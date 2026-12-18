//! MediaTek XFlash ("V5") Download Agent session: load the DA, then read and write the eMMC by absolute sector.
//!
//! The XFlash protocol frames every message as a 12-byte little-endian header (MAGIC 0xFEEEEEEF, data type, length)
//! followed by `length` payload bytes. Control, command and status frames use DT_PROTOCOL_FLOW; bulk partition data
//! uses DT_MESSAGE. A status is a DT_PROTOCOL_FLOW frame whose 4-byte payload is a little-endian u32 (0 = success).
//!
//! The DA is loaded in two stages: stage-1 (region[1] of the image) is sent from the BootROM into SRAM and serves the
//! setup/handshake; stage-2 (region[2], a DRAM address) is launched by stage-1 once DRAM is initialised. The device
//! here is insecure (SBC/SLA/DAA clear), so no BootROM exploit payload is needed to load stage-1.
//!
//! Many command ids and struct layouts below are reconstructed from the public protocol and are **UNVERIFIED on
//! hardware** (marked inline); the first real DA bring-up must confirm each one before any write. Stage-2 (EMI/DRAM
//! init and boot_to) is not wired yet: `start` brings stage-1 up and reports the connection agent, then stops.

use super::super::usb::Usb;
use crate::ui::Ctx;
use crate::{fmt, pins, tr};
use anyhow::{Context, Result, bail};
use std::time::Duration;

const MAGIC: u32 = 0xFEEE_EEEF;

// XFlash data-type tags.
const DT_PROTOCOL_FLOW: u32 = 0x0000_0001;
const DT_MESSAGE: u32 = 0x0000_0002;

// XFlash command ids (MTK DA "V5"), from the public protocol. Stage-1 bring-up: device sends a raw 0xC0, host sends a
// framed SYNC_SIGNAL (no reply read), then SETUP_ENVIRONMENT and SETUP_HW_INIT, then the device sends SYNC_SIGNAL back
// as the "fully up" confirmation. A status frame's OK payload is 0xFEEEEEEF (0 is also accepted).
const SYNC_SIGNAL: u32 = 0x434E_5953; // "SYNC" as little-endian bytes 53 59 4E 43
const CMD_SETUP_ENVIRONMENT: u32 = 0x0001_0100;
const CMD_SETUP_HW_INIT: u32 = 0x0001_0101;
const CMD_DEVICE_CTRL: u32 = 0x0001_0009;
const CMD_READ_DATA: u32 = 0x0001_0005;
const CMD_WRITE_DATA: u32 = 0x0001_0004;
const CMD_BOOT_TO: u32 = 0x0001_0008;
const CMD_INIT_EXT_RAM: u32 = 0x0001_000A;
// DEVICE_CTRL sub-commands.
const SUB_SET_CHECKSUM_LEVEL: u32 = 0x0002_0003;
const SUB_GET_EMMC_INFO: u32 = 0x0004_0001;
const SUB_GET_CONNECTION_AGENT: u32 = 0x0004_000A;

// Storage selector for READ_DATA/WRITE_DATA.
const STORAGE_EMMC: u32 = 0x1;

/// Which eMMC physical region a read/write targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Region {
    User,
    Boot1,
    Boot2,
}

impl Region {
    /// eMMC physical-area selector (`parttype`) for the DA read/write parameter struct. UNVERIFIED.
    fn part(self) -> u32 {
        match self {
            Region::User => 0x8,
            Region::Boot1 => 0x1,
            Region::Boot2 => 0x2,
        }
    }
}

/// eMMC geometry reported by the DA.
#[derive(Clone, Debug, Default)]
pub struct EmmcInfo {
    /// 16-byte CID as device identity.
    pub cid: [u8; 16],
    pub user_sectors: u64,
    pub boot1_sectors: u64,
    pub boot2_sectors: u64,
}

/// Running DA session.
pub struct Da {
    usb: Usb,
    pub info: EmmcInfo,
    /// Set while a command is in flight and left set if it did not finish (error or cancel). The stream may then hold
    /// unread frames, so every later command is refused: a leftover data frame must never be taken as a status.
    poisoned: bool,
    /// Connection agent reported by stage-1: "brom" (DRAM down) or "preloader" (DRAM already up).
    pub agent: String,
}

