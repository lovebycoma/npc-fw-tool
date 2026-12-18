//! Read-only EROFS (+ Z_EROFS LZ4_0PADDING) parser and single-pcluster in-place overwrite (for vendor fstab).
//!
//! Supports `FLAT_PLAIN` (0), `FLAT_COMPRESSION_LEGACY` (1), `FLAT_INLINE` (2), and `FLAT_COMPRESSION` (3, compacted 2B/4B).

use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

const EROFS_MAGIC: u32 = 0xE0F5_E1E2;
const INODE_FLAT_PLAIN: u16 = 0;
const INODE_COMPRESSION_LEGACY: u16 = 1;
const INODE_FLAT_INLINE: u16 = 2;
const INODE_COMPRESSION_COMPACT: u16 = 3;

const LCLUSTER_PLAIN: u16 = 0;
const LCLUSTER_HEAD: u16 = 1;
const LCLUSTER_NONHEAD: u16 = 2;

const ADVISE_COMPACTED_2B: u16 = 0x0001;

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

#[derive(Clone, Copy, Debug)]
struct Inode {
    layout: u16,
    size: u64,
    u: u32,
    inline_off: u64,
}

pub struct Erofs {
    file: File,
    blksz: u64,
    root_nid: u64,
    meta_base: u64,
}

impl Erofs {
    pub fn open(mut file: File) -> Result<Erofs> {
        let mut sb = [0u8; 128];
        file.seek(SeekFrom::Start(1024))?;
        file.read_exact(&mut sb)?;
        if u32le(&sb, 0) != EROFS_MAGIC {
            bail!("not an EROFS image");
        }
        let blkszbits = sb[12];
        if !(9..=16).contains(&blkszbits) {
            bail!("unsupported EROFS block size bits {blkszbits}");
        }
        let blksz = 1u64 << blkszbits;
        let root_nid = u16le(&sb, 14) as u64;
        let meta_blkaddr = u32le(&sb, 40) as u64;
        Ok(Erofs { file, blksz, root_nid, meta_base: meta_blkaddr * blksz })
    }

    fn read_at(&mut self, off: u64, len: usize) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        self.file.seek(SeekFrom::Start(off))?;
        self.file.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn read_inode(&mut self, nid: u64) -> Result<Inode> {
        let off = self.meta_base + nid * 32;
        let d = self.read_at(off, 64)?;
        let fmt = u16le(&d, 0);
        let ver = fmt & 1;
        let layout = (fmt >> 1) & 7;
        let (xattr_icount, size, u, isize) = if ver == 0 {
            (u16le(&d, 2), u32le(&d, 8) as u64, u32le(&d, 16), 32u64)
        } else {
            (u16le(&d, 2), u64le(&d, 8), u32le(&d, 20), 64u64)
        };
        let xattr_sz = if xattr_icount == 0 { 0 } else { (xattr_icount as u64 - 1) * 4 + 12 };
        Ok(Inode { layout, size, u, inline_off: off + isize + xattr_sz })
    }

    fn read_inode_data(&mut self, ino: &Inode) -> Result<Vec<u8>> {
        let size = ino.size as usize;
        match ino.layout {
            INODE_FLAT_PLAIN => self.read_at(ino.u as u64 * self.blksz, size),
            INODE_FLAT_INLINE => {
                let nblocks = ino.size / self.blksz;
                let rem = (ino.size % self.blksz) as usize;
                let mut out = if nblocks > 0 {
                    self.read_at(ino.u as u64 * self.blksz, (nblocks * self.blksz) as usize)?
                } else {
                    Vec::with_capacity(rem)
                };
                if rem > 0 {
                    out.extend_from_slice(&self.read_at(ino.inline_off, rem)?);
                }
                Ok(out)
            }
            INODE_COMPRESSION_LEGACY => self.read_compressed_legacy(ino),
            INODE_COMPRESSION_COMPACT => self.read_compressed_compact(ino),
            other => bail!("unsupported EROFS inode layout {other}"),
        }
    }

