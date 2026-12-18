//! Build install images (never touches the device).
//!
//! Input: this device's stock backup + LineageOS GSI (+ Magisk APK). Output: output/lineageos-<ver>[-magisk]-<time>/
//!  - super.img : GSI system + stock vendor (fstab patched) + stock odm (+ npc_magisk for Magisk builds).
//!    GPT is changed to grow super if it doesn't fit in 2 GiB
//!  - boot.img  : stock boot with only the ramdisk first-stage fstab patched (kernel/resource/dtb unchanged).
//!    Magisk builds also get Magisk here (magisk.rs)
//!  - vbmeta.img: dm-verity off (flags=1), boot/dtbo hashes, signed with the local key
//!  - gpt/      : new primary/backup GPT, only when super grows

pub mod apps;
pub mod fstab;
pub mod github;
pub mod magisk;
pub mod microg;
pub mod modules;

use crate::device::{Backup, vendor_info};
use crate::download::Pinned;
use crate::format::{avb, bootimg, erofs, ext4, gpt, lp};
use crate::ui::Ctx;
use crate::{fmt, hash, paths, tr};
use anyhow::{Context, Result, bail};
use modules::Module;
use sha2::Digest;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// LineageOS GSI to install; only the latest one (update these values and RECIPE together).
/// LineageOS 24.0 (Android 17) arm64 A/B, **ext4** (the EROFS build is rejected: the stock kernel's EROFS support is
/// unknown and ext4 is what the GSI author recommends without it). No bundled su; one universal build (no separate
/// vanilla/GApps images since 2026-12-10). SHA-256 as published in the release's SHA256SUMS.txt and the GitHub asset
/// digest (both checked 2026-12-18); the file is xz-compressed and holds the raw system image.
///
/// **Whether Android 17 runs on this device is unproven** (only Android 15 was ever seen
/// booting, on a different tool). The build refuses to continue unless this GSI ships the stock vendor's SELinux
/// mapping and its VNDK apex, so an incompatible pairing fails before anything is written.
pub const GSI: Pinned = Pinned {
    name: "lineage-24.0-20261210-UNOFFICIAL-EXT4-arm64_buN4.img.xz",
    url: "https://github.com/eyzner/LineageOS-GSI/releases/download/lineage-24.0-20261210/lineage-24.0-20261210-UNOFFICIAL-EXT4-arm64_buN4.img.xz",
    sha256: "ba4dceea7c5275c2bb3769bb171f6c3a5df676f22de19a9c0a75bc14b168b02b",
};
pub const GSI_VERSION: &str = "24.0";
pub const GSI_DESC: &str = "LineageOS 24.0 (Android 17) arm64_buN4, ext4 (Aizner 2026-12-10)";

/// Build variant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    /// Magisk (root) + Zygisk, DenyList, prop hiding
    Magisk,
    /// Plain GSI (no root)
    Vanilla,
}

impl Variant {
    pub const ALL: [Variant; 2] = [Variant::Magisk, Variant::Vanilla];
    pub fn id(self) -> &'static str {
        match self {
            Variant::Magisk => "magisk",
            Variant::Vanilla => "vanilla",
        }
    }
}

/// Bump when the build method changes (so old results aren't reused).
/// 3: vbmeta sets FLAG_VERIFICATION_DISABLED | FLAG_HASHTREE_DISABLED; GKI 2.0 keeps stock vendor/vendor_boot/system_dlkm.
pub const RECIPE: &str = "3";

/// RECIPE plus a hash of the boot scripts embedded in the binary, so editing them without a
/// RECIPE bump still invalidates cached builds.
fn recipe() -> String {
    let h = magisk::embedded_sha256();
    format!("{RECIPE}-{}", &h[..12])
}
const GROUP: &str = "rockchip_dynamic_partitions";
const MIB: u64 = 1 << 20;

pub struct Build {
    pub dir: PathBuf,
    pub m: BTreeMap<String, String>,
}

