//! Device procedures: connect (BootROM → DA), verified writes, full backup, stock restore, bootloader unlock.
//! Submodules: `usb` (nusb transport, mode detection), `mtk` (BootROM/preloader/DA protocol),
//! `unlock` (seccfg bootloader unlock), `diag` (boot diagnostics, read-only).

pub mod diag;
pub mod mtk;
pub mod unlock;
pub mod usb;

use crate::format::gpt::{self, Gpt};
use crate::format::{erofs, ext4, lp};
use crate::ui::{Ctx, Panel};
use crate::{download, fmt, hash, host, paths, pins, tr};
use anyhow::{Context, Result, anyhow, bail};
use mtk::da::{Da, Region};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use usb::{Mode, OpenError, Usb};

/// Device with the Download Agent running, ready to read and write the eMMC.
pub struct Session {
    da: Da,
    /// Device's current primary GPT (on the USER region).
    pub gpt: Gpt,
    /// Total sectors of the eMMC USER region.
    pub flash_sectors: u64,
    /// eMMC CID (device identity, recorded in backups and checked on restore).
    pub cid: [u8; 16],
    /// The one seccfg write a session may make has been spent (see `unlock_write`).
    unlock_used: bool,
}

/// Opens the device in BootROM/preloader mode; on a Linux permission error, offers a temporary udev rule.
fn open(ctx: &Ctx, asked: &mut bool) -> Result<Usb> {
    loop {
        match Usb::open() {
            Ok(u) => return Ok(u),
            Err(OpenError::Permission) if cfg!(target_os = "linux") && !*asked => {
                *asked = true;
                if !ctx.yes_no(tr!("usb-permission-ask", host::UDEV_RULE), true)? {
                    bail!(tr!("usb-permission-denied"));
                }
                let ok = ctx.suspend(|| {
                    println!("\n{}\n", tr!("usb-sudo-explain"));
                    host::udev_add_interactive()
                })?;
                if !ok {
                    bail!(tr!("usb-permission-failed"));
                }
                ctx.ok(tr!("usb-permission-ok"));
                std::thread::sleep(Duration::from_millis(800));
            }
            Err(OpenError::Permission) => bail!(tr!("usb-permission-failed")),
            Err(OpenError::NotFound) => bail!(tr!("usb-disappeared")),
            Err(OpenError::Other(e)) => bail!("{}: {e}", tr!("usb-open-failed")),
        }
    }
}

/// Waits until a device in BootROM mode appears and opens it.
fn wait_for_brom(ctx: &Ctx, asked: &mut bool, secs: u64) -> Result<Usb> {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        ctx.check()?;
        if usb::detect() == Mode::Brom
            && let Ok(u) = open(ctx, asked)
        {
            return Ok(u);
        }
        ctx.sleep(Duration::from_millis(400))?;
    }
    bail!(tr!("usb-no-answer"))
}

fn windows_driver(ctx: &Ctx) -> Result<()> {
    ctx.warn(tr!("driver-missing"));
    if !ctx.yes_no(tr!("driver-ask"), true)? {
        bail!(tr!("driver-needed"));
    }
    let z = download::fetch(ctx, &pins::ZADIG, &paths::get().downloads)?;
    host::launch_zadig(&z).with_context(|| tr!("driver-launch-failed"))?;
    ctx.panel(Some(Panel::Driver));
    while usb::detect() == Mode::NoDriver {
        ctx.sleep(Duration::from_millis(700))?;
    }
    ctx.panel(None);
    ctx.ok(tr!("driver-ok"));
    Ok(())
}

