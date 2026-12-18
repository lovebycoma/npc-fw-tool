//! Optional apps for the Magisk build. Stored in npc_magisk as `app-<id>.apk` + `app-<id>.conf`;
//! on first boot npc-boot.sh moves them to /data/adb/npc/apps/ and npc-hide.sh installs them once after the Magisk app
//! (pm install via stdin). With root=1 in the conf, root is pre-granted to the app's uid (Magisk policies table).
//!
//! - Shizuku Next (rushiranpise/Shizuku-Next, Apache-2.0): APK from the latest GitHub release at build time.
//!   Package name is the original moe.shizuku.privileged.api (checked in the v14.0.46-next manifest/resources.arsc).
//!   Root is pre-granted, so Magisk doesn't prompt on 'Start' (root) and the app is kept out of the auto DenyList.

use crate::build::github::{self, Source};
use crate::ui::Ctx;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// An app to include.
pub struct App {
    /// Payload name (app-<id>.apk) and npc-hide.sh install record (/data/adb/npc/app-<id>.installed).
    pub id: &'static str,
    /// Package name for post-install checks and root grant.
    pub package: &'static str,
    /// Pre-grant root after install.
    pub root: bool,
    /// Downloaded APK.
    pub apk: PathBuf,
}

impl App {
    /// app-<id>.conf (read by npc-hide.sh).
    pub fn conf(&self) -> String {
        format!("package={}\nroot={}\n", self.package, self.root as u8)
    }
    pub fn file_name(&self) -> String {
        self.apk.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

pub const SHIZUKU_ID: &str = "shizuku";
const SHIZUKU_PACKAGE: &str = "moe.shizuku.privileged.api";

/// Releases contain shizuku-v<version>-next.apk, an identical shizuku-next.apk, and -debug builds.
/// Only the versioned release build is used, so the newest downloaded one can be picked.
pub const SHIZUKU: Source = Source {
    repo: "rushiranpise/Shizuku-Next",
    label: "Shizuku Next",
    matches: |n| n.starts_with("shizuku-v") && n.ends_with("-next.apk") && !n.contains("-debug"),
};

/// Prepare the latest Shizuku Next APK (verify if already downloaded; offline, use the cached one).
pub fn shizuku(ctx: &Ctx, dl: &Path) -> Result<App> {
    let a = github::resolve(ctx, &SHIZUKU, dl)?;
    let head = std::fs::read(&a.path)?.get(..2).map(<[u8]>::to_vec).unwrap_or_default();
    if head != b"PK" {
        bail!("{}: not an APK", a.name());
    }
    Ok(App { id: SHIZUKU_ID, package: SHIZUKU_PACKAGE, root: true, apk: a.path })
}

pub const LED_ID: &str = "npc-led";
const LED_PACKAGE: &str = "com.lovebycoma.npcled";
/// Name the LED app's APK must have in downloads/ (this repository's `app/`, built with Flutter).
pub const LED_APK: &str = "npc-led.apk";

/// Where the LED control app's APK may be found: downloads/, or a Flutter release build in this source tree.
/// Never the debug APK: it is debuggable, and with pre-granted root `run-as` would hand out a root shell.
pub fn led_apk_path(dl: &Path) -> Option<PathBuf> {
    let candidates = [dl.join(LED_APK), crate::paths::get().root.join("app/build/app/outputs/flutter-apk/app-release.apk")];
    candidates.into_iter().find(|p| p.is_file())
}

/// The LED control app from this repository. Root is pre-granted: it writes /sys/class/leds, which an ordinary
/// app cannot do. Not downloaded — the APK is built from `app/` (see README), so this is offered only when present.
pub fn led(ctx: &Ctx, dl: &Path) -> Result<App> {
    let apk = led_apk_path(dl).ok_or_else(|| anyhow::anyhow!(crate::tr!("app-led-missing", LED_APK)))?;
    let head = std::fs::read(&apk)?.get(..2).map(<[u8]>::to_vec).unwrap_or_default();
    if head != b"PK" {
        bail!("{}: not an APK", apk.display());
    }
    ctx.detail(crate::tr!("app-led-found", &crate::paths::get().rel(&apk)));
    Ok(App { id: LED_ID, package: LED_PACKAGE, root: true, apk })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shizuku_matches_release_names() {
        assert!((SHIZUKU.matches)("shizuku-v14.0.46-next.apk"));
        assert!(!(SHIZUKU.matches)("shizuku-v14.0.46-next-debug.apk"));
        assert!(!(SHIZUKU.matches)("shizuku-next.apk"));
        assert!(!(SHIZUKU.matches)("shizuku-v14.0.46-next.apk.sha256"));
    }

    #[test]
    fn conf_format() {
        let a = App { id: SHIZUKU_ID, package: SHIZUKU_PACKAGE, root: true, apk: PathBuf::from("x.apk") };
        assert_eq!(a.conf(), "package=moe.shizuku.privileged.api\nroot=1\n");
    }
}