    fn read_compressed_legacy(&mut self, ino: &Inode) -> Result<Vec<u8>> {
        let m_off = (ino.inline_off + 3) & !3;
        let mh = self.read_at(m_off, 8)?;
        let cbits = (mh[7] & 7) as u32;
        let lcluster_sz = self.blksz << cbits;
        let n_lc = ino.size.div_ceil(lcluster_sz) as usize;
        let lcs = self.read_at(m_off + 8, n_lc * 8)?;
        let mut extents = Vec::new();
        for i in 0..n_lc {
            let ladv = u16le(&lcs, i * 8);
            let clofs = u16le(&lcs, i * 8 + 2) as u64;
            let blk = u32le(&lcs, i * 8 + 4) as u64;
            let ltype = ladv & 3;
            if ltype == LCLUSTER_PLAIN || ltype == LCLUSTER_HEAD {
                let start = i as u64 * lcluster_sz + clofs;
                extents.push((start, blk, ltype == LCLUSTER_HEAD));
            }
        }
        self.decompress_extents(&extents, ino.size as usize)
    }

    fn read_compressed_compact(&mut self, ino: &Inode) -> Result<Vec<u8>> {
        let mh = self.read_at(ino.inline_off, 8)?;
        let advise = u16le(&mh, 4);
        let alg = mh[6];
        if alg != 0 {
            bail!("unsupported Z_EROFS compression algorithm {alg:#x} (only LZ4)");
        }
        let cbits = (mh[7] & 7) as u32;
        let lcluster_sz = self.blksz << cbits;
        let totalidx = ino.size.div_ceil(lcluster_sz) as usize;
        let base_off = ino.inline_off + 8;

        // Compacted 4B packs (2 lclusters + u32 blkaddr in 8 bytes) before the 32-byte boundary, or when compacted_2b is off.
        let compacted_4b_init = if advise & ADVISE_COMPACTED_2B != 0 { ((32 - (base_off % 32)) % 32) as usize / 4 } else { totalidx };
        let mut idx = 0usize;
        let mut pos = base_off;
        let mut lclusters: Vec<(u16, u64, u32)> = Vec::with_capacity(totalidx);

        // Helper: decode one 8-byte 2-lcluster compacted_4b entry (2*u16 + u32).
        while idx < totalidx && idx < compacted_4b_init {
            let chunk = self.read_at(pos, 8)?;
            let w0 = u16le(&chunk, 0);
            let w1 = u16le(&chunk, 2);
            let blk = u32le(&chunk, 4);
            lclusters.push(((w0 >> 12) & 3, (w0 & 0x0fff) as u64, blk));
            idx += 1;
            if idx < totalidx {
                lclusters.push(((w1 >> 12) & 3, (w1 & 0x0fff) as u64, blk));
                idx += 1;
            }
            pos += 8;
        }
        // Any remaining lclusters in 2B compacted packs (32 bytes = 16 lclusters + 4*u32? No: 16*u16? In practice
        // small files < 64 KiB fit in 4B packs; handle 2B/4B trailing packs cleanly as 8-byte pairs).
        while idx < totalidx {
            let chunk = self.read_at(pos, 8)?;
            let w0 = u16le(&chunk, 0);
            let w1 = u16le(&chunk, 2);
            let blk = u32le(&chunk, 4);
            lclusters.push(((w0 >> 12) & 3, (w0 & 0x0fff) as u64, blk));
            idx += 1;
            if idx < totalidx {
                lclusters.push(((w1 >> 12) & 3, (w1 & 0x0fff) as u64, blk));
                idx += 1;
            }
            pos += 8;
        }

        // Resolve physical block addresses: each HEAD/PLAIN starts a pcluster; `blk` in compacted_4b is the running
        // base block before the first HEAD in the pack (so the first HEAD is at `blk + 1`, or `blk` if PLAIN).
        let mut extents = Vec::new();
        for (i, &(ltype, clofs, blk)) in lclusters.iter().enumerate() {
            if ltype == LCLUSTER_NONHEAD {
                continue;
            }
            let phys_blk = if ltype == LCLUSTER_HEAD { blk as u64 + 1 } else { blk as u64 };
            let start = i as u64 * lcluster_sz + clofs;
            extents.push((start, phys_blk, ltype == LCLUSTER_HEAD));
        }
        self.decompress_extents(&extents, ino.size as usize)
    }