/// Waits for the device, brings it to BootROM, loads the Download Agent, and reads the GPT.
///
/// The DA runs from RAM only; nothing is written to the eMMC here. The device is insecure (SBC/SLA/DAA clear), so the
/// DA loads without a BootROM exploit payload. The seccfg unlock needs the DA extension, so that extra blob is loaded
/// lazily by the unlock step, not here.
pub fn connect(ctx: &Ctx) -> Result<Session> {
    let p = paths::get();
    let payload = std::fs::read(download::fetch(ctx, &pins::PAYLOAD, &p.downloads)?)?;
    let da_img = std::fs::read(download::fetch(ctx, &pins::DA, &p.downloads)?)?;
    let mut asked = false;
    let mut shown = false;
    // Loading the DA from the preloader would skip the EMI step, but this device's preloader rejects the DA
    // (SEND_DA final status 0x7024), so it is only tried on request; the BootROM path is the default.
    let mut via_preloader = std::env::var_os("NPC_PRELOADER_DA").is_some();
    loop {
        ctx.check()?;
        match usb::detect() {
            Mode::None => {
                if !shown {
                    ctx.head(tr!("connect-wait-log"));
                    ctx.panel(Some(Panel::Connect));
                    shown = true;
                }
                ctx.sleep(Duration::from_millis(500))?;
                continue;
            }
            Mode::Multiple => {
                ctx.panel(Some(Panel::Text(tr!("device-multiple").into(), tr!("device-multiple-body").into())));
                shown = false;
                ctx.sleep(Duration::from_secs(1))?;
                continue;
            }
            Mode::NoDriver => {
                ctx.panel(None);
                windows_driver(ctx)?;
                continue;
            }
            Mode::Fastboot => {
                ctx.panel(Some(Panel::Text(tr!("device-fastboot").into(), tr!("device-fastboot-body").into())));
                shown = false;
                ctx.sleep(Duration::from_secs(1))?;
                continue;
            }
            Mode::Preloader | Mode::Brom => {}
        }
        ctx.panel(None);
        let mut usbdev = match open(ctx, &mut asked) {
            Ok(u) => u,
            // The preloader stays only a few seconds (e.g. while the sudo password was typed): wait for it again.
            Err(_) if usb::detect() == Mode::None => {
                ctx.warn(tr!("usb-disappeared"));
                shown = false;
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut da = if usbdev.mode == Mode::Preloader && via_preloader {
            // Load the DA straight from the preloader: it has already brought DRAM up, so the DA would not need the
            // EMI/DRAM settings the BootROM path requires. If that fails, the next attempt goes through the BootROM.
            ctx.ok(tr!("device-found", tr!("device-preloader")));
            ctx.info(tr!("mtk-pl-da"));
            let r = match mtk::preloader::open_session(ctx, &mut usbdev) {
                Ok(()) => {
                    ctx.info(tr!("mtk-loading-da", pins::DA.name));
                    Da::start(ctx, usbdev, &da_img, None)
                }
                Err(e) => Err(e),
            };
            match r {
                Ok(da) => da,
                Err(e) => {
                    ctx.warn(tr!("mtk-pl-da-fail", &format!("{e:#}")));
                    via_preloader = false;
                    // The device is left in an unknown state: wait for it to be unplugged before trying again.
                    ctx.panel(Some(Panel::Text(tr!("mtk-replug").into(), tr!("mtk-replug-body").into())));
                    while usb::detect() != Mode::None {
                        ctx.sleep(Duration::from_millis(500))?;
                    }
                    shown = false;
                    continue;
                }
            }
        } else {
            if usbdev.mode == Mode::Preloader {
                // Hand control back to the BootROM and wait for it to re-enumerate.
                ctx.ok(tr!("device-found", tr!("device-preloader")));
                ctx.info(tr!("mtk-to-brom"));
                mtk::preloader::drop_to_brom(ctx, &mut usbdev).context(tr!("mtk-to-brom-failed"))?;
                drop(usbdev);
                usbdev = wait_for_brom(ctx, &mut asked, 30)?;
            }
            ctx.ok(tr!("device-found", tr!("device-brom")));
            // BootROM: handshake, confirm hardware code, read the security config. The watchdog is not touched here
            // (WRITE32 is memory-auth gated in BootROM); the stage-1 DA disables it once it is running.
            let (hw, cfg) = mtk::brom::init(&mut usbdev).context(tr!("mtk-brom-failed"))?;
            ctx.detail(tr!("mtk-hwcode", &format!("{hw:#06x}")));
            let secure = cfg & (mtk::brom::TGT_SBC | mtk::brom::TGT_SLA | mtk::brom::TGT_DAA);
            ctx.detail(tr!("mtk-target-config", &format!("{cfg:#010x}"), &format!("{secure:#x}")));
            // Stage-2 runs from DRAM, which the DA brings up only with this model's EMI settings. Prefer a preloader
            // already in downloads/; if none is present, use the kamakiri2 BootROM bypass to unlock READ32 and dump
            // the preloader left in SRAM at PRELOADER_ADDR, saving it to downloads/ for future runs.
            let emi = find_emi(ctx, &p.downloads).or_else(|| {
                let dumped = dump_emi_from_sram(ctx, &mut usbdev, &payload, &p.downloads);
                if dumped.is_none() {
                    ctx.warn(tr!("mtk-emi-missing", &paths::get().rel(&p.downloads)));
                }
                dumped
            });
            ctx.info(tr!("mtk-loading-da", pins::DA.name));
            Da::start(ctx, usbdev, &da_img, emi.as_deref()).context(tr!("mtk-da-failed"))?
        };
        let flash_sectors = da.region_sectors(Region::User);
        if flash_sectors == 0 {
            bail!(tr!("mtk-no-emmc"));
        }
        let cid = da.info.cid;
        // Read the primary GPT from the USER region before building the session.
        let mut head = Vec::with_capacity((gpt::PRIMARY_SECTORS * 512) as usize);
        da.read(Region::User, 0, gpt::PRIMARY_SECTORS, &mut |b| {
            head.extend_from_slice(b);
            Ok(())
        })?;
        let gpt = Gpt::parse(&head).context(tr!("device-gpt-invalid"))?;
        let s = Session { da, gpt, flash_sectors, cid, unlock_used: false };
        ctx.ok(tr!("usb-ready"));
        ctx.info(tr!("device-emmc", &fmt::bytes(flash_sectors * 512), &s.gpt.guid_string()));
        return Ok(s);
    }
}

/// Finds this model's DRAM (EMI) settings in a stock preloader image the user placed in downloads/. Scans files whose
/// name contains "preloader" first (then any other file up to a few MiB), and returns the EMI from the first one that
/// parses. Returns None (with instructions) if none is present, and the DA start then reports the settings missing.
fn find_emi(ctx: &Ctx, downloads: &Path) -> Option<Vec<u8>> {
    const MAX: u64 = 8 << 20; // a preloader image is well under this
    let mut files: Vec<PathBuf> = std::fs::read_dir(downloads)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX))
        .collect();
    // Try the obvious names first.
    files.sort_by_key(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().contains("preloader")));
    for f in &files {
        let Ok(data) = std::fs::read(f) else { continue };
        if let Ok(emi) = mtk::da::extract_emi(&data) {
            ctx.ok(tr!("mtk-emi-found", &paths::get().rel(f), &fmt::bytes(emi.len() as u64)));
            return Some(emi);
        }
    }
    None
}

