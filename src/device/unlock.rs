//! Bootloader unlock by rewriting the lock-state record in `seccfg`.
//!
//! `seccfg` is an 8 MiB partition whose first 512-byte sector holds a MediaTek V4 security-config record: a magic,
//! a version, a size, the lock-state fields, and a trailing SHA-256 over the record. Unlocking flips the lock-state
//! fields to "unlocked" and recomputes the hash; nothing else in the record changes, and only that one sector is
//! written. This is the single most dangerous write the tool makes, so it is fenced (AGENTS.md "Unlock is fenced").
//!
//! **Unverified on hardware.** The field offsets and the unlock value below are the public MediaTek V4 layout; the
//! first real run must confirm that the parsed record round-trips and that the device reports `unlocked` afterwards.

use super::Session;
use crate::ui::Ctx;
use crate::{download, paths, pins, tr};
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

const MAGIC: u32 = 0x4D4D_4D4D;
const VERSION: u32 = 4;
/// Lock-state value meaning "unlocked" in the V4 record.
const UNLOCK: u32 = 3;
// Field offsets within the record.
const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_SIZE: usize = 8;
const OFF_LOCK_STATE: usize = 12;
const OFF_CRITICAL: usize = 16;
/// The record ends with a 32-byte (plain or SEJ-encrypted) SHA-256 over everything before it.
const HASH_LEN: usize = 32;

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HashMode {
    Plain,
    SejHw { legacy: bool, xor_iv: bool },
}

/// A parsed V4 seccfg record (held as the full 512-byte first sector).
pub struct Seccfg {
    sector: Vec<u8>,
    size: usize,
    mode: HashMode,
}

impl Seccfg {
    pub fn parse(sector: &[u8]) -> Result<Seccfg> {
        Self::parse_with(sector, None)
    }

    fn parse_with(sector: &[u8], s: Option<&mut Session>) -> Result<Seccfg> {
        if sector.len() < 512 {
            bail!("seccfg sector too small");
        }
        if u32le(sector, OFF_MAGIC) != MAGIC {
            bail!("seccfg: bad magic {:#010x}", u32le(sector, OFF_MAGIC));
        }
        if u32le(sector, OFF_VERSION) != VERSION {
            bail!("seccfg: unsupported version {} (only V4)", u32le(sector, OFF_VERSION));
        }
        let size = u32le(sector, OFF_SIZE) as usize;
        if size < OFF_CRITICAL + 4 + HASH_LEN || size > sector.len() {
            bail!("seccfg: record size {size} out of range");
        }
        let plain: [u8; 32] = Sha256::digest(&sector[..size - HASH_LEN]).into();
        let trailer: [u8; 32] = sector[size - HASH_LEN..size].try_into().unwrap();
        let mode = if trailer == plain {
            HashMode::Plain
        } else if let Some(sess) = s {
            let candidates = [
                HashMode::SejHw { legacy: false, xor_iv: false },
                HashMode::SejHw { legacy: true, xor_iv: false },
                HashMode::SejHw { legacy: true, xor_iv: true },
            ];
            let mut found = None;
            for m in candidates {
                if let HashMode::SejHw { legacy, xor_iv } = m
                    && sej_v3_crypt(sess, &trailer, false, legacy, xor_iv)? == plain
                {
                    found = Some(m);
                    break;
                }
            }
            found.context("seccfg: hash mismatch (plain and SEJ hardware modes) — refusing to touch it")?
        } else {
            bail!("seccfg: hash mismatch — record layout not understood, refusing to touch it");
        };
        Ok(Seccfg { sector: sector[..512].to_vec(), size, mode })
    }

    pub fn lock_state(&self) -> u32 {
        u32le(&self.sector, OFF_LOCK_STATE)
    }

    pub fn is_unlocked(&self) -> bool {
        self.lock_state() == UNLOCK
    }

    /// Returns the single 512-byte sector to write to unlock, or None if already unlocked.
    /// Only the lock-state fields and the trailing hash differ from the current sector.
    pub fn unlocked_sector(&self) -> Option<Vec<u8>> {
        self.unlocked_sector_with(None).ok().flatten()
    }

    fn unlocked_sector_with(&self, s: Option<&mut Session>) -> Result<Option<Vec<u8>>> {
        if self.is_unlocked() {
            return Ok(None);
        }
        let mut out = self.sector.clone();
        out[OFF_LOCK_STATE..OFF_LOCK_STATE + 4].copy_from_slice(&UNLOCK.to_le_bytes());
        out[OFF_CRITICAL..OFF_CRITICAL + 4].copy_from_slice(&0u32.to_le_bytes());
        let plain: [u8; 32] = Sha256::digest(&out[..self.size - HASH_LEN]).into();
        let trailer = match self.mode {
            HashMode::Plain => plain,
            HashMode::SejHw { legacy, xor_iv } => {
                let sess = s.context("SEJ hardware session required to sign unlocked seccfg")?;
                sej_v3_crypt(sess, &plain, true, legacy, xor_iv)?
            }
        };
        out[self.size - HASH_LEN..self.size].copy_from_slice(&trailer);
        Ok(Some(out))
    }