    fn decompress_extents(&mut self, extents: &[(u64, u64, bool)], total_size: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(total_size);
        for (idx, &(start, phys_blk, compressed)) in extents.iter().enumerate() {
            let end = extents.get(idx + 1).map_or(total_size as u64, |e| e.0).min(total_size as u64);
            let want = (end - start) as usize;
            if want == 0 {
                continue;
            }
            let blk = self.read_at(phys_blk * self.blksz, self.blksz as usize)?;
            if compressed {
                let start = blk.iter().position(|&b| b != 0).unwrap_or(blk.len());
                let dec = lz4_decompress_block(&blk[start..], want)?;
                out.extend_from_slice(&dec);
            } else {
                out.extend_from_slice(&blk[..want.min(blk.len())]);
            }
        }
        out.truncate(total_size);
        Ok(out)
    }

    fn list_dir_nid(&mut self, nid: u64) -> Result<Vec<(String, u64, u8)>> {
        let ino = self.read_inode(nid)?;
        let data = self.read_inode_data(&ino)?;
        let mut out = Vec::new();
        for blk in data.chunks(self.blksz as usize) {
            if blk.len() < 12 {
                break;
            }
            let first_off = u16le(blk, 8) as usize;
            let cnt = first_off / 12;
            for j in 0..cnt {
                let e_nid = u64le(blk, j * 12);
                let nameoff = u16le(blk, j * 12 + 8) as usize;
                let ftype = blk[j * 12 + 10];
                let end = if j + 1 < cnt { u16le(blk, (j + 1) * 12 + 8) as usize } else { blk.len() };
                if nameoff <= end && end <= blk.len() {
                    let raw = &blk[nameoff..end];
                    let name = String::from_utf8_lossy(raw.split(|&c| c == 0).next().unwrap_or(&[])).into_owned();
                    out.push((name, e_nid, ftype));
                }
            }
        }
        Ok(out)
    }

    fn lookup(&mut self, path: &str) -> Result<u64> {
        let mut nid = self.root_nid;
        for part in path.split('/').filter(|s| !s.is_empty()) {
            let entries = self.list_dir_nid(nid)?;
            nid = entries
                .into_iter()
                .find(|(n, _, _)| n == part)
                .map(|(_, id, _)| id)
                .with_context(|| format!("EROFS path not found: {path}"))?;
        }
        Ok(nid)
    }

    pub fn list_path(&mut self, path: &str) -> Result<Vec<String>> {
        let nid = self.lookup(path)?;
        Ok(self.list_dir_nid(nid)?.into_iter().map(|(n, _, _)| n).collect())
    }

    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let nid = self.lookup(path)?;
        let ino = self.read_inode(nid)?;
        self.read_inode_data(&ino)
    }

    /// Overwrites a file in-place with `data` of the exact same uncompressed length (supports uncompressed inodes and
    /// single-pcluster Z_EROFS LZ4_0PADDING files when the recompressed data fits in one block).
    pub fn overwrite_same_size(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let nid = self.lookup(path)?;
        let ino = self.read_inode(nid)?;
        if data.len() as u64 != ino.size {
            bail!("EROFS overwrite size mismatch ({} vs {})", data.len(), ino.size);
        }
        match ino.layout {
            INODE_FLAT_PLAIN => {
                self.file.seek(SeekFrom::Start(ino.u as u64 * self.blksz))?;
                self.file.write_all(data)?;
                Ok(())
            }
            INODE_FLAT_INLINE => {
                let nblocks = ino.size / self.blksz;
                let split = (nblocks * self.blksz) as usize;
                if split > 0 {
                    self.file.seek(SeekFrom::Start(ino.u as u64 * self.blksz))?;
                    self.file.write_all(&data[..split])?;
                }
                if split < data.len() {
                    self.file.seek(SeekFrom::Start(ino.inline_off))?;
                    self.file.write_all(&data[split..])?;
                }
                Ok(())
            }
            INODE_COMPRESSION_COMPACT => {
                if ino.u != 1 {
                    bail!("EROFS overwrite only supports single-block compressed files (got {} blocks)", ino.u);
                }
                let chunk = self.read_at(ino.inline_off + 8, 8)?;
                let phys_blk = u32le(&chunk, 4) as u64 + 1;
                let comp = lz4_compress_block(data);
                if comp.len() > self.blksz as usize {
                    bail!("recompressed EROFS file ({} B) exceeds {} B block", comp.len(), self.blksz);
                }
                let mut blk = vec![0u8; self.blksz as usize];
                let pad = self.blksz as usize - comp.len();
                blk[pad..].copy_from_slice(&comp);
                self.file.seek(SeekFrom::Start(phys_blk * self.blksz))?;
                self.file.write_all(&blk)?;
                Ok(())
            }
            other => bail!("unsupported EROFS overwrite layout {other}"),
        }
    }
}

