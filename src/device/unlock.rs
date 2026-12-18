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
use crate::pins;
use crate::tr;
use crate::ui::Ctx;
use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

const MAGIC: u32 = 0x4D4D_4D4C;
const VERSION: u32 = 4;
/// Lock-state value meaning "unlocked" in the V4 record.
const UNLOCK: u32 = 3;
// Field offsets within the record.
const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_SIZE: usize = 8;
const OFF_LOCK_STATE: usize = 12;
const OFF_CRITICAL: usize = 16;
/// The record ends with a 32-byte SHA-256 over everything before it.
const HASH_LEN: usize = 32;

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// A parsed V4 seccfg record (held as the full 512-byte first sector).
pub struct Seccfg {
    sector: Vec<u8>,
    size: usize,
}

impl Seccfg {
    pub fn parse(sector: &[u8]) -> Result<Seccfg> {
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
        let s = Seccfg { sector: sector[..512].to_vec(), size };
        // The record must hash to its own trailer, or we do not understand the layout and must not write.
        if s.body_hash() != s.sector[size - HASH_LEN..size] {
            bail!("seccfg: hash mismatch — record layout not understood, refusing to touch it");
        }
        Ok(s)
    }

    fn body_hash(&self) -> [u8; 32] {
        Sha256::digest(&self.sector[..self.size - HASH_LEN]).into()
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
        if self.is_unlocked() {
            return None;
        }
        let mut out = self.sector.clone();
        out[OFF_LOCK_STATE..OFF_LOCK_STATE + 4].copy_from_slice(&UNLOCK.to_le_bytes());
        out[OFF_CRITICAL..OFF_CRITICAL + 4].copy_from_slice(&0u32.to_le_bytes());
        let h: [u8; 32] = Sha256::digest(&out[..self.size - HASH_LEN]).into();
        out[self.size - HASH_LEN..self.size].copy_from_slice(&h);
        Some(out)
    }

    /// Bytes that must be identical between the current and the unlocked sector (everything but lock state and hash).
    fn frozen_ranges(&self) -> Vec<std::ops::Range<usize>> {
        vec![0..OFF_LOCK_STATE, OFF_CRITICAL + 4..self.size - HASH_LEN, self.size..512]
    }
}

/// The fence, checked by both `run` and `Session::unlock_write`: `before` is a valid locked V4 record, `after` is
/// exactly `Seccfg::unlocked_sector` of it, and no byte outside the lock-state fields and the hash differs.
pub fn check_candidate(before: &[u8], after: &[u8]) -> Result<()> {
    if before.len() != 512 || after.len() != 512 {
        bail!("unlock: candidate must be exactly one 512-byte sector");
    }
    let cfg = Seccfg::parse(before)?;
    if cfg.is_unlocked() {
        bail!("unlock: record is already unlocked");
    }
    if cfg.unlocked_sector().as_deref() != Some(after) {
        bail!("unlock: candidate is not the computed unlock record — refusing");
    }
    for r in cfg.frozen_ranges() {
        if after[r.clone()] != before[r.clone()] {
            bail!("unlock: a byte outside the lock-state field would change — refusing");
        }
    }
    if !Seccfg::parse(after)?.is_unlocked() {
        bail!("unlock: prepared sector does not read back as unlocked");
    }
    Ok(())
}

/// Reads seccfg, requires a verified backup holding this exact partition, confirms with the user, writes exactly one
/// sector through the session fence, and compares the whole partition afterwards.
pub fn run(ctx: &Ctx, s: &mut Session) -> Result<Vec<String>> {
    let (start, count) = s.gpt.part("seccfg").map(|p| (p.start, p.count)).ok_or_else(|| anyhow::anyhow!(tr!("unlock-no-seccfg")))?;
    if count * 512 != pins::SECCFG_SIZE {
        bail!(tr!("unlock-wrong-size", &crate::fmt::bytes(count * 512)));
    }
    let sector = s.read_vec(start, 1)?;
    let cfg = Seccfg::parse(&sector)?;
    if cfg.is_unlocked() {
        return Ok(vec![tr!("unlock-already").into()]);
    }
    let Some(new_sector) = cfg.unlocked_sector() else {
        return Ok(vec![tr!("unlock-already").into()]);
    };
    check_candidate(&sector, &new_sector)?;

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
    if after[..512] != new_sector[..] || after[512..] != before[512..] || !Seccfg::parse(&after[..512])?.is_unlocked() {
        bail!(tr!("unlock-readback-failed"));
    }
    ctx.ok(tr!("unlock-done"));
    Ok(vec![tr!("unlock-done").into()])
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
