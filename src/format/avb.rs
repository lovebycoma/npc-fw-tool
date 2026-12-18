//! AVB vbmeta (replaces avbtool): hash descriptors, vbmeta build/sign (SHA256_RSA4096), parsing.
//!
//! The device boots unlocked (empty `security`), so a locally generated key (output/avb-key.pem)
//! is enough. flags=1 disables hashtree (dm-verity) verification.

use anyhow::{Context, Result, bail};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const FLAG_HASHTREE_DISABLED: u32 = 1;
pub const FLAG_VERIFICATION_DISABLED: u32 = 2;
const ALG_SHA256_RSA4096: u32 = 2;
const TAG_HASH: u64 = 2;
const TAG_CHAIN: u64 = 4;
const RELEASE: &str = "avbtool 1.4.0";

fn be64(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(b[o..o + 8].try_into().unwrap())
}
fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}
fn round(n: usize, m: usize) -> usize {
    n.div_ceil(m) * m
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashDesc {
    pub partition: String,
    pub image_size: u64,
    pub salt: Vec<u8>,
    pub digest: Vec<u8>,
}

impl HashDesc {
    /// Descriptor over the whole image; the salt is derived from name and content for reproducibility.
    pub fn new(partition: &str, image: &[u8]) -> HashDesc {
        let salt =
            Sha256::new().chain_update(b"plf-avb-salt:").chain_update(partition).chain_update(Sha256::digest(image)).finalize().to_vec();
        Self::with_salt(partition, image, salt)
    }

    pub fn with_salt(partition: &str, image: &[u8], salt: Vec<u8>) -> HashDesc {
        let digest = Sha256::new().chain_update(&salt).chain_update(image).finalize().to_vec();
        HashDesc { partition: partition.into(), image_size: image.len() as u64, salt, digest }
    }

    pub fn encode(&self) -> Vec<u8> {
        let payload = self.partition.len() + self.salt.len() + self.digest.len();
        let nbf = round(116 + payload, 8);
        let mut b = Vec::with_capacity(16 + nbf);
        b.extend(TAG_HASH.to_be_bytes());
        b.extend((nbf as u64).to_be_bytes());
        b.extend(self.image_size.to_be_bytes());
        let mut alg = [0u8; 32];
        alg[..6].copy_from_slice(b"sha256");
        b.extend(alg);
        for v in [self.partition.len(), self.salt.len(), self.digest.len(), 0] {
            b.extend((v as u32).to_be_bytes());
        }
        b.extend([0u8; 60]);
        b.extend(self.partition.as_bytes());
        b.extend(&self.salt);
        b.extend(&self.digest);
        b.resize(16 + nbf, 0);
        b
    }
}

/// One descriptor as stored (tag + size header included), with the partition it names for hash/chain descriptors.
#[derive(Clone, Debug)]
pub struct Descriptor {
    pub tag: u64,
    pub partition: Option<String>,
    pub raw: Vec<u8>,
}

/// Parsed vbmeta summary.
#[derive(Debug)]
pub struct Vbmeta {
    pub flags: u32,
    pub algorithm: u32,
    pub rollback_index: u64,
    pub hashes: Vec<HashDesc>,
    /// Every descriptor in order, unparsed, so a rebuilt vbmeta can carry the stock ones over unchanged.
    pub descriptors: Vec<Descriptor>,
    pub release: String,
}

pub fn parse(data: &[u8]) -> Result<Vbmeta> {
    if data.len() < 256 || &data[..4] != b"AVB0" {
        bail!("not a vbmeta image");
    }
    let auth = be64(data, 12) as usize;
    let aux = data.get(256 + auth..256 + auth + be64(data, 20) as usize).context("vbmeta truncated")?;
    let (doff, dsize) = (be64(data, 96) as usize, be64(data, 104) as usize);
    let desc = aux.get(doff..doff + dsize).context("vbmeta descriptors out of range")?;
    let mut hashes = Vec::new();
    let mut descriptors = Vec::new();
    let mut o = 0;
    while o + 16 <= desc.len() {
        let (tag, nbf) = (be64(desc, o), be64(desc, o + 8) as usize);
        let d = desc.get(o..o.checked_add(16 + nbf).context("descriptor size overflow")?).context("descriptor truncated")?;
        let partition = match tag {
            TAG_HASH if d.len() >= 132 => d.get(132..132 + be32(d, 56) as usize),
            TAG_CHAIN if d.len() >= 92 => d.get(92..92 + be32(d, 20) as usize),
            _ => None,
        }
        .map(|n| String::from_utf8_lossy(n).into_owned());
        descriptors.push(Descriptor { tag, partition, raw: d.to_vec() });
        if tag == TAG_HASH && d.len() >= 132 {
            let (nl, sl, dl) = (be32(d, 56) as usize, be32(d, 60) as usize, be32(d, 64) as usize);
            let p = d.get(132..132 + nl + sl + dl).context("hash descriptor truncated")?;
            hashes.push(HashDesc {
                partition: String::from_utf8_lossy(&p[..nl]).into_owned(),
                image_size: be64(d, 16),
                salt: p[nl..nl + sl].to_vec(),
                digest: p[nl + sl..].to_vec(),
            });
        }
        o += 16 + nbf;
    }
    let release = String::from_utf8_lossy(data[128..176].split(|&c| c == 0).next().unwrap_or(&[])).into_owned();
    Ok(Vbmeta { flags: be32(data, 120), algorithm: be32(data, 28), rollback_index: be64(data, 112), hashes, descriptors, release })
}

/// AVB public key format: num_bits, n0inv, n, rr (all big-endian).
fn encode_public_key(key: &RsaPrivateKey) -> Vec<u8> {
    let n = key.n();
    let bits = n.bits();
    let bytes = bits / 8;
    let n_bytes = n.to_bytes_be();
    let lo = u32::from_be_bytes(n_bytes[n_bytes.len() - 4..].try_into().unwrap());
    // n0inv = -1/n[0] mod 2^32 (Newton iteration)
    let mut x: u32 = lo;
    for _ in 0..5 {
        x = x.wrapping_mul(2u32.wrapping_sub(lo.wrapping_mul(x)));
    }
    let n0inv = x.wrapping_neg();
    let rr = (BigUint::from(1u8) << (2 * bits)) % n;
    let pad_be = |v: Vec<u8>| {
        let mut o = vec![0u8; bytes - v.len()];
        o.extend(v);
        o
    };
    let mut out = Vec::new();
    out.extend((bits as u32).to_be_bytes());
    out.extend(n0inv.to_be_bytes());
    out.extend(pad_be(n_bytes));
    out.extend(pad_be(rr.to_bytes_be()));
    out
}

/// Signed vbmeta image, zero-padded to a multiple of `padding`.
pub fn make_vbmeta(key: &RsaPrivateKey, descs: &[HashDesc], flags: u32, padding: usize) -> Result<Vec<u8>> {
    let raw: Vec<Vec<u8>> = descs.iter().map(HashDesc::encode).collect();
    make_vbmeta_raw(key, &raw, flags, 0, padding)
}

/// Signed vbmeta from already-encoded descriptors (e.g. stock ones carried over).
pub fn make_vbmeta_raw(key: &RsaPrivateKey, descs: &[Vec<u8>], flags: u32, rollback_index: u64, padding: usize) -> Result<Vec<u8>> {
    if key.size() != 512 {
        bail!("AVB key must be RSA-4096");
    }
    let descriptors: Vec<u8> = descs.concat();
    let pk = encode_public_key(key);
    let mut aux = descriptors.clone();
    aux.extend(&pk);
    aux.resize(round(aux.len(), 64), 0);
    let auth_size = round(32 + 512, 64);

    let mut h = Vec::with_capacity(256);
    h.extend(b"AVB0");
    h.extend(1u32.to_be_bytes());
    h.extend(0u32.to_be_bytes());
    h.extend((auth_size as u64).to_be_bytes());
    h.extend((aux.len() as u64).to_be_bytes());
    h.extend(ALG_SHA256_RSA4096.to_be_bytes());
    for v in [
        0u64,                                  // hash_offset
        32,                                    // hash_size
        32,                                    // signature_offset
        512,                                   // signature_size
        descriptors.len() as u64,              // public_key_offset
        pk.len() as u64,                       // public_key_size
        (descriptors.len() + pk.len()) as u64, // public_key_metadata_offset
        0,                                     // public_key_metadata_size
        0,                                     // descriptors_offset
        descriptors.len() as u64,              // descriptors_size
        rollback_index,                        // rollback_index
    ] {
        h.extend(v.to_be_bytes());
    }
    h.extend(flags.to_be_bytes());
    h.extend(0u32.to_be_bytes()); // rollback_index_location
    let mut rel = [0u8; 48];
    rel[..RELEASE.len()].copy_from_slice(RELEASE.as_bytes());
    h.extend(rel);
    h.resize(256, 0);

    let hash = Sha256::new().chain_update(&h).chain_update(&aux).finalize();
    let sig = key.sign(Pkcs1v15Sign::new::<Sha256>(), &hash)?;
    let mut auth = hash.to_vec();
    auth.extend(sig);
    auth.resize(auth_size, 0);

    let mut out = [h, auth, aux].concat();
    out.resize(round(out.len(), padding.max(1)), 0);
    Ok(out)
}

/// Verify the signature (self-check).
pub fn verify(data: &[u8], key: &RsaPrivateKey) -> Result<()> {
    let auth = be64(data, 12) as usize;
    let aux_len = be64(data, 20) as usize;
    let hash = Sha256::new().chain_update(&data[..256]).chain_update(&data[256 + auth..256 + auth + aux_len]).finalize();
    if data[256..288] != hash[..] {
        bail!("vbmeta hash mismatch");
    }
    key.to_public_key().verify(Pkcs1v15Sign::new::<Sha256>(), &hash, &data[288..288 + 512]).context("vbmeta signature does not verify")
}

/// Local signing key; created if missing (RSA-4096, PKCS#8 PEM).
pub fn load_or_create_key(path: &Path) -> Result<(RsaPrivateKey, bool)> {
    if path.is_file() {
        let pem = std::fs::read_to_string(path)?;
        let key = RsaPrivateKey::from_pkcs8_pem(&pem)
            .or_else(|_| <RsaPrivateKey as rsa::pkcs1::DecodeRsaPrivateKey>::from_pkcs1_pem(&pem))
            .with_context(|| format!("cannot read AVB key {}", path.display()))?;
        return Ok((key, false));
    }
    let key = RsaPrivateKey::new(&mut rand_core::OsRng, 4096)?;
    let pem = key.to_pkcs8_pem(LineEnding::LF)?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, pem.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok((key, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stock-like chain descriptor survives a rebuild byte for byte, and boot's is replaced.
    #[test]
    fn carries_stock_descriptors() {
        let key = RsaPrivateKey::new(&mut rand_core::OsRng, 4096).unwrap();
        let mut chain = vec![0u8; 16 + 76 + 16];
        chain[..8].copy_from_slice(&TAG_CHAIN.to_be_bytes());
        chain[8..16].copy_from_slice(&(76u64 + 16).to_be_bytes());
        chain[20..24].copy_from_slice(&13u32.to_be_bytes());
        chain[92..105].copy_from_slice(b"vbmeta_system");
        let old_boot = HashDesc::new("boot", b"old").encode();
        let stock = make_vbmeta_raw(&key, &[old_boot, chain.clone()], 0, 7, 4096).unwrap();
        let p = parse(&stock).unwrap();
        assert_eq!(p.rollback_index, 7);
        assert_eq!(p.descriptors.iter().map(|d| d.partition.clone().unwrap()).collect::<Vec<_>>(), ["boot", "vbmeta_system"]);
        assert_eq!(p.descriptors[1].raw, chain);
        let new_boot = HashDesc::new("boot", b"new");
        let out = make_vbmeta_raw(&key, &[new_boot.encode(), p.descriptors[1].raw.clone()], FLAG_HASHTREE_DISABLED, 7, 4096).unwrap();
        verify(&out, &key).unwrap();
        let q = parse(&out).unwrap();
        assert_eq!(q.flags, FLAG_HASHTREE_DISABLED);
        assert_eq!(q.hashes, vec![new_boot]);
        assert_eq!(q.descriptors[1].raw, chain);
    }
}
