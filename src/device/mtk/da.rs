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

// XFlash command ids (MTK DA "V5"), from the public protocol. Stage-1 bring-up: device sends a raw 0xC0, host sends a
// framed SYNC_SIGNAL (no reply read), then SETUP_ENVIRONMENT and SETUP_HW_INIT, then the device sends SYNC_SIGNAL back
// as the "fully up" confirmation. A status frame's OK payload is 0xFEEEEEEF (0 is also accepted).
const SYNC_SIGNAL: u32 = 0x434E_5953; // "SYNC" as little-endian bytes 53 59 4E 43
const CMD_SETUP_ENVIRONMENT: u32 = 0x0001_0100;
const CMD_SETUP_HW_INIT: u32 = 0x0001_0101;
const CMD_DEVICE_CTRL: u32 = 0x0001_0009;
const CMD_READ_DATA: u32 = 0x0001_0005;
const CMD_WRITE_DATA: u32 = 0x0001_0004;
const CMD_SHUTDOWN: u32 = 0x0001_0007;
const CMD_BOOT_TO: u32 = 0x0001_0008;
const CMD_INIT_EXT_RAM: u32 = 0x0001_000A;
// DEVICE_CTRL sub-commands.
const SUB_SET_CHECKSUM_LEVEL: u32 = 0x0002_0003;
const SUB_GET_EMMC_INFO: u32 = 0x0004_0001;
const SUB_GET_CONNECTION_AGENT: u32 = 0x0004_000A;
const SUB_CUSTOM_ACK: u32 = 0x000F_0000;
const SUB_CUSTOM_READREGISTER: u32 = 0x000F_0002;
const SUB_CUSTOM_WRITEREGISTER: u32 = 0x000F_0004;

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
    /// Stage-2 DA body and load address, kept so `da_x.bin` can be patched and loaded lazily.
    da2: Vec<u8>,
    da2_addr: u32,
    ext_loaded: bool,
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

/// Patches `da_x.bin` with stage-2 Thumb function addresses (`register_devctrl`, eMMC helpers) and `EFUSE_ADDR`.
fn patch_da_ext(da_ext: &[u8], da2: &[u8], da2_addr: u32) -> Result<Vec<u8>> {
    let find = |pat: &[u8]| da2.windows(pat.len()).position(|w| w == pat);
    let thumb = |off: Option<usize>| off.map_or(0, |o| (o as u32 + da2_addr) | 1);

    let register_devctrl = thumb(find(&[0x38, 0xB5, 0x05, 0x46, 0x0C, 0x20]));
    if register_devctrl == 0 {
        bail!("da_x.bin: register_devctrl pattern not found in stage-2 DA");
    }
    let mmc_get_card = thumb(
        find(&[0x4B, 0x4F, 0xF4, 0x3C, 0x72])
            .map(|o| o - 1)
            .or_else(|| find(&[0xA3, 0xEB, 0x00, 0x13, 0x18, 0x1A, 0x02, 0xEB, 0x00, 0x10]).map(|o| o - 10)),
    );
    let mut mmc_set_part_config = None;
    let mut pos = 0;
    let pat_part = [0xC3, 0x69, 0x0A, 0x46, 0x10, 0xB5];
    while let Some(rel) = da2[pos..].windows(pat_part.len()).position(|w| w == pat_part) {
        let abs = pos + rel;
        if da2.get(abs + 20..abs + 22) == Some(&[0xB3, 0x21]) {
            mmc_set_part_config = Some(abs);
            break;
        }
        pos = abs + 1;
    }
    let mmc_set_part_config = thumb(mmc_set_part_config.or_else(|| find(&[0xC3, 0x69, 0x13, 0xF0, 0x01, 0x03])));
    let mmc_rpmb_send_command =
        thumb(find(&[0xF8, 0xB5, 0x06, 0x46, 0x9D, 0xF8, 0x18, 0x50]).or_else(|| find(&[0x2D, 0xE9, 0xF0, 0x41, 0x4F, 0xF6, 0xFD, 0x74])));

    let mut out = da_ext.to_vec();
    let patch_slot = |buf: &mut [u8], marker: u32, val: u32| -> bool {
        let m = marker.to_le_bytes();
        if let Some(p) = buf.windows(4).position(|w| w == m) {
            buf[p..p + 4].copy_from_slice(&val.to_le_bytes());
            true
        } else {
            false
        }
    };
    if !patch_slot(&mut out, 0x1111_1111, register_devctrl) || !patch_slot(&mut out, 0x2222_2222, mmc_get_card) {
        bail!("da_x.bin: missing patch slots");
    }
    patch_slot(&mut out, 0x3333_3333, mmc_set_part_config);
    patch_slot(&mut out, 0x4444_4444, mmc_rpmb_send_command);
    patch_slot(&mut out, 0x5555_5555, 0); // ufshcd_queuecommand (eMMC device)
    patch_slot(&mut out, 0x6666_6666, 0); // ufshcd_get_free_tag
    patch_slot(&mut out, 0x7777_7777, 0); // ptr_g_ufs_hba
    patch_slot(&mut out, 0x8888_8888, pins::EFUSE_ADDR);
    Ok(out)
}

