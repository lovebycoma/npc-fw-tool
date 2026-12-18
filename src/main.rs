//! Naver Pay Connect (Npay_connect, MT6768) LineageOS installer (TUI).
//! Steps: prepare → connect → backup → build → install; each runs alone or in order via [Next].
//! Builds the latest LineageOS GSI as a Magisk (root + hiding) or vanilla variant.
//! Tools: stock restore, boot diagnostics.

use anyhow::{Context, Result, bail};
use npc_connect::build::{self, Extra, Variant, apps, magisk, microg};
use npc_connect::device::diag;
use npc_connect::device::{self, Backup, Device, Session, Src};
use npc_connect::format::gpt;
use npc_connect::ui::{self, App, Cancelled, Ctx, Step};
use npc_connect::{download, fmt, hash, host, paths, pins, tr};

/// Results passed between steps.
#[derive(Default)]
struct State {
    dev: Device,
    backup: Option<Backup>,
    build: Option<build::Build>,
}

fn main() -> std::process::ExitCode {
    if npc_connect::terminal::ensure() {
        return std::process::ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            npc_connect::terminal::pause_on_error();
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    ui::run(
        App {
            id: "lineageos",
            title: "app-lineageos-title",
            steps: vec![
                Step { title: "step-prepare", desc: "los-prepare-desc", run: prepare },
                Step { title: "step-connect", desc: "step-connect-desc", run: connect },
                Step { title: "step-backup", desc: "step-backup-desc", run: backup },
                Step { title: "step-unlock", desc: "step-unlock-desc", run: unlock_step },
                Step { title: "step-build", desc: "los-build-desc", run: build_step },
                Step { title: "step-install", desc: "los-install-desc", run: install },
            ],
            tools: vec![
                Step { title: "menu-restore", desc: "menu-restore-desc", run: restore },
                Step { title: "los-menu-diag", desc: "los-menu-diag-desc", run: diag_step },
            ],
            status,
        },
        State::default(),
    )
}

fn status(st: &State) -> Vec<String> {
    let p = paths::get();
    let mut v = vec![tr!("status-os", host::os_name(), &p.root.display().to_string())];
    if let Some(free) = host::free_space(&p.root) {
        v.push(tr!("status-free", &fmt::bytes(free)));
    }
    let bks: Vec<Backup> = Backup::all().into_iter().filter(|b| b.complete()).collect();
    match bks.last() {
        Some(b) => v.push(tr!("status-backups", &bks.len().to_string(), &b.summary())),
        None => v.push(tr!("status-no-backup").into()),
    }
    let gsi = download::cached(&build::GSI, &p.downloads).is_some();
    v.push(if gsi { tr!("los-status-gsi-yes", build::GSI_VERSION) } else { tr!("los-status-gsi-no", build::GSI_VERSION) });
    if let Some(b) = build::all_builds().last() {
        v.push(tr!("los-status-build", &b.name()));
    }
    v.push(if st.dev.connected() { tr!("status-connected").into() } else { tr!("status-not-connected").into() });
    v
}

/// 1. Prepare: folders, free space, Download Agent + payload download (the GSI is fetched by the build step).
fn prepare(ctx: &Ctx, _st: &mut State) -> Result<Vec<String>> {
    let p = paths::get();
    p.ensure()?;
    if let Some(free) = host::free_space(&p.root) {
        ctx.info(tr!("status-free", &fmt::bytes(free)));
        // Before connecting, the eMMC size is unknown; the backup step checks against the real partition sizes.
        if free < 40 << 30 {
            ctx.warn(tr!("space-low", &fmt::bytes(free)));
        }
    }
    ctx.head(tr!("prepare-downloads"));
    // The DA itself loads without the BootROM exploit payload (the device is insecure). The payload is still fetched:
    // when the device is in BootROM (DRAM down), bringing up the stage-2 DA needs the EMI/DRAM settings, which have to
    // come from the preloader image — reachable through this payload. The unlock step fetches its DA extension lazily.
    download::fetch(ctx, &pins::PAYLOAD, &p.downloads)?;
    download::fetch(ctx, &pins::DA, &p.downloads)?;
    Ok(vec![tr!("prepare-done").into()])
}

/// 4. Unlock the bootloader (writes one sector of seccfg; fenced). Required before install.
fn unlock_step(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    st.dev.with(ctx, |s| device::unlock::run(ctx, s))
}

/// 2. Connect the device.
fn connect(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    let s = st.dev.connect(ctx)?;
    let (complete, _) = device::backups_for(s);
    match complete {
        Some(b) => ctx.ok(tr!("backup-found", &b.summary())),
        None => ctx.info(tr!("connect-no-backup")),
    }
    Ok(vec![tr!("usb-ready").into()])
}

/// 3. Backup (reuses an existing backup of this device).
fn backup(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    let b = st.dev.with(ctx, |s| device::ensure_backup(ctx, s))?;
    let sum = b.summary();
    st.backup = Some(b);
    Ok(vec![sum])
}

/// Step 4, build (no device needed): pick a variant, download the latest GSI (+ Magisk) and build.
/// Skips download and build if a result for the same backup, GSI, Magisk and variant exists.
fn build_step(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    let bk = match &st.backup {
        Some(b) => b.clone(),
        None => device::choose_backup(ctx, st.dev.session(), true)?,
    };
    if !bk.stock() {
        bail!(tr!("build-not-stock"));
    }
    // Default: last built variant, else Magisk.
    let last = st.build.as_ref().map(|b| b.variant()).or_else(|| build::all_builds().last().map(|b| b.variant()));
    let cur = Variant::ALL.iter().position(|v| Some(*v) == last).unwrap_or(0);
    let opts = vec![tr!("los-variant-magisk", build::GSI_VERSION), tr!("los-variant-vanilla", build::GSI_VERSION)];
    let variant = Variant::ALL[ctx.choice_default(tr!("los-variant-ask"), opts, cur)?.ok_or(Cancelled)?];
    // Magisk variant: pick extras (vanilla has no boot scripts, so nothing to pick).
    let extras = match variant {
        Variant::Magisk => Some(choose_extras(ctx)?),
        Variant::Vanilla => None,
    };
    let dl = &paths::get().downloads;
    ctx.head(tr!("build-download"));
    // Magisk, microG and Shizuku Next are always latest (a new release triggers a rebuild).
    let addons = match &extras {
        Some(x) => Some(addons(ctx, dl, x)?),
        None => None,
    };
    let key = addons.as_ref().map(build::Addons::key).transpose()?;
    let b = match build::cached(&bk, Some(variant), key.as_deref()) {
        Some(b) => {
            ctx.ok(tr!("build-cached", &b.name()));
            b
        }
        None => {
            let gsi = download::fetch(ctx, &build::GSI, dl)?;
            build::build(ctx, &bk, variant, &gsi, addons.as_ref())?
        }
    };
    let name = b.name();
    st.backup = Some(bk);
    st.build = Some(b);
    Ok(vec![name])
}

/// Picks Magisk extras; defaults to the previous Magisk build's picks (all on first run).
fn choose_extras(ctx: &Ctx) -> Result<Vec<Extra>> {
    let opts = Extra::ALL.iter().map(|e| npc_connect::i18n::get(e.label()).to_string()).collect();
    let sel = ctx.choose_many(tr!("los-extras-ask"), opts, Extra::last_selection())?.ok_or(Cancelled)?;
    Ok(Extra::ALL.iter().zip(sel).filter(|x| x.1).map(|x| *x.0).collect())
}

/// Magisk build contents: latest Magisk + picked extras (latest microG, speaker noise fix, black-screen backlight, latest Shizuku Next).
fn addons(ctx: &Ctx, dl: &std::path::Path, extras: &[Extra]) -> Result<build::Addons> {
    let magisk = magisk::resolve(ctx, dl)?.path;
    let (mut mods, mut app_list) = (Vec::new(), Vec::new());
    for e in extras {
        match e {
            Extra::Microg => mods.push(microg::module(ctx, dl)?),
            Extra::Shizuku => app_list.push(apps::shizuku(ctx, dl)?),
            Extra::Led => app_list.push(apps::led(ctx, dl)?),
        }
    }
    Ok(build::Addons { magisk, modules: mods, apps: app_list })
}

/// 5. Install.
fn install(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    let State { dev, backup, build, .. } = st;
    let (label, variant) = dev.with(ctx, |s| {
        let bk = match backup.as_ref().filter(|b| s.owns(b).is_ok()) {
            Some(b) => b.clone(),
            None => device::backups_for(s).0.context(tr!("ui-need-backup"))?,
        };
        let b = match build.as_ref().filter(|b| b.get("backup").ok() == Some(bk.name.as_str())) {
            Some(b) => build::Build::load(&b.dir).context("build disappeared")?,
            None => build::cached(&bk, None, None).context(tr!("ui-need-build"))?,
        };
        flash(ctx, s, &bk, &b)?;
        Ok((b.label(), b.variant()))
    })?;
    dev.reboot(ctx);
    ctx.info(tr!("los-first-boot"));
    if variant == Variant::Magisk {
        ctx.info(tr!("los-first-boot-magisk"));
    }
    Ok(vec![tr!("los-installed", &label)])
}

/// Resolves a partition in the build's GPT: the plain name, else its A/B slot form (`boot_a`).
fn slot_part(tsv: &[(String, u64, u64)], base: &str) -> Option<(u64, u64)> {
    tsv.iter().find(|p| p.0 == base || p.0 == format!("{base}_a")).map(|p| (p.1, p.2))
}

/// Flashes the build; every write is read back and compared. Only super, boot, vbmeta and the wiped data areas are
/// written — never the preloader, and the bootloader lock is handled separately by the unlock step (seccfg).
fn flash(ctx: &Ctx, s: &mut Session, bk: &Backup, b: &build::Build) -> Result<()> {
    ctx.head(tr!("flash-check-build"));
    let sums = hash::read_sums(&b.dir.join("SHA256SUMS"))?;
    for (rel, want) in &sums {
        let f = b.dir.join(rel);
        let size = std::fs::metadata(&f)?.len();
        let label = tr!("flash-verify-file", rel);
        let got = hash::sha256_file(&f, &mut |d| {
            ctx.progress(&label, d, size);
            ctx.check()
        })?;
        if &got != want {
            bail!(tr!("flash-build-damaged", rel));
        }
    }
    ctx.progress_clear();
    if b.get("backup")? != bk.name || Some(b.get("backup_super_sha256")?) != bk.sums.get("super.img").map(String::as_str) {
        bail!("build was made from a different backup");
    }
    s.owns(bk)?;
    let gpt_changed = b.get("gpt_changed")? == "1";
    let (target_primary, target_backup) = if gpt_changed {
        (std::fs::read(b.dir.join("gpt/primary.img"))?, std::fs::read(b.dir.join("gpt/backup.img"))?)
    } else {
        bk.verify(ctx, &["EFI_part.img", "gpt_tail.img"])?;
        (bk.primary_gpt()?, std::fs::read(bk.file("gpt_tail.img"))?)
    };
    let dev_head = s.read_vec(0, gpt::PRIMARY_SECTORS)?;
    let write_gpt = dev_head != target_primary;
    let tsv = gpt::parse_tsv(&std::fs::read_to_string(b.dir.join("partitions.tsv"))?);
    let part = |n: &str| slot_part(&tsv, n).with_context(|| format!("no {n} in partitions.tsv"));

    // The bootloader must already be unlocked (the unlock step), or the device will reject an unsigned boot/vbmeta.
    if !device::unlock::is_unlocked(ctx, s).unwrap_or(false) {
        bail!(tr!("flash-need-unlock"));
    }

    ctx.info(tr!("flash-plan", b.get("desc")?, &b.name(), &bk.name));
    if write_gpt {
        ctx.warn(tr!("flash-gpt-change", &fmt::bytes(b.num("super_sectors")? * 512)));
    }
    if !ctx.confirm_word(tr!("los-flash-confirm", &b.label()), "FLASH")? {
        return Err(Cancelled.into());
    }
    if write_gpt {
        // Backup GPT first, then primary, so one copy stays consistent if interrupted.
        let (ts, _) = bk.gpt.tail_range();
        s.write_verify(ctx, "gpt_backup", ts, Src::Bytes(&target_backup))?;
        s.write_verify(ctx, "gpt_primary", 0, Src::Bytes(&target_primary))?;
    }
    s.write_verify(ctx, "super", b.num("super_start")?, Src::File(&b.dir.join("super.img")))?;
    for (img, pname) in [("boot.img", "boot"), ("init_boot.img", "init_boot"), ("vendor_boot.img", "vendor_boot")] {
        let p = b.dir.join(img);
        if p.exists() {
            s.write_verify(ctx, pname, part(pname)?.0, Src::File(&p))?;
        } else if let Ok((start, _)) = part(pname) {
            let stock = bk.file(&format!("{}.img", bk.slot(pname)));
            if stock.is_file() {
                s.write_verify(ctx, pname, start, Src::File(&stock))?;
            }
        }
    }
    s.write_verify(ctx, "vbmeta", part("vbmeta")?.0, Src::File(&b.dir.join("vbmeta.img")))?;
    // The GSI cannot use stock encrypted data, so wipe the head of userdata (Android reformats on first boot).
    // Restore stock f2fs metadata instead of zeroing it: first-stage init may not format a zeroed metadata partition.
    if let Ok((mt, mc)) = part("metadata") {
        let stock_meta = bk.file("metadata.img");
        let src = if stock_meta.is_file() { Src::File(&stock_meta) } else { Src::Zeros(mc) };
        s.write_verify(ctx, "metadata", mt, src)?;
    }
    s.write_verify(ctx, "userdata", part("userdata")?.0, Src::Zeros(64 * 2048))?;
    s.reload_gpt()?;
    ctx.ok(tr!("los-flash-done"));
    Ok(())
}

/// Tool: stock restore.
fn restore(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    st.dev.with(ctx, |s| {
        let bk = device::pick_backup(ctx, s)?;
        device::run_restore(ctx, s, &bk)
    })?;
    st.dev.reboot(ctx);
    ctx.info(tr!("restore-first-boot"));
    Ok(vec![tr!("restore-done").into()])
}

/// Tool: boot diagnostics (read-only).
fn diag_step(ctx: &Ctx, st: &mut State) -> Result<Vec<String>> {
    let dir = st.dev.with(ctx, |s| diag::run(ctx, s))?;
    if ctx.yes_no(tr!("diag-reboot-ask"), false)? {
        st.dev.reboot(ctx);
    }
    Ok(vec![tr!("diag-saved", &paths::get().rel(&dir))])
}

#[cfg(test)]
mod tests {
    use npc_connect::build::{self, Variant};

    /// Full build from a real backup and GSI (+ Magisk APK); no device, needs local files: cargo test --release -- --ignored
    /// NPC_TEST_VARIANT=vanilla builds vanilla (default: magisk).
    #[test]
    #[ignore]
    fn build_from_local_backup() {
        let bk = npc_connect::device::Backup::all().into_iter().rev().find(|b| b.complete()).expect("no complete backup");
        let variant = if std::env::var("NPC_TEST_VARIANT").as_deref() == Ok("vanilla") { Variant::Vanilla } else { Variant::Magisk };
        let dl = &npc_connect::paths::get().downloads;
        let gsi = dl.join(build::GSI.name);
        let b = npc_connect::ui::headless(|ctx| {
            let addons = (variant == Variant::Magisk).then(|| crate::addons(ctx, dl, &build::Extra::ALL).unwrap());
            build::build(ctx, &bk, variant, &gsi, addons.as_ref())
        })
        .unwrap();
        assert_eq!(b.get("gpt_changed").unwrap(), "1");
        assert_eq!(b.get("lineage").unwrap(), build::GSI_VERSION);
        assert_eq!(b.variant(), variant);
        let lpdump = std::fs::read_to_string(b.dir.join("lpdump.txt")).unwrap();
        assert_eq!(lpdump.contains(npc_connect::build::magisk::PART), variant == Variant::Magisk);
        if variant == Variant::Magisk {
            assert_eq!(b.get("modules").unwrap(), "npc-microg");
            assert_eq!(b.get("apps").unwrap(), "shizuku npc-led");
            for id in b.get("modules").unwrap().split(' ') {
                let z = std::fs::read(b.dir.join(format!("modules/{id}.zip"))).unwrap();
                let names = ["META-INF/com/google/android/update-binary", "META-INF/com/google/android/updater-script", "module.prop"];
                assert_eq!(npc_connect::build::magisk::unzip(&z, &names).unwrap().len(), 3, "{id}.zip");
            }
            assert_eq!(build::Extra::last_selection(), vec![true; build::Extra::ALL.len()]);
        }
        eprintln!("{}", std::fs::read_to_string(b.dir.join("manifest.txt")).unwrap());
    }
}
