//! Low-level USB access to the MediaTek BootROM and preloader (pure Rust, nusb); no mtkclient, no driver tools.
//!
//! - Mode is detected from USB IDs only, never by sending a command: a device in an unknown state must not be
//!   given bytes it cannot answer.
//! - Both modes enumerate as CDC-ACM; the protocol is raw bulk traffic on the data interface. The host writes a
//!   command and reads the answer, so every transfer here is timed and short reads are an error, never silent truncation.

use anyhow::{Context, Result, anyhow, bail};
use nusb::MaybeFuture;
use nusb::transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, In, Out, Recipient};
use std::time::Duration;

pub const MTK_VID: u16 = 0x0e8d;
/// Preloader (normal boot, CDC serial).
pub const PID_PRELOADER: u16 = 0x2000;
/// BootROM download mode.
pub const PID_BROM: u16 = 0x0003;
/// Bootloader fastboot (not used by this tool; see AGENTS.md).
pub const PID_FASTBOOT: u16 = 0x201c;
/// Userspace fastboot (Google generic ID).
pub const FASTBOOTD_VID: u16 = 0x18d1;
pub const FASTBOOTD_PID: u16 = 0x4ee0;

/// Sectors per DA transfer (512 KiB; the DA splits further internally).
pub const CHUNK_SECTORS: u64 = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    None,
    /// Preloader: can be asked to hand over to BROM.
    Preloader,
    /// BootROM download mode: where the DA is loaded.
    Brom,
    /// Fastboot or fastbootd; this tool does not use it and says so.
    Fastboot,
    /// More than one usable device connected.
    Multiple,
    /// Windows: not bound to the WinUSB driver.
    NoDriver,
}

impl Mode {
    /// i18n key
    pub fn key(self) -> &'static str {
        match self {
            Mode::None => "device-none",
            Mode::Preloader => "device-preloader",
            Mode::Brom => "device-brom",
            Mode::Fastboot => "device-fastboot",
            Mode::Multiple => "device-multiple",
            Mode::NoDriver => "device-nodriver",
        }
    }
    /// Usable for reading and writing (after the DA is up).
    pub fn present(self) -> bool {
        matches!(self, Mode::Preloader | Mode::Brom)
    }
}

fn mode_of(d: &nusb::DeviceInfo) -> Option<Mode> {
    match (d.vendor_id(), d.product_id()) {
        (MTK_VID, PID_PRELOADER) => Some(Mode::Preloader),
        (MTK_VID, PID_BROM) => Some(Mode::Brom),
        (MTK_VID, PID_FASTBOOT) | (FASTBOOTD_VID, FASTBOOTD_PID) => Some(Mode::Fastboot),
        _ => None,
    }
}

fn devices() -> Vec<(nusb::DeviceInfo, Mode)> {
    nusb::list_devices().wait().map(|it| it.filter_map(|d| mode_of(&d).map(|m| (d, m))).collect()).unwrap_or_default()
}

/// Whether a usable (non-fastboot) driver binding exists (Windows).
#[cfg(windows)]
fn driver_ok(d: &nusb::DeviceInfo) -> bool {
    d.driver().is_some_and(|s| s.eq_ignore_ascii_case("winusb"))
}
#[cfg(not(windows))]
fn driver_ok(_d: &nusb::DeviceInfo) -> bool {
    true
}

/// Connection state from USB IDs only (does not open; always safe).
pub fn detect() -> Mode {
    let list = devices();
    let usable: Vec<&(nusb::DeviceInfo, Mode)> = list.iter().filter(|(_, m)| m.present()).collect();
    match usable.as_slice() {
        [] => list.first().map(|(_, m)| *m).unwrap_or(Mode::None),
        [(d, _)] if !driver_ok(d) => Mode::NoDriver,
        [(_, m)] => *m,
        _ => Mode::Multiple,
    }
}

/// Every MediaTek VID:PID currently on the bus, for diagnostics (e.g. whether the DA re-enumerated). Never opens.
pub fn mtk_ids() -> String {
    let ids: Vec<String> = nusb::list_devices()
        .wait()
        .map(|it| it.filter(|d| d.vendor_id() == MTK_VID).map(|d| format!("{:04x}:{:04x}", d.vendor_id(), d.product_id())).collect())
        .unwrap_or_default();
    if ids.is_empty() { "none".into() } else { ids.join(", ") }
}

/// Failure kinds when opening the device.
#[derive(Debug)]
pub enum OpenError {
    NotFound,
    /// Linux: no permission on the /dev/bus/usb node
    Permission,
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::NotFound => write!(f, "device not found"),
            OpenError::Permission => write!(f, "permission denied"),
            OpenError::Other(s) => write!(f, "{s}"),
        }
    }
}

fn map_open(e: nusb::Error) -> OpenError {
    if e.kind() == nusb::ErrorKind::PermissionDenied { OpenError::Permission } else { OpenError::Other(e.to_string()) }
}