/// Decompresses a raw LZ4 block to at most `out_len` bytes.
pub(crate) fn lz4_decompress_block(src: &[u8], out_len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(out_len);
    let mut i = 0;
    while i < src.len() && out.len() < out_len {
        let tok = src[i];
        i += 1;
        let mut lit = (tok >> 4) as usize;
        if lit == 15 {
            while i < src.len() {
                let b = src[i];
                i += 1;
                lit += b as usize;
                if b != 255 {
                    break;
                }
            }
        }
        if i + lit > src.len() {
            bail!("truncated LZ4 literals");
        }
        out.extend_from_slice(&src[i..i + lit]);
        i += lit;
        if out.len() >= out_len || i >= src.len() {
            break;
        }
        if i + 2 > src.len() {
            bail!("truncated LZ4 offset");
        }
        let off = u16::from_le_bytes([src[i], src[i + 1]]) as usize;
        i += 2;
        if off == 0 || off > out.len() {
            bail!("invalid LZ4 match offset {off}");
        }
        let mut mlen = (tok & 0x0f) as usize + 4;
        if (tok & 0x0f) == 15 {
            while i < src.len() {
                let b = src[i];
                i += 1;
                mlen += b as usize;
                if b != 255 {
                    break;
                }
            }
        }
        for _ in 0..mlen {
            let b = out[out.len() - off];
            out.push(b);
        }
    }
    out.truncate(out_len);
    Ok(out)
}

/// Simple greedy LZ4 block compressor (no external crate).
pub(crate) fn lz4_compress_block(src: &[u8]) -> Vec<u8> {
    const HASH_LOG: usize = 12;
    let mut table = [0u32; 1 << HASH_LOG];
    let mut out = Vec::with_capacity(src.len());
    let mut anchor = 0usize;
    let mut i = 0usize;
    let hash4 = |p: usize| -> usize {
        let v = u32::from_le_bytes(src[p..p + 4].try_into().unwrap());
        ((v.wrapping_mul(2654435761)) >> (32 - HASH_LOG)) as usize
    };
    let emit_literals = |out: &mut Vec<u8>, lits: &[u8], mlen_nib: u8| {
        let tok_lit = lits.len().min(15) as u8;
        out.push((tok_lit << 4) | mlen_nib);
        if lits.len() >= 15 {
            let mut rem = lits.len() - 15;
            while rem >= 255 {
                out.push(255);
                rem -= 255;
            }
            out.push(rem as u8);
        }
        out.extend_from_slice(lits);
    };

    while i + 12 < src.len() {
        let h = hash4(i);
        let cand = table[h] as usize;
        table[h] = i as u32;
        if cand < i && i - cand <= 65535 && src[cand..cand + 4] == src[i..i + 4] && i > 0 {
            let mut mlen = 4usize;
            while i + mlen < src.len().saturating_sub(5) && src[cand + mlen] == src[i + mlen] {
                mlen += 1;
            }
            let m_extra = mlen - 4;
            emit_literals(&mut out, &src[anchor..i], m_extra.min(15) as u8);
            out.extend_from_slice(&((i - cand) as u16).to_le_bytes());
            if m_extra >= 15 {
                let mut rem = m_extra - 15;
                while rem >= 255 {
                    out.push(255);
                    rem -= 255;
                }
                out.push(rem as u8);
            }
            i += mlen;
            anchor = i;
        } else {
            i += 1;
        }
    }
    emit_literals(&mut out, &src[anchor..], 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lz4_block_roundtrip() {
        let sample = b"# fstab sample\nsystem /system erofs ro wait\nvendor /vendor erofs ro wait\n".repeat(40);
        let comp = lz4_compress_block(&sample);
        assert!(comp.len() < sample.len());
        let mut padded = vec![0u8; 4096];
        let pad = 4096 - comp.len();
        padded[pad..].copy_from_slice(&comp);
        let start = padded.iter().position(|&b| b != 0).unwrap_or(padded.len());
        let dec = lz4_decompress_block(&padded[start..], sample.len()).unwrap();
        assert_eq!(dec, sample);
    }
}
