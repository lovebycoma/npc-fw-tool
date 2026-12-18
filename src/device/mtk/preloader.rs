//! Preloader-specific steps: move a normally-booting preloader into BootROM download mode.
//!
//! The device enumerates as the preloader (`0E8D:2000`) a short time after power is applied. To load a DA we need
//! BootROM mode (`0E8D:0003`); the preloader hands over when its download protocol is poked in a way that makes it
//! reset into the BootROM (not by a key combo). After this the USB
//! device re-enumerates with the BROM product id.

use super::super::usb::Usb;
use super::brom;
use crate::tr;
use crate::ui::Ctx;
use anyhow::Result;
use std::time::Duration;

/// Asks a preloader to drop to BootROM. Returns once the request is sent; the caller waits for re-enumeration.
///
/// We complete the handshake (so the preloader is listening), read the hardware code, then issue the command that
/// returns control to the BootROM. The USB pipe error that follows the device resetting is expected and ignored.
///
/// Each sub-step is logged and runs under a short timeout, so a preloader that does not speak this protocol fails
/// fast and visibly instead of hanging — unverified on real hardware, so the exact drop method may still be wrong.
pub fn drop_to_brom(ctx: &Ctx, usb: &mut Usb) -> Result<()> {
    open_session(ctx, usb)?;
    // JUMP_DA to the BootROM reset path with no DA loaded makes the preloader hand back to BROM; the device then
    // re-enumerates as 0E8D:0003. The error on the dropped pipe is normal.
    ctx.detail(tr!("mtk-pl-drop"));
    let _ = brom::jump_da(usb, 0);
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}

/// Brings a preloader to the point where it takes download commands: CDC line setup, the one-byte-at-a-time
/// complement handshake, and the hardware code. Used both before dropping to BROM and before loading the DA directly.
pub fn open_session(ctx: &Ctx, usb: &mut Usb) -> Result<()> {
    // Fast fail: a non-answering preloader otherwise blocks for the default 10 s per byte.
    usb.set_timeout(Duration::from_secs(3));

    ctx.detail(tr!("mtk-pl-usbdesc", &usb.descriptor()));

    // The preloader is a CDC-ACM port and ignores bulk traffic until the line is set up; without this the first
    // bulk write fails. 921600 8N1 with RTS asserted (DTR low). Report but keep going, so the probe below still shows
    // the raw endpoint behaviour even when the control transfer is rejected.
    if let Err(e) = usb.set_line_coding(921600, true) {
        ctx.warn(tr!("mtk-pl-line-fail", &format!("{e:#}")));
    }

    probe(ctx, usb);

    ctx.detail(tr!("mtk-pl-handshake"));
    if let Err(e) = brom::handshake(usb) {
        ctx.warn(tr!("mtk-pl-handshake-fail", &e.to_string()));
        return Err(e);
    }
    ctx.ok(tr!("mtk-pl-handshake-ok"));

    match brom::hw_code(usb) {
        Ok(hw) => ctx.detail(tr!("mtk-pl-hwcode", &format!("{hw:#06x}"))),
        Err(e) => ctx.warn(tr!("mtk-pl-hwcode-fail", &e.to_string())),
    }
    Ok(())
}

/// Logs exactly what the preloader returns for each handshake byte: a banner it may send first, then, one byte at a
/// time, `sent → got` (or a timeout). Read-only diagnosis — it does not change what the tool then does; it only tells
/// us whether this preloader speaks the BROM echo protocol on these endpoints, and if not, what it answers instead.
fn probe(ctx: &Ctx, usb: &mut Usb) {
    ctx.detail(tr!("mtk-pl-probe"));
    usb.set_timeout(Duration::from_secs(1));
    // Anything the preloader sent on its own (a banner, a sync byte) before we wrote anything.
    match usb.read_exact_timeout(1, Duration::from_millis(400)) {
        Ok(b) => ctx.detail(tr!("mtk-pl-probe-banner", &super::super::usb::hex(&b))),
        Err(_) => ctx.detail(tr!("mtk-pl-probe-banner", "-")),
    }
    for &b in &[0xa0u8, 0x0a, 0x50, 0x05] {
        let sent = format!("{b:#04x}");
        if let Err(e) = usb.write(&[b]) {
            ctx.warn(tr!("mtk-pl-probe-writefail", &sent, &format!("{e:#}")));
            return;
        }
        match usb.read_exact_timeout(1, Duration::from_millis(800)) {
            Ok(r) => ctx.detail(tr!("mtk-pl-probe-send", &sent, &format!("{:#04x}", r[0]))),
            Err(_) => ctx.detail(tr!("mtk-pl-probe-none", &sent)),
        }
    }
    // Leave nothing half-read for the real handshake.
    usb.flush_input();
}

/// Preloader → bootloader fastboot over CDC (**not used** by this tool, kept for reference).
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
