//! MediaTek BootROM / preloader command protocol (public MTK download protocol, implemented from scratch).
//!
//! The BootROM answers single-byte commands followed by big-endian arguments, echoing each argument back.
//! Status words are 2 bytes, big-endian, 0 = OK. This is the common MT67xx protocol; the stock preloader on this
//! device needs the one-byte complement handshake, which `handshake_preloader` does.

use super::super::usb::Usb;
use crate::{pins, ui::Ctx};
use anyhow::{Context, Result, bail};
use nusb::transfer::{ControlType, Recipient};
use std::time::Duration;

// BootROM command bytes (public MediaTek protocol).
const CMD_GET_HW_CODE: u8 = 0xfd;
const CMD_GET_HW_SW_VER: u8 = 0xfc;
const CMD_READ32: u8 = 0xd1;
const CMD_WRITE32: u8 = 0xd4;
const CMD_SEND_DA: u8 = 0xd7;
const CMD_JUMP_DA: u8 = 0xd5;
const CMD_GET_TARGET_CONFIG: u8 = 0xd8;
const CMD_BROM_REGISTER_ACCESS: u8 = 0xda;

/// Target-config (security) bits from GET_TARGET_CONFIG. On a secure part, memory WRITE and JUMP are auth-gated
/// until a bypass payload runs, so a raw watchdog write32 is refused (status != 0) before then.
pub const TGT_SBC: u32 = 0x1; // secure boot
pub const TGT_SLA: u32 = 0x2; // serial link authentication
pub const TGT_DAA: u32 = 0x4; // download agent authentication

/// The upstream batched handshake bytes; each is answered by its bitwise complement.
const HANDSHAKE: [u8; 4] = [0xa0, 0x0a, 0x50, 0x05];

/// Reads the four-byte complement handshake, one byte at a time (needed by the stock preloader, tolerated by BROM).
pub fn handshake(usb: &mut Usb) -> Result<()> {
    usb.set_timeout(Duration::from_millis(500));
    let res = (|| {
        for attempt in 1..=5 {
            usb.flush_input();
            let mut ok = true;
            for &b in &HANDSHAKE {
                match usb.echo_byte(b) {
                    Ok(r) if r == !b => {}
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100 * attempt));
        }
        bail!("BootROM handshake failed (no complement echo)")
    })();
    usb.set_timeout(Duration::from_secs(10));
    res
}

/// Sends a command byte and requires the device to echo it (BootROM acknowledges the opcode).
fn cmd(usb: &mut Usb, c: u8) -> Result<()> {
    let back = usb.echo_byte(c)?;
    if back != c {
        bail!("command {c:#04x} not echoed (got {back:#04x})");
    }
    Ok(())
}

fn status(usb: &mut Usb) -> Result<u16> {
    let b = usb.read_exact(2)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn expect_ok(usb: &mut Usb, what: &str) -> Result<()> {
    let s = status(usb)?;
    if s != 0 {
        bail!("{what}: device status {s:#06x}");
    }
    Ok(())
}

/// Hardware code (0x0707 on this device) and hardware/software version.
pub fn hw_code(usb: &mut Usb) -> Result<u16> {
    cmd(usb, CMD_GET_HW_CODE)?;
    let b = usb.read_exact(4)?;
    // Answer is hwcode (2 bytes) then a status-like field; take the first word.
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

/// GET_TARGET_CONFIG: the 32-bit security configuration word (secure-boot / SLA / DAA / memory-auth bits).
pub fn get_target_config(usb: &mut Usb) -> Result<u32> {
    cmd(usb, CMD_GET_TARGET_CONFIG)?;
    let b = usb.read_exact(4)?;
    let cfg = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    expect_ok(usb, "target config")?;
    Ok(cfg)
}

pub fn hw_sw_ver(usb: &mut Usb) -> Result<(u16, u16, u16)> {
    cmd(usb, CMD_GET_HW_SW_VER)?;
    let b = usb.read_exact(6)?;
    Ok((u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]), u16::from_be_bytes([b[4], b[5]])))
}