/// Runs the BootROM kamakiri2 bypass, dumps the preloader from SRAM, extracts its EMI, and caches the dumped
/// preloader in `downloads/preloader-sram.bin` so subsequent runs do not need to re-run the bypass.
fn dump_emi_from_sram(ctx: &Ctx, usb: &mut Usb, payload: &[u8], downloads: &Path) -> Option<Vec<u8>> {
    ctx.info(tr!("mtk-brom-bypass"));
    if let Err(e) = mtk::brom::bypass(usb, payload) {
        ctx.warn(tr!("mtk-brom-bypass-fail", &format!("{e:#}")));
        return None;
    }
    let pl = match mtk::brom::dump_preloader(ctx, usb) {
        Ok(pl) => pl,
        Err(e) => {
            ctx.warn(tr!("mtk-brom-bypass-fail", &format!("{e:#}")));
            return None;
        }
    };
    let emi = match mtk::da::extract_emi(&pl) {
        Ok(emi) => emi,
        Err(e) => {
            ctx.warn(tr!("mtk-brom-bypass-fail", &format!("{e:#}")));
            return None;
        }
    };
    let out = downloads.join("preloader-sram.bin");
    let _ = std::fs::write(&out, &pl);
    ctx.ok(tr!("mtk-brom-bypass-ok", &paths::get().rel(&out), &fmt::bytes(emi.len() as u64)));
    Some(emi)
}

pub enum Src<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
    /// That many zero sectors
    Zeros(u64),
}

impl Session {
    /// Rereads the device's primary GPT.
    pub fn reload_gpt(&mut self) -> Result<()> {
        let head = self.read_vec(0, gpt::PRIMARY_SECTORS)?;
        self.gpt = Gpt::parse(&head).context(tr!("device-gpt-invalid"))?;
        Ok(())
    }