impl Build {
    pub fn load(dir: &Path) -> Option<Build> {
        let m = fmt::kv_parse(&std::fs::read_to_string(dir.join("manifest.txt")).ok()?);
        (m.get("target").map(String::as_str) == Some("lineageos")).then(|| Build { dir: dir.to_path_buf(), m })
    }
    pub fn get(&self, k: &str) -> Result<&str> {
        self.m.get(k).map(String::as_str).with_context(|| format!("manifest has no {k}"))
    }
    pub fn num(&self, k: &str) -> Result<u64> {
        self.get(k)?.parse().with_context(|| format!("manifest {k} is not a number"))
    }
    pub fn name(&self) -> String {
        self.dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
    pub fn variant(&self) -> Variant {
        if self.m.get("variant").map(String::as_str) == Some("magisk") { Variant::Magisk } else { Variant::Vanilla }
    }
    /// "23.2" / "23.2 + Magisk 31.1"
    pub fn label(&self) -> String {
        let v = self.m.get("lineage").map(String::as_str).unwrap_or("?");
        match self.m.get("magisk_version") {
            Some(mv) if self.variant() == Variant::Magisk => format!("{v} + Magisk {mv}"),
            _ => v.to_string(),
        }
    }
}

/// LineageOS builds in output/ (oldest first).
pub fn all_builds() -> Vec<Build> {
    let mut v: Vec<Build> =
        std::fs::read_dir(&paths::get().output).map(|rd| rd.flatten().filter_map(|e| Build::load(&e.path())).collect()).unwrap_or_default();
    v.sort_by_key(|b| b.name());
    v
}

/// Latest result built from this backup, the latest GSI and the current recipe. variant None matches any;
/// with addons Some, Magisk builds must match that Magisk and modules (Addons::key).
pub fn cached(bk: &Backup, variant: Option<Variant>, addons: Option<&str>) -> Option<Build> {
    let super_sha = bk.sums.get("super.img")?;
    all_builds().into_iter().rev().find(|b| {
        b.m.get("recipe").is_some_and(|r| *r == recipe())
            && b.m.get("gsi_sha256").map(String::as_str) == Some(GSI.sha256)
            && variant.is_none_or(|v| v == b.variant())
            && (b.variant() == Variant::Vanilla || addons.is_none_or(|s| b.m.get("addons_sha256").map(String::as_str) == Some(s)))
            && b.m.get("backup").map(String::as_str) == Some(bk.name.as_str())
            && b.m.get("backup_super_sha256") == Some(super_sha)
            && b.dir.join("SHA256SUMS").is_file()
    })
}

fn align_mib(n: u64) -> u64 {
    n.div_ceil(MIB) * MIB
}

/// Logical partition name in the stock super: the plain `base`, else the A/B slot form `base_a`.
/// This device is A/B (slot A), so stock dynamic partitions are expected to be slot-suffixed.
fn slot_name(md: &lp::Metadata, base: &str) -> String {
    if md.part(base).is_some() { base.to_string() } else { format!("{base}_a") }
}

/// Copy r to w until EOF (progress: bytes written of total).
fn copy_progress(ctx: &Ctx, r: &mut dyn Read, w: &mut dyn Write, total: u64) -> Result<()> {
    let mut buf = vec![0u8; 4 << 20];
    let label = tr!("build-decompress");
    let mut out = 0u64;
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        w.write_all(&buf[..k])?;
        out += k as u64;
        ctx.progress(label, out, total);
        ctx.check()?;
    }
    w.flush()?;
    ctx.progress_clear();
    Ok(())
}

/// Extract the GSI into dst as the system image: `.img.xz` (one xz stream) or `.7z` (archive holding one .img).
fn unpack(ctx: &Ctx, src: &Path, dst: &Path) -> Result<()> {
    let name = src.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".xz") {
        return unpack_xz(ctx, src, dst);
    }
    if name.ends_with(".img") {
        // Already a raw image: copy it in (keeps the rest of the pipeline identical).
        let total = std::fs::metadata(src)?.len();
        let mut w = std::io::BufWriter::new(File::create(dst)?);
        copy_progress(ctx, &mut File::open(src)?, &mut w, total)?;
        return Ok(());
    }
    unpack_7z(ctx, src, dst)
}

/// xz-compressed single image (the LineageOS 24 GSI format).
fn unpack_xz(ctx: &Ctx, src: &Path, dst: &Path) -> Result<()> {
    let total = lzma_rust2::xz_uncompressed_size(std::io::BufReader::new(File::open(src)?)).unwrap_or(0);
    let mut r = lzma_rust2::XzReader::new(std::io::BufReader::new(File::open(src)?), true);
    let mut w = std::io::BufWriter::new(File::create(dst)?);
    copy_progress(ctx, &mut r, &mut w, total)?;
    drop(w);
    let got = std::fs::metadata(dst)?.len();
    if total > 0 && got != total {
        bail!("xz: extracted size mismatch ({got} of {total} bytes)");
    }
    Ok(())
}

