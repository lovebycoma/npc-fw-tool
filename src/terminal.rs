//! Opening the program without a terminal (e.g. double-click in a Linux file manager) relaunches it in the
//! desktop's default terminal. Windows already gives a double-clicked .exe its own console.

use std::io::IsTerminal;
use std::process::Command;

/// Set in the relaunched process: prevents loops and keeps the window open after an error.
const SPAWNED: &str = "PLF_SPAWNED_TERMINAL";

/// Relaunches in a terminal when started without one. Returns true if the caller should exit now.
pub fn ensure() -> bool {
    if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() || std::env::var_os(SPAWNED).is_some() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let args: Vec<String> = std::env::args().skip(1).collect();
        for (term, pre) in candidates() {
            let mut c = Command::new(&term);
            c.args(&pre).arg(&exe).args(&args).env(SPAWNED, "1");
            if c.spawn().is_ok() {
                return true;
            }
        }
    }
    false
}

/// Terminals to try, most specific first: (program, arguments before the command)
#[cfg(target_os = "linux")]
fn candidates() -> Vec<(String, Vec<&'static str>)> {
    let mut v: Vec<(String, Vec<&str>)> = vec![("xdg-terminal-exec".into(), vec![])];
    if let Ok(t) = std::env::var("TERMINAL")
        && !t.trim().is_empty()
    {
        v.push((t, vec!["-e"]));
    }
    v.push(("x-terminal-emulator".into(), vec!["-e"]));
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    let gnome = [("ptyxis", vec!["--"]), ("kgx", vec!["--"]), ("gnome-terminal", vec!["--"])];
    let kde = [("konsole", vec!["-e"])];
    let xfce = [("xfce4-terminal", vec!["-x"])];
    let rest: [(&str, Vec<&str>); 8] = [
        ("kitty", vec![]),
        ("alacritty", vec!["-e"]),
        ("foot", vec![]),
        ("wezterm", vec!["start", "--"]),
        ("tilix", vec!["-e"]),
        ("mate-terminal", vec!["-x"]),
        ("lxterminal", vec!["-e"]),
        ("xterm", vec!["-e"]),
    ];
    let mut add = |list: &[(&str, Vec<&'static str>)]| v.extend(list.iter().map(|(t, a)| (t.to_string(), a.clone())));
    if desktop.contains("kde") {
        add(&kde);
    } else if desktop.contains("xfce") {
        add(&xfce);
    } else {
        add(&gnome);
    }
    add(&gnome);
    add(&kde);
    add(&xfce);
    add(&rest);
    v
}

/// True when closing this process closes its window: relaunched by `ensure`, or a Windows console owned by us alone.
pub fn owns_window() -> bool {
    if std::env::var_os(SPAWNED).is_some() {
        return true;
    }
    #[cfg(windows)]
    {
        let mut ids = [0u32; 2];
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { windows_sys::Win32::System::Console::GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
        return n == 1;
    }
    #[allow(unreachable_code)]
    false
}

/// After a fatal error, waits for Enter so the window doesn't vanish.
pub fn pause_on_error() {
    if owns_window() {
        eprintln!("\n{}", crate::i18n::get("ui-press-enter-exit"));
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
    }
}