    /// Small read (no progress, not cancellable).
    pub fn read_vec(&mut self, start: u64, count: u64) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity((count * 512) as usize);
        self.da.read(Region::User, start, count, &mut |b| {
            out.extend_from_slice(b);
            Ok(())
        })?;
        Ok(out)
    }

    /// Reads a range into sink (progress reported, cancellable). A cancel leaves the DA mid-transfer, so the session
    /// is then unusable and `Device::with` drops it.
    pub fn read_range(&mut self, ctx: &Ctx, label: &str, start: u64, count: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.read_region(ctx, label, Region::User, start, count, true, sink)
    }

    /// Reads from any eMMC region. `cancel = false` for read-backs that belong to a write: once a write sequence
    /// has started it runs to the end.
    #[allow(clippy::too_many_arguments)]
    fn read_region(
        &mut self,
        ctx: &Ctx,
        label: &str,
        region: Region,
        start: u64,
        count: u64,
        cancel: bool,
        sink: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let total = count * 512;
        let mut done = 0u64;
        self.da.read(region, start, count, &mut |b| {
            sink(b)?;
            done += b.len() as u64;
            ctx.progress(label, done, total);
            if cancel { ctx.check() } else { Ok(()) }
        })?;
        ctx.progress_clear();
        Ok(())
    }

    /// Sectors of an eMMC region as reported by the DA.
    pub fn region_sectors(&self, r: Region) -> u64 {
        self.da.region_sectors(r)
    }

    /// Whether the DA stream is out of sync (an interrupted command); the session must not be reused.
    pub fn poisoned(&self) -> bool {
        self.da.poisoned()
    }

    pub(super) fn load_extension(&mut self, da_ext: &[u8]) -> Result<()> {
        self.da.load_extension(da_ext)
    }

    pub(super) fn read_reg32(&mut self, addr: u32) -> Result<u32> {
        self.da.read_reg32(addr)
    }

    pub(super) fn write_reg32(&mut self, addr: u32, val: u32) -> Result<()> {
        self.da.write_reg32(addr, val)
    }

    /// Strict check before writing anything from a backup: same GPT family **and** the same eMMC CID.
    /// A backup without a recorded CID, or a device whose CID reads as blank, is refused.
    pub fn owns(&self, bk: &Backup) -> Result<()> {
        self.gpt.same_family(&bk.gpt).map_err(|why| anyhow!("{} ({why})", tr!("restore-wrong-device")))?;
        if self.cid.iter().all(|&b| b == 0) || self.cid.iter().all(|&b| b == 0xff) {
            bail!("{} (eMMC CID unreadable)", tr!("restore-wrong-device"));
        }
        match bk.info.get("emmc_cid") {
            Some(c) if *c == hash::hex(&self.cid) => Ok(()),
            Some(_) => bail!("{} (different eMMC CID)", tr!("restore-wrong-device")),
            None => bail!("{} (backup has no eMMC CID)", tr!("restore-wrong-device")),
        }
    }

    /// Lenient match for listing backups: GPT family, and the CID if the backup recorded one (partial backups
    /// write info.txt only at the end). Writes always go through `owns`.
    pub fn may_own(&self, bk: &Backup) -> bool {
        self.gpt.same_family(&bk.gpt).is_ok() && bk.info.get("emmc_cid").is_none_or(|c| *c == hash::hex(&self.cid))
    }

    /// The seccfg partition range on the device, if any.
    fn seccfg(&self) -> Option<(u64, u64)> {
        self.gpt.part("seccfg").map(|p| (p.start, p.count))
    }

    /// Writes `count` sectors from `src`; DA transfers happen in whole chunks, so progress is per chunk.
    /// Device writes are never cancelled (no `ctx.check()` here).
    fn write_range(&mut self, ctx: &Ctx, label: &str, start: u64, count: u64, src: &mut dyn Read) -> Result<String> {
        let mut h = Sha256::new();
        let mut buf = vec![0u8; (usb::CHUNK_SECTORS * 512) as usize];
        let total = count * 512;
        let mut off = 0;
        while off < count {
            let n = usb::CHUNK_SECTORS.min(count - off);
            let b = &mut buf[..(n * 512) as usize];
            src.read_exact(b)?;
            self.da.write(Region::User, start + off, b)?;
            h.update(&*b);
            off += n;
            ctx.progress(label, off * 512, total);
        }
        ctx.progress_clear();
        Ok(hash::hex(&h.finalize()))
    }

    /// Writes, then reads the range back and compares SHA-256. Not interruptible (write or read-back).
    /// Refuses any range touching seccfg: that partition is written only by `unlock_write` and `restore_seccfg`.
    pub fn write_verify(&mut self, ctx: &Ctx, name: &str, start: u64, src: Src) -> Result<()> {
        self.write_verify_inner(ctx, name, start, src, false)
    }

    /// Full restore only: writes the backup's whole seccfg partition back (returns the device to its stock lock state).
    pub fn restore_seccfg(&mut self, ctx: &Ctx, file: &Path) -> Result<()> {
        let (start, count) = self.seccfg().context(tr!("unlock-no-seccfg"))?;
        if std::fs::metadata(file)?.len() != count * 512 {
            bail!("seccfg: backup image size does not match the partition");
        }
        self.write_verify_inner(ctx, "seccfg", start, Src::File(file), true)
    }

    /// The single fenced seccfg write: exactly the first sector, exactly once per session, only if the device still
    /// holds `before`, and only if `before`→`after` is a valid unlock (`unlock::check_candidate`). Read back after.
    pub fn unlock_write(&mut self, before: &[u8], after: &[u8]) -> Result<()> {
        if self.unlock_used {
            bail!("unlock: this session already made its one seccfg write — refusing another");
        }
        unlock::check_candidate_with(before, after, Some(self))?;
        let (start, _) = self.seccfg().context(tr!("unlock-no-seccfg"))?;
        if self.read_vec(start, 1)? != before {
            bail!("unlock: seccfg changed since it was read — refusing");
        }
        self.unlock_used = true;
        self.da.write(Region::User, start, after)?;
        if self.read_vec(start, 1)? != after {
            bail!(tr!("unlock-readback-failed"));
        }
        Ok(())
    }

    fn write_verify_inner(&mut self, ctx: &Ctx, name: &str, start: u64, src: Src, allow_seccfg: bool) -> Result<()> {
        let bytes = match &src {
            Src::File(p) => std::fs::metadata(p)?.len(),
            Src::Bytes(b) => b.len() as u64,
            Src::Zeros(n) => n * 512,
        };
        if bytes == 0 || bytes % 512 != 0 {
            bail!("{name}: size {bytes} is not a positive multiple of 512");
        }
        let count = bytes / 512;
        let end = start + count;
        if self.flash_sectors == 0 || end > self.flash_sectors {
            bail!("{name}: beyond the end of the eMMC");
        }
        if let Some((ss, sc)) = self.seccfg() {
            let overlaps = start < ss + sc && ss < end;
            if overlaps && !(allow_seccfg && start == ss && count == sc) {
                bail!("{name}: write would touch seccfg — refused (only the unlock step writes it)");
            }
        }
        ctx.head(tr!("write-part", name, &format!("{start:#x}"), &fmt::bytes(bytes)));
        let mut reader: Box<dyn Read> = match src {
            Src::File(p) => Box::new(std::io::BufReader::new(File::open(p)?)),
            Src::Bytes(b) => Box::new(std::io::Cursor::new(b.to_vec())),
            Src::Zeros(_) => Box::new(std::io::repeat(0).take(bytes)),
        };
        let written =
            self.write_range(ctx, &tr!("write-progress", name), start, count, &mut reader).with_context(|| tr!("write-failed", name))?;
        let mut h = Sha256::new();
        self.read_region(ctx, &tr!("verify-progress", name), Region::User, start, count, false, &mut |b| {
            h.update(b);
            Ok(())
        })
        .with_context(|| tr!("readback-failed", name))?;
        if hash::hex(&h.finalize()) != written {
            bail!(tr!("readback-mismatch", name));
        }
        ctx.ok(tr!("write-ok", name));
        Ok(())
    }

    /// Reboots normally.
    pub fn reboot(mut self, ctx: &Ctx) {
        match self.da.reboot() {
            Ok(()) => ctx.ok(tr!("device-rebooted")),
            Err(e) => ctx.warn(tr!("device-reboot-failed", &format!("{e:#}"))),
        }
    }
}

// ---------------------------------------------------------------- Backup ---

/// One backup/<time>/ folder.
#[derive(Clone)]
pub struct Backup {
    pub dir: PathBuf,
    pub name: String,
    /// GPT from EFI_part.img (stock table).
    pub gpt: Gpt,
    pub sums: BTreeMap<String, String>,
    pub info: BTreeMap<String, String>,
}

impl Backup {
    pub fn load(dir: &Path) -> Option<Backup> {
        let mut f = File::open(dir.join("EFI_part.img")).ok()?;
        let mut head = vec![0u8; 34 * 512];
        f.read_exact(&mut head).ok()?;
        let gpt = Gpt::parse(&head).ok()?;
        let sums = hash::read_sums(&dir.join("SHA256SUMS")).unwrap_or_default();
        let info = std::fs::read_to_string(dir.join("info.txt")).map(|t| fmt::kv_parse(&t)).unwrap_or_default();
        Some(Backup { dir: dir.to_path_buf(), name: dir.file_name()?.to_string_lossy().into_owned(), gpt, sums, info })
    }