/// Extracts the EMI (DRAM settings) blob from a preloader image, the way the public tools do it: find the GFH header
/// (`4D 4D 4D 01 38 00 00 00`), cut the image to its length minus the signature (u32 at 0x20 and 0x2C of that
/// header), then the image ends with the EMI blob followed by its u32 length (when that length reads 0, the last
/// 0x800 bytes are padding and the length sits before them). The blob must carry the `MTK_BLOADER_INFO_v` tag.
pub(crate) fn extract_emi(image: &[u8]) -> Result<Vec<u8>> {
    const GFH: [u8; 8] = [0x4d, 0x4d, 0x4d, 0x01, 0x38, 0x00, 0x00, 0x00];
    let start = image.windows(GFH.len()).position(|w| w == GFH).context("no preloader header (GFH) found")?;
    let data = &image[start..];
    if data.len() < 0x30 {
        bail!("preloader header truncated");
    }
    let u32at = |d: &[u8], o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize;
    let (mlen, siglen) = (u32at(data, 0x20), u32at(data, 0x2c));
    if mlen <= siglen || mlen > data.len() {
        bail!("preloader length {mlen:#x} (signature {siglen:#x}) does not fit the {:#x} bytes read", data.len());
    }
    let mut body = &data[..mlen - siglen];
    let mut size = u32at(body, body.len() - 4);
    if size == 0 {
        if body.len() < 0x800 + 4 {
            bail!("preloader too short for its padding");
        }
        body = &body[..body.len() - 0x800];
        size = u32at(body, body.len() - 4);
    }
    if size == 0 || size + 4 > body.len() {
        bail!("EMI size {size:#x} does not fit the preloader");
    }
    let emi = &body[body.len() - 4 - size..body.len() - 4];
    const TAG: &[u8] = b"MTK_BLOADER_INFO_v";
    if !emi.windows(TAG.len()).any(|w| w == TAG) {
        bail!("EMI blob has no MTK_BLOADER_INFO tag");
    }
    Ok(emi.to_vec())
}

/// One load region of a DA entry: five little-endian u32 (m_buf, m_len, m_start_addr, m_start_offset, m_sig_len).
struct DaRegion {
    file_off: u32,
    len: u32,
    load_addr: u32,
    sig_len: u32,
}

/// Parses the `MTK_AllInOne_DA` image and returns the stage-1 and stage-2 regions for SoC `da_code` (e.g. 0x6768).
///
/// Layout (verified against MTK_DA_V5.bin): a `u32` entry count at 0x68, then one 0xDC-byte record per entry from
/// 0x6C. Each record starts with 10 little-endian u16 (magic 0xDADA, hw_code, …, entry_region_count at offset 18),
/// then `entry_region_count` regions of five u32 each. For XFlash, region[1] is the stage-1 loader (sent from the
/// BootROM) and region[2] is the stage-2 DA.
fn parse_da(da: &[u8], da_code: u16) -> Result<(DaRegion, DaRegion)> {
    const BASE: usize = 0x6C;
    const STRIDE: usize = 0xDC;
    if da.len() < 0x6C || &da[0x20..0x2C] != b"MTK_AllInOne" {
        bail!("not a MTK_AllInOne_DA image");
    }
    let u16at = |o: usize| u16::from_le_bytes(da[o..o + 2].try_into().unwrap());
    let u32at = |o: usize| u32::from_le_bytes(da[o..o + 4].try_into().unwrap());
    let count = u32at(0x68) as usize;
    for i in 0..count {
        let off = BASE + i * STRIDE;
        if off + 20 > da.len() || u16at(off) != 0xDADA || u16at(off + 2) != da_code {
            continue;
        }
        let ecnt = u16at(off + 18) as usize;
        let region = |idx: usize| -> Result<DaRegion> {
            if idx >= ecnt {
                bail!("DA entry {da_code:#06x} has no region {idx}");
            }
            let r = off + 20 + idx * 20;
            Ok(DaRegion { file_off: u32at(r), len: u32at(r + 4), load_addr: u32at(r + 8), sig_len: u32at(r + 16) })
        };
        return Ok((region(1)?, region(2)?));
    }
    bail!("DA image has no entry for SoC code {da_code:#06x}")
}