fn unpack_7z(ctx: &Ctx, src: &Path, dst: &Path) -> Result<()> {
    let mut w = std::io::BufWriter::new(File::create(dst)?);
    let mut ar =
        sevenz_rust2::ArchiveReader::new(std::io::BufReader::new(File::open(src)?), sevenz_rust2::Password::empty()).context("7z")?;
    let imgs: Vec<_> = ar.archive().files.iter().filter(|e| e.has_stream && e.name.to_ascii_lowercase().ends_with(".img")).collect();
    if imgs.len() != 1 || ar.archive().files.iter().filter(|e| e.has_stream).count() != 1 {
        bail!("the GSI archive must contain exactly one .img file");
    }
    let total = imgs[0].size;
    let mut err: Option<anyhow::Error> = None;
    let res = ar.for_each_entries(|e, r| {
        if !e.has_stream {
            return Ok(true);
        }
        match copy_progress(ctx, r, &mut w, total) {
            Ok(()) => Ok(true),
            Err(x) => {
                err = Some(x);
                Err(sevenz_rust2::Error::Other("stopped".into()))
            }
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    res.context("7z")?; // includes CRC check
    drop(w);
    if std::fs::metadata(dst)?.len() != total {
        bail!("7z: extracted size mismatch");
    }
    Ok(())
}

/// Optional extras for the Magisk build (chosen by the user at build time).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extra {
    /// Module npc-microg (latest microG, microg.rs)
    Microg,
    /// App Shizuku Next (latest, apps.rs)
    Shizuku,
    /// App: this repository's LED control app (apps.rs, local APK)
    Led,
}

impl Extra {
    pub const ALL: [Extra; 3] = [Extra::Microg, Extra::Shizuku, Extra::Led];
    /// Module or app id (name used in the manifest's modules= / apps=)
    pub fn id(self) -> &'static str {
        match self {
            Extra::Microg => microg::ID,
            Extra::Shizuku => apps::SHIZUKU_ID,
            Extra::Led => apps::LED_ID,
        }
    }
    pub fn is_app(self) -> bool {
        matches!(self, Extra::Shizuku | Extra::Led)
    }
    /// i18n key of the name on the selection screen
    pub fn label(self) -> &'static str {
        match self {
            Extra::Microg => "los-extra-microg",
            Extra::Shizuku => "los-extra-shizuku",
            Extra::Led => "los-extra-led",
        }
    }
    /// Selection from the last Magisk build (on for items without a record or when there is no build).
    /// The LED app is only ever on by default when its APK is actually there to include.
    pub fn last_selection() -> Vec<bool> {
        let last = all_builds().into_iter().rev().find(|b| b.variant() == Variant::Magisk);
        Extra::ALL
            .iter()
            .map(|e| {
                if *e == Extra::Led && apps::led_apk_path(&paths::get().downloads).is_none() {
                    return false;
                }
                let field = if e.is_app() { "apps" } else { "modules" };
                last.as_ref().and_then(|b| b.m.get(field)).is_none_or(|v| v.split_whitespace().any(|x| x == e.id()))
            })
            .collect()
    }
}

/// Contents of the Magisk build: Magisk APK + chosen modules and apps.
pub struct Addons {
    pub magisk: PathBuf,
    pub modules: Vec<Module>,
    pub apps: Vec<apps::App>,
}

impl Addons {
    /// Cache key: SHA-256 of the Magisk APK, module zips and app APKs (rebuild on any change in selection or content).
    pub fn key(&self) -> Result<String> {
        let mut h = sha2::Sha256::new();
        h.update(hash::sha256_file(&self.magisk, &mut |_| Ok(()))?.as_bytes());
        for m in &self.modules {
            h.update(format!("\n{} {}", m.id, hash::sha256(&m.zip)).as_bytes());
        }
        for a in &self.apps {
            h.update(format!("\napp {} {} {}", a.id, hash::sha256_file(&a.apk, &mut |_| Ok(()))?, a.conf()).as_bytes());
        }
        Ok(hash::hex(&h.finalize()))
    }
}

