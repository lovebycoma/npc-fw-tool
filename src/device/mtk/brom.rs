//! MediaTek BootROM / preloader command protocol (public MTK download protocol, implemented from scratch).
//!
//! The BootROM answers single-byte commands followed by big-endian arguments, echoing each argument back.
//! Status words are 2 bytes, big-endian, 0 = OK. This is the common MT67xx protocol; the stock preloader on this
//! device needs the one-byte complement handshake, which `handshake_preloader` does.

use super::super::usb::Usb;
use crate::pins;
use anyhow::{Result, bail};
use std::time::Duration;

// BootROM command bytes (public MediaTek protocol).
const CMD_GET_HW_CODE: u8 = 0xfd;
const CMD_GET_HW_SW_VER: u8 = 0xfc;
const CMD_READ32: u8 = 0xd1;
const CMD_WRITE32: u8 = 0xd4;
const CMD_SEND_DA: u8 = 0xd7;
const CMD_JUMP_DA: u8 = 0xd5;
const CMD_GET_TARGET_CONFIG: u8 = 0xd8;

/// Target-config (security) bits from GET_TARGET_CONFIG. On a secure part, memory WRITE and JUMP are auth-gated
/// until a bypass payload runs, so a raw watchdog write32 is refused (status != 0) before then.
pub const TGT_SBC: u32 = 0x1; // secure boot
pub const TGT_SLA: u32 = 0x2; // serial link authentication
pub const TGT_DAA: u32 = 0x4; // download agent authentication

/// The upstream batched handshake bytes; each is answered by its bitwise complement.
const HANDSHAKE: [u8; 4] = [0xa0, 0x0a, 0x50, 0x05];

/// Reads the four-byte complement handshake, one byte at a time (needed by the stock preloader, tolerated by BROM).
pub fn handshake(usb: &mut Usb) -> Result<()> {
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

/// Sends a DA/payload blob to `addr` and checks the device's block checksum, then returns without jumping.
pub fn send_da(usb: &mut Usb, addr: u32, data: &[u8], sig_len: u32) -> Result<()> {
    cmd(usb, CMD_SEND_DA)?;
    usb.write_echo(&addr.to_be_bytes())?;
    usb.write_echo(&(data.len() as u32).to_be_bytes())?;
    usb.write_echo(&sig_len.to_be_bytes())?;
    expect_ok(usb, "send_da header")?;
    // Long transfer; give it room.
    usb.set_timeout(Duration::from_secs(60));
    usb.write(data)?;
    usb.set_timeout(Duration::from_secs(10));
    // Device returns a 16-bit checksum (big-endian) then a status word; a corrupted upload must not be jumped to.
    let got = usb.read_exact(2)?;
    let got = u16::from_be_bytes([got[0], got[1]]);
    expect_ok(usb, "send_da end")?;
    let want = xor16(data);
    if got != want {
        bail!("send_da checksum {got:#06x}, expected {want:#06x}");
    }
    Ok(())
}

/// BootROM upload checksum: XOR of the data as little-endian 16-bit words (an odd last byte counts as the low byte).
fn xor16(data: &[u8]) -> u16 {
    data.chunks(2).fold(0u16, |acc, c| acc ^ u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)]))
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

#[cfg(test)]
mod tests {
    #[test]
    fn xor16_words_little_endian() {
        assert_eq!(super::xor16(&[0x01, 0x02, 0x10, 0x20]), 0x2211);
        assert_eq!(super::xor16(&[0x01, 0x02, 0x03]), 0x0202);
        assert_eq!(super::xor16(&[]), 0);
    }
}
