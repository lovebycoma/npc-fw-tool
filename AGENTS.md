# AGENTS.md — guide for agents and developers working in this repository

A Rust TUI tool that lets "anyone, easily" install **LineageOS 24 (Android 17, + Magisk)** on the Naver Pay Connect
(네이버페이 커넥트) payment terminal (`ro.product.model` = `Npay_connect`, MediaTek MT6768/MT6769, eMMC, A/B, dynamic partitions)
(executable `npc-lineageos`, GitHub repository name `npc-fw-tool`). Users download and run a single executable from GitHub Releases
(Linux `npc-lineageos-linux-x86_64`, Windows `npc-lineageos-windows-x86_64.exe`). For development: `cargo run --release`.
The screen is a paged numbered menu (crossterm, not a full-screen TUI): from the first screen's **procedure** (numbered steps + tools),
a single digit key opens a step screen (description + `1` run / `0` back), and `Enter` runs the first step, in order, that is not done yet.
The run log is plain terminal output (scrollback); questions appear in place as a numbered choice (digit, immediate), a multi-select
(`[x]` list, digit = toggle, Enter = confirm) or text input (+Enter). There is no separate documentation —
**the on-screen text (src/i18n/ko.ftl) is the entire explanation**.

This repository also holds the **LED control app** for the device's card-reader indicator LEDs (`app/`, Flutter UI + Kotlin native side).

## Structure

```text
Cargo.toml        single package (npc-connect: lib + executable npc-lineageos)
src/main.rs       the procedure (step/tool list, install flow flash). Everything else is a lib (src/lib.rs) module
src/build/        mod.rs(GSI/image building, 7z extraction, RECIPE) magisk.rs(inject Magisk on the PC) github.rs(fetch latest release, verify digest)
                  modules.rs(built-in module zips) microg.rs(microG module) apps.rs(selectable apps: Shizuku Next) fstab.rs(fstab rules)
                  Extra in mod.rs = list of modules/apps chosen at build time (microG, Shizuku Next, the LED app)
src/device/       mod.rs(connect, Session read/write + write_verify, backup, restore, Device = keeps the connection between steps,
                  choose_backup) usb.rs(nusb, mode detection from USB IDs only) unlock.rs(seccfg: parse, one pinned write, read-back)
                  mtk/brom.rs(BootROM: handshake, registers, hwcode, SEND_DA/JUMP_DA) mtk/da.rs(XFlash DA: eMMC regions, read/write, CID)
                  mtk/preloader.rs(preloader handshake, crash into BROM) diag.rs(boot diagnostics, read-only)
src/format/       gpt.rs(read, grow/resize, same-disk check) lp.rs(super, liblp read/write = lpunpack/lpmake)
                  ext4.rs(read-only + "overwrite a file of the same size", replaces debugfs) bootimg.rs(boot.img v0-4, newc cpio, gzip/lz4)
                  avb.rs(vbmeta create/sign(SHA256_RSA4096)/parse, replaces avbtool)
src/ui.rs         screen runtime (numbered menu, crossterm): App<S>{steps, tools} → Step::run(&Ctx, &mut S) on a thread. Ctx = log, progress, questions, panel, suspend.
                  S (app state) holds results between steps (connected device, backup, build …). headless() is for tests
src/i18n.rs       key = value language files, Korean built in, tr!() macro
src/i18n/ko.ftl   all on-screen text (the only language file; for another language copy it to <code>.ftl in the same folder and translate)
src/download.rs   downloads with pinned SHA-256 (resumable), only into downloads/
src/pins.rs       device constants (USB IDs, DA/payload downloads, MT6768 hwcode, seccfg size)
src/paths.rs host.rs fmt.rs hash.rs   folder layout, host (USB permissions, drivers, free space), display formatting, SHA-256
data/magisk/      npc.rc, npc-boot.sh, npc-hide.sh (boot scripts placed in ramdisk overlay.d, embedded in the binary)
data/modules/     selectable Magisk modules written by us, embedded in the binary. Empty for now: the Toss Front's audio and
                  backlight fixes were specific to that hardware
app/              LED control app (Flutter): lib/ is the UI (standard Material 3 from material_ui; Expressive only where
                  Flutter ships it officially, so far IconButton), lib/l10n/app_ko.arb its text. android/.../kotlin/ holds LED
                  access (root shell), Tasker broadcasts, the boot receiver and the webhook service, which must work without the
                  Flutter engine; the UI reaches them over the `com.lovebycoma.npcled/led` method channel (MainActivity).
                  Built separately; the installer includes downloads/npc-led.apk or app/build/app/outputs/flutter-apk/... when present
tests/            i18n_keys.rs(ko.ftl format, missing keys, unused keys); unit tests live next to the code they cover
src/terminal.rs   when opened without a terminal (double-click in a file manager), relaunch in the default terminal; on error exit keep the window until Enter
.github/workflows/release.yml  only on push to main: checks + Linux (static musl) and Windows builds + Release v<version> (once per version)
```

