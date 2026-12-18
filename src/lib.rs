//! Library part of the Naver Pay Connect LineageOS installer; `main.rs` holds only the steps.
//!
//! - `build`: GSI, boot, vbmeta and super images; Magisk, modules, microG; vendor/ramdisk fstab
//! - `device`: MediaTek BootROM + Download Agent, connect, backup, flash, restore, unlock, boot diagnostics
//! - `format`: `gpt`, `lp` (super), `ext4` (read + same-size overwrite), `bootimg` (boot.img, cpio), `avb` (vbmeta)
//! - UI: `ui` (step TUI runtime, crossterm), `i18n` (language files, default `src/i18n/ko.ftl`)
//! - Misc: `paths` (folder layout), `download` (pinned-hash downloads), `host` (USB access, drivers, free space), `pins` (device constants)

pub mod build;
pub mod device;
pub mod download;
pub mod fmt;
pub mod format;
pub mod hash;
pub mod host;
pub mod i18n;
pub mod paths;
pub mod pins;
pub mod terminal;
pub mod ui;