/// Open MediaTek device in preloader or BootROM mode: raw bulk pipe plus CDC line control.
pub struct Usb {
    iface: nusb::Interface,
    ep_in: nusb::Endpoint<Bulk, In>,
    ep_out: nusb::Endpoint<Bulk, Out>,
    pub mode: Mode,
    timeout: Duration,
    /// Bytes read from the device but not yet consumed (bulk reads come in packet-sized pieces).
    pending: Vec<u8>,
    /// Data interface number claimed (carries the bulk pair).
    iface_num: u8,
    /// CDC Communications interface, claimed so line-coding/control-line requests reach it; None if the device has
    /// no separate control interface (then control requests go to the data interface). The u8 is its wIndex.
    comm: Option<(nusb::Interface, u8)>,
    /// Human-readable interface/endpoint layout, for diagnostics when a transfer fails.
    desc: String,
}

impl Usb {
    /// Opens the only preloader/BootROM device.
    pub fn open() -> Result<Usb, OpenError> {
        let list = devices();
        let usable: Vec<&(nusb::DeviceInfo, Mode)> = list.iter().filter(|(_, m)| m.present()).collect();
        let (info, mode) = match usable.as_slice() {
            [] => return Err(OpenError::NotFound),
            [(d, m)] => (d.clone(), *m),
            _ => return Err(OpenError::Other("more than one MediaTek device".into())),
        };
        let dev = info.open().wait().map_err(map_open)?;
        // CDC-ACM: the data interface carries the bulk pair; take the first interface that has both.
        // Record the whole layout so a later failure can report what the device actually offered.
        let mut found = None;
        let mut comm_num = None;
        let mut desc = String::new();
        const CDC_COMM: u8 = 0x02; // CDC Communications interface class (carries SET_LINE_CODING etc.).
        for config in dev.configurations() {
            for alt in config.interface_alt_settings() {
                use std::fmt::Write;
                let _ = write!(
                    desc,
                    "if{}.{} cls={:#04x}/{:#04x} [",
                    alt.interface_number(),
                    alt.alternate_setting(),
                    alt.class(),
                    alt.subclass()
                );
                for e in alt.endpoints() {
                    let t = match e.transfer_type() {
                        nusb::descriptors::TransferType::Bulk => "bulk",
                        nusb::descriptors::TransferType::Interrupt => "int",
                        nusb::descriptors::TransferType::Isochronous => "iso",
                        nusb::descriptors::TransferType::Control => "ctrl",
                    };
                    let _ = write!(desc, "{:#04x}:{t} ", e.address());
                }
                desc.push_str("] ");
                if alt.class() == CDC_COMM && comm_num.is_none() {
                    comm_num = Some(alt.interface_number());
                }
                let ep = |dir| alt.endpoints().find(|e| e.direction() == dir && e.transfer_type() == nusb::descriptors::TransferType::Bulk);
                if let (Some(i), Some(o)) = (ep(nusb::transfer::Direction::In), ep(nusb::transfer::Direction::Out))
                    && found.is_none()
                {
                    found = Some((alt.interface_number(), i.address(), o.address()));
                }
            }
        }
        let (num, ia, oa) = found.ok_or_else(|| OpenError::Other("no bulk endpoints".into()))?;
        // Linux binds cdc_acm to these interfaces (preloader and BootROM are CDC-ACM), so a plain claim fails as busy.
        // Detaching is Linux-only in nusb; elsewhere this is a plain claim.
        let iface = dev.detach_and_claim_interface(num).wait().map_err(map_open)?;
        let ep_in = iface.endpoint::<Bulk, In>(ia).map_err(map_open)?;
        let ep_out = iface.endpoint::<Bulk, Out>(oa).map_err(map_open)?;
        // Claim the separate CDC control interface too, so line coding / DTR-RTS reach it. A split CDC device opens
        // its data pipe only once the control line is set; without this the first bulk write is rejected.
        let comm = match comm_num {
            Some(cn) if cn != num => dev.detach_and_claim_interface(cn).wait().ok().map(|i| (i, cn)),
            _ => None,
        };
        Ok(Usb { iface, ep_in, ep_out, mode, timeout: Duration::from_secs(10), pending: Vec::new(), iface_num: num, comm, desc })
    }

