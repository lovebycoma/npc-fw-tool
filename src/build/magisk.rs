//! Patch Magisk into boot.img on the PC (no Magisk app/magiskboot; same result as boot_patch.sh).
//!
//! - ramdisk: init -> magiskinit, overlay.d/sbin/{magisk,init-ld}.xz, original init in .backup/init.xz,
//!   new entries in .backup/.rmlist, config in .backup/.magisk (magiskboot cpio "backup" rules)
//! - Our overlay.d additions: npc.rc + npc-boot.sh + npc-hide.sh: prepare /data/adb/magisk, enable Zygisk/DenyList,
//!   hide props, install the Magisk app and chosen apps, auto-DenyList user apps (see data/magisk/)
//! - The boot partition (40 MiB) is full, so the Magisk app and binaries go into the super logical partition npc_magisk
//!   (first-stage init maps every logical partition in super via dm)

use crate::build::apps::App;
use crate::build::github::{self, Asset, Source};
use crate::build::modules::Module;
use crate::format::bootimg::CpioEntry;
use crate::ui::Ctx;
use anyhow::{Context, Result, bail};
use sha2::Digest;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

/// Always the latest Magisk release (queried from GitHub at build time, see github.rs).
pub const SOURCE: Source =
    Source { repo: "topjohnwu/Magisk", label: "Magisk", matches: |n| n.starts_with("Magisk-v") && n.ends_with(".apk") };

/// Prepare the latest Magisk APK (verify if already downloaded; offline, use the cached one).
pub fn resolve(ctx: &Ctx, dir: &Path) -> Result<Asset> {
    github::resolve(ctx, &SOURCE, dir)
}

/// Logical partition name in super (must match npc-boot.sh).
pub const PART: &str = "npc_magisk";

const RC: &str = include_str!("../../data/magisk/npc.rc");
const BOOT_SH: &str = include_str!("../../data/magisk/npc-boot.sh");
const HIDE_SH: &str = include_str!("../../data/magisk/npc-hide.sh");

/// SHA-256 over the embedded boot scripts (part of the build cache key).
pub fn embedded_sha256() -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [RC, BOOT_SH, HIDE_SH] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    crate::hash::hex(&h.finalize())
}

/// Preinit (module sepolicy.rule) partition. /data is unencrypted ext4, so Magisk would pick userdata too.
const PREINIT: &str = "userdata";

const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;
const S_IFMT: u32 = 0o170000;

pub struct Magisk {
    pub apk: Vec<u8>,
    /// SHA-256 of the APK
    pub sha256: String,
    files: BTreeMap<String, Vec<u8>>,
    /// "31.1"
    pub version: String,
    /// "31100"
    pub version_code: String,
}

/// Files extracted from the APK -> names in /data/adb/magisk (same as the Magisk app's extractFiles).
const BINS: [(&str, &str); 11] = [
    ("lib/arm64-v8a/libbusybox.so", "busybox"),
    ("lib/arm64-v8a/libmagisk.so", "magisk"),
    ("lib/arm64-v8a/libmagiskboot.so", "magiskboot"),
    ("lib/arm64-v8a/libmagiskinit.so", "magiskinit"),
    ("lib/arm64-v8a/libmagiskpolicy.so", "magiskpolicy"),
    ("lib/arm64-v8a/libinit-ld.so", "init-ld"),
    ("lib/arm64-v8a/libbootctl.so", "bootctl"),
    ("lib/armeabi-v7a/libmagisk.so", "magisk32"),
    ("assets/util_functions.sh", "util_functions.sh"),
    ("assets/boot_patch.sh", "boot_patch.sh"),
    ("assets/addon.d.sh", "addon.d.sh"),
];

