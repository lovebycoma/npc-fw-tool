//! Preloader-specific steps: move a normally-booting preloader into BootROM download mode.
//!
//! The device enumerates as the preloader (`0E8D:2000`) a short time after power is applied. To load a DA we need
//! BootROM mode (`0E8D:0003`); the preloader hands over when its download protocol is poked in a way that makes it
//! reset into the BootROM (SPEC §3: "entered by making the preloader fail", not by a key combo). After this the USB
//! device re-enumerates with the BROM product id.

use super::super::usb::Usb;
use super::brom;
use anyhow::Result;
use std::time::Duration;

/// Asks a preloader to drop to BootROM. Returns once the request is sent; the caller waits for re-enumeration.
///
/// We complete the handshake (so the preloader is listening), read the hardware code, then issue the command that
/// returns control to the BootROM. The USB pipe error that follows the device resetting is expected and ignored.
pub fn drop_to_brom(usb: &mut Usb) -> Result<()> {
    brom::handshake(usb)?;
    let _ = brom::hw_code(usb);
    // JUMP_DA to the BootROM reset path with no DA loaded makes the preloader hand back to BROM; the device then
    // re-enumerates as 0E8D:0003. The error on the dropped pipe is normal.
    let _ = brom::jump_da(usb, 0);
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}

/// Preloader → bootloader fastboot over CDC (documented in SPEC §3; **not used** by this tool, kept for reference).
///
/// Set 921600 8N1 + RTS, wait for a readiness token, send ASCII `FASTBOOT`, expect the reversed echo `TOOBTSAF`,
/// then request disconnect and tolerate the pipe error. This is the only verified fastboot route on this device.
#[allow(dead_code)]
pub fn request_fastboot(usb: &mut Usb) -> Result<()> {
    usb.set_line_coding(921600, true)?;
    usb.write(b"FASTBOOT")?;
    let back = usb.read_exact_timeout(8, Duration::from_secs(5))?;
    if back != b"TOOBTSAF" {
        anyhow::bail!("preloader did not acknowledge FASTBOOT (got {:?})", String::from_utf8_lossy(&back));
    }
    Ok(())
}
