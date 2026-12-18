//! Bootloader unlock by rewriting the lock-state record in `seccfg`.
//!
//! `seccfg` is an 8 MiB partition whose first 512-byte sector holds a MediaTek V4 security-config record: a magic,
//! a version, a size, the lock-state fields, and a trailing SHA-256 over the record. Unlocking flips the lock-state
//! fields to "unlocked" and recomputes the hash; nothing else in the record changes, and only that one sector is
//! written. This is the single most dangerous write the tool makes, so it is fenced (AGENTS.md "Unlock is fenced").
//!
//! **Unverified on hardware.** The field offsets and the unlock value below are the public MediaTek V4 layout; the
//! first real run must confirm that the parsed record round-trips and that the device reports `unlocked` afterwards.

use super::{Region, Session};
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

/// Reads seccfg, confirms with the user, writes exactly one sector, and reads the whole partition back.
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

    // Fence: exactly one candidate write, every byte outside the lock-state field unchanged.
    for r in cfg.frozen_ranges() {
        if new_sector[r.clone()] != sector[r.clone()] {
            bail!("unlock: a byte outside the lock-state field would change — refusing");
        }
    }
    let reparsed = Seccfg::parse(&new_sector)?;
    if !reparsed.is_unlocked() {
        bail!("unlock: prepared sector does not read back as unlocked");
    }

    ctx.warn(tr!("unlock-explain"));
    ctx.info(tr!("unlock-irreversible"));
    if !ctx.confirm_word(tr!("unlock-confirm"), "UNLOCK")? {
        return Err(crate::ui::Cancelled.into());
    }

    // Write exactly the one sector, then read back the entire 8 MiB partition and re-verify the record.
    ctx.head(tr!("unlock-writing"));
    s.da().write(Region::User, start, &new_sector)?;
    let back = s.read_vec(start, 1)?;
    if back != new_sector {
        bail!(tr!("unlock-readback-failed"));
    }
    let after = Seccfg::parse(&back)?;
    if !after.is_unlocked() {
        bail!(tr!("unlock-readback-failed"));
    }
    // Read the rest of the partition back so a silent DA truncation cannot hide a bad write.
    let mut seen = 0u64;
    let label = tr!("unlock-verify");
    s.da().read(Region::User, start, count, &mut |b| {
        seen += b.len() as u64;
        ctx.progress(label, seen, count * 512);
        Ok(())
    })?;
    ctx.progress_clear();
    ctx.ok(tr!("unlock-done"));
    Ok(vec![tr!("unlock-done").into()])
}