    /// Bytes that must be identical between the current and the unlocked sector (everything but lock state and hash).
    fn frozen_ranges(&self) -> Vec<std::ops::Range<usize>> {
        vec![0..OFF_LOCK_STATE, OFF_CRITICAL + 4..self.size - HASH_LEN, self.size..512]
    }
}

/// The fence, checked by both `run` and `Session::unlock_write`: `before` is a valid locked V4 record, `after` is
/// exactly `Seccfg::unlocked_sector` of it, and no byte outside the lock-state fields and the hash differs.
pub fn check_candidate(before: &[u8], after: &[u8]) -> Result<()> {
    check_candidate_with(before, after, None)
}

pub(super) fn check_candidate_with(before: &[u8], after: &[u8], mut s: Option<&mut Session>) -> Result<()> {
    if before.len() != 512 || after.len() != 512 {
        bail!("unlock: candidate must be exactly one 512-byte sector");
    }
    let cfg = Seccfg::parse_with(before, s.as_deref_mut())?;
    if cfg.is_unlocked() {
        bail!("unlock: record is already unlocked");
    }
    let expected = cfg.unlocked_sector_with(s.as_deref_mut())?.context("unlock: no candidate generated")?;
    if after != expected.as_slice() {
        bail!("unlock: candidate is not the computed unlock record — refusing");
    }
    for r in cfg.frozen_ranges() {
        if after[r.clone()] != before[r.clone()] {
            bail!("unlock: a byte outside the lock-state field would change — refusing");
        }
    }
    if !Seccfg::parse_with(after, s)?.is_unlocked() {
        bail!("unlock: prepared sector does not read back as unlocked");
    }
    Ok(())
}

/// Checks whether `seccfg` is unlocked (loading `da_x.bin` if SEJ hardware decryption is needed).
pub fn is_unlocked(ctx: &Ctx, s: &mut Session) -> Result<bool> {
    let (start, _) = s.gpt.part("seccfg").map(|p| (p.start, p.count)).ok_or_else(|| anyhow::anyhow!(tr!("unlock-no-seccfg")))?;
    let sector = s.read_vec(start, 1)?;
    if let Ok(cfg) = Seccfg::parse(&sector) {
        return Ok(cfg.is_unlocked());
    }
    let da_ext = std::fs::read(download::fetch(ctx, &pins::DA_EXT, &paths::get().downloads)?)?;
    s.load_extension(&da_ext)?;
    Ok(Seccfg::parse_with(&sector, Some(s))?.is_unlocked())
}

/// Reads seccfg, requires a verified backup holding this exact partition, confirms with the user, writes exactly one
/// sector through the session fence, and compares the whole partition afterwards.
pub fn run(ctx: &Ctx, s: &mut Session) -> Result<Vec<String>> {
    let (start, count) = s.gpt.part("seccfg").map(|p| (p.start, p.count)).ok_or_else(|| anyhow::anyhow!(tr!("unlock-no-seccfg")))?;
    if count * 512 != pins::SECCFG_SIZE {
        bail!(tr!("unlock-wrong-size", &crate::fmt::bytes(count * 512)));
    }
    let sector = s.read_vec(start, 1)?;
    // Load da_x.bin lazily so SEJ hardware registers are reachable if the seccfg hash is SEJ-encrypted.
    let da_ext = std::fs::read(download::fetch(ctx, &pins::DA_EXT, &paths::get().downloads)?)?;
    s.load_extension(&da_ext)?;

    let cfg = Seccfg::parse_with(&sector, Some(s))?;
    if cfg.is_unlocked() {
        return Ok(vec![tr!("unlock-already").into()]);
    }
    let Some(new_sector) = cfg.unlocked_sector_with(Some(s))? else {
        return Ok(vec![tr!("unlock-already").into()]);
    };
    check_candidate_with(&sector, &new_sector, Some(s))?;

    // The original record must be safe on the PC first: a complete backup of this device (GPT + CID) whose
    // seccfg.img is intact and identical to the whole partition on the device right now.
    let bk = super::backups_for(s).0.ok_or_else(|| anyhow::anyhow!(tr!("unlock-need-backup")))?;
    s.owns(&bk)?;
    bk.verify(ctx, &["seccfg.img"])?;
    let saved = std::fs::read(bk.file("seccfg.img"))?;
    let label = tr!("unlock-verify");
    let before = read_all(ctx, s, label, start, count)?;
    if saved != before {
        bail!(tr!("unlock-backup-differs", &bk.name));
    }

    ctx.warn(tr!("unlock-explain"));
    ctx.info(tr!("unlock-irreversible"));
    if !ctx.confirm_word(tr!("unlock-confirm"), "UNLOCK")? {
        return Err(crate::ui::Cancelled.into());
    }

    ctx.head(tr!("unlock-writing"));
    s.unlock_write(&sector, &new_sector)?;
    // Whole partition: sector 0 must be the new record, every other byte exactly what was there before.
    let after = read_all(ctx, s, label, start, count)?;
    if after[..512] != new_sector[..] || after[512..] != before[512..] || !Seccfg::parse_with(&after[..512], Some(s))?.is_unlocked() {
        bail!(tr!("unlock-readback-failed"));
    }
    ctx.ok(tr!("unlock-done"));
    Ok(vec![tr!("unlock-done").into()])
}