/// Reads one 32-bit word from a physical address.
pub fn read32(usb: &mut Usb, addr: u32) -> Result<u32> {
    cmd(usb, CMD_READ32)?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&1u32.to_be_bytes())?; // one word
    expect_ok(usb, "read32 arg")?;
    let v = usb.read_exact(4)?;
    expect_ok(usb, "read32 end")?;
    Ok(u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
}

/// Reads `count` 32-bit words from `addr` and returns them as little-endian memory bytes.
pub fn read32_words(usb: &mut Usb, addr: u32, count: u32) -> Result<Vec<u8>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    cmd(usb, CMD_READ32)?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&count.to_be_bytes())?;
    expect_ok(usb, "read32 arg")?;
    let raw = usb.read_exact(count as usize * 4)?;
    expect_ok(usb, "read32 end")?;
    let mut out = Vec::with_capacity(raw.len());
    for w in raw.as_chunks::<4>().0 {
        out.extend_from_slice(&u32::from_be_bytes(*w).to_le_bytes());
    }
    Ok(out)
}

/// Writes one 32-bit word to a physical address.
pub fn write32(usb: &mut Usb, addr: u32, val: u32) -> Result<()> {
    cmd(usb, CMD_WRITE32)?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&1u32.to_be_bytes())?;
    expect_ok(usb, "write32 arg")?;
    usb.write_echo(&val.to_be_bytes())?;
    expect_ok(usb, "write32 end")?;
    Ok(())
}

/// Disables the watchdog so the SoC does not reset while the DA is taking over.
pub fn disable_watchdog(usb: &mut Usb) -> Result<()> {
    let cur = read32(usb, pins::WDT_REG)?;
    // Clear the enable bit (bit 0), keep the rest.
    write32(usb, pins::WDT_REG, cur & !1)?;
    let back = read32(usb, pins::WDT_REG)?;
    if back & 1 != 0 {
        bail!("watchdog still enabled ({back:#010x})");
    }
    Ok(())
}

/// Sends a DA/payload blob to `addr` and returns the device's 16-bit block checksum, without jumping.
///
/// The checksum is advisory: mtkclient treats it as a warning, and the algorithm the BootROM uses here is not pinned.
/// A truly corrupt upload is caught downstream — the stage-1 DA fails to emit its 0xC0 sync byte — so we do not fail
/// on the checksum, only return it for the log.
pub fn send_da(usb: &mut Usb, addr: u32, data: &[u8], sig_len: u32) -> Result<u16> {
    cmd(usb, CMD_SEND_DA)?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&(data.len() as u32).to_be_bytes())?;
    usb.write_echo(&sig_len.to_be_bytes())?;
    expect_ok(usb, "send_da header")?;
    // Long transfer; give it room.
    usb.set_timeout(Duration::from_secs(60));
    usb.write(data)?;
    usb.set_timeout(Duration::from_secs(10));
    // Device returns a 16-bit checksum (big-endian) then a status word.
    let got = usb.read_exact(2)?;
    let got = u16::from_be_bytes([got[0], got[1]]);
    expect_ok(usb, "send_da end")?;
    Ok(got)
}

/// Jumps to code previously sent to `addr`.
pub fn jump_da(usb: &mut Usb, addr: u32) -> Result<()> {
    cmd(usb, CMD_JUMP_DA)?;
    usb.write_echo(&addr.to_be_bytes())?;
    expect_ok(usb, "jump_da")?;
    Ok(())
}

/// Logs the running preloader image identity (magic at a fixed RAM address), best-effort.
pub fn preloader_present(usb: &mut Usb) -> bool {
    let mut magic = [0u8; 8];
    for (i, w) in magic.chunks_mut(4).enumerate() {
        match read32(usb, pins::PRELOADER_ADDR + i as u32 * 4) {
            Ok(v) => w.copy_from_slice(&v.to_le_bytes()),
            Err(_) => return false,
        }
    }
    magic == pins::PRELOADER_MAGIC
}