impl Magisk {
    pub fn load(apk: Vec<u8>) -> Result<Magisk> {
        let want: Vec<&str> = BINS.iter().map(|b| b.0).collect();
        let files = unzip(&apk, &want).context("Magisk APK")?;
        for w in &want {
            if !files.contains_key(*w) {
                bail!("Magisk APK has no {w}");
            }
        }
        let util = String::from_utf8_lossy(&files["assets/util_functions.sh"]).into_owned();
        let get = |k: &str| util.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim_matches('\'').to_string());
        let version = get("MAGISK_VER=").context("util_functions.sh has no MAGISK_VER")?;
        let version_code = get("MAGISK_VER_CODE=").context("util_functions.sh has no MAGISK_VER_CODE")?;
        if !version_code.bytes().all(|c| c.is_ascii_digit()) {
            bail!("bad MAGISK_VER_CODE {version_code}");
        }
        let sha256 = crate::hash::hex(&sha2::Sha256::digest(&apk));
        Ok(Magisk { apk, sha256, files, version, version_code })
    }

    fn file(&self, zip_name: &str) -> &[u8] {
        &self.files[zip_name]
    }

    /// Add Magisk to the stock ramdisk (only our fstab changed). orig_sha1 = SHA-1 of the boot.img before patching.
    pub fn patch_ramdisk(&self, orig: &[CpioEntry], orig_sha1: &str) -> Result<Vec<CpioEntry>> {
        let orig: BTreeMap<String, CpioEntry> = orig
            .iter()
            .filter(|e| e.name != "TRAILER!!!")
            .map(|e| (norm(&e.name), CpioEntry { name: norm(&e.name), ..e.clone() }))
            .collect();
        if orig.contains_key(".backup/.magisk") || orig.contains_key("overlay.d") {
            bail!("ramdisk is already patched by Magisk");
        }
        if !orig.get("init").is_some_and(|e| e.fields[1] & S_IFMT == S_IFREG) {
            bail!("ramdisk has no regular /init");
        }
        let mut new = orig.clone();
        let mut add = |name: &str, mode: u32, data: Vec<u8>| {
            new.insert(name.to_string(), CpioEntry::new(name, mode, data));
        };
        add("init", S_IFREG | 0o750, self.file("lib/arm64-v8a/libmagiskinit.so").to_vec());
        add("overlay.d", S_IFDIR | 0o750, vec![]);
        add("overlay.d/sbin", S_IFDIR | 0o750, vec![]);
        add("overlay.d/sbin/magisk.xz", S_IFREG | 0o644, xz(self.file("lib/arm64-v8a/libmagisk.so"))?);
        add("overlay.d/sbin/init-ld.xz", S_IFREG | 0o644, xz(self.file("lib/arm64-v8a/libinit-ld.so"))?);
        add("overlay.d/npc.rc", S_IFREG | 0o644, RC.as_bytes().to_vec());
        add("overlay.d/sbin/npc-boot.sh", S_IFREG | 0o755, BOOT_SH.replace("@MAGISK_VER_CODE@", &self.version_code).into_bytes());
        add("overlay.d/sbin/npc-hide.sh", S_IFREG | 0o755, HIDE_SH.as_bytes().to_vec());
        // KEEPVERITY/KEEPFORCEENCRYPT=true: we already patched fstab, so magiskboot "patch" has nothing to do

        // magiskboot cpio "backup": changed/removed originals go to .backup/<name>.xz, new entries to .rmlist
        let mut backups: Vec<CpioEntry> = vec![CpioEntry::new(".backup", S_IFDIR, vec![])];
        let mut rmlist = String::new();
        for (name, o) in &orig {
            match new.get(name) {
                Some(n) if n.data == o.data => {}
                _ => {
                    let mut b = o.clone();
                    if o.fields[1] & S_IFMT == S_IFREG {
                        b.data = xz(&o.data)?;
                        b.name = format!(".backup/{name}.xz");
                    } else {
                        b.name = format!(".backup/{name}");
                    }
                    backups.push(b);
                }
            }
        }
        for name in new.keys() {
            if !orig.contains_key(name) {
                rmlist.push_str(name);
                rmlist.push('\0');
            }
        }
        if !rmlist.is_empty() {
            backups.push(CpioEntry::new(".backup/.rmlist", S_IFREG, rmlist.into_bytes()));
        }
        for b in backups {
            new.insert(b.name.clone(), b);
        }
        // "mkdir 000 .backup", "add 000 .backup/.magisk config"
        let config = format!(
            "KEEPVERITY=true\nKEEPFORCEENCRYPT=true\nRECOVERYMODE=false\nVENDORBOOT=false\nPREINITDEVICE={PREINIT}\nSHA1={orig_sha1}\n"
        );
        new.insert(".backup".into(), CpioEntry::new(".backup", S_IFDIR, vec![]));
        new.insert(".backup/.magisk".into(), CpioEntry::new(".backup/.magisk", S_IFREG, config.into_bytes()));
        // Sorted by name like magiskboot; cpio_build renumbers ino
        Ok(new
            .into_values()
            .map(|mut e| {
                e.fields[0] = 0;
                e
            })
            .collect())
    }

    /// npc_magisk image: first 4 KiB is the index ("NPCMAGISK 1", "name start_block size sha256"..., "END"), files 4 KiB-aligned.
    /// Chosen modules go in as mod-<id>.zip (unpacked by npc-boot.sh to /data/adb/modules/<id>).
    /// Chosen apps as app-<id>.apk + app-<id>.conf (moved to /data/adb/npc/apps by npc-boot.sh, installed by npc-hide.sh).
    pub fn payload(&self, mods: &[Module], apps: &[App]) -> Result<Vec<u8>> {
        let mut extra: Vec<(String, Vec<u8>)> = mods.iter().map(|m| (format!("mod-{}.zip", m.id), m.zip.clone())).collect();
        for a in apps {
            let apk = std::fs::read(&a.apk).with_context(|| a.apk.display().to_string())?;
            extra.push((format!("app-{}.apk", a.id), apk));
            extra.push((format!("app-{}.conf", a.id), a.conf().into_bytes()));
        }
        let mut items: Vec<(&str, &[u8])> = vec![("magisk.apk", &self.apk)];
        items.extend(BINS.iter().map(|(z, n)| (*n, self.file(z))));
        items.extend(extra.iter().map(|(n, d)| (n.as_str(), d.as_slice())));
        let mut index = String::from("NPCMAGISK 1 0 0\n");
        let mut body = Vec::new();
        for (name, data) in &items {
            let off = 1 + body.len() / 4096;
            index.push_str(&format!("{name} {off} {} {}\n", data.len(), crate::hash::hex(&sha2::Sha256::digest(data))));
            body.extend_from_slice(data);
            body.resize(body.len().next_multiple_of(4096), 0);
        }
        index.push_str("END\n");
        if index.len() > 4096 {
            bail!("payload index too large");
        }
        let mut out = index.into_bytes();
        out.resize(4096, 0);
        out.extend(body);
        Ok(out)
    }
}