/// addons: Magisk APK + modules when Variant::Magisk.
pub fn build(ctx: &Ctx, bk: &Backup, variant: Variant, gsi_file: &Path, addons: Option<&Addons>) -> Result<Build> {
    let mg = match (variant, addons) {
        (Variant::Magisk, Some(a)) => Some((magisk::Magisk::load(std::fs::read(&a.magisk)?)?, a)),
        (Variant::Magisk, None) => bail!("Magisk APK is required"),
        (Variant::Vanilla, _) => None,
    };
    let p = paths::get();
    let stamp = fmt::stamp();
    let work = p.work.join("lineageos");
    let out = p.output.join(match variant {
        Variant::Magisk => format!("lineageos-{GSI_VERSION}-magisk-{stamp}"),
        Variant::Vanilla => format!("lineageos-{GSI_VERSION}-{stamp}"),
    });
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&out)?;
    // On failure, remove the partial result
    struct Guard(PathBuf, PathBuf, bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.2 {
                let _ = std::fs::remove_dir_all(&self.0);
            }
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let mut guard = Guard(out.clone(), work.clone(), false);

    // ------------------------------------------------- stock backup ---
    ctx.head(tr!("build-check-backup"));
    let boot_name = bk.slot("boot");
    let init_boot_name = bk.gpt.part(&bk.slot("init_boot")).map(|_| bk.slot("init_boot"));
    let vendor_boot_name = bk.gpt.part(&bk.slot("vendor_boot")).map(|_| bk.slot("vendor_boot"));
    let vbmeta_name = bk.slot("vbmeta");
    let mut verify_list = vec![
        "super.img".to_string(),
        format!("{boot_name}.img"),
        format!("{vbmeta_name}.img"),
        "EFI_part.img".into(),
        "gpt_tail.img".into(),
    ];
    if let Some(n) = &init_boot_name {
        verify_list.push(format!("{n}.img"));
    }
    if let Some(n) = &vendor_boot_name {
        verify_list.push(format!("{n}.img"));
    }
    let verify_refs: Vec<&str> = verify_list.iter().map(String::as_str).collect();
    bk.verify(ctx, &verify_refs)?;
    let stock_super = bk.file("super.img");
    if !bk.stock() {
        bail!(tr!("build-not-stock"));
    }
    // The device's own super size is the baseline for growth (it is read per device, never hardcoded).
    let stock_super_size = bk.part("super")?.1 * 512;
    let md = lp::Metadata::read(&mut File::open(&stock_super)?)?;
    let vi = vendor_info(&stock_super, &work)?;
    if vi.sepolicy.is_empty() {
        bail!(tr!("build-no-sepolicy"));
    }
    ctx.ok(tr!("build-vendor", &vi.device, &vi.build, &vi.sepolicy));
    // Logical partition names may carry an A/B slot suffix (system_a); resolve against the stock metadata.
    let sys_name = slot_name(&md, "system");
    let ven_name = slot_name(&md, "vendor");
    let group = md.part(&sys_name).and_then(|p| md.groups.get(p.group)).map(|g| g.0.clone()).unwrap_or_else(|| GROUP.to_string());
    let ven = work.join("vendor.img");
    let mut extra_parts: Vec<(&str, String, PathBuf)> = Vec::new();
    for base in ["odm", "odm_dlkm", "vendor_dlkm", "system_dlkm"] {
        let nm = slot_name(&md, base);
        if md.part(&nm).is_some() {
            extra_parts.push((base, nm, work.join(format!("{base}.img"))));
        }
    }
    let mut keep: Vec<&str> = vec!["system", "vendor"];
    for (base, _, _) in &extra_parts {
        keep.push(base);
    }
    let mut to_extract: Vec<(&str, &Path)> = vec![(&ven_name, &ven)];
    for (_, nm, dest) in &extra_parts {
        to_extract.push((nm, dest));
    }
    for (name, dest) in to_extract {
        let part = md.part(name).with_context(|| tr!("build-missing-part", name))?;
        let label = tr!("build-extract", name);
        lp::extract(&stock_super, part, dest, &mut |d, t| {
            ctx.progress(&label, d, t);
            ctx.check()
        })?;
    }
    ctx.progress_clear();

    // ------------------------------------------------------------ GSI ---
    ctx.head(tr!("build-gsi", GSI_VERSION));
    let sys = work.join("system.img");
    unpack(ctx, gsi_file, &sys)?;
    let sys_size = std::fs::metadata(&sys)?.len();
    {
        let mut magic = [0u8; 4];
        File::open(&sys)?.read_exact(&mut magic)?;
        if magic == [0x3a, 0xff, 0x26, 0xed] {
            bail!("the GSI is an Android sparse image (not supported)");
        }
    }
    let mut fs = ext4::Ext4::open(File::open(&sys)?).context(tr!("build-gsi-not-ext4"))?;
    let props = fs.read_file("/system/build.prop").unwrap_or_default();
    let release = ext4::prop(&props, "ro.system.build.version.release").unwrap_or_else(|| "?".into());
    let spl = ext4::prop(&props, "ro.build.version.security_patch").unwrap_or_else(|| "?".into());
    // The GSI must support this vendor's SELinux version or init can't build the policy (falls back to fastboot)
    if !fs.exists(&format!("/system/etc/selinux/mapping/{}.cil", vi.sepolicy))? {
        let have = fs.list_path("/system/etc/selinux/mapping").unwrap_or_default();
        let have: Vec<&str> = have.iter().filter_map(|n| n.strip_suffix(".cil")).filter(|n| !n.contains("compat")).collect();
        bail!(tr!("build-gsi-no-mapping", &release, &vi.sepolicy, &have.join(" ")));
    }
    // Pre-Android 15 vendors (30.0..34.0) also need the matching VNDK apex; Android 15+ (YYYYMM like 202404) dropped VNDK.
    if vi.sepolicy.contains('.') {
        let vndk = vi.sepolicy.split('.').next().unwrap_or_default();
        let apex = format!("com.android.vndk.v{vndk}.apex");
        if !fs.exists(&format!("/system/system_ext/apex/{apex}"))? && !fs.exists(&format!("/system/apex/{apex}"))? {
            bail!(tr!("build-gsi-no-vndk", &release, vndk));
        }
    }
    drop(fs);
    if sys_size % 4096 != 0 {
        bail!("GSI size is not a multiple of 4096");
    }
    ctx.ok(tr!("build-gsi-ok", &release, &spl, &fmt::bytes(sys_size)));

    let gki2 = init_boot_name.is_some() && vendor_boot_name.is_some();
    // --------------------------------------------------- vendor fstab ---
    // Legacy v0-v2 devices need fstab patched inside vendor; GKI 2.0 devices use vbmeta verification-disabled and
    // keep stock EROFS vendor/vendor_boot untouched (ref: naver-connect-tool).
    let vendor_fstab = if gki2 {
        String::new()
    } else {
        ctx.head(tr!("build-vendor-fstab"));
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&ven)?;
        enum Fs {
            Ext4(ext4::Ext4<File>),
            Erofs(erofs::Erofs),
        }
        impl Fs {
            fn list(&mut self, p: &str) -> Result<Vec<String>> {
                match self {
                    Fs::Ext4(x) => x.list_path(p),
                    Fs::Erofs(x) => x.list_path(p),
                }
            }
            fn read(&mut self, p: &str) -> Result<Vec<u8>> {
                match self {
                    Fs::Ext4(x) => x.read_file(p),
                    Fs::Erofs(x) => x.read_file(p),
                }
            }
            fn overwrite(&mut self, p: &str, d: &[u8]) -> Result<()> {
                match self {
                    Fs::Ext4(x) => x.overwrite_same_size(p, d),
                    Fs::Erofs(x) => x.overwrite_same_size(p, d),
                }
            }
        }
        let mut vfs = match ext4::Ext4::open(f) {
            Ok(x) => Fs::Ext4(x),
            Err(_) => Fs::Erofs(erofs::Erofs::open(std::fs::OpenOptions::new().read(true).write(true).open(&ven)?)?),
        };
        // The mount fstab is the one that mounts /data; MTK vendors also ship e.g. fstab.enableswap, which sorts first.
        let mut found = None;
        for n in vfs.list("/etc")?.into_iter().filter(|n| n.starts_with("fstab.")) {
            let data = vfs.read(&format!("/etc/{n}"))?;
            let mounts_data = String::from_utf8_lossy(&data).lines().any(|l| l.split_whitespace().nth(1) == Some("/data"));
            if mounts_data {
                found = Some((n, data));
                break;
            }
        }
        let (name, stock_fstab) = found.with_context(|| tr!("build-no-fstab"))?;
        let path = format!("/etc/{name}");
        let (new, notes) = fstab::patch(&String::from_utf8_lossy(&stock_fstab), &keep)?;
        for n in &notes {
            ctx.detail(n);
        }
        let padded = fstab::pad_to(&new, stock_fstab.len())?;
        vfs.overwrite(&path, &padded)?;
        if vfs.read(&path)? != padded {
            bail!("vendor fstab verification failed");
        }
        std::fs::write(out.join(&name), &new)?;
        ctx.ok(tr!("build-vendor-fstab-ok", &notes.len().to_string()));
        name
    };

    // ----------------------------------------- boot / init_boot / vendor_boot ---
    let mut vb_replacements: Vec<(&str, Vec<u8>)> = Vec::new();
    if let Some(ib_name) = init_boot_name.as_ref().filter(|_| gki2) {
        if let Some(m) = mg.as_ref().map(|x| &x.0) {
            ctx.head(tr!("build-boot"));
            ctx.info(tr!("build-magisk", &m.version));
            let stock_ib = bootimg::BootImage::parse(&std::fs::read(bk.file(&format!("{ib_name}.img")))?)?;
            let orig_sha1 = hash::hex(&sha1::Sha1::digest(stock_ib.to_bytes()));
            let (raw_rd, kind) = bootimg::decompress_ramdisk(&stock_ib.ramdisk)?;
            let entries = bootimg::cpio_parse(&raw_rd)?;
            let patched = m.patch_ramdisk(&entries, &orig_sha1)?;
            let mut ib = stock_ib.clone();
            ib.ramdisk = bootimg::compress_ramdisk(&bootimg::cpio_build(&patched), kind);
            ctx.detail(tr!("build-magisk-ramdisk", &fmt::bytes(stock_ib.ramdisk.len() as u64), &fmt::bytes(ib.ramdisk.len() as u64)));
            let ib_bytes = ib.to_bytes();
            let chk_ib = bootimg::BootImage::parse(&ib_bytes)?;
            if !bootimg::ramdisk_file(&chk_ib, ".backup/.magisk").is_ok_and(|c| c.starts_with(b"KEEPVERITY=")) {
                bail!("init_boot Magisk verification failed");
            }
            let (_, ib_sectors) = bk.part(ib_name)?;
            if ib_bytes.len() as u64 > ib_sectors * 512 {
                bail!(tr!("build-boot-too-big", &fmt::bytes(ib_bytes.len() as u64), &fmt::bytes(ib_sectors * 512)));
            }
            std::fs::write(out.join("init_boot.img"), &ib_bytes)?;
            vb_replacements.push(("init_boot", ib_bytes));
            ctx.ok(tr!("build-boot-ok"));
        }
    } else {
        ctx.head(tr!("build-boot"));
        let stock_boot = bootimg::BootImage::parse(&std::fs::read(bk.file(&format!("{boot_name}.img")))?)?;
        // First-stage fstab in the boot ramdisk; usually the same SoC name, possibly under first_stage_ramdisk/.
        let rd_fstab_name = [vendor_fstab.clone(), format!("first_stage_ramdisk/{vendor_fstab}")]
            .into_iter()
            .find(|n| bootimg::ramdisk_file(&stock_boot, n).is_ok())
            .with_context(|| tr!("build-no-fstab"))?;
        let rd_fstab = bootimg::ramdisk_file(&stock_boot, &rd_fstab_name)?;
        let (rd_new, _) = fstab::patch(&String::from_utf8_lossy(&rd_fstab), &keep)?;
        let boot = bootimg::replace_ramdisk_file(&stock_boot, &rd_fstab_name, rd_new.as_bytes())?;
        let boot = match mg.as_ref().map(|x| &x.0) {
            None => boot,
            Some(m) => {
                ctx.info(tr!("build-magisk", &m.version));
                // SHA-1 in .backup/.magisk = boot.img before Magisk (same meaning as magiskboot's sha1)
                let orig_sha1 = hash::hex(&sha1::Sha1::digest(boot.to_bytes()));
                let (raw_rd, kind) = bootimg::decompress_ramdisk(&boot.ramdisk)?;
                let entries = bootimg::cpio_parse(&raw_rd)?;
                let patched = m.patch_ramdisk(&entries, &orig_sha1)?;
                let mut b = boot.clone();
                b.ramdisk = bootimg::compress_ramdisk(&bootimg::cpio_build(&patched), kind);
                ctx.detail(tr!("build-magisk-ramdisk", &fmt::bytes(boot.ramdisk.len() as u64), &fmt::bytes(b.ramdisk.len() as u64)));
                b
            }
        };
        let boot_bytes = boot.to_bytes();
        let chk = bootimg::BootImage::parse(&boot_bytes)?;
        if chk.kernel != stock_boot.kernel
            || chk.second != stock_boot.second
            || chk.dtb != stock_boot.dtb
            || chk.recovery_dtbo != stock_boot.recovery_dtbo
        {
            bail!("boot.img repack changed kernel/second/dtb");
        }
        if bootimg::ramdisk_file(&chk, &rd_fstab_name)? != rd_new.as_bytes() {
            bail!("boot.img ramdisk fstab verification failed");
        }
        if mg.is_some() && !bootimg::ramdisk_file(&chk, ".backup/.magisk").is_ok_and(|c| c.starts_with(b"KEEPVERITY=")) {
            bail!("boot.img Magisk verification failed");
        }
        let (_, boot_sectors) = bk.part(&boot_name)?;
        if boot_bytes.len() as u64 > boot_sectors * 512 {
            bail!(tr!("build-boot-too-big", &fmt::bytes(boot_bytes.len() as u64), &fmt::bytes(boot_sectors * 512)));
        }
        std::fs::write(out.join("boot.img"), &boot_bytes)?;
        vb_replacements.push(("boot", boot_bytes));
        ctx.ok(tr!("build-boot-ok"));
    }

    // ------------------------------------------------------ vbmeta ---
    ctx.head(tr!("build-vbmeta"));
    let key_path = p.output.join("avb-key.pem");
    let (key, created) = avb::load_or_create_key(&key_path)?;
    if created {
        ctx.info(tr!("build-key-created", &p.rel(&key_path)));
    }
    // Carry every stock descriptor over unchanged (lk, tee, modem, chained vbmeta_* …: the MTK bootloader may look
    // any of them up) and replace only the rebuilt partition hash descriptors.
    let stock_vb = avb::parse(&std::fs::read(bk.file(&format!("{vbmeta_name}.img")))?)?;
    let mut descs: Vec<Vec<u8>> = Vec::with_capacity(stock_vb.descriptors.len() + vb_replacements.len());
    let mut done_parts = Vec::new();
    for d in &stock_vb.descriptors {
        if let Some((_, bytes)) = d.partition.as_deref().and_then(|p| vb_replacements.iter().find(|(n, _)| *n == p)) {
            let pname = d.partition.as_deref().unwrap();
            if !done_parts.contains(&pname) {
                descs.push(avb::HashDesc::new(pname, bytes).encode());
                done_parts.push(pname);
            }
        } else {
            descs.push(d.raw.clone());
        }
    }
    for (pname, bytes) in &vb_replacements {
        if !done_parts.contains(pname) {
            descs.push(avb::HashDesc::new(pname, bytes).encode());
        }
    }
    let mut vb = avb::make_vbmeta_raw(
        &key,
        &descs,
        stock_vb.flags | avb::FLAG_HASHTREE_DISABLED | avb::FLAG_VERIFICATION_DISABLED,
        stock_vb.rollback_index,
        4096,
    )?;
    avb::verify(&vb, &key)?;
    let (_, vb_sectors) = bk.part(&vbmeta_name)?;
    vb.resize((vb_sectors * 512) as usize, 0);
    std::fs::write(out.join("vbmeta.img"), &vb)?;
    ctx.ok(tr!("build-vbmeta-ok"));

    // ------------------------------------------------------ layout ---
    ctx.head(tr!("build-layout"));
    let payload = work.join("npc_magisk.img");
    let mut images: Vec<(&str, &Path)> = vec![(sys_name.as_str(), &sys), (ven_name.as_str(), &ven)];
    for (_, nm, dest) in &extra_parts {
        images.push((nm.as_str(), dest.as_path()));
    }
    if let Some((m, a)) = &mg {
        std::fs::write(&payload, m.payload(&a.modules, &a.apps)?)?;
        images.push((magisk::PART, &payload));
    }
    let sizes: Vec<(&str, u64)> = images.iter().map(|(n, p)| Ok((*n, std::fs::metadata(p)?.len()))).collect::<Result<_>>()?;
    let need: u64 = sizes.iter().map(|s| align_mib(s.1)).sum();
    let super_size = if need + 4 * MIB <= stock_super_size {
        stock_super_size
    } else {
        // Round up to 256 MiB (+64 MiB headroom)
        (need + 68 * MIB).div_ceil(256 * MIB) * 256 * MIB
    };
    let layout = lp::plan(super_size, &group, super_size - 4 * MIB, &sizes)?;
    let (super_start, _) = bk.part("super")?;
    let gpt_changed = super_size != stock_super_size;
    let parts = if gpt_changed {
        ctx.warn(tr!("build-super-grows", &fmt::bytes(super_size), &fmt::bytes(super_size - stock_super_size)));
        let tail = std::fs::read(bk.file("gpt_tail.img"))?;
        let (prim, back, parts) = bk.gpt.resized(&tail, "super", super_size / 512)?;
        gpt::Gpt::parse(&prim)?.same_family(&bk.gpt)?;
        std::fs::create_dir_all(out.join("gpt"))?;
        std::fs::write(out.join("gpt/primary.img"), prim)?;
        std::fs::write(out.join("gpt/backup.img"), back)?;
        parts
    } else {
        bk.gpt.parts.clone()
    };
    std::fs::write(out.join("partitions.tsv"), gpt::tsv(&parts))?;
    let new_super = parts.iter().find(|p| p.name == "super").context("no super")?;
    if new_super.start != super_start || new_super.count * 512 != super_size {
        bail!("super moved unexpectedly");
    }
    ctx.ok(tr!("build-layout-ok", &fmt::bytes(need), &fmt::bytes(super_size)));

    // ------------------------------------------------------- super ---
    ctx.head(tr!("build-super"));
    let paths_: Vec<&Path> = images.iter().map(|i| i.1).collect();
    let label = tr!("build-super-write");
    let sums = layout.write(&out.join("super.img"), &paths_, &mut |d, t| {
        ctx.progress(label, d, t);
        ctx.check()
    })?;
    ctx.progress_clear();
    // Verify: re-read the resulting metadata and compare each partition's hash with the source
    let md2 = lp::Metadata::read(&mut File::open(out.join("super.img"))?)?;
    for ((name, _), want) in images.iter().zip(&sums) {
        let part = md2.part(name).with_context(|| format!("{name} missing in the result"))?;
        let label = tr!("build-verify", name);
        let got = lp::hash_part(&out.join("super.img"), part, &mut |d, t| {
            ctx.progress(&label, d, t);
            ctx.check()
        })?;
        if &got != want {
            bail!("{name} differs after writing super.img");
        }
    }
    ctx.progress_clear();
    std::fs::write(out.join("lpdump.txt"), md2.dump())?;
    ctx.ok(tr!("build-super-ok"));

    // ---------------------------------------------------- manifest ---
    let userdata = parts.iter().find(|p| p.name == "userdata").context("no userdata")?;
    let mut m: Vec<(&str, String)> = vec![
        ("target", "lineageos".into()),
        ("recipe", recipe()),
        ("desc", GSI_DESC.into()),
        ("lineage", GSI_VERSION.into()),
        ("variant", variant.id().into()),
        ("built", stamp),
        ("gsi_name", GSI.name.into()),
        ("gsi_sha256", GSI.sha256.into()),
        ("gsi_android", release),
        ("gsi_security_patch", spl),
        ("backup", bk.name.clone()),
        ("backup_super_sha256", bk.sums["super.img"].clone()),
        ("stock_build", vi.build),
        ("super_start", super_start.to_string()),
        ("super_sectors", (super_size / 512).to_string()),
        ("gpt_changed", (gpt_changed as u8).to_string()),
        ("userdata_start", userdata.start.to_string()),
        ("userdata_sectors", userdata.count.to_string()),
    ];
    if let Some((mg, a)) = &mg {
        m.push(("magisk_version", mg.version.clone()));
        m.push(("magisk_sha256", mg.sha256.clone()));
        m.push(("modules", a.modules.iter().map(|x| x.id).collect::<Vec<_>>().join(" ")));
        m.push(("apps", a.apps.iter().map(|x| x.id).collect::<Vec<_>>().join(" ")));
        m.push(("app_files", a.apps.iter().map(|x| x.file_name()).collect::<Vec<_>>().join(" ")));
        m.push(("addons_sha256", a.key()?));
    }
    std::fs::write(out.join("manifest.txt"), fmt::kv_write(&m))?;
    let mut all = BTreeMap::new();
    // For devices that already have Magisk: Magisk app -> Modules -> Install from storage
    if let Some((_, a)) = &mg
        && !a.modules.is_empty()
    {
        std::fs::create_dir_all(out.join("modules"))?;
        for md in &a.modules {
            let rel = format!("modules/{}.zip", md.id);
            let zip = md.installable_zip()?;
            std::fs::write(out.join(&rel), &zip)?;
            all.insert(rel, hash::sha256(&zip));
        }
        ctx.info(tr!("build-modules-zip", &p.rel(&out.join("modules"))));
    }
    for rel in [
        "super.img",
        "boot.img",
        "init_boot.img",
        "vendor_boot.img",
        "vbmeta.img",
        "partitions.tsv",
        "manifest.txt",
        &vendor_fstab,
        "lpdump.txt",
        "gpt/primary.img",
        "gpt/backup.img",
    ] {
        let f = out.join(rel);
        if f.is_file() {
            all.insert(rel.to_string(), hash::sha256_file(&f, &mut |_| Ok(()))?);
        }
    }
    hash::write_sums(&out.join("SHA256SUMS"), &all)?;
    guard.2 = true;
    drop(guard);
    ctx.ok(tr!("build-done", &p.rel(&out)));
    // Delete older builds from the same backup (2.5+ GiB each)
    for old in all_builds() {
        if old.dir != out && old.m.get("backup").map(String::as_str) == Some(bk.name.as_str()) {
            let _ = std::fs::remove_dir_all(&old.dir);
            ctx.info(tr!("build-removed-old", &old.name()));
        }
    }
    Build::load(&out).context("manifest unreadable")
}