/// Convenience: BootROM handshake + hardware-code check. Returns the hardware code and the security config word.
///
/// The watchdog is NOT touched here: on a secure part write32 is auth-gated and refused until a bypass payload has
/// run, so disabling the watchdog has to wait until after the payload (see `Da::start`).
pub fn init(usb: &mut Usb) -> Result<(u16, u32)> {
    handshake(usb)?;
    let hw = hw_code(usb)?;
    if hw != pins::HWCODE {
        bail!("unexpected hardware code {hw:#06x} (expected {:#06x}) — wrong device?", pins::HWCODE);
    }
    let cfg = get_target_config(usb).unwrap_or(0);
    Ok((hw, cfg))
}

/// BootROM `0xDA` register/memory access command (used by kamakiri2 to read/write around `BROM_PTR_DA`).
fn brom_register_access(usb: &mut Usb, addr: u32, len: u32, data: Option<&[u8]>, check_status: bool) -> Result<Vec<u8>> {
    let mode: u32 = if data.is_none() { 0 } else { 1 };
    cmd(usb, CMD_BROM_REGISTER_ACCESS)?;
    usb.write_echo(&mode.to_be_bytes())?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&len.to_be_bytes())?;
    let s = u16::from_le_bytes(usb.read_exact(2)?.try_into().unwrap());
    if s != 0 {
        bail!("brom_register_access status {s:#06x}");
    }
    let out = if let Some(d) = data {
        usb.write(&d[..len as usize])?;
        Vec::new()
    } else {
        usb.read_exact(len as usize)?
    };
    if check_status {
        let s = u16::from_le_bytes(usb.read_exact(2)?.try_into().unwrap());
        if s != 0 {
            bail!("brom_register_access end status {s:#06x}");
        }
    }
    Ok(out)
}

struct Kamakiri2 {
    linecode: [u8; 8],
}

impl Kamakiri2 {
    fn new(usb: &Usb) -> Self {
        let mut linecode = [0x80, 0x25, 0x00, 0x00, 0x00, 0x00, 0x08, 0x00];
        if let Ok(got) = usb.ctrl_in(ControlType::Class, Recipient::Interface, 0x21, 0, 0, 7)
            && got.len() == 7
        {
            linecode[..7].copy_from_slice(&got);
        }
        Self { linecode }
    }

    /// Triggers the BootROM CDC SET_LINE_CODING + GET_DESCRIPTOR(0x02FF) overflow to zero-out bytes at `addr`.
    fn trigger(&self, usb: &Usb, addr: u32) {
        let mut buf = [0u8; 12];
        buf[..8].copy_from_slice(&self.linecode);
        buf[8..12].copy_from_slice(&addr.to_le_bytes());
        let _ = usb.ctrl_out(ControlType::Class, Recipient::Interface, 0x20, 0, 0, &buf);
        let _ = usb.ctrl_in(ControlType::Standard, Recipient::Device, 0x06, 0x02FF, 0, 9);
    }

    fn da_rw(&self, usb: &mut Usb, addr: u32, len: u32, data: Option<&[u8]>, check_status: bool) -> Result<Vec<u8>> {
        let _ = brom_register_access(usb, 0, 1, None, true);
        let _ = read32(usb, pins::WDT_REG + 0x50);
        let ptr_da = pins::BROM_PTR_DA;
        for i in 0..3 {
            self.trigger(usb, ptr_da + 8 - 3 + i);
        }
        if addr < 0x40 {
            for i in 0..4 {
                self.trigger(usb, ptr_da - 6 + (4 - i));
            }
            brom_register_access(usb, addr, len, data, check_status)
        } else {
            for i in 0..3 {
                self.trigger(usb, ptr_da - 5 + (3 - i));
            }
            brom_register_access(usb, addr - 0x40, len, data, check_status)
        }
    }
}