    /// All backups, sorted by name (time).
    pub fn all() -> Vec<Backup> {
        let mut v: Vec<Backup> = std::fs::read_dir(&paths::get().backup)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| Backup::load(&e.path())).collect())
            .unwrap_or_default();
        for b in v.iter_mut() {
            b.fill_info();
        }
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Fills stock info once for a complete old-format backup (no info.txt); images untouched.
    fn fill_info(&mut self) {
        if !self.info.is_empty() && !(self.info.get("stock_super").is_some_and(|v| v == "no") && !self.info.contains_key("stock_build")) {
            return;
        }
        if !self.complete() {
            return;
        }
        let Ok(v) = vendor_info(&self.file("super.img"), &paths::get().work) else { return };
        let mut info: Vec<(String, String)> = self.info.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let set = |list: &mut Vec<(String, String)>, k: &str, val: String| {
            if let Some(p) = list.iter_mut().find(|(x, _)| x == k) {
                p.1 = val;
            } else {
                list.push((k.to_string(), val));
            }
        };
        if info.is_empty() {
            set(&mut info, "created", "-".into());
            set(&mut info, "disk_guid", self.gpt.guid_string());
            set(&mut info, "userdata", if self.userdata_included() { "yes".into() } else { "skipped".into() });
        }
        set(&mut info, "stock_build", v.build);
        set(&mut info, "vendor_device", v.device);
        set(&mut info, "vendor_sepolicy", v.sepolicy);
        set(&mut info, "stock_super", if v.stock_layout { "yes".into() } else { "no".into() });
        let pairs: Vec<(&str, String)> = info.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        if std::fs::write(self.file("info.txt"), fmt::kv_write(&pairs)).is_ok() {
            self.info = info.into_iter().collect();
        }
    }

    pub fn userdata_included(&self) -> bool {
        self.sums.contains_key("userdata.img")
    }

    /// All required images are listed in SHA256SUMS.
    pub fn complete(&self) -> bool {
        let skip_ud = self.info.get("userdata").is_some_and(|v| v == "skipped");
        ["EFI_part.img", "gpt_tail.img"].iter().all(|f| self.sums.contains_key(*f))
            && self.gpt.parts.iter().all(|p| (skip_ud && p.name == "userdata") || self.sums.contains_key(&format!("{}.img", p.name)))
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Whether super is stock (true if unknown, i.e. no info).
    pub fn stock(&self) -> bool {
        self.info.get("stock_super").is_none_or(|v| v == "yes")
    }

    pub fn summary(&self) -> String {
        let build = self.info.get("stock_build").cloned().unwrap_or_else(|| "?".into());
        let ud = if self.userdata_included() { tr!("backup-with-userdata") } else { tr!("backup-without-userdata") };
        tr!("backup-summary", &self.name, &build, ud)
    }

    /// Checks files against SHA256SUMS.
    pub fn verify(&self, ctx: &Ctx, files: &[&str]) -> Result<()> {
        for f in files {
            let want = self.sums.get(*f).with_context(|| tr!("backup-missing-file", f, &self.name))?;
            let p = self.file(f);
            let size = std::fs::metadata(&p).with_context(|| tr!("backup-missing-file", f, &self.name))?.len();
            let label = tr!("backup-verifying", f);
            let got = hash::sha256_file(&p, &mut |d| {
                ctx.progress(&label, d, size);
                ctx.check()
            })?;
            if &got != want {
                bail!(tr!("backup-damaged", f, &self.name));
            }
        }
        ctx.progress_clear();
        ctx.ok(tr!("backup-verified", &self.name));
        Ok(())
    }

    /// Partition (start, count) from the backup GPT.
    pub fn part(&self, name: &str) -> Result<(u64, u64)> {
        self.gpt.part(name).map(|p| (p.start, p.count)).with_context(|| format!("no partition {name} in the backup GPT"))
    }

    /// The partition name present in this backup for a base name: `base`, else the A/B slot form `base_a`.
    pub fn slot(&self, base: &str) -> String {
        if self.gpt.part(base).is_some() { base.to_string() } else { format!("{base}_a") }
    }

    /// Stock primary GPT (first 34 sectors of EFI_part).
    pub fn primary_gpt(&self) -> Result<Vec<u8>> {
        let mut f = File::open(self.file("EFI_part.img"))?;
        let mut b = vec![0u8; (gpt::PRIMARY_SECTORS * 512) as usize];
        f.read_exact(&mut b)?;
        Ok(b)
    }
}

/// This device's backups (GPT family and CID, `Session::may_own`): (latest complete, latest incomplete).
pub fn backups_for(s: &Session) -> (Option<Backup>, Option<Backup>) {
    let mine: Vec<Backup> = Backup::all().into_iter().filter(|b| s.may_own(b)).collect();
    let complete = mine.iter().rev().find(|b| b.complete()).cloned();
    let partial = mine.iter().rev().find(|b| !b.complete()).cloned();
    (complete, partial)
}

/// Stock super vendor info: (ro.product.vendor.device, build number, SELinux version).
pub struct VendorInfo {
    pub device: String,
    pub build: String,
    pub sepolicy: String,
    /// Whether this is the stock layout with product/system_ext.
    pub stock_layout: bool,
}