/// Normalize cpio paths like magiskboot (strip leading "/" and "./").
fn norm(p: &str) -> String {
    let mut s = p;
    loop {
        if let Some(r) = s.strip_prefix("./") {
            s = r;
        } else if let Some(r) = s.strip_prefix('/') {
            s = r;
        } else {
            return s.to_string();
        }
    }
}

/// xz (LZMA2 preset 6, CRC32), decodable by magiskinit's xz-embedded (same as magiskboot compress=xz).
pub fn xz(data: &[u8]) -> Result<Vec<u8>> {
    let mut opt = lzma_rust2::XzOptions::with_preset(6);
    opt.set_check_sum_type(lzma_rust2::CheckType::Crc32);
    let mut w = lzma_rust2::XzWriter::new(Vec::new(), opt)?;
    w.write_all(data)?;
    Ok(w.finish()?)
}

/// Extract only `names` from a ZIP (APK) (stored/deflate, CRC checked).
pub fn unzip(zip: &[u8], names: &[&str]) -> Result<BTreeMap<String, Vec<u8>>> {
    unzip_where(zip, &|n| names.contains(&n))
}

/// Extract entries from a ZIP (APK) where `want` returns true.
pub fn unzip_where(zip: &[u8], want: &dyn Fn(&str) -> bool) -> Result<BTreeMap<String, Vec<u8>>> {
    let u16le = |o: usize| -> Result<usize> { Ok(u16::from_le_bytes(zip.get(o..o + 2).context("zip truncated")?.try_into()?) as usize) };
    let u32le = |o: usize| -> Result<u32> { Ok(u32::from_le_bytes(zip.get(o..o + 4).context("zip truncated")?.try_into()?)) };
    let from = zip.len().saturating_sub(22 + 65535);
    let eocd = (from..=zip.len().saturating_sub(22)).rev().find(|&i| zip[i..i + 4] == *b"PK\x05\x06").context("no zip end record")?;
    let count = u16le(eocd + 10)?;
    let mut p = u32le(eocd + 16)? as usize;
    let mut out = BTreeMap::new();
    for _ in 0..count {
        if u32le(p)? != 0x0201_4b50 {
            bail!("bad zip central directory");
        }
        let method = u16le(p + 10)?;
        let crc = u32le(p + 16)?;
        let csize = u32le(p + 20)? as usize;
        let usize_ = u32le(p + 24)? as usize;
        let (nlen, elen, clen) = (u16le(p + 28)?, u16le(p + 30)?, u16le(p + 32)?);
        let local = u32le(p + 42)? as usize;
        let name = String::from_utf8_lossy(zip.get(p + 46..p + 46 + nlen).context("zip truncated")?).into_owned();
        p += 46 + nlen + elen + clen;
        if !want(&name) {
            continue;
        }
        if u32le(local)? != 0x0403_4b50 {
            bail!("bad zip local header for {name}");
        }
        let start = local + 30 + u16le(local + 26)? + u16le(local + 28)?;
        let raw = zip.get(start..start + csize).context("zip truncated")?;
        let data = match method {
            0 => raw.to_vec(),
            8 => {
                let mut v = Vec::with_capacity(usize_);
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut v)?;
                v
            }
            m => bail!("{name}: zip method {m} not supported"),
        };
        let mut c = flate2::Crc::new();
        c.update(&data);
        if data.len() != usize_ || c.sum() != crc {
            bail!("{name}: zip CRC mismatch");
        }
        out.insert(name, data);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xz_roundtrip() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let c = xz(&data).unwrap();
        assert_eq!(&c[..6], b"\xfd7zXZ\0");
        let mut back = Vec::new();
        lzma_rust2::XzReader::new(&c[..], false).read_to_end(&mut back).unwrap();
        assert_eq!(back, data);
    }

    /// Without a real APK: chosen modules/apps are indexed and stored intact at 4 KiB-aligned offsets.
    #[test]
    fn payload_has_modules_and_apps() {
        let files = BINS.iter().map(|(z, _)| (z.to_string(), z.as_bytes().to_vec())).collect();
        let m = Magisk { apk: b"PKmagisk".to_vec(), sha256: String::new(), files, version: "1".into(), version_code: "1".into() };
        let dir = crate::paths::get().work.join(format!("payload-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let apk = dir.join("shizuku-v1.0-next.apk");
        std::fs::write(&apk, vec![0x5au8; 5000]).unwrap();
        let app = App { id: "shizuku", package: "moe.shizuku.privileged.api", root: true, apk };
        let mods = vec![Module { id: "npc-x", zip: b"PKzip".to_vec() }];
        let pl = m.payload(&mods, &[app]).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let index = String::from_utf8_lossy(&pl[..4096]).trim_end_matches('\0').to_string();
        let get = |name: &str| -> Vec<u8> {
            let l = index.lines().find(|l| l.split(' ').next() == Some(name)).unwrap_or_else(|| panic!("{name} missing"));
            let f: Vec<&str> = l.split(' ').collect();
            let (off, size): (usize, usize) = (f[1].parse().unwrap(), f[2].parse().unwrap());
            pl[off * 4096..off * 4096 + size].to_vec()
        };
        assert_eq!(get("mod-npc-x.zip"), b"PKzip");
        assert_eq!(get("app-shizuku.apk"), vec![0x5au8; 5000]);
        assert_eq!(get("app-shizuku.conf"), b"package=moe.shizuku.privileged.api\nroot=1\n");
        assert_eq!(get("magisk.apk"), b"PKmagisk");
        assert!(index.ends_with("END\n"));
        assert_eq!(pl.len() % 4096, 0);
    }

    #[test]
    fn norm_paths() {
        assert_eq!(norm("./init"), "init");
        assert_eq!(norm("/overlay.d/sbin"), "overlay.d/sbin");
    }

    /// Ramdisk patch with a real APK (only if one is in downloads/).
    #[test]
    fn patch_with_real_apk() {
        let Some(a) = github::newest_local(&SOURCE, &crate::paths::get().downloads) else { return };
        let m = Magisk::load(std::fs::read(&a.path).unwrap()).unwrap();
        let stock = vec![
            CpioEntry::new("init", S_IFREG | 0o750, b"stock-init".repeat(100)),
            CpioEntry::new("fstab.mt6768", S_IFREG | 0o640, b"fstab".to_vec()),
            CpioEntry::new("dev", S_IFDIR | 0o755, vec![]),
        ];
        let out = m.patch_ramdisk(&stock, "abc").unwrap();
        let names: Vec<&str> = out.iter().map(|e| e.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        for n in
            [".backup", ".backup/.magisk", ".backup/.rmlist", ".backup/init.xz", "init", "overlay.d/sbin/magisk.xz", "overlay.d/npc.rc"]
        {
            assert!(names.contains(&n), "{n} missing");
        }
        let get = |n: &str| out.iter().find(|e| e.name == n).unwrap();
        let mut init = Vec::new();
        lzma_rust2::XzReader::new(&get(".backup/init.xz").data[..], false).read_to_end(&mut init).unwrap();
        assert_eq!(init, b"stock-init".repeat(100));
        assert_eq!(get(".backup/init.xz").fields[1], S_IFREG | 0o750);
        let rm = String::from_utf8(get(".backup/.rmlist").data.clone()).unwrap();
        assert!(rm.split('\0').any(|n| n == "overlay.d/sbin/magisk.xz"));
        assert!(!rm.split('\0').any(|n| n == "init" || n == "dev"));
        let cfg = String::from_utf8(get(".backup/.magisk").data.clone()).unwrap();
        assert!(cfg.contains("PREINITDEVICE=userdata\n") && cfg.contains("SHA1=abc\n"));
        let boot_sh = String::from_utf8(get("overlay.d/sbin/npc-boot.sh").data.clone()).unwrap();
        assert!(boot_sh.contains(&format!("VER={}\n", m.version_code)));
        let mods = crate::build::modules::bundled().unwrap();
        let pl = m.payload(&mods, &[]).unwrap();
        assert!(pl.starts_with(b"NPCMAGISK 1 0 0\nmagisk.apk 1 "));
        assert_eq!(pl.len() % 4096, 0);
    }
}
