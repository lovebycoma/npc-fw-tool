# Clean-room functional specification: Naver Pay Connect (네이버페이 커넥트) firmware tooling

Prepared by the "reader" role from publicly published GPL-3.0 repositories. Facts only; no source text,
code, or extended prose from those repositories is reproduced here. Every item is marked
**VERIFIED-in-source** (deduced from the program logic / constants), **CLAIMED-in-docs** (stated in the
project's README, changelog or verification manifest only), or **UNKNOWN**.

Important scope note up front: the studied projects target a **MediaTek MT6768/MT6769** device and install
an **Android 15-based LineageOS 22.2 GSI**. Nothing in them concerns Rockchip, MaskROM/rkusb, Android 17,
Magisk, EROFS, or an Android LED-control app with Tasker intents or webhooks. Those parts of the planned
Rust tool have **no precedent in the source** and are marked UNKNOWN throughout.

---

## 1. License, authorship, purpose

| Item | Value | Status |
| --- | --- | --- |
| Repository | `pigeon-brain/naver-connect-tool` (host tooling) | VERIFIED |
| Companion repository | `pigeon-brain/naver-connect-diagnostics` (Android diagnostics app + root helper) | VERIFIED |
| License | **GNU General Public License version 3** (29 June 2007), full text in `LICENSE` in both repos; READMEs and `THIRD_PARTY.md` restate GPL-3.0 for source and launch scripts | VERIFIED |
| Bundled third-party licensing | A Windows WinUSB install helper derived from libwdi 1.5.1 ships with its own GPL/LGPL license files; bundled `.exe` and source zip are not covered by the project's own grant | VERIFIED |
| Authorship | Single author, GitHub account `pigeon-brain` (commits as `Son666`, one early commit as `kimwoo666`), Dec 2026 and earlier; declared an independent, non-official project (not Naver/Npay/LineageOS) | VERIFIED |
| Third-party code reused | mtkclient (B. Kerler, GPL-3.0) pinned at commit `118a000a83ea31c4f427fe5225abfe964546e05e` with a local patch; PyUSB; Python/Tkinter; Android Platform-Tools (external); MisterZtr LineageOS GSI (external image) | VERIFIED |

Overall purpose (VERIFIED): a Windows, Python/Tkinter tool that (a) dumps the stock eMMC of a Naver Pay
Connect payment terminal over MediaTek BROM/DA, (b) verifies the dump, (c) unlocks the bootloader by
rewriting one 512-byte `seccfg` record, (d) moves the device from Preloader to Fastboot, (e) flashes a
verified LineageOS GSI into the dynamic `system_a` partition with AVB disabled, and (f) over ADB mutes
Android, installs a console APK and a diagnostics APK and launches the console. The companion repo adds an
Android diagnostics app plus a root "hardware bridge" daemon that exposes the terminal's RGB indicator LEDs
and its IC-card reader to unprivileged apps.

**Because the planned Rust tool is for a Rockchip device with Android 17 + Magisk, most of section 5–6 and
all of the Rockchip/MaskROM/A-B assumptions in the brief are unsupported by this source.**

---

## 2. Device identity

| Item | Value | Status |
| --- | --- | --- |
| Marketing name | Naver Pay Connect / Npay Connect (네이버페이 커넥트) | VERIFIED |
| Android `ro.product.model` | `Npay_connect` (checked exactly, case-sensitive, by host scripts before any device action) | VERIFIED |
| OEM / manufacturer | UNKNOWN (never named; `Build.MANUFACTURER` is only displayed, never asserted) | UNKNOWN |
| SoC | MediaTek MT6768/MT6769 family (Helio G-series class). Confirmed at runtime by MediaTek hardware code **`0x707`**, asserted in Preloader and BROM; the MT6768 exploit payload is the one used | VERIFIED |
| RAM size | UNKNOWN | UNKNOWN |
| eMMC size | Not stated. Indirect: the tool requires **≥ 35 GiB** free for a full dump of BOOT1 + BOOT2 + USER, implying a ~32 GB eMMC USER area | CLAIMED/derived |
| Storage type | eMMC (the tool aborts if the DA reports anything else). Regions: `boot1`, `boot2`, `user`; eMMC CID is read and used as device identity | VERIFIED |
| Sector size | 512 bytes (DA page size asserted to be 512) | VERIFIED |
| Stock Android version | UNKNOWN. Not recorded anywhere. The diagnostics app's `minSdkVersion` is 28 and `targetSdkVersion` 35; a GUI mock-up shows "Android 15" but that is the post-install LineageOS state, not stock | UNKNOWN |
| Stock vendor SELinux / VNDK version | UNKNOWN (never mentioned) | UNKNOWN |
| Kernel version | UNKNOWN. Only the UART driver name `mt6577-uart` is known | VERIFIED (driver only) |
| Filesystem support | `userdata` is formatted **f2fs** by the installer; the system image is **ext4** (raw or Android-sparse ext4 accepted). No EROFS anywhere | VERIFIED |
| AVB / dm-verity | Stock `seccfg` reports lock state = locked with dm-verity state field = 0. After install, `vbmeta_a` is re-flashed with verity and verification disabled, so AVB is switched off rather than re-signed | VERIFIED |
| Bootloader lock state | Stock = locked; the tool unlocks via `seccfg`. After unlock, bootloader-mode fastboot reports `unlocked: yes`, `secure: no`; fastbootd reports `unlocked: yes`, `secure: yes` | VERIFIED |
| A/B | **A/B device, slot A only in practice.** `current-slot` is asserted to be `a`; only `system_a` and `vbmeta_a` are touched. No slot switching, no `_b` handling | VERIFIED |
| Dynamic partitions | **Yes.** A `super` partition exists; `system_a` is asserted logical (`is-logical:system_a` = `yes`) and is resized inside `super` via fastbootd | VERIFIED |
| Virtual A/B snapshots | `snapshot-update-status` is asserted to be `none` before flashing | VERIFIED |

---

## 3. Entering flashing mode, USB IDs, protocol, loaders

### Modes and USB IDs (VERIFIED)

| Mode | USB VID:PID | Notes |
| --- | --- | --- |
| Preloader (CDC serial) | `0E8D:2000` | Normal MediaTek preloader enumeration |
| BROM (Boot ROM / download mode) | `0E8D:0003` | Reached by crashing the preloader, not by key combo |
| Bootloader fastboot | `0E8D:201C` | MediaTek fastboot, needs the Android device-interface GUID on Windows |
| fastbootd (userspace fastboot) | `18D1:4EE0` | Google generic ID |

### Entry method (VERIFIED)

- **No button combination, test pad, or special connector is documented.** Entry is purely software/USB:
  the host waits for the Preloader PID to enumerate after a power/USB reconnect, and the operator is
  prompted to re-plug power and USB at specific points.
- BROM is entered by deliberately crashing the preloader (mtkclient's crash path), then waiting up to
  20–25 s for `0E8D:0003` to appear.
- Preloader → bootloader fastboot is a separate path over the preloader's CDC-ACM interface: set line
  coding to 921600 8N1 with RTS asserted, wait for an ASCII readiness token, send the 8-byte ASCII request
  `FASTBOOT`, and expect the byte-reversed echo `TOOBTSAF` as acknowledgement; then a disconnect request
  is sent and the USB pipe error that follows is expected and tolerated. Fastboot presence is then
  confirmed by `fastboot devices`. The note in the source is explicit that DA shutdown is **not** a
  verified fastboot route on this device.
- A second, lower-level handshake is used for the Preloader in the backup/unlock path because the stock
  preloader on this device does not accept the upstream batched handshake: the four handshake bytes
  `A0 0A 50 05` are sent **one byte at a time**, each immediately read back and required to equal the
  bitwise complement of the byte sent; up to 5 retries with a stale-read flush between attempts. BROM
  keeps the unmodified upstream handshake.
- Watchdog register at **`0x10007000`** with expected configuration value `0x22000064`; if bit 0 is set the
  watchdog is disabled and the register is read back to confirm.
- RAM preloader image is read from physical address **`0x200000`**, located by a header magic of the bytes
  `4D 4D 4D 01 38 00 00 00`, with the declared length taken from offset +0x20 of that header and accepted
  only if 1 KiB < length < 16 MiB.

### Protocol and loaders (VERIFIED)

- Protocol: MediaTek **BROM/Preloader + XFlash Download Agent** (via mtkclient), then **fastboot** /
  **fastbootd**. No rockusb, no EDL.
- Loader/payload files are *not* bundled; they come from the pinned mtkclient checkout and are hash-pinned:

| File (within mtkclient tree) | SHA-256 | Role |
| --- | --- | --- |
| `mtkclient/Loader/MTK_DA_V5.bin` | `aef234190ccb8145d2e3b8459741e9adb70f2caa8481aa216c1b25152afaca1f` | Download Agent V5 |
| `mtkclient/payloads/mt6768_payload.bin` | `1374139e112b7961abf6571582c8330d879d956ff33ed39bd51c882ddec8a6c5` | RAM-access payload for the security bypass |
| `mtkclient/payloads/da_x.bin` | `b83ebbbff36e330713080e719856241065e51f732658f4b931399df0e17e00fd` | DA extension (needed only for the unlock step) |

- Windows driver requirement: each of the four USB IDs needs a WinUSB binding; the tool generates a
  per-mode INF from a template (USBDevice class GUID `{88BAE032-5A81-49F0-BC3D-A4FF138216D6}`, in-box
  `winusb.inf`, per-device `DeviceInterfaceGUIDs` registry value) and installs it with the libwdi helper
  after UAC approval. Fastboot and fastbootd additionally require the Android device-interface GUID.
- The backup path uses the **stock DA with no patching** once the RAM session is up (read-only); the
  unlock path uses the **patched/extended DA** because the seccfg write needs the DA extension.

---

## 4. Partition table

| Item | Value | Status |
| --- | --- | --- |
| Table format | **GPT** on the eMMC USER area; protective MBR + primary header at LBA 1. Parsed from the raw dump: signature `EFI PART` at byte 512, header size accepted 92–512, header CRC at header+16, entries LBA at byte 584, entry count/size/CRC at bytes 592/596/600; entry count accepted 1–4096, entry size ≥128 and a multiple of 8. No `parameter.txt` (that is Rockchip) | VERIFIED |
| Partition names confirmed to exist | `seccfg`, `super`, `system_a`, `vbmeta_a`, `userdata` | VERIFIED |
| `seccfg` size | **8 MiB (8,388,608 bytes)** exactly; the tool refuses to continue if it is any other size. Only its **first 512-byte sector** is ever written | VERIFIED |
| `super` size | Read from the device via `getvar partition-size:super` and required to equal the size recorded in the stock GPT dump. The absolute number is device-specific and **not recorded in the repo** | VERIFIED (mechanism) / UNKNOWN (value) |
| `system_a` stock size | Read at runtime; grown to the image size when smaller. Absolute value UNKNOWN | UNKNOWN |
| Full offsets/LBAs | **Not present in the repo.** The GPT is dumped per device at runtime into `gpt-read.bin` and `session-status.json` (name, start sector, sector count per entry) | UNKNOWN |
| Must never be written | Everything except the single `seccfg` sector and, in the install phase, `system_a`, `userdata`, `vbmeta_a`. The flash-write path is wrapped by a guard that rejects any write whose address, length (512), partition type (`user`), or payload bytes differ from the one validated candidate, and allows exactly one write per session. Explicitly never backed up or restored: **RPMB**, GP/secure partitions, external secure element, payment keys, server-side registration/authentication state | VERIFIED |

---

## 5. Image-building / install procedure

The tool does **not build** an image. It verifies a prebuilt GSI and flashes it. Steps, in plain words
(VERIFIED unless noted):

1. Require explicit user authorization for userdata erasure; validate the target serial against a strict
   character pattern.
2. Verify the GSI. For the tested preset: exact size **2,623,557,632 bytes** and SHA-256
   `ad4d00d5b865c35964033c7ac8aaf e74c67a1921b7fcd3f9491df643ac17fd8f` (as published with an embedded space
   that the program strips, i.e. `ad4d00d5b865c35964033c7ac8aafe74c67a1921b7fcd3f9491df643ac17fd8f`).
   For a user-supplied "custom GSI": parse the file as raw or Android-sparse ext4 (sparse magic
   `ED 26 FF 3A`, major version 1, chunk types raw/fill/don't-care/CRC32 validated, total expanded block
   count must match), require the ext4 superblock magic `53 EF` at byte offset 1080 of the expanded image,
   a log-block-size field ≤ 6, a filesystem size that fits inside the image, and a 4 KiB-aligned total
   size. The **expanded** size is what gets used for allocation.
3. Verify the stock backup (sizes + SHA-256 of `boot1.bin`, `boot2.bin`, `user.bin`, plus the session
   record claiming completion and hardware code `0x707`).
4. Require the supplied `vbmeta_a` file to be **byte-identical to the vbmeta_a region carved out of that
   device's own `user.bin` dump** — i.e. vbmeta must come from the same device.
5. Confirm exactly one fastboot device with the chosen serial; assert `unlocked=yes`, `current-slot=a`.
6. If in bootloader fastboot, reboot to fastbootd and wait (≤120 s) for `is-userspace=yes`.
7. Re-assert: `unlocked=yes`, `current-slot=a`, `is-userspace=yes`, `snapshot-update-status=none`,
   `is-logical:system_a=yes`.
8. Read `partition-size:super` and `partition-size:system_a` (hex, must be positive and a multiple of 512);
   require `super` to match the stock backup's recorded `super` size; require both the current `system_a`
   size and the image size to be strictly smaller than `super`.
9. If `system_a` is smaller than the image, ask fastbootd to resize the logical partition to exactly the
   image size (fastbootd itself checks free extents and the group quota), then **read the size back** and
   abort if it is not exactly the requested value. A "not enough space" failure aborts before any write.
10. Flash the image to `system_a` with a 128 MiB sparse send size (long timeout, 30 min).
11. Format `userdata` as **f2fs**.
12. Reboot to bootloader fastboot, wait for `is-userspace=no`, re-assert the identity variables.
13. Flash the device's own `vbmeta_a` with **verity and verification disabled** (the fastboot
    `--disable-verity --disable-verification` flags), which clears AVB enforcement.
14. Reboot; the operator confirms the first boot / setup screen manually.

Nothing else is modified: **no fstab edits, no boot ramdisk changes, no vbmeta re-signing, no super image
rebuild, no Magisk patching.** AVB is handled purely by the vbmeta disable flags.

GSI used (VERIFIED): `LineageOS-22.2-20260105-VANILLA-EXT4-GSI.img` from MisterZtr's LineageOS_gsi project,
release tag `v2026.01.05-lineage22.2`, i.e. LineageOS 22.2 = **Android 15**, ARM64, A/B, vanilla, ext4.
Reported working: that exact image booted to the LineageOS setup screen on real hardware, ADB verified
(CLAIMED-in-docs, backed by the verification manifest). Reported not working / not supported: recovery
ZIPs, full factory firmware packages, and generic Linux images (declared to need a different method);
any other GSI is accepted only as "file format validated", with boot and hardware compatibility explicitly
unverified. **Android 16/17 and Rockchip GSIs: UNKNOWN — never attempted.**

---

## 6. Magisk / root approach

- **No Magisk, no boot image patching, no systemless root anywhere in either repo.** VERIFIED.
- Root for the diagnostics/LED features is obtained from the **LineageOS userdebug GSI's own `adb root`**,
  used to launch a small privileged helper process. No `su` binary is installed; the helper must be
  relaunched after every reboot (auto-start after reboot is listed as unfinished). VERIFIED.

---

## 7. LED / card reader / peripheral control interfaces

### 7.1 RGB indicator LEDs

| Item | Value | Status |
| --- | --- | --- |
| Interface | Standard Linux LED class sysfs, root of `/sys/class/leds` | VERIFIED |
| Zones | **3 zones × 3 colors = 9 channels** | VERIFIED |
| Node names | `red`, `green`, `blue` (face / front indicator zone); `red_ic`, `green_ic`, `blue_ic` (IC card slot); `red_msr`, `green_msr`, `blue_msr` (MSR swipe slot) | VERIFIED |
| Attributes used | `brightness` (read and write, decimal ASCII integer, newline tolerated) and `max_brightness` (read) within each channel directory | VERIFIED |
| Brightness range | 0 … `max_brightness`, clamped by the helper to a hard ceiling of **255**; a write is refused if it exceeds the channel's own `max_brightness` | VERIFIED |
| Per-channel `max_brightness` values | UNKNOWN (read at runtime; only asserted to be ≥ 1) | UNKNOWN |
| IR LED | Present on the device but deliberately **not** controlled | CLAIMED-in-docs |
| Permissions | An ordinary app cannot write `brightness` on LineageOS here; the app first tests writability and falls back to the root helper. The helper runs as uid 0 via the Android `app_process` launcher from a jar placed under `/data/system/connect-rgb-bridge/` (dir mode 0700, owner root), logging to `bridge.log` there | VERIFIED |
| SELinux | The helper launcher deliberately **does not change SELinux mode**; running as root in the GSI's permissive-enough context is sufficient. No policy/label work for LEDs | CLAIMED-in-docs |

Helper IPC (interop facts, described, not quoted): a root daemon listens on the Linux **abstract**
`LocalServerSocket` name `local.son.connecthardware.rgb.v1`. Clients connect, and the daemon accepts the
connection only if the peer's uid (from socket credentials) is in an allow-list passed on its command line;
the allow-list is built from the package uids of `local.son.connectconsole` and
`local.son.connectdiagnostics` (each required to be a unique, non-shared app uid in 10000–19999). Clients
likewise verify the peer uid is 0 before trusting the daemon.

Request/response framing (big-endian, as Java `DataOutputStream` writes):

| Field | Size | Meaning |
| --- | --- | --- |
| command | 1 byte | 1 = get brightness, 2 = set brightness, 3 = get max brightness |
| channel index | 1 byte | 0–8, in the order red, green, blue, red_ic, green_ic, blue_ic, red_msr, green_msr, blue_msr |
| brightness | 1 byte | present only for command 2; 0–255 |
| reply | 2 bytes, signed big-endian | resulting/read value 0–255, or a negative value meaning the operation failed; client timeouts 750 ms (RGB) |

The diagnostics app's LED test per zone: read and remember the current brightness and max of all three
channels, then light each color alone at roughly one tenth of its max for ~450 ms, then restore the saved
values; only "write succeeded" is asserted, actual illumination needs human eyes.

### 7.2 IC card reader (and MSR / payment NFC on the same link)

| Item | Value | Status |
| --- | --- | --- |
| Reader model / firmware | **NC1-KIC**, firmware **XR0012** (KICC-style protocol); an earlier/other firmware called **MP25** is referenced as analysed but not the test unit | VERIFIED |
| Transport | UART character device **`/dev/ttyS1`** | VERIFIED |
| Kernel identity checks | `/sys/class/tty/ttyS1/dev` must read `4:65`; the resolved driver link basename must be `mt6577-uart`; `/dev/ttyS1` must be a real character device (not a symlink) whose major:minor in hex is `4:41` (= 4:65 decimal) | VERIFIED |
| Line settings | **115200 baud, 8 data bits, 1 stop bit, no parity, raw, no echo, no software or hardware flow control, clocal** | VERIFIED |
| Node repair | After some reboots the node is missing; it is recreated as a character device major 4 minor 65 with mode 0600 and SELinux label **`u:object_r:serial_device:s0`** | VERIFIED |
| Mutual exclusion | A lock is taken by creating the directory `/dev/.ts201-reader-probe-lock` (atomic mkdir); every reader session takes it and removes it afterwards. Reads are bounded (typically 64 bytes, 1–2 s, hard-killed on timeout) and the previous tty settings are always restored | VERIFIED |
| Permissions | Root required; an unprivileged app only learns insertion state through the helper's second abstract socket `local.son.connecthardware.card.v1` (1-byte request `0x01` = status, 1-byte reply enum: 0 inserted, 1 removed, 2 unsupported reader, 3 unknown; client timeout 8 s) | VERIFIED |

Production-protocol frames (all byte values hex; these are interop facts):

| Purpose | Bytes sent | Status |
| --- | --- | --- |
| Firmware/version query | `02 FD 00 01 33 CD` | VERIFIED |
| IC presence (status) query | `02 00 08 01 FB 11 32 30 31 03 05 BA` | VERIFIED |
| Acknowledge a status reply | `06 06 06` | VERIFIED |

Response parsing:

- **Firmware reply**: a 31-byte frame starting `02 FD 00 26 00 33`, validated by requiring the XOR of all
  31 bytes to be zero (i.e. a trailing XOR checksum over the frame). The ASCII model string occupies
  offsets 6–12 (`NC1-KIC`) and the ASCII firmware string offsets 22–27 (`XR0012`, format `[A-Z0-9]{6}`).
  Exactly one matching frame must be found in the buffer.
- **IC status reply**: a 14-byte frame; byte 0 = `02`, bytes 1–2 = big-endian payload length (8, so total
  length = 8 + 4 + 2 framing = 14), bytes 4–6 = `FB 11 32`, byte 11 = `03` (ETX), bytes 12–13 = a
  little-endian **CRC-16 computed over bytes 1…11**. The CRC is the reflected (LSB-first) variant with
  polynomial **0x8005**, init **0xFFFF**, final XOR **0xFFFF**. The presence indicator is **byte 10**:
  ASCII `'0'` (0x30 = 48) means **card inserted**, ASCII `'1'` (0x31 = 49) means **removed**; other values
  or other firmware are reported as unverified.
- **MSR (magnetic swipe)**, experimental, receive-only: frames begin `02`, byte 1 is `FC` or `FD`, bytes
  2–3 carry a 4-digit **BCD** payload length (each nibble ≤ 9), total frame length = length + 5, and the
  XOR over the whole frame must be zero. A swipe event is counted when byte 1 = `FC` and byte 4 = `34`
  (referred to as the "FC34" event). Only counting is done; no card content is read or stored. A real
  swipe has never been confirmed.
- **Payment NFC / factory mode**, experimental: the reader is pushed into a factory mode by sending the
  ASCII string `@@@2777@@@` and returned to production mode with `@@@2778@@@` (1 s settling each way).
  In factory mode an RF presence request is sent as `02 00 0B 01 0E 01 E6 00 01 01 9F 76 03`; a valid reply
  is a 15-byte frame whose bytes 2–8 are `0B 01 0E 01 E6 00 03`, terminated by `03`, with a 2-byte
  **big-endian CRC-16 over bytes 1…11** using the MSB-first variant: polynomial **0x8005**, init **0x0000**,
  no final XOR. The 3-byte payload at offsets 9–11 decodes as `00 01 01` = ISO type A, `00 01 02` = type B,
  `00 01 04` = unknown card type, `F2 01 FB` = no card detected. After the test the tool re-verifies (up to
  3 attempts) that the production protocol answers again.

### 7.3 Other peripherals as seen by the diagnostics app

| Peripheral | What is known | Status |
| --- | --- | --- |
| Cameras | Two: camera id 0 delivers frames; camera id 1 only opened a capture session. Face authentication unfinished | CLAIMED-in-docs |
| Audio | Speaker tone and microphone level test via standard Android APIs; Android `STREAM_MUSIC` mute state is read from `dumpsys audio` | VERIFIED |
| Reader buzzer | A **separate hardware buzzer inside the card reader**, not affected by Android mute. Silent operation is unverified, so swipe tests, RF activation, reader mode switches and reader restarts are blocked unless the operator explicitly allows reader sound | VERIFIED |
| Android NFC | A normal `NfcAdapter` reader-mode tag test exists and is explicitly distinct from the payment RF reader | VERIFIED |
| Sensors | Sensor list enumerated; an ambient light sensor is probed (may be absent) | VERIFIED |
| Display / touch | Tested only by a manual full-screen 5-color sweep and a max-simultaneous-touch-point count | VERIFIED |
| HID keyboard path | Key events are counted (some reader paths appear as HID input); content never stored | VERIFIED |
| Printer | Never mentioned | UNKNOWN |
| Backlight, physical buttons | Never mentioned beyond volume/back keys being excluded from the HID test | UNKNOWN |
| Stock payment software | Packages `com.naverfin.locus` (with a foreground service `…locus.LocusForegroundService`) and `com.naverfin.npayconnect`; no public status API found for them | VERIFIED |

---

## 8. Quirks, known bugs, workarounds

- **Preloader handshake incompatibility** — the stock preloader rejects the upstream batched handshake;
  the fix is the byte-at-a-time complement-echo handshake described in §3.
- **DA shutdown does not reach fastboot** on this device; the documented route is the preloader `FASTBOOT`
  request followed by a power cycle, and the USB pipe error on disconnect is normal.
- **Upstream mtkclient read path bugs** — the project patches mtkclient so that a failed/short flash read
  or a dead file-writer thread is reported as a failure instead of silently returning partial data, and so
  that device-ID configuration uses the newer nested mapping form. Important consequence for a
  reimplementation: **verify read completion and byte counts explicitly; do not trust a success return.**
- **`/dev/ttyS1` may be absent after a reboot**; workaround is the explicit node-recreation option (§7.2).
- **The root helper dies on reboot** and must be restarted; only one helper may own the RGB socket, so an
  older console-only helper must be stopped before starting the diagnostics helper (which serves both RGB
  and IC).
- **Windows-only pain**: per-USB-ID WinUSB binding; a device can be enumerated yet invisible to
  `fastboot devices` if the Android interface GUID is missing; the tool distinguishes "201C not present",
  "201C present but WinUSB not bound", and "both fine but fastboot list empty" and says which.
- **Unfinished / not supported** (CLAIMED-in-docs): automatic restore to stock, re-locking, resuming an
  interrupted operation, standalone factory reset, auto-start of the helper after reboot, MSR physical
  swipe, valid NFC RF detection, silent-buzzer control, face authentication. Restoration from the backup
  has **never been tested** — this is stated repeatedly.
- Repeating the OS install on a working device erases its data; stock payment registration/keys are *not*
  in the backup, so a device may not return to a working payment state at all.

---

## 9. External downloads

| Item | URL / identity | Size | SHA-256 | Status |
| --- | --- | --- | --- | --- |
| LineageOS GSI archive | `https://downloads.sourceforge.net/project/misterztr-gsi/LineageOS/Android%2015/LineageOS-22.2-20260105-VANILLA-EXT4-GSI.7z` | 895,742,353 B | `024c216b348dd39c26164aaaabdcd2e3bb88abc97b5595fb46034d0aadc449f0` | VERIFIED |
| Extracted GSI image | `LineageOS-22.2-20260105-VANILLA-EXT4-GSI.img` | 2,623,557,632 B | `ad4d00d5b865c35964033c7ac8aafe74c67a1921b7fcd3f9491df643ac17fd8f` | VERIFIED |
| Release page cited | `https://github.com/MisterZtr/LineageOS_gsi/releases/tag/v2026.01.05-lineage22.2` | — | — | VERIFIED |
| mtkclient | `https://github.com/bkerler/mtkclient` at commit `118a000a83ea31c4f427fe5225abfe964546e05e` + local patch | — | per-file loader hashes in §3 | VERIFIED |
| Android Platform-Tools | Google, fetched by the setup script; no pinned version or hash | — | — | VERIFIED |
| Python, py7zr 1.1.4, pyusb 1.3.1 | PyPI / python.org via the bootstrap script | — | — | VERIFIED |
| libwdi 1.5.1 | Bundled source zip + prebuilt helper exe in-tree | — | a local build manifest exists | VERIFIED |

Download hardening worth copying: the archive fetch requires the final redirect to be HTTPS on a
`*.sourceforge.net` host, rejects a `Content-Length` other than the expected size, aborts as soon as more
bytes than expected arrive, verifies the archive hash before extraction, requires the archive to contain
exactly one non-symlink member with the expected name and uncompressed size, and verifies the extracted
image again before it is published into place from a temporary staging directory. At least ~3.52 GB free is
required for archive + image.

---

## 10. User-facing flow and safety checks

GUI layout (VERIFIED): a tabbed "workbench" with (1) Backup · Unlock · OS, (2) Setup/readiness, (3) Connect ·
Install apps; plus a separate fully-simulated installer preview that cannot run external processes, and a
CLI menu (USB driver status, fastboot device list, fastboot variable dump, preloader→fastboot entry, verify
an existing backup, copy a backup, generate a SHA-256 manifest — deliberately *excluding* dumping and
unlocking). UI languages: Korean, English, Japanese; switching language preserves entered values and is
locked while work is in progress.

Main sequence presented to the operator:

1. Choose target serial and a **new, non-existent** backup folder with ≥ 35 GiB free (NAS paths allowed).
2. Run the readiness/preflight check; each failed item is shown with a suggested fix and blocks the run.
3. Run backup-first workflow: dump and verify.
4. Reconnect USB and power when prompted ("waiting for device").
5. Unlock: match device identity and stock seccfg against the backup, write the single validated 512-byte
   V4 unlock record, re-read the whole 8 MiB partition and verify.
6. Power-cycle again as prompted; confirm fastboot detection.
7. Optionally install the OS: slot/mode/snapshot checks, then `system_a`, `userdata`, `vbmeta_a` in order.
8. After Android first-boot setup and USB-debugging authorization: wireless ADB discovery/pairing (6-digit
   code), APK hash verification, mute configuration, app install, console launch.

Safety checks worth reproducing (all VERIFIED):

- Fail-closed on any mismatch of identity, GPT, hash, partition size, mode, or read-back; later steps are
  never attempted after a failure (e.g. a failed system flash must not reach the userdata format).
- Backup directory must not already exist (no overwrite); dumps are written to `.partial` names and only
  renamed after the exact expected byte count is present and hashed.
- Dump coverage and exclusions are recorded in a session status JSON together with hwcode, eMMC CID,
  region sizes and the per-partition GPT entries; the install/unlock steps refuse to run unless that
  record says the dump completed and the hardware code matches.
- GPT is re-read in full and both its header CRC and entry-array CRC are verified; the unlock step requires
  the live GPT, live seccfg, and live eMMC CID to be byte-identical to the backup's.
- Only one flash write per unlock session, with address/length/type/payload all pinned; a mismatch raises
  instead of writing.
- The unlock candidate record is cryptographically re-parsed before and after writing, and the bytes
  outside the lock-state fields must be unchanged relative to the original record.
- Symlinks, junctions, path traversal and odd path components are rejected when verifying or copying
  backups; manifests must list exactly the files present.
- Dumps larger than free space are refused (regions total + 1 GiB headroom).
- Fastboot actions require exactly one connected device matching the chosen serial.
- ADB actions re-verify model, serial and `sys.boot_completed` before every state change, and read back
  each setting they change.
- Explicit, separate authorization flags for destructive actions (userdata erase; reader-sound-producing
  factory mode).
- The preview/simulation path is architecturally prevented from touching devices.

ADB "mute and install" specifics (VERIFIED interop): confirm `ro.product.model` = `Npay_connect`,
`ro.serialno` = chosen serial, `sys.boot_completed` = 1; mute media by sending keyevent **164**
(KEYCODE_VOLUME_MUTE) and confirming `STREAM_MUSIC` shows muted in `dumpsys audio`; set Do Not Disturb via
`cmd notification set_dnd none` and confirm `settings get global zen_mode` = 2; set
`settings put system sound_effects_enabled 0` and `lockscreen_sounds_enabled 0` and read both back; verify
each APK's SHA-256 against a manifest; install; confirm with `pm path <package>`; launch
`local.son.connectconsole/.MainActivity`.

---

## Open questions

1. The brief's device (Rockchip RK-class, Android 17, Magisk, EROFS, MaskROM) does not match this source at
   all — is the Rust tool really targeting the same Naver Pay Connect hardware, or a different unit?
2. Stock Android version, kernel version, vendor VNDK/SELinux level, RAM and exact eMMC capacity of the
   Connect are all unrecorded — they must be read from a real device.
3. The actual GPT (offsets, sizes, full partition list) and the `super` size are device-specific and absent
   from the repo; a reimplementation must dump them, not hardcode them.
4. Whether anything newer than Android 15 (LineageOS 22.2) boots on this device is untested; no Android 16
   or 17 GSI evidence exists, and AVB is only disabled, never re-signed.
5. Restore-to-stock has never been validated by the source author, and RPMB / secure-element / payment-key
   state is explicitly outside the backup — can a flashed unit ever be returned to a working payment state?
6. No Tasker-style broadcast intents, webhooks, or any public LED API exist in the source; the LED control
   surface is the root helper's abstract socket only. The intent/webhook layer is entirely new design.
7. Per-channel `max_brightness` values, whether the LED channels support hardware blink/trigger attributes,
   and what the "face" zone physically is, are all unknown.
8. Reader buzzer silencing on firmware XR0012 is unsolved; any LED/reader app that switches reader modes may
   audibly beep.