Folders created at runtime (git-ignored): `downloads/` (**all** external files and tools go here), `backup/` (device backups, private),
`output/` (builds `lineageos-<version>-<variant>-<time>/`, `diag/<time>/` latest 5, `logs/` latest 20, `avb-key.pem`), `.work/` (temporary).
The root is located by `paths::get()` (override with `NPC_HOME`).

## Device facts

**Nothing here has been checked against real hardware yet** (no device in hand as of 2026-12-18) — every value marked UNKNOWN below
must be read from the device during the first connect/backup run, and anything we learn goes back into this section.

- Target is `Npay_connect` (MT6768/MT6769, MediaTek hardware code `0x707`). eMMC with `boot1`, `boot2`, `user` regions,
  512-byte sectors, GPT on `user`, A/B (slot A used in practice), dynamic partitions (`super`, logical `system_a`).
- **Stock Android version, kernel version, vendor SELinux/VNDK level, exact eMMC size, super size and the partition table are all UNKNOWN**
  and are not pinned anywhere in this code. The tool always reads the device's own GPT (`pins` has no partition layout on purpose).
- Flashing mode is entered **without buttons or test pads**: the preloader enumerates as `0E8D:2000` after a power/USB reconnect,
  and BROM (`0E8D:0003`) is reached by making the preloader fail. Mode detection uses USB IDs only, never a command, so a device
  in an unknown state is never sent bytes it cannot answer.
- The stock preloader rejects a batched handshake: the four handshake bytes are sent **one at a time** and each read back must be the
  bitwise complement of the byte sent (up to 5 attempts, flushing stale input between them). BROM takes the plain handshake.
- Watchdog register `0x10007000` (expected configuration `0x22000064`) is disabled before the DA runs.
- The **Download Agent is not bundled**: `MTK_DA_V5.bin`, `mt6768_payload.bin` and `da_x.bin` are downloaded with pinned SHA-256
  (`pins.rs`) and only ever loaded into RAM, like the RAM loader of the Toss Front tool. They are MediaTek/third-party binaries.
- Everything (backup, unlock, install) goes through BROM + DA. **fastboot is deliberately not implemented**: with DA we can read and
  write whole partitions and verify every write by reading it back, which is what the restore path needs; fastbootd's resize/flash
  cannot create the extra logical partition the Magisk build wants.