impl Da {
    /// Boots the DA on a device already in BootROM mode and reads eMMC geometry.
    ///
    /// The device is insecure (SBC/SLA/DAA all clear), so no BootROM exploit payload is needed: the stage-1 DA from
    /// the image is sent straight through SEND_DA/JUMP_DA. The signature length is carried but not enforced.
    pub fn start(ctx: &Ctx, mut usb: Usb, da: &[u8], emi: Option<&[u8]>) -> Result<Da> {
        use super::brom;
        let (s1, s2) = parse_da(da, pins::DA_CODE)?;
        let s1_data = da.get(s1.file_off as usize..(s1.file_off as usize + s1.len as usize)).context("DA stage-1 region out of range")?;
        // Stage 1: BootROM loads the stage-1 DA into SRAM and jumps to it.
        ctx.detail(tr!("mtk-da-stage1", &fmt::bytes(s1.len as u64), &format!("{:#010x}", s1.load_addr)));
        let csum = brom::send_da(&mut usb, s1.load_addr, s1_data, s1.sig_len).context("send DA stage-1")?;
        ctx.detail(tr!("mtk-da-checksum", &format!("{csum:#06x}")));
        brom::jump_da(&mut usb, s1.load_addr).context("jump DA stage-1")?;
        let mut d = Da { usb, info: EmmcInfo::default(), poisoned: false, agent: String::new() };
        // Stage-1 announces itself with a single raw 0xC0 byte. The host answers with a framed SYNC_SIGNAL (and reads
        // nothing back for it), then runs the setup commands; the device echoes SYNC_SIGNAL once stage-1 is fully up.
        d.usb.set_timeout(Duration::from_secs(5));
        let sync = d.usb.read_exact(1).context("waiting for DA stage-1 sync byte")?;
        ctx.detail(tr!("mtk-da-sync", &format!("{:#04x}", sync[0])));
        if sync[0] != 0xC0 {
            bail!("DA stage-1 sync byte {:#04x}, expected 0xc0", sync[0]);
        }
        // The DA brings up its own USB CDC stack. Like the preloader, a CDC port may refuse bulk OUT until the line is
        // configured, so send line coding + control-line state again before the first write (UNVERIFIED: hypothesis
        // from the preloader behaviour; the first OUT write after 0xC0 was rejected without it).
        if let Err(e) = d.usb.set_line_coding(921_600, true) {
            ctx.warn(tr!("mtk-da-line-fail", &format!("{e:#}")));
        }
        ctx.detail(tr!("mtk-da-usb-ids", &super::super::usb::mtk_ids()));
        // Framed SYNC. mtkclient reads nothing for it, but on hardware the DA then refused the next OUT write, which
        // fits a single-threaded DA blocked on sending an answer the host never collects. So look briefly: if the
        // device answered, take that frame off the wire (and log it) before the setup commands.
        d.send_u32(DT_PROTOCOL_FLOW, SYNC_SIGNAL).with_context(|| format!("DA sync write (USB now: {})", super::super::usb::mtk_ids()))?;
        let early = d.usb.peek(Duration::from_millis(1500));
        if early.is_empty() {
            ctx.detail(tr!("mtk-da-sync-reply", "none"));
        } else if early.len() >= 12 && early[0..4] == MAGIC.to_le_bytes() {
            let (dt, p) = d.recv()?;
            ctx.detail(tr!("mtk-da-sync-reply", &format!("dt={dt:#x} {}", super::super::usb::hex(&p))));
        } else {
            ctx.detail(tr!("mtk-da-sync-reply", &super::super::usb::hex(&early)));
        }
        d.setup()?;
        d.agent = d.connection_agent()?;
        ctx.ok(tr!("mtk-da-agent", &d.agent));
        // No per-packet checksums: transfers then carry only data frames and plain acks.
        d.devctrl_set(SUB_SET_CHECKSUM_LEVEL, 0).context("set checksum level")?;
        if d.agent != "preloader" {
            // Loaded from the BootROM: DRAM is down, so stage-2 (a DRAM address) needs the EMI settings first. Stage-1
            // cannot read storage (READ_DATA is refused with 0xC0010003, seen on hardware), so the caller supplies
            // EMI taken from the preloader image still in SRAM. The eMMC geometry is readable already; log it.
            let pre = d.read_emmc_info().context("eMMC info (stage-1)")?;
            ctx.detail(tr!("mtk-da-emmc-pre", &fmt::bytes(pre.user_sectors * 512), &super::super::usb::hex(&pre.cid)));
            let emi = emi.context("no EMI (DRAM settings) available; cannot start the DA's second stage")?;
            ctx.detail(tr!("mtk-da-emi", &fmt::bytes(emi.len() as u64)));
            d.send_emi(emi)?;
            ctx.ok(tr!("mtk-da-dram-ok"));
        }
        let s2_data = da.get(s2.file_off as usize..(s2.file_off as usize + s2.len as usize)).context("DA stage-2 region out of range")?;
        ctx.detail(tr!("mtk-da-stage2", &fmt::bytes(s2.len as u64), &format!("{:#010x}", s2.load_addr)));
        d.boot_to(s2.load_addr, s2_data)?;
        ctx.ok(tr!("mtk-da-stage2-ok"));
        d.info = d.read_emmc_info().context("eMMC info")?;
        Ok(d)
    }

