//! MediaTek bring-up: BootROM → payload/DA → whole-partition read/write.
//!
//! This implements MediaTek's public BootROM/preloader download protocol directly (no mtkclient). The command
//! opcodes and handshake are the documented MediaTek BootROM protocol; the device-specific quirks (one-byte
//! complement handshake on the stock preloader, hwcode 0x0707, watchdog register) come from docs/cleanroom/SPEC.md.
//!
//! None of this has run against real hardware. Every step logs what it did so a first run on a device can be
//! checked against the SPEC, and anything surprising goes back into the SPEC.

pub mod brom;
pub mod da;
pub mod preloader;

pub use da::Da;