/// Patches stage-1 and stage-2 DA security checks (so `da_x.bin` can be booted by `unlock`) and updates the
/// stage-2 SHA-256 embedded in stage-1.
fn patch_da(da1: &mut [u8], da2: &mut [u8]) {
    use sha2::{Digest, Sha256};

    let orig_hash: [u8; 32] = Sha256::digest(&*da2).into();
    let replace = |buf: &mut [u8], pat: &[u8], rep: &[u8]| {
        if let Some(i) = buf.windows(pat.len()).position(|w| w == pat) {
            buf[i..i + rep.len()].copy_from_slice(rep);
        }
    };

    let common: &[(&[u8], &[u8])] = &[
        (&[0xA3, 0x68, 0x7B, 0xB1, 0x28, 0x46], &[0x01, 0x23, 0xA3, 0x60, 0x28, 0x46]),
        (
            &[0xB3, 0xF5, 0x80, 0x7F, 0x01, 0xD1],
            &[0xB3, 0xF5, 0x80, 0x7F, 0x01, 0xD1, 0x4F, 0xF0, 0x00, 0x00, 0x4F, 0xF0, 0x00, 0x00, 0x70, 0x47],
        ),
        (
            &[0xB3, 0xF5, 0x80, 0x7F, 0x04, 0xBF, 0x4F, 0xF4, 0x80, 0x73, 0x05, 0xF0, 0x11, 0xB8, 0x4F, 0xF0, 0xFF, 0x30, 0x70, 0x47],
            &[0xB3, 0xF5, 0x80, 0x7F, 0x04, 0xBF, 0x4F, 0xF4, 0x80, 0x73, 0x4F, 0xF0, 0x00, 0x00, 0x4F, 0xF0, 0x00, 0x00, 0x70, 0x47],
        ),
        (&[0x10, 0xB5, 0x0C, 0x68, 0x02, 0x68], &[0x10, 0xB5, 0x01, 0x20, 0x10, 0xBD]),
        (&[0x08, 0xB5, 0x10, 0x4B, 0x7B, 0x44, 0x1B, 0x68, 0x1B, 0x68], &[0x00, 0x20, 0x70, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
        (
            &[0xF0, 0xB5, 0x8B, 0xB0, 0x02, 0xAE, 0x20, 0x25, 0x0C, 0x46, 0x07, 0x46],
            &[0x00, 0x20, 0x70, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x53, 0x74, 0x61, 0x72, 0x74],
        ),
        (&[0xFF, 0xC0, 0xF3, 0x40, 0x00, 0x08, 0xBD], &[0xFF, 0x4F, 0xF0, 0x00, 0x00, 0x08, 0xBD]),
    ];
    for &(pat, rep) in common {
        replace(da2, pat, rep);
        replace(da1, pat, rep);
    }
    replace(da2, &[0x01, 0x2B, 0x03, 0xD1, 0x01, 0x23], &[0x00, 0x00, 0x00, 0x00]);
    // Patch cmd_boot_to hash check (0xC0070004 -> 0), security/anti-rollback, register R/W, write-not-allowed.
    replace(da2, &[0x01, 0x23, 0x03, 0x60, 0x00, 0x20, 0x70, 0x47, 0x70, 0xB5], &[0x00, 0x23]);
    replace(da2, &0xC007_0004u32.to_le_bytes(), &[0, 0, 0, 0]);
    replace(da2, &0xC002_0053u32.to_le_bytes(), &[0, 0, 0, 0]);
    replace(da2, &0xC004_000Du32.to_le_bytes(), &[0, 0, 0, 0]);
    replace(
        da2,
        &[0x02, 0x4B, 0x18, 0x68, 0xC0, 0xF3, 0x40, 0x00, 0x70, 0x47],
        &[0x02, 0x4B, 0x18, 0x68, 0x4F, 0xF0, 0x00, 0x00, 0x70, 0x47],
    );
    while let Some(i) = da2.windows(8).position(|w| w == [0x37, 0xB5, 0x00, 0x23, 0x04, 0x46, 0x02, 0xA8]) {
        da2[i..i + 8].copy_from_slice(&[0x37, 0xB5, 0x00, 0x20, 0x03, 0xB0, 0x30, 0xBD]);
    }

    replace(da1, &[0x1F, 0xB5, 0x00, 0x23, 0x01, 0xA8, 0x00, 0x93, 0x00, 0xF0], &[0x00, 0x20, 0x70, 0x47]);
    replace(da1, &[0x04, 0x00, 0x07, 0xC0], &[0x00, 0x00, 0x00, 0x00]);
    replace(da1, &[0xCC, 0xF2, 0x07, 0x09], &[0x4F, 0xF0, 0x00, 0x09]);

    let new_hash: [u8; 32] = Sha256::digest(&*da2).into();
    replace(da1, &orig_hash, &new_hash);
}

impl Da {
    /// Boots the DA on a device already in BootROM mode and reads eMMC geometry.
    ///
    /// The device is insecure (SBC/SLA/DAA all clear), so no BootROM exploit payload is needed: the stage-1 DA from
    /// the image is sent straight through SEND_DA/JUMP_DA. The signature length is carried but not enforced.
    pub fn start(ctx: &Ctx, mut usb: Usb, da: &[u8], emi: Option<&[u8]>) -> Result<Da> {
        use super::brom;
        let (s1, s2) = parse_da(da, pins::DA_CODE)?;
        let mut s1_data =
            da.get(s1.file_off as usize..(s1.file_off as usize + s1.len as usize)).context("DA stage-1 region out of range")?.to_vec();
        let s2_body_len = s2.len.checked_sub(s2.sig_len).context("DA stage-2 signature longer than region")?;
        let mut s2_data =
            da.get(s2.file_off as usize..(s2.file_off as usize + s2_body_len as usize)).context("DA stage-2 region out of range")?.to_vec();
        patch_da(&mut s1_data, &mut s2_data);
        // Stage 1: BootROM loads the stage-1 DA into SRAM and jumps to it.
        ctx.detail(tr!("mtk-da-stage1", &fmt::bytes(s1.len as u64), &format!("{:#010x}", s1.load_addr)));
        let csum = brom::send_da(&mut usb, s1.load_addr, &s1_data, s1.sig_len).context("send DA stage-1")?;
        ctx.detail(tr!("mtk-da-checksum", &format!("{csum:#06x}")));
        brom::jump_da(&mut usb, s1.load_addr).context("jump DA stage-1")?;
        let mut d = Da {
            usb,
            info: EmmcInfo::default(),
            poisoned: false,
            agent: String::new(),
            da2: Vec::new(),
            da2_addr: s2.load_addr,
            ext_loaded: false,
        };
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
        ctx.detail(tr!("mtk-da-stage2", &fmt::bytes(s2_data.len() as u64), &format!("{:#010x}", s2.load_addr)));
        d.boot_to(s2.load_addr, &s2_data)?;
        d.da2 = s2_data;
        ctx.ok(tr!("mtk-da-stage2-ok"));
        d.info = d.read_emmc_info().context("eMMC info")?;
        Ok(d)
    }

    /// Patches `da_x.bin` with stage-2 symbol addresses and loads it at `DA_EXT_ADDR` (idempotent).
    pub fn load_extension(&mut self, da_ext: &[u8]) -> Result<()> {
        if self.ext_loaded {
            return Ok(());
        }
        let patched = patch_da_ext(da_ext, &self.da2, self.da2_addr)?;
        self.boot_to(pins::DA_EXT_ADDR, &patched).context("boot da_x.bin")?;
        let ack = self.devctrl_get(SUB_CUSTOM_ACK).context("da_x.bin ACK")?;
        if ack != 0xA1A2_A3A4u32.to_le_bytes() {
            bail!("unexpected da_x.bin ACK: {:02x?}", ack);
        }
        self.ext_loaded = true;
        Ok(())
    }

    /// Reads one 32-bit hardware register via the loaded `da_x.bin` extension.
    pub fn read_reg32(&mut self, addr: u32) -> Result<u32> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_DEVICE_CTRL)?;
        self.expect_ok("device_ctrl")?;
        self.send_u32(DT_PROTOCOL_FLOW, SUB_CUSTOM_READREGISTER)?;
        self.expect_ok("custom_readregister")?;
        self.send_u32(DT_PROTOCOL_FLOW, addr)?;
        self.send_u32(DT_PROTOCOL_FLOW, 1)?;
        let (_, d) = self.recv()?;
        self.expect_ok("custom_readregister end")?;
        if d.len() < 4 {
            bail!("short register read ({} bytes)", d.len());
        }
        Ok(u32::from_le_bytes(d[..4].try_into().unwrap()))
    }

    /// Writes one 32-bit hardware register via the loaded `da_x.bin` extension.
    pub fn write_reg32(&mut self, addr: u32, val: u32) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_DEVICE_CTRL)?;
        self.expect_ok("device_ctrl")?;
        self.send_u32(DT_PROTOCOL_FLOW, SUB_CUSTOM_WRITEREGISTER)?;
        self.expect_ok("custom_writeregister")?;
        self.send_u32(DT_PROTOCOL_FLOW, addr)?;
        self.send_u32(DT_PROTOCOL_FLOW, val)?;
        self.expect_ok("custom_writeregister end")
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
            for chunk in data.chunks(512 * 1024) {
                let csum: u32 = chunk.iter().map(|&b| b as u32).sum::<u32>() & 0xFFFF;
                d.send_u32(DT_PROTOCOL_FLOW, 0)?;
                d.send_u32(DT_PROTOCOL_FLOW, csum)?;
                d.send_bytes(DT_PROTOCOL_FLOW, chunk)?;
                d.expect_ok("write_data chunk")?;
            }
            d.usb.set_timeout(Duration::from_secs(10));
            d.expect_ok("write_data end")
        })
    }

    /// Reboots the device.
    /// Reboots the device into Android (`SHUTDOWN` with `bootmode = 1` = home screen).
    pub fn reboot(&mut self) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SHUTDOWN)?;
        self.expect_ok("shutdown")?;
        let mut p = [0u8; 32];
        // [hasflags=1, enablewdt=1, async_mode=0, bootmode=1 (HOME_SCREEN), dl_bit=0, dont_resetrtc=0, leaveusb=0, 0]
        p[0..4].copy_from_slice(&1u32.to_le_bytes());
        p[4..8].copy_from_slice(&1u32.to_le_bytes());
        p[12..16].copy_from_slice(&1u32.to_le_bytes());
        self.send_bytes(DT_PROTOCOL_FLOW, &p)?;
        self.expect_ok("shutdown param")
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