    /// INIT_EXT_RAM: command (+status), the EMI length as its own frame (no status), then the blob (+one status).
    fn send_emi(&mut self, emi: &[u8]) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_INIT_EXT_RAM)?;
        self.expect_ok("init ext ram")?;
        std::thread::sleep(Duration::from_millis(10));
        self.send_u32(DT_PROTOCOL_FLOW, emi.len() as u32)?;
        self.usb.set_timeout(Duration::from_secs(30)); // DRAM calibration takes a moment
        self.send_bytes(DT_PROTOCOL_FLOW, emi)?;
        let r = self.expect_ok("DRAM setup (EMI)");
        self.usb.set_timeout(Duration::from_secs(10));
        r
    }

    /// BOOT_TO stage-2: command (+status), `<QQ addr,len>` (no status), the whole image as one frame (+status), then
    /// the started stage-2 reports in with SYNC_SIGNAL (or 0). No answer there means DRAM is not working.
    fn boot_to(&mut self, addr: u32, image: &[u8]) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_BOOT_TO)?;
        self.expect_ok("boot_to")?;
        let mut p = [0u8; 16];
        p[0..8].copy_from_slice(&(addr as u64).to_le_bytes());
        p[8..16].copy_from_slice(&(image.len() as u64).to_le_bytes());
        self.send_bytes(DT_PROTOCOL_FLOW, &p)?;
        self.usb.set_timeout(Duration::from_secs(30));
        self.send_bytes(DT_PROTOCOL_FLOW, image)?;
        self.expect_ok("boot_to data")?;
        std::thread::sleep(Duration::from_millis(500));
        let (_, d) = self.recv().context("stage-2 did not report in (DRAM not working?)")?;
        self.usb.set_timeout(Duration::from_secs(10));
        let v = if d.len() == 4 { u32::from_le_bytes(d[0..4].try_into().unwrap()) } else { u32::MAX };
        if v != SYNC_SIGNAL && v != 0 && v != MAGIC {
            bail!("stage-2 start status {v:#010x}");
        }
        Ok(())
    }

    // ------------------------------------------------------------- framing ---

    fn send_u32(&mut self, dt: u32, v: u32) -> Result<()> {
        self.send_bytes(dt, &v.to_le_bytes())
    }

    /// One frame: the 12-byte header as a single bulk write, then the payload as a single write. Each write must be
    /// whole: a short USB packet ends the DA's receive, so a header split into 4-byte writes desynchronises it
    /// (seen on hardware: the DA stopped accepting OUT data after the first split frame).
    fn send_bytes(&mut self, dt: u32, data: &[u8]) -> Result<()> {
        let mut hdr = [0u8; 12];
        hdr[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        hdr[4..8].copy_from_slice(&dt.to_le_bytes());
        hdr[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        self.write_or_explain(&hdr)?;
        self.write_or_explain(data)?;
        Ok(())
    }

    /// A bulk write that, when the device stops accepting data, reports what it was trying to send us instead: a DA
    /// blocked on an unread IN transfer (log output, an unexpected answer) refuses OUT until it is read.
    fn write_or_explain(&mut self, data: &[u8]) -> Result<()> {
        self.usb.write(data).map_err(|e| {
            let pending = self.usb.peek(Duration::from_millis(500));
            let shown = &pending[..pending.len().min(64)];
            let text: String = shown.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
            e.context(format!("device IN had {} bytes: {} |{text}|", pending.len(), super::super::usb::hex(shown)))
        })
    }

    fn recv(&mut self) -> Result<(u32, Vec<u8>)> {
        let hdr = self.usb.read_exact(12)?;
        let magic = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
        if magic != MAGIC {
            bail!("DA framing lost (magic {magic:#010x})");
        }
        let dt = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let len = u32::from_le_bytes(hdr[8..12].try_into().unwrap()) as usize;
        let data = if len > 0 { self.usb.read_exact(len)? } else { Vec::new() };
        Ok((dt, data))
    }

    /// Reads one status frame. The DA sends OK as a 4-byte payload of 0xFEEEEEEF (some paths send 0); a 2-byte frame
    /// carries a u16 where 0 is OK. Any other value is the error code.
    fn expect_ok(&mut self, what: &str) -> Result<()> {
        let (_, d) = self.recv()?;
        let code = match d.len() {
            4 => u32::from_le_bytes(d[0..4].try_into().unwrap()),
            2 => u16::from_le_bytes(d[0..2].try_into().unwrap()) as u32,
            n => bail!("{what}: unexpected DA status frame ({n} bytes)"),
        };
        if code == 0 || code == MAGIC {
            Ok(())
        } else {
            bail!("{what}: DA status {code:#010x}");
        }
    }

    // -------------------------------------------------------------- setup ---

    fn setup(&mut self) -> Result<()> {
        // SETUP_ENVIRONMENT: command frame, then the 5-u32 param frame back-to-back (no status in between), then one
        // status. Params: da_log_level=2 (INFO), log_channel=1 (UART), system_os=1 (LINUX), ufs_provision=0, reserved=0.
        // log_channel 2 means USB: the DA then pushes its log over bulk IN and, with nobody reading, stops taking OUT
        // data (seen on hardware: the next write after SETUP_ENVIRONMENT stalled).
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SETUP_ENVIRONMENT).context("setup environment cmd write")?;
        let mut env = Vec::with_capacity(20);
        for v in [2u32, 1, 1, 0, 0] {
            env.extend_from_slice(&v.to_le_bytes());
        }
        self.send_bytes(DT_PROTOCOL_FLOW, &env).context("setup environment param write")?;
        self.expect_ok("setup environment")?;
        // SETUP_HW_INIT_PARAMS: command frame, then one u32 = 0 param, then one status.
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SETUP_HW_INIT).context("hw init cmd write")?;
        self.send_bytes(DT_PROTOCOL_FLOW, &0u32.to_le_bytes()).context("hw init param write")?;
        self.expect_ok("hw init")?;
        // Stage-1 signals it is fully up by sending SYNC_SIGNAL back.
        let (_, d) = self.recv()?;
        let v = if d.len() == 4 { u32::from_le_bytes(d[0..4].try_into().unwrap()) } else { 0 };
        if v != SYNC_SIGNAL {
            bail!("DA stage-1 confirmation {v:#010x}, expected {SYNC_SIGNAL:#010x}");
        }
        Ok(())
    }

    /// DEVICE_CTRL with a GET sub-command: a status after each sent frame, then the result payload frame, then a
    /// trailing status.
    fn devctrl_get(&mut self, sub: u32) -> Result<Vec<u8>> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_DEVICE_CTRL)?;
        self.expect_ok("device_ctrl")?;
        self.send_u32(DT_PROTOCOL_FLOW, sub)?;
        self.expect_ok("device_ctrl sub")?;
        let (_, d) = self.recv()?;
        self.expect_ok("device_ctrl end")?;
        Ok(d)
    }

    /// DEVICE_CTRL with a SET sub-command: a status after the wrapper and the sub-command, then the u32 parameter as
    /// its own frame and one more status.
    fn devctrl_set(&mut self, sub: u32, param: u32) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_DEVICE_CTRL)?;
        self.expect_ok("device_ctrl")?;
        self.send_u32(DT_PROTOCOL_FLOW, sub)?;
        self.expect_ok("device_ctrl sub")?;
        self.send_u32(DT_PROTOCOL_FLOW, param)?;
        self.expect_ok("device_ctrl set")
    }

    /// Connection agent string ("brom" when DRAM is still down, "preloader" when it is already up).
    fn connection_agent(&mut self) -> Result<String> {
        let d = self.devctrl_get(SUB_GET_CONNECTION_AGENT)?;
        Ok(String::from_utf8_lossy(&d).trim_end_matches('\0').trim().to_string())
    }

    /// READ_DATA/WRITE_DATA parameter struct: storage, parttype, 64-bit byte offset and length, then a NandExtension
    /// trailer that is all zero for eMMC. NandExtension is 8 u32; parttype values UNVERIFIED.
    fn io_param(part: u32, byte_addr: u64, byte_len: u64) -> Vec<u8> {
        let mut p = Vec::with_capacity(4 + 4 + 8 + 8 + 32);
        p.extend_from_slice(&STORAGE_EMMC.to_le_bytes());
        p.extend_from_slice(&part.to_le_bytes());
        p.extend_from_slice(&byte_addr.to_le_bytes());
        p.extend_from_slice(&byte_len.to_le_bytes());
        p.extend_from_slice(&[0u8; 32]); // NandExtension (8 u32, zero for eMMC)
        p
    }

    /// eMMC geometry via DEVICE_CTRL/GET_EMMC_INFO (works from stage-1 too, before DRAM is up).
    fn read_emmc_info(&mut self) -> Result<EmmcInfo> {
        let d = self.devctrl_get(SUB_GET_EMMC_INFO)?;
        // Little-endian: 0x00 type u32, 0x04 block_size u32, 0x08 boot1 u64, 0x10 boot2 u64, 0x18 rpmb u64,
        // 0x20..0x40 gp1-4 u64, 0x40 user u64, 0x48 CID[16], 0x58 fw version u64. Sizes are bytes; 512-byte sectors.
        if d.len() < 0x58 {
            bail!("eMMC info too short ({} bytes)", d.len());
        }
        let u64at = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
        let mut cid = [0u8; 16];
        cid.copy_from_slice(&d[0x48..0x58]);
        Ok(EmmcInfo { cid, user_sectors: u64at(0x40) / 512, boot1_sectors: u64at(0x08) / 512, boot2_sectors: u64at(0x10) / 512 })
    }

    pub fn region_sectors(&self, r: Region) -> u64 {
        match r {
            Region::User => self.info.user_sectors,
            Region::Boot1 => self.info.boot1_sectors,
            Region::Boot2 => self.info.boot2_sectors,
        }
    }

    /// Whether an earlier command was cut short; the session must then be dropped and the device reconnected.
    pub fn poisoned(&self) -> bool {
        self.poisoned
    }

    /// Runs one command, marking the session unusable unless it completes.
    fn guarded<R>(&mut self, f: impl FnOnce(&mut Self) -> Result<R>) -> Result<R> {
        if self.poisoned {
            bail!("DA session is out of sync after an interrupted command; reconnect the device");
        }
        self.poisoned = true;
        let r = f(self)?;
        self.poisoned = false;
        Ok(r)
    }

    // ---------------------------------------------------------- read/write ---

    /// Reads `count` sectors from `start` in `region`, feeding each chunk to `sink`. Exactly `count * 512` bytes
    /// must arrive: a short or long answer is an error, never data.
    pub fn read(&mut self, region: Region, start: u64, count: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.guarded(|d| {
            d.send_u32(DT_PROTOCOL_FLOW, CMD_READ_DATA)?;
            d.expect_ok("read_data")?;
            let param = Self::io_param(region.part(), start * 512, count * 512);
            d.send_bytes(DT_PROTOCOL_FLOW, &param)?;
            d.expect_ok("read_data param")?;
            let mut left = count * 512;
            d.usb.set_timeout(Duration::from_secs(30));
            while left > 0 {
                let (_, chunk) = d.recv()?;
                // A frame of 4 bytes or less in the data phase is a status, not data: OK continues, anything else aborts.
                if chunk.len() <= 4 {
                    let code = match chunk.len() {
                        4 => u32::from_le_bytes(chunk[0..4].try_into().unwrap()),
                        2 => u16::from_le_bytes(chunk[0..2].try_into().unwrap()) as u32,
                        _ => u32::MAX,
                    };
                    if code == 0 || code == MAGIC {
                        continue;
                    }
                    bail!("read_data aborted by the DA (status {code:#010x}, {left} bytes left)");
                }
                if chunk.len() as u64 > left {
                    bail!("read_data returned {} bytes with only {left} left", chunk.len());
                }
                // The host acknowledges every data chunk with a zero dword frame; no answer is read for it.
                d.send_u32(DT_PROTOCOL_FLOW, 0)?;
                sink(&chunk)?;
                left -= chunk.len() as u64;
            }
            d.usb.set_timeout(Duration::from_secs(10));
            d.expect_ok("read_data end")
        })
    }

    /// Writes `data` (whole sectors) to `start` in `region`. Only `Session` calls this, through its write fences.
    pub(in crate::device) fn write(&mut self, region: Region, start: u64, data: &[u8]) -> Result<()> {
        if !data.len().is_multiple_of(512) {
            bail!("write not sector-aligned ({} bytes)", data.len());
        }
        self.guarded(|d| {
            d.send_u32(DT_PROTOCOL_FLOW, CMD_WRITE_DATA)?;
            d.expect_ok("write_data")?;
            let param = Self::io_param(region.part(), start * 512, data.len() as u64);
            d.send_bytes(DT_PROTOCOL_FLOW, &param)?;
            d.expect_ok("write_data param")?;
            d.usb.set_timeout(Duration::from_secs(60));
            // Checksums are disabled in setup(), so each packet is acknowledged by a plain status frame.
            for chunk in data.chunks(1024 * 1024) {
                d.send_bytes(DT_MESSAGE, chunk)?;
                d.expect_ok("write_data chunk")?;
            }
            d.usb.set_timeout(Duration::from_secs(10));
            d.expect_ok("write_data end")
        })
    }

    /// Reboots the device.
    pub fn reboot(&mut self) -> Result<()> {
        // DA shutdown-with-reboot; exact command unverified. Fall back to dropping the connection.
        let _ = self.send_u32(DT_PROTOCOL_FLOW, 0x0000_0002);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::extract_emi;

    /// A preloader image: junk, GFH header (length at 0x20, signature length at 0x2C), code, EMI blob + its u32
    /// length, signature, then trailing bytes beyond the image.
    fn image(emi: &[u8], pad: bool) -> Vec<u8> {
        let mut img = vec![0x4d, 0x4d, 0x4d, 0x01, 0x38, 0x00, 0x00, 0x00];
        img.resize(0x30, 0);
        img.extend_from_slice(&[0x11; 50]);
        img.extend_from_slice(emi);
        img.extend_from_slice(&(emi.len() as u32).to_le_bytes());
        if pad {
            img.extend_from_slice(&[0u8; 0x800]);
        }
        img.extend_from_slice(&[0xee; 16]); // signature
        let mlen = img.len() as u32;
        img[0x20..0x24].copy_from_slice(&mlen.to_le_bytes());
        img[0x2c..0x30].copy_from_slice(&16u32.to_le_bytes());
        let mut out = vec![0x55; 37];
        out.extend_from_slice(&img);
        out.extend_from_slice(&[0x77; 20]);
        out
    }

    #[test]
    fn emi_from_preloader() {
        let mut emi = b"MTK_BLOADER_INFO_v22".to_vec();
        emi.extend_from_slice(&[0xaa; 100]);
        assert_eq!(extract_emi(&image(&emi, false)).unwrap(), emi);
        assert_eq!(extract_emi(&image(&emi, true)).unwrap(), emi);
    }

    #[test]
    fn emi_needs_tag() {
        assert!(extract_emi(&image(&[0xaa; 64], false)).is_err());
        assert!(extract_emi(&[0u8; 4096]).is_err());
    }
}