/// Runs the MediaTek SEJ (HACC) hardware AES-128-CBC engine on a 32-byte seccfg hash via `da_x.bin` register I/O.
fn sej_v3_crypt(s: &mut Session, data: &[u8; 32], encrypt: bool, legacy: bool, xor_iv: bool) -> Result<[u8; 32]> {
    const HACC_ACON: u32 = pins::SEJ_BASE + 0x0004;
    const HACC_ACON2: u32 = pins::SEJ_BASE + 0x0008;
    const HACC_ACONK: u32 = pins::SEJ_BASE + 0x000C;
    const HACC_ASRC0: u32 = pins::SEJ_BASE + 0x0010;
    const HACC_AKEY0: u32 = pins::SEJ_BASE + 0x0020;
    const HACC_ACFG0: u32 = pins::SEJ_BASE + 0x0040;
    const HACC_AOUT0: u32 = pins::SEJ_BASE + 0x0050;
    const HACC_SECINIT0_NEW: u32 = pins::SEJ_BASE + 0x00BC;

    const HACC_AES_ENC: u32 = 0x0000_0001;
    const HACC_AES_CBC: u32 = 0x0000_0002;
    const HACC_AES_START: u32 = 0x0000_0001;
    const HACC_AES_CLR: u32 = 0x0000_0002;
    const HACC_AES_RDY: u32 = 0x0000_8000;
    const HACC_AES_BK2C: u32 = 0x0000_0010;
    const HACC_AES_R2K: u32 = 0x0000_0100;

    const G_CFG_RANDOM_PATTERN: [u32; 12] = [
        0x2D44_BB70,
        0xA744_D227,
        0xD0A9_864B,
        0x83FF_C244,
        0x7EC8_266B,
        0x43E8_0FB2,
        0x01A6_348A,
        0x2067_F9A0,
        0x5453_6405,
        0xD546_A6B1,
        0x1CC3_EC3A,
        0xDE37_7A83,
    ];
    const G_HACC_CFG_1: [u32; 4] = [0x9ED4_0400, 0x00E8_84A1, 0xE3F0_83BD, 0x2F4E_6D8A];

    let mut buf = *data;
    if encrypt && xor_iv {
        for (i, &k) in G_HACC_CFG_1.iter().enumerate() {
            let v = u32le(&buf, i * 4) ^ k;
            buf[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }

    let acon = HACC_AES_CBC | if encrypt { HACC_AES_ENC } else { 0 };
    for i in 0..8 {
        s.write_reg32(HACC_AKEY0 + i * 4, 0)?;
    }
    s.write_reg32(HACC_ACON, HACC_AES_CBC)?;
    s.write_reg32(HACC_ACONK, HACC_AES_BK2C | HACC_AES_R2K)?;
    s.write_reg32(HACC_ACON2, HACC_AES_CLR)?;
    for (i, &v) in G_HACC_CFG_1.iter().enumerate() {
        s.write_reg32(HACC_ACFG0 + i as u32 * 4, v)?;
    }
    if legacy {
        let v = s.read_reg32(HACC_SECINIT0_NEW)?;
        s.write_reg32(HACC_SECINIT0_NEW, v | 2)?;
        let v = s.read_reg32(HACC_ACON2)?;
        s.write_reg32(HACC_ACON2, v | 0x4000_0000)?;
        for _ in 0..20 {
            if s.read_reg32(HACC_ACON2)? > 0x8000_0000 {
                break;
            }
        }
        let v = s.read_reg32(HACC_SECINIT0_NEW)?;
        s.write_reg32(HACC_SECINIT0_NEW, v & 0xFFFF_FFFE)?;
        s.write_reg32(HACC_ACONK, HACC_AES_BK2C)?;
        s.write_reg32(HACC_ACON, acon)?;
    } else {
        s.write_reg32(HACC_SECINIT0_NEW, 1)?;
        for r in 0..3 {
            for i in 0..4 {
                s.write_reg32(HACC_ASRC0 + i as u32 * 4, G_CFG_RANDOM_PATTERN[r * 4 + i])?;
            }
            s.write_reg32(HACC_ACON2, HACC_AES_START)?;
            for _ in 0..20 {
                if s.read_reg32(HACC_ACON2)? & HACC_AES_RDY != 0 {
                    break;
                }
            }
        }
        s.write_reg32(HACC_ACON2, HACC_AES_CLR)?;
        for (i, &v) in G_HACC_CFG_1.iter().enumerate() {
            s.write_reg32(HACC_ACFG0 + i as u32 * 4, v)?;
        }
        s.write_reg32(HACC_ACON, acon)?;
        s.write_reg32(HACC_ACONK, 0)?;
    }

    if legacy {
        let v = s.read_reg32(HACC_ACONK)?;
        s.write_reg32(HACC_ACONK, v & 0xFFFF_FEFF)?;
    }
    let mut out = [0u8; 32];
    for blk in 0..2 {
        for i in 0..4 {
            s.write_reg32(HACC_ASRC0 + i as u32 * 4, u32le(&buf, blk * 16 + i * 4))?;
        }
        s.write_reg32(HACC_ACON2, HACC_AES_START)?;
        for _ in 0..20 {
            if s.read_reg32(HACC_ACON2)? & HACC_AES_RDY != 0 {
                break;
            }
        }
        for i in 0..4 {
            let v = s.read_reg32(HACC_AOUT0 + i as u32 * 4)?;
            out[blk * 16 + i * 4..blk * 16 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }

    s.write_reg32(HACC_ACON2, HACC_AES_CLR)?;
    for i in 0..8 {
        s.write_reg32(HACC_AKEY0 + i * 4, 0)?;
    }
    if !encrypt && xor_iv {
        for (i, &k) in G_HACC_CFG_1.iter().enumerate() {
            let v = u32le(&out, i * 4) ^ k;
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    Ok(out)
}

/// Reads the whole partition (8 MiB) into memory; not cancellable, it is part of the write's verification.
fn read_all(ctx: &Ctx, s: &mut Session, label: &str, start: u64, count: u64) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((count * 512) as usize);
    let total = count * 512;
    // Small reads so progress shows; each is a complete DA command.
    let step = 2048;
    let mut off = 0;
    while off < count {
        let n = step.min(count - off);
        out.extend_from_slice(&s.read_vec(start + off, n)?);
        off += n;
        ctx.progress(label, off * 512, total);
    }
    ctx.progress_clear();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A locked V4 record with a valid trailing hash.
    fn locked() -> Vec<u8> {
        let size = 60usize;
        let mut b = vec![0u8; 512];
        b[OFF_MAGIC..4].copy_from_slice(&MAGIC.to_le_bytes());
        b[OFF_VERSION..8].copy_from_slice(&VERSION.to_le_bytes());
        b[OFF_SIZE..12].copy_from_slice(&(size as u32).to_le_bytes());
        b[OFF_LOCK_STATE..16].copy_from_slice(&1u32.to_le_bytes());
        b[OFF_CRITICAL..20].copy_from_slice(&1u32.to_le_bytes());
        b[20..24].copy_from_slice(&0x4545_4545u32.to_le_bytes());
        b[100] = 0x5a; // beyond the record: must never change
        let h: [u8; 32] = Sha256::digest(&b[..size - HASH_LEN]).into();
        b[size - HASH_LEN..size].copy_from_slice(&h);
        b
    }

    #[test]
    fn candidate_accepted() {
        let before = locked();
        let after = Seccfg::parse(&before).unwrap().unlocked_sector().unwrap();
        check_candidate(&before, &after).unwrap();
        assert!(Seccfg::parse(&after).unwrap().is_unlocked());
    }

    #[test]
    fn candidate_rejects_any_other_change() {
        let before = locked();
        let good = Seccfg::parse(&before).unwrap().unlocked_sector().unwrap();
        for i in [0, 8, 20, 100, 511] {
            let mut bad = good.clone();
            bad[i] ^= 1;
            assert!(check_candidate(&before, &bad).is_err(), "byte {i}");
        }
        assert!(check_candidate(&before, &good[..511]).is_err());
        assert!(check_candidate(&good, &good).is_err(), "already unlocked");
    }

    #[test]
    fn parse_rejects_bad_hash() {
        let mut b = locked();
        b[OFF_LOCK_STATE] = 3;
        assert!(Seccfg::parse(&b).is_err());
    }
}