/// Runs the MT6768 kamakiri2 BootROM bypass payload so `read32`/`write32` work even when `target_config` misreports
/// insecure while memory reads are gated. Leaves SRAM `0x200000` (where the preloader sits) untouched.
pub fn bypass(usb: &mut Usb, payload: &[u8]) -> Result<()> {
    let mut padded = payload.to_vec();
    while !padded.len().is_multiple_of(4) {
        padded.push(0);
    }
    let k = Kamakiri2::new(usb);
    let send_ptr_bytes = k.da_rw(usb, pins::BROM_SEND_PTR, 4, None, true).context("read send_ptr")?;
    let ptr_send = u32::from_le_bytes(send_ptr_bytes.try_into().unwrap()) + 8;
    k.da_rw(usb, pins::BROM_PAYLOAD_ADDR, padded.len() as u32, Some(&padded), true).context("write payload")?;
    k.da_rw(usb, ptr_send, 4, Some(&pins::BROM_PAYLOAD_ADDR.to_le_bytes()), false).context("jump payload")?;
    std::thread::sleep(Duration::from_millis(200));
    let ack = usb.read_exact(4).context("read payload ack")?;
    if ack != pins::BROM_PAYLOAD_ACK {
        bail!("unexpected payload ack: {:02x?}", ack);
    }
    handshake(usb).context("post-payload handshake")?;
    Ok(())
}

/// Scans SRAM (`PRELOADER_ADDR`..+256 KiB) for the preloader GFH header and dumps the full image
/// (must be called after `bypass` unlocks `read32`).
pub fn dump_preloader(ctx: &Ctx, usb: &mut Usb) -> Result<Vec<u8>> {
    const CHUNK_WORDS: u32 = 1024; // 4 KiB per READ32
    const SCAN_BYTES: usize = 256 << 10;
    let mut head_bytes = [0u8; 16];
    let mut found_addr = None;
    let mut out = Vec::new();

    for off in (0..SCAN_BYTES).step_by(CHUNK_WORDS as usize * 4) {
        ctx.check()?;
        let chunk = read32_words(usb, pins::PRELOADER_ADDR + off as u32, CHUNK_WORDS).context("scan SRAM for preloader")?;
        if off == 0 {
            head_bytes.copy_from_slice(&chunk[..16]);
        }
        if let Some(pos) = chunk.windows(pins::PRELOADER_MAGIC.len()).position(|w| w == pins::PRELOADER_MAGIC) {
            found_addr = Some(pins::PRELOADER_ADDR + (off + pos) as u32);
            out.extend_from_slice(&chunk[pos..]);
            break;
        }
    }
    let Some(base) = found_addr else {
        bail!("no preloader GFH header in SRAM {:#010x}..+{:#x} (head: {:02x?})", pins::PRELOADER_ADDR, SCAN_BYTES, head_bytes);
    };
    while out.len() < 0x30 {
        ctx.check()?;
        let next = base + out.len() as u32;
        let chunk = read32_words(usb, next, CHUNK_WORDS).context("read preloader header")?;
        out.extend_from_slice(&chunk);
    }
    let mlen = u32::from_le_bytes(out[0x20..0x24].try_into().unwrap()) as usize;
    if !(0x30..=(2 << 20)).contains(&mlen) {
        bail!("implausible preloader length {mlen:#x}");
    }
    while out.len() < mlen {
        ctx.check()?;
        let rem_words = (mlen - out.len()).div_ceil(4) as u32;
        let n = rem_words.min(CHUNK_WORDS);
        let chunk = read32_words(usb, base + out.len() as u32, n)?;
        out.extend_from_slice(&chunk);
    }
    out.truncate(mlen);
    Ok(out)
}