pub fn vendor_info(super_img: &Path, work: &Path) -> Result<VendorInfo> {
    let md = lp::Metadata::read(&mut File::open(super_img)?)?;
    // A/B supers name logical partitions with the slot suffix (vendor_a); slot a is the one in use.
    let named = |base: &str| md.part(base).or_else(|| md.part(&format!("{base}_a")));
    let v = named("vendor").context("super has no vendor partition")?;
    std::fs::create_dir_all(work)?;
    let vp = work.join("vendor-probe.img");
    lp::extract(super_img, v, &vp, &mut |_, _| Ok(()))?;
    let r = (|| {
        let (props, sep) = if let Ok(mut fs) = ext4::Ext4::open(File::open(&vp)?) {
            (fs.read_file("/build.prop")?, fs.read_file("/etc/selinux/plat_sepolicy_vers.txt").unwrap_or_default())
        } else {
            let mut fs = erofs::Erofs::open(File::open(&vp)?)?;
            (fs.read_file("/build.prop")?, fs.read_file("/etc/selinux/plat_sepolicy_vers.txt").unwrap_or_default())
        };
        Ok(VendorInfo {
            device: ext4::prop(&props, "ro.product.vendor.device").unwrap_or_default(),
            build: ext4::prop(&props, "ro.vendor.build.version.incremental").unwrap_or_default(),
            sepolicy: String::from_utf8_lossy(&sep).trim().to_string(),
            stock_layout: named("product").is_some() || named("system_ext").is_some(),
        })
    })();
    let _ = std::fs::remove_file(&vp);
    r
}

/// Dumps a whole eMMC boot region (boot1/boot2) to `<name>.img`, resuming if already hashed.
fn dump_region(
    ctx: &Ctx,
    s: &mut Session,
    dir: &Path,
    done: &mut BTreeMap<String, String>,
    progress_file: &Path,
    name: &str,
    region: Region,
) -> Result<()> {
    let count = s.region_sectors(region);
    if count == 0 {
        return Ok(());
    }
    let file = format!("{name}.img");
    let path = dir.join(&file);
    if done.contains_key(&file) && std::fs::metadata(&path).ok().map(|m| m.len()) == Some(count * 512) {
        ctx.ok(tr!("backup-skip-done", name));
        return Ok(());
    }
    ctx.head(tr!("backup-reading", name, "0x0", &fmt::bytes(count * 512)));
    let part = dir.join(format!("{file}.part"));
    let mut w = std::io::BufWriter::new(File::create(&part)?);
    let mut h = Sha256::new();
    let label = tr!("backup-progress", name);
    let total = count * 512;
    s.read_region(ctx, &label, region, 0, total / 512, true, &mut |b| {
        h.update(b);
        w.write_all(b)?;
        Ok(())
    })?;
    w.flush()?;
    drop(w);
    let hx = hash::hex(&h.finalize());
    std::fs::rename(&part, &path)?;
    let mut pf = std::fs::OpenOptions::new().create(true).append(true).open(progress_file)?;
    writeln!(pf, "{file}\t{hx}")?;
    done.insert(file, hx);
    ctx.ok(tr!("backup-part-ok", name, ""));
    Ok(())
}