    /// Interface/endpoint layout and the claimed interface number, for diagnostics.
    pub fn descriptor(&self) -> String {
        let cn = self.comm.as_ref().map_or_else(|| "-".to_string(), |(_, n)| n.to_string());
        format!("data if{}, comm if{} | {}", self.iface_num, cn, self.desc.trim_end())
    }

    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }

    /// Drops input the device sent before this point (a stale answer would desynchronise the next command).
    pub fn flush_input(&mut self) {
        self.pending.clear();
        let len = self.ep_in.max_packet_size();
        while let Ok(buf) = self.ep_in.transfer_blocking(Buffer::new(len), Duration::from_millis(50)).into_result() {
            if buf.is_empty() {
                break;
            }
        }
    }

    /// Waits up to `timeout` for one IN transfer and keeps what arrives buffered (nothing is consumed): later reads
    /// still see it. Returns everything buffered so far. For diagnostics where the device may or may not answer.
    pub fn peek(&mut self, timeout: Duration) -> Vec<u8> {
        if self.pending.is_empty() {
            let len = self.ep_in.max_packet_size();
            if let Ok(buf) = self.ep_in.transfer_blocking(Buffer::new(len), timeout).into_result() {
                self.pending.extend_from_slice(&buf);
            }
        }
        self.pending.clone()
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        let c = self.ep_out.transfer_blocking(data.to_vec().into(), self.timeout);
        c.into_result().map_err(|e| anyhow!("usb write ({} bytes): {e}", data.len()))?;
        Ok(())
    }

    /// Reads exactly `n` bytes, buffering what the device sends beyond them.
    pub fn read_exact(&mut self, n: usize) -> Result<Vec<u8>> {
        self.read_exact_timeout(n, self.timeout)
    }

    pub fn read_exact_timeout(&mut self, n: usize, timeout: Duration) -> Result<Vec<u8>> {
        let deadline = std::time::Instant::now() + timeout;
        while self.pending.len() < n {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                bail!("usb read timed out ({} of {n} bytes)", self.pending.len());
            }
            let want = (n - self.pending.len()).next_multiple_of(self.ep_in.max_packet_size());
            let c = self.ep_in.transfer_blocking(Buffer::new(want), left);
            let buf = c.into_result().map_err(|e| anyhow!("usb read: {e}"))?;
            if buf.is_empty() {
                continue;
            }
            self.pending.extend_from_slice(&buf);
        }
        Ok(self.pending.drain(..n).collect())
    }

    /// Writes one byte and returns the byte the device echoes (BootROM/preloader handshake and command protocol).
    pub fn echo_byte(&mut self, b: u8) -> Result<u8> {
        self.write(&[b])?;
        Ok(self.read_exact(1)?[0])
    }

    /// Writes bytes and requires the device to echo them unchanged (how BootROM acknowledges command parameters).
    pub fn write_echo(&mut self, data: &[u8]) -> Result<()> {
        self.write(data)?;
        let back = self.read_exact(data.len())?;
        if back != data {
            bail!("echo mismatch: sent {}, got {}", hex(data), hex(&back));
        }
        Ok(())
    }

    /// CDC SET_LINE_CODING + SET_CONTROL_LINE_STATE. The preloader is a CDC-ACM port and ignores bulk traffic until
    /// the line is configured, so this runs before the first byte is written to it (921600 8N1, RTS asserted).
    /// `rts` sets RTS only; DTR stays low.
    pub fn set_line_coding(&mut self, baud: u32, rts: bool) -> Result<()> {
        let mut d = [0u8; 7];
        d[..4].copy_from_slice(&baud.to_le_bytes());
        d[4] = 0; // 1 stop bit
        d[5] = 0; // no parity
        d[6] = 8; // data bits
        // CDC control requests go to the Communications interface when the device has one, else the data interface.
        let (iface, idx) = match &self.comm {
            Some((i, n)) => (i, *n as u16),
            None => (&self.iface, self.iface_num as u16),
        };
        let req =
            ControlOut { control_type: ControlType::Class, recipient: Recipient::Interface, request: 0x20, value: 0, index: idx, data: &d };
        iface.control_out(req, self.timeout).wait().context("set line coding")?;
        // bit0 = DTR, bit1 = RTS.
        let bits = if rts { 0x02 } else { 0x00 };
        let req = ControlOut {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: 0x22,
            value: bits,
            index: idx,
            data: &[],
        };
        iface.control_out(req, self.timeout).wait().context("set control line state")?;
        Ok(())
    }

    fn ctrl_iface(&self, recipient: Recipient, index: u16) -> &nusb::Interface {
        if recipient == Recipient::Interface
            && let Some((comm, cn)) = &self.comm
            && *cn as u16 == index
        {
            return comm;
        }
        &self.iface
    }

    pub fn ctrl_in(
        &self,
        control_type: ControlType,
        recipient: Recipient,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    ) -> Result<Vec<u8>> {
        let req = ControlIn { control_type, recipient, request, value, index, length };
        self.ctrl_iface(recipient, index).control_in(req, self.timeout).wait().map_err(|e| anyhow!("usb ctrl_in: {e}"))
    }

    pub fn ctrl_out(
        &self,
        control_type: ControlType,
        recipient: Recipient,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> Result<()> {
        let req = ControlOut { control_type, recipient, request, value, index, data };
        self.ctrl_iface(recipient, index).control_out(req, self.timeout).wait().map_err(|e| anyhow!("usb ctrl_out: {e}"))
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}