- **Bootloader is locked** on a stock device and must be unlocked by rewriting one 512-byte record in `seccfg` (8 MiB partition; the unlock writes only
  its first sector, and only a "full" restore writes the backup's whole partition back, which re-locks). The unlock step is the single most dangerous write in the tool, so it is fenced (see Principles).
- AVB: the prior art only disabled verification by flashing the device's own `vbmeta_a` with the fastboot disable flags. We instead
  rebuild `vbmeta` signed with a local key: every stock descriptor (lk, tee, modem, chained `vbmeta_*` …) is carried over byte for byte,
  only boot's is replaced by a hash of the new boot.img, and the hashtree-disabled flag is set.
- **Android 17 is unproven on this device.** Nothing newer than Android 15 (LineageOS 22.2) has ever booted.
  We target Android 17 anyway, and the build step refuses to continue unless the GSI carries the stock vendor's SELinux mapping
  (`mapping/<ver>.cil`) and the matching VNDK apex — the exact check that proved Android 17 impossible on the Toss Front. If the stock
  vendor turns out to be too old, that check will say so before anything is written.
- **Never backed up and never recoverable**: RPMB, secure element, payment keys and server-side registration. A flashed terminal may not
  return to a working payment state even after a perfect restore. The on-screen text must say so before the first write.
- Card reader: NC1-KIC, firmware XR0012, on `/dev/ttyS1` (115200 8N1 raw). The LED app does not talk to the reader.
- LEDs: nine Linux LED-class channels under `/sys/class/leds` — `red`, `green`, `blue` and the `_ic` / `_msr` variants
  (front indicator, IC card slot, MSR slot), each with `brightness` (0…`max_brightness`, write) and `max_brightness` (read).
  An unprivileged app cannot write them. The prior art solved this with a root daemon on an abstract socket that had to be
  restarted by hand after every boot; we do not need one. The Magisk build pre-grants root to installed apps (the same
  mechanism Shizuku Next uses, `build/apps.rs` `root=1`), so the app keeps **one long-lived root shell** and writes the sysfs
  nodes itself — no daemon, no socket, no extra module, and a boot receiver is enough to come back after a reboot.

## Principles (user decisions)

- No GApps (payment terminal, modest hardware). microG is a selectable module in the Magisk build. Build variants:
  **Magisk** (root + Zygisk/DenyList/property hiding auto-configured, default) and **vanilla** (plain GSI).
  Only one LineageOS GSI, the latest Android 17 build (`build::GSI`, pinned SHA-256) — when updating, re-check the SELinux mapping
  and VNDK requirements and bump RECIPE.
- Magisk, microG and Shizuku Next are always the **latest stable release** (`build/github.rs`): queried at build time, verified with the
  asset digest GitHub provides, `<file>.sha256` left alongside. Offline falls back to the newest verified download.
- **Korean only for now.** All user-visible text still goes through `tr!()` + `src/i18n/ko.ftl` so other languages are a file copy away.
  The LED app keeps its UI text in `app/lib/l10n/app_ko.arb` and native text in Android string resources, for the same reason.
- Never change the host system permanently. If unavoidable, only while running (`/run/udev/rules.d`, `host::cleanup` on exit).
- No Python. Works on Linux and Windows without external executables (no `fastboot`, no `adb`, no mtkclient).
- Every download is SHA-256 verified. Every device write is read back and SHA-256 compared (`Session::write_verify`).
- Before writing to the device, always `ctx.confirm_word(…, "FLASH"/"RESTORE"/"UNLOCK")`. Backups from another device are rejected by
  GPT disk GUID, layout and eMMC CID (`Session::owns`; listing uses the lenient `may_own`). A blank CID is refused.
- **Unlock is fenced**: raw DA writes are not reachable outside `Session`. `write_verify` refuses any range touching seccfg; only
  `Session::unlock_write` (first sector, once per session, candidate must pass `unlock::check_candidate`, device must still hold the
  original) and `Session::restore_seccfg` (whole partition, full restore) write it. Unlock requires a complete backup of this device
  whose `seccfg.img` equals the partition on the device, and compares the whole 8 MiB before/after: only sector 0 may change.
  Fail-closed: a mismatch raises instead of writing.
- **A cut-short DA command poisons the session** (`Da::poisoned`): the stream may hold unread frames, so every later command is refused
  and `Device::with` drops the session. Read-backs that verify a write are never cancellable.
- The backup format (`EFI_part.img`, `<partition>.img`, `boot1.img`, `boot2.img`, `gpt_tail.img`, `SHA256SUMS`, `partitions.tsv`,
  `info.txt`) follows the Toss Front tool, plus the eMMC boot regions and CID this device needs.
- When the build method changes, bump `build::RECIPE` (so cached results are not reused).

## Code rules

- Identifiers and comments are in English, and this AGENTS.md is written in English too. Keep comments short; do not repeat the code,
  state only reasons and facts (device quirks, formats, safety).
- User-facing text that cannot be translated through language files (module.prop, device-side logs) is written in English.
- **All user-visible text goes through `tr!("key", args…)` + `src/i18n/ko.ftl`**. When adding or removing keys, update ko.ftl as well
  (`tests/i18n_keys.rs` catches missing and unused keys). Low-level errors in format and protocol modules stay in English, with a
  translated context attached higher up. The confirmation words (FLASH/RESTORE/UNLOCK) are not translated.
- Step functions are `fn(&Ctx, &mut State) -> Result<Vec<String>>` (returned strings are result lines). **Any step must be runnable on its
  own**: if a previous step's result is not in State, find it on disk (backup, build, cache), or for the device let `Device::with`
  auto-connect, or if it cannot be found, return an error telling which step to run first (`ui-need-*`).
- In long loops use `ctx.check()?` (cancellation point); report progress with `ctx.progress()`.
  Never cancel while writing to the device (no check in write loops).
- `cargo fmt` (rustfmt.toml: 140 columns), keep `cargo clippy --all-targets` at zero warnings.
- Anything not yet verified on real hardware says so in a comment and in TODO.md.

## Tests

```sh
cargo test --release
```

Tested without a device: the unlock fence, the BROM checksum, AVB (stock descriptors carried over), build helpers and the i18n file.
GPT/liblp/boot.img still have no round-trip tests (TODO.md). The device protocol itself is not testable here.
Check the screen with tmux (keys: digit = pick menu item, Enter = next step, 0 = back/cancel/quit):
`tmux new -d -s t -x 112 -y 34 target/release/npc-lineageos; tmux send-keys -t t 4; tmux capture-pane -t t -p`.
ko.ftl must be one line = one key (newlines as `\n`). The `i18n_keys` test checks format, missing keys and unused keys.

## Branches and releases

- Commit messages follow Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `ci:`, `chore:` …, with a scope like
  `feat(device):` when useful, `!` for breaking changes).
- Work on the `dev` branch. Only on merge (push) to `main` does GitHub Actions check, build and create Release `v<Cargo version>`
  (skipped if it already exists → bump the version to release again).
- README.md is the user guide (Korean); keep it in step with the on-screen text.

## Status (2026-12-18)

- Project re-based from the Toss Front 1.5 tool (`tf-fw-tool`, MIT, same author): UI runtime, i18n, downloads, paths, host, hashing and
  the GPT/liblp/ext4/boot.img/AVB implementations carry over unchanged; the Rockchip device layer is replaced by MediaTek BROM/DA.
- **Nothing has run against a real Naver Pay Connect.** Treat the device layer, the partition assumptions and the Android 17 claim as
  unverified until the first successful backup.