/// Full eMMC backup (never writes to the device). With `resume`, skips verified files.
pub fn run_backup(ctx: &Ctx, s: &mut Session, include_userdata: bool, resume: Option<Backup>) -> Result<Backup> {
    let p = paths::get();
    let dir = match &resume {
        Some(b) => b.dir.clone(),
        None => p.backup.join(fmt::stamp()),
    };
    std::fs::create_dir_all(&dir)?;
    paths::private_dir(&dir);
    ctx.head(tr!("backup-dir", &p.rel(&dir)));
    let progress_file = dir.join("progress.tsv");
    let mut done: BTreeMap<String, String> = std::fs::read_to_string(&progress_file)
        .map(|t| t.lines().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.to_string(), b.to_string())).collect())
        .unwrap_or_default();
    // Also resumes the old format (incomplete, SHA256SUMS only).
    if let Some(b) = &resume {
        for (k, v) in &b.sums {
            done.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    // 1) Primary GPT and everything up to the first partition (at most 4 MiB), so no partition is ever in two images.
    let efi_count = s.gpt.parts.iter().map(|p| p.start).min().unwrap_or(8192).min(8192);
    if efi_count < gpt::PRIMARY_SECTORS {
        bail!(tr!("device-gpt-invalid"));
    }
    // A failed or cancelled read leaves the DA out of sync, so there is no in-session retry: the step fails, the
    // session is dropped, and running the step again resumes from the files already hashed.
    let mut dump = |ctx: &Ctx, s: &mut Session, name: &str, start: u64, count: u64| -> Result<String> {
        let file = format!("{name}.img");
        let path = dir.join(&file);
        if let Some(h) = done.get(&file)
            && std::fs::metadata(&path).ok().map(|m| m.len()) == Some(count * 512)
        {
            ctx.ok(tr!("backup-skip-done", name));
            return Ok(h.clone());
        }
        ctx.check()?;
        ctx.head(tr!("backup-reading", name, &format!("{start:#x}"), &fmt::bytes(count * 512)));
        let part = dir.join(format!("{file}.part"));
        let mut w = std::io::BufWriter::new(File::create(&part)?);
        let mut h = Sha256::new();
        let t0 = Instant::now();
        s.read_range(ctx, &tr!("backup-progress", name), start, count, &mut |b| {
            h.update(b);
            w.write_all(b)?;
            Ok(())
        })
        .with_context(|| tr!("backup-part-failed", name))?;
        w.flush()?;
        drop(w);
        let h = hash::hex(&h.finalize());
        std::fs::rename(&part, &path)?;
        let rate = (count * 512) as f64 / t0.elapsed().as_secs_f64().max(0.001);
        ctx.ok(tr!("backup-part-ok", name, &format!("{}/s", fmt::bytes(rate as u64))));
        let mut pf = std::fs::OpenOptions::new().create(true).append(true).open(&progress_file)?;
        writeln!(pf, "{file}\t{h}")?;
        done.insert(file, h.clone());
        Ok(h)
    };

    dump(ctx, s, "EFI_part", 0, efi_count)?;
    let mut efi = vec![0u8; 34 * 512];
    File::open(dir.join("EFI_part.img"))?.read_exact(&mut efi)?;
    let g = Gpt::parse(&efi).context(tr!("device-gpt-invalid"))?;
    std::fs::write(dir.join("partitions.tsv"), g.tsv())?;
    std::fs::write(dir.join("partitions.txt"), g.table())?;
    // The partition table is read from the device, not compared to a fixed layout (this device has none pinned).
    ctx.info(tr!("backup-layout-read", &g.parts.len().to_string()));
    ctx.detail(g.table());

    // 2) Partitions
    for part in &g.parts {
        if part.name == "userdata" && !include_userdata {
            ctx.info(tr!("backup-skip-userdata"));
            continue;
        }
        dump(ctx, s, &part.name, part.start, part.count)?;
    }
    // 3) After the last partition to disk end (includes the backup GPT)
    let (ts, tc) = g.tail_range();
    dump(ctx, s, "gpt_tail", ts, tc)?;
    // 4) eMMC boot regions (not part of the USER GPT; small, always included).
    dump_region(ctx, s, &dir, &mut done, &progress_file, "boot1", Region::Boot1)?;
    dump_region(ctx, s, &dir, &mut done, &progress_file, "boot2", Region::Boot2)?;

    // 5) Stock info
    let mut info: Vec<(&str, String)> = vec![
        ("created", fmt::now()),
        ("tool", format!("npc-lineageos {}", env!("CARGO_PKG_VERSION"))),
        ("disk_guid", g.guid_string()),
        ("emmc_cid", hash::hex(&s.cid)),
        ("userdata", if include_userdata { "yes".into() } else { "skipped".into() }),
    ];
    match vendor_info(&dir.join("super.img"), &p.work) {
        Ok(v) => {
            ctx.ok(tr!("backup-vendor", &v.device, &v.build));
            if !v.stock_layout {
                ctx.warn(tr!("backup-not-stock"));
            }
            info.push(("stock_build", v.build));
            info.push(("vendor_device", v.device));
            info.push(("vendor_sepolicy", v.sepolicy));
            info.push(("stock_super", if v.stock_layout { "yes".into() } else { "no".into() }));
        }
        Err(e) => {
            ctx.warn(tr!("backup-vendor-unknown", &format!("{e:#}")));
            info.push(("stock_super", "no".into()));
        }
    }
    std::fs::write(dir.join("info.txt"), fmt::kv_write(&info))?;
    hash::write_sums(&dir.join("SHA256SUMS"), &done)?;
    let _ = std::fs::remove_file(&progress_file);
    let b = Backup::load(&dir).ok_or_else(|| anyhow!("backup unreadable"))?;
    if !b.complete() {
        bail!(tr!("backup-incomplete", &b.name));
    }
    ctx.ok(tr!("backup-complete", &p.rel(&dir)));
    ctx.info(tr!("backup-keep-safe"));
    Ok(b)
}

/// Ensures a complete backup of this device (reuses one or creates it).
pub fn ensure_backup(ctx: &Ctx, s: &mut Session) -> Result<Backup> {
    let (complete, partial) = backups_for(s);
    if let Some(b) = complete {
        ctx.ok(tr!("backup-found", &b.summary()));
        return Ok(b);
    }
    let resume = match partial {
        Some(b) if ctx.yes_no(tr!("backup-resume-ask", &b.name), true)? => Some(b),
        _ => None,
    };
    let userdata = s.gpt.part("userdata").map_or(0, |p| p.count * 512);
    let include = match &resume {
        Some(b) => b.info.get("userdata").is_none_or(|v| v != "skipped") && b.sums.contains_key("userdata.img"),
        None => ctx.yes_no(tr!("backup-userdata-ask", &fmt::bytes(userdata)), false)?,
    };
    // Images are written whole: every partition (userdata only if chosen) plus both eMMC boot regions.
    let need = s.gpt.parts.iter().filter(|p| include || p.name != "userdata").map(|p| p.count * 512).sum::<u64>()
        + (s.region_sectors(Region::Boot1) + s.region_sectors(Region::Boot2)) * 512;
    if let Some(free) = host::free_space(&paths::get().backup)
        && free < need
    {
        ctx.warn(tr!("backup-space-low", &fmt::bytes(free), &fmt::bytes(need)));
    }
    run_backup(ctx, s, include, resume)
}

/// Picks one of this device's backups (asks if several).
pub fn pick_backup(ctx: &Ctx, s: &Session) -> Result<Backup> {
    let mine: Vec<Backup> = Backup::all().into_iter().rev().filter(|b| b.complete() && s.owns(b).is_ok()).collect();
    match mine.len() {
        0 => bail!(tr!("restore-no-backup")),
        1 => Ok(mine.into_iter().next().unwrap()),
        _ => {
            let opts = mine.iter().map(|b| b.summary()).collect();
            let i = ctx.choice(tr!("restore-pick"), opts)?.ok_or(crate::ui::Cancelled)?;
            Ok(mine[i].clone())
        }
    }
}

// --------------------------------------------------------------- Restore ---

/// Restores stock from a backup; every write is read back and compared.
pub fn run_restore(ctx: &Ctx, s: &mut Session, bk: &Backup) -> Result<()> {
    s.owns(bk)?;
    let full = ctx
        .choice(tr!("restore-set-ask"), vec![tr!("restore-set-default").into(), tr!("restore-set-full").into()])?
        .ok_or(crate::ui::Cancelled)?
        == 1;
    let restore_ud = bk.userdata_included()
        && ctx.yes_no(tr!("restore-userdata-ask", &fmt::bytes(bk.part("userdata").map_or(0, |(_, n)| n * 512))), false)?;
    let mut set: Vec<String> = if full {
        bk.gpt.parts.iter().map(|p| p.name.clone()).filter(|n| n != "userdata" && n != "seccfg").collect()
    } else {
        // Slot-aware, and only what the backup actually has: this device's partition set is not fully known.
        ["super", "boot", "vbmeta", "dtbo", "vendor_boot", "init_boot", "md_udc", "misc", "metadata"]
            .iter()
            .map(|n| bk.slot(n))
            .filter(|n| bk.gpt.part(n).is_some() && bk.sums.contains_key(&format!("{n}.img")))
            .collect()
    };
    if restore_ud {
        set.push("userdata".into());
    }
    let mut files: Vec<String> = vec!["EFI_part.img".into(), "gpt_tail.img".into()];
    files.extend(set.iter().map(|n| format!("{n}.img")));
    if full && bk.gpt.part("seccfg").is_some() {
        files.push("seccfg.img".into());
    }
    ctx.head(tr!("restore-checking"));
    bk.verify(ctx, &files.iter().map(String::as_str).collect::<Vec<_>>())?;

    ctx.info(tr!("restore-plan", &bk.name, &set.join(", ")));
    if !restore_ud {
        ctx.info(tr!("restore-wipe-userdata"));
    }
    if !ctx.confirm_word(tr!("restore-confirm"), "RESTORE")? {
        return Err(crate::ui::Cancelled.into());
    }
    // GPT first (backup GPT, then primary, so one copy stays consistent if interrupted).
    let (ts, _) = bk.gpt.tail_range();
    s.write_verify(ctx, "gpt_backup", ts, Src::File(&bk.file("gpt_tail.img")))?;
    if full {
        s.write_verify(ctx, "EFI_part", 0, Src::File(&bk.file("EFI_part.img")))?;
    } else {
        s.write_verify(ctx, "gpt_primary", 0, Src::Bytes(&bk.primary_gpt()?))?;
    }
    for n in &set {
        let (start, _) = bk.part(n)?;
        s.write_verify(ctx, n, start, Src::File(&bk.file(&format!("{n}.img"))))?;
    }
    if full && bk.gpt.part("seccfg").is_some() {
        s.restore_seccfg(ctx, &bk.file("seccfg.img"))?;
    }
    if !restore_ud {
        let (start, _) = bk.part("userdata")?;
        s.write_verify(ctx, "userdata", start, Src::Zeros(64 * 2048))?;
    }
    s.reload_gpt()?;
    ctx.ok(tr!("restore-done"));
    Ok(())
}

// -------------------------------------------------- Device between steps ---

/// Connection kept between steps; steps that need it connect first if necessary.
#[derive(Default)]
pub struct Device {
    s: Option<Session>,
}

impl Device {
    pub fn connected(&self) -> bool {
        self.s.is_some()
    }

    /// Connect step: always reconnects (the previous DA session, if any, is dropped first).
    pub fn connect(&mut self, ctx: &Ctx) -> Result<&mut Session> {
        self.s = None;
        self.s = Some(connect(ctx)?);
        Ok(self.s.as_mut().unwrap())
    }

    /// Runs f on the connected device, connecting first if needed.
    /// On a device error the state is unknown, so the connection is dropped (the next step reconnects). A cancel
    /// keeps it only if no DA command was cut short.
    pub fn with<R>(&mut self, ctx: &Ctx, f: impl FnOnce(&mut Session) -> Result<R>) -> Result<R> {
        if self.s.is_none() {
            ctx.info(tr!("ui-auto-connect"));
            self.s = Some(connect(ctx)?);
        }
        let s = self.s.as_mut().unwrap();
        let r = f(s);
        if s.poisoned() || r.as_ref().is_err_and(|e| !e.is::<crate::ui::Cancelled>()) {
            self.s = None;
        }
        r
    }

    /// The connected session, if any (read-only; for matching backups without connecting).
    pub fn session(&self) -> Option<&Session> {
        self.s.as_ref()
    }

    /// Reboots and ends the connection.
    pub fn reboot(&mut self, ctx: &Ctx) {
        if let Some(s) = self.s.take() {
            s.reboot(ctx);
        }
    }

    /// GPT of the connected device (None if not connected).
    pub fn gpt(&self) -> Option<&Gpt> {
        self.s.as_ref().map(|s| &s.gpt)
    }
}

/// Backups selectable without a device: the connected device's if any, else all complete ones (asks if several).
pub fn choose_backup(ctx: &Ctx, dev: Option<&Session>, stock_only: bool) -> Result<Backup> {
    let mut v: Vec<Backup> = Backup::all()
        .into_iter()
        .rev()
        .filter(|b| b.complete() && (!stock_only || b.stock()) && dev.is_none_or(|s| s.may_own(b)))
        .collect();
    match v.len() {
        0 => bail!(tr!("ui-need-backup")),
        1 => Ok(v.remove(0)),
        _ => {
            let opts = v.iter().map(|b| b.summary()).collect();
            let i = ctx.choice(tr!("restore-pick"), opts)?.ok_or(crate::ui::Cancelled)?;
            Ok(v.remove(i))
        }
    }
}
