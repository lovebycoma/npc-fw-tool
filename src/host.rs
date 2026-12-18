//! Host-side tasks: free space, USB access (Linux), WinUSB driver (Windows).
//! Never changes system settings permanently; the temporary Linux udev rule lives in /run and is removed on exit.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Free bytes on the disk holding the path.
#[cfg(unix)]
pub fn free_space(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a NUL-terminated path, s is a writable struct.
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(windows)]
pub fn free_space(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: w is a NUL-terminated UTF-16 path.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

#[cfg(not(any(unix, windows)))]
pub fn free_space(_p: &Path) -> Option<u64> {
    None
}

pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    }
}

// ------------------------------------------------------- Linux udev rule ---

pub const UDEV_RULE: &str = "/run/udev/rules.d/70-npc-mtk.rules";
static RULE_ADDED: AtomicBool = AtomicBool::new(false);

/// Shell command that adds the temporary rule (run via sudo). ID_MM_DEVICE_IGNORE keeps ModemManager from probing
/// the CDC-ACM port with AT commands, which would break the preloader handshake.
pub fn udev_add_script() -> String {
    format!(
        "mkdir -p /run/udev/rules.d && printf '%s\\n' 'SUBSYSTEMS==\"usb\", ATTRS{{idVendor}}==\"0e8d\", MODE=\"0666\", ENV{{ID_MM_DEVICE_IGNORE}}=\"1\"' > {UDEV_RULE} \
         && udevadm control --reload-rules && udevadm trigger --subsystem-match=usb --attr-match=idVendor=0e8d && udevadm settle"
    )
}

/// Adds the temporary rule via sudo (terminal outside the TUI); cleanup() removes it on exit.
pub fn udev_add_interactive() -> bool {
    let ok = std::process::Command::new("sudo").args(["sh", "-c", &udev_add_script()]).status().map(|s| s.success()).unwrap_or(false);
    if ok {
        RULE_ADDED.store(true, Ordering::SeqCst);
    }
    ok
}

/// Call at exit: reverts temporary changes.
pub fn cleanup() {
    if RULE_ADDED.swap(false, Ordering::SeqCst) {
        let script = format!("rm -f {UDEV_RULE}; udevadm control --reload-rules");
        let ok = std::process::Command::new("sudo").args(["sh", "-c", &script]).status().map(|s| s.success()).unwrap_or(false);
        let msg = if ok { crate::tr!("host-udev-removed").to_string() } else { crate::tr!("host-udev-remove-failed", UDEV_RULE) };
        println!("{msg}");
    }
}

// --------------------------------------------------------------- Windows ---

/// Runs Zadig (triggers a UAC prompt).
pub fn launch_zadig(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // Must go through `start` to get the UAC elevation prompt.
        std::process::Command::new("cmd").args(["/C", "start", ""]).arg(path).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(std::io::Error::other("Zadig is Windows-only"))
    }
}
