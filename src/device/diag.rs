//! Boot failure diagnostics (read-only): reads traces on the device to show how far boot got after install.
//! Output: output/diag/<time>/ (diag.txt and the images read)
//!
//! - GPT: super size; the first 1 MiB of super (LP metadata) shows which build is installed
//! - vbmeta / boot: same as the build? (on dm-verity errors the kernel may invalidate vbmeta)
//! - metadata / userdata: formatted by Android? → reached first-stage mount / /data mount
//! - misc: bootloader message (reboot reason, recovery command)
//! - cache: stock recovery logs (last_kmsg etc.)

use crate::build;
use crate::device::{Backup, Session};
use crate::format::ext4;
use crate::ui::Ctx;
use crate::{fmt, paths, tr};
use anyhow::Result;
use std::io::Cursor;
use std::path::PathBuf;

pub fn run(ctx: &Ctx, s: &mut Session) -> Result<PathBuf> {
    let p = paths::get();
    let dir = p.output.join("diag").join(fmt::stamp());
    std::fs::create_dir_all(&dir)?;
    paths::private_dir(&dir);
    let mut report = Vec::new();
    let mut say = |ctx: &Ctx, ok: bool, line: &str| {
        if ok {
            ctx.ok(line)
        } else {
            ctx.warn(line)
        }
        report.push(format!("{} {line}", if ok { "[ok]" } else { "[!!]" }));
    };

    let g = s.gpt.clone();
    std::fs::write(dir.join("partitions.tsv"), g.tsv())?;
    // Slot-aware (boot_a) and tolerant: this device's partition set is not fully known, so a missing
    // partition is reported and skipped instead of failing the whole diagnosis.
    let find = |n: &str| g.part(n).or_else(|| g.part(&format!("{n}_a"))).map(|p| (p.start, p.count));
    let part = |n: &str| find(n).ok_or_else(|| anyhow::anyhow!("no {n} partition"));
    let (sup, sup_n) = part("super")?;
    say(ctx, true, &tr!("diag-super-size", &fmt::bytes(sup_n * 512)));

    // Which build, from super metadata
    ctx.head(tr!("diag-reading", "super"));
    let head = s.read_vec(sup, 2048)?;
    let read_head = |path: &std::path::Path| -> Option<Vec<u8>> {
        use std::io::Read;
        let mut b = vec![0u8; 2048 * 512];
        std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
        Some(b)
    };
    let builds = build::all_builds();
    let found = builds.iter().rev().find(|b| read_head(&b.dir.join("super.img")).as_deref() == Some(&head[..]));
    let bk = Backup::all().into_iter().rev().find(|b| b.complete() && g.same_family(&b.gpt).is_ok());
    match (found, &bk) {
        (Some(b), _) => say(ctx, true, &tr!("diag-super-build", &b.name())),
        (None, Some(k)) if read_head(&k.file("super.img")).as_deref() == Some(&head[..]) => {
            say(ctx, true, &tr!("diag-super-stock", &k.name))
        }
        _ => say(ctx, false, tr!("diag-super-unknown")),
    }

    // vbmeta / boot
    for name in ["vbmeta", "boot"] {
        let Some((st, n)) = find(name) else {
            say(ctx, false, &tr!("diag-no-part", name));
            continue;
        };
        ctx.head(tr!("diag-reading", name));
        let data = s.read_vec(st, n)?;
        std::fs::write(dir.join(format!("{name}.img")), &data)?;
        let same_as = |f: std::path::PathBuf| std::fs::read(f).ok().is_some_and(|ref_| data.starts_with(&ref_));
        if let Some(b) = found.filter(|b| same_as(b.dir.join(format!("{name}.img")))) {
            say(ctx, true, &tr!("diag-same-build", name, &b.name()));
        } else if bk.as_ref().is_some_and(|k| same_as(k.file(&format!("{}.img", k.slot(name))))) {
            say(ctx, true, &tr!("diag-same-stock", name));
        } else {
            say(ctx, false, &tr!("diag-differs", name));
            if name == "vbmeta" && !data.starts_with(b"AVB0") {
                say(ctx, false, tr!("diag-vbmeta-invalid"));
            }
        }
    }

    // misc (bootloader message)
    if let Some((st, n)) = find("misc") {
        ctx.head(tr!("diag-reading", "misc"));
        let misc = s.read_vec(st, n.min(2048))?;
        std::fs::write(dir.join("misc.img"), &misc)?;
        let strings: Vec<String> = misc[..2048.min(misc.len())]
            .split(|c| !(0x20..0x7f).contains(c))
            .filter(|w| w.len() >= 3)
            .take(10)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect();
        say(ctx, true, &tr!("diag-misc", &if strings.is_empty() { "-".to_string() } else { strings.join(" | ") }));
    }

    // metadata / userdata formatted?
    for (name, sectors, ok_key, bad_key) in [
        ("metadata", None, "diag-metadata-ok", "diag-metadata-bad"),
        ("userdata", Some(64 * 2048u64), "diag-userdata-ok", "diag-userdata-bad"),
    ] {
        let Some((st, n)) = find(name) else {
            say(ctx, false, &tr!("diag-no-part", name));
            continue;
        };
        ctx.head(tr!("diag-reading", name));
        let data = s.read_vec(st, sectors.unwrap_or(n).min(n))?;
        std::fs::write(dir.join(format!("{name}_head.img")), &data)?;
        match ext4::probe(&data) {
            Some(sb) => {
                say(ctx, true, tr!(ok_key));
                say(
                    ctx,
                    true,
                    &tr!(
                        "diag-ext4",
                        &sb.volume_name,
                        &fmt::unix_time(sb.mkfs_time),
                        &fmt::unix_time(sb.mount_time),
                        &sb.mount_count.to_string()
                    ),
                );
            }
            None => say(ctx, false, tr!(bad_key)),
        }
    }

    // cache: stock recovery logs. A/B devices often have no cache partition at all.
    let cache = match find("cache") {
        Some((st, n)) => {
            ctx.head(tr!("diag-reading", "cache"));
            s.read_vec(st, n)?
        }
        None => Vec::new(),
    };
    match ext4::Ext4::open(Cursor::new(cache)) {
        Ok(mut fs) => {
            let names = fs.list_path("/recovery").unwrap_or_default();
            let mut saved = Vec::new();
            for f in ["last_log", "last_kmsg", "last_install", "log"] {
                if names.iter().any(|n| n == f)
                    && let Ok(d) = fs.read_file(&format!("/recovery/{f}"))
                {
                    std::fs::write(dir.join(format!("cache-{f}.txt")), d)?;
                    saved.push(f);
                }
            }
            say(ctx, true, &tr!("diag-cache", &if saved.is_empty() { "-".to_string() } else { saved.join(", ") }));
        }
        Err(_) => say(ctx, true, tr!("diag-cache-none")),
    }
    std::fs::write(dir.join("diag.txt"), report.join("\n") + "\n")?;
    ctx.info(tr!("diag-hint"));
    prune(&p.output.join("diag"), KEEP);
    Ok(dir)
}

/// Number of diagnostic results kept in output/diag.
const KEEP: usize = 5;

/// Keeps only the newest `keep` <time>/ folders in dir (name = time).
fn prune(dir: &std::path::Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.len() == 15 && n.as_bytes()[8] == b'-'))
        .collect();
    dirs.sort();
    let n = dirs.len().saturating_sub(keep);
    for d in &dirs[..n] {
        let _ = std::fs::remove_dir_all(d);
    }
}
