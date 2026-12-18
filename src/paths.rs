//! Project folder layout. Everything created at runtime lives in these folders under the root.
//!
//! | Folder | Contents |
//! |---|---|
//! | `downloads/` | All external files and tools (Loader, GSI, Magisk, Zadig …) |
//! | `backup/`    | Device backups (private; the only way back to stock) |
//! | `output/`    | Build results, diagnostics, logs, local AVB key |
//! | `.work/`     | Scratch (safe to delete) |

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Paths {
    pub root: PathBuf,
    pub downloads: PathBuf,
    pub backup: PathBuf,
    pub output: PathBuf,
    pub logs: PathBuf,
    pub work: PathBuf,
}

static PATHS: OnceLock<Paths> = OnceLock::new();

/// Root: NPC_HOME → source tree above the executable (Cargo.toml + src/) → current dir (if a source tree) → executable dir.
fn find_root() -> PathBuf {
    if let Some(h) = std::env::var_os("NPC_HOME") {
        return PathBuf::from(h);
    }
    let is_tree = |d: &Path| d.join("Cargo.toml").is_file() && d.join("src").is_dir();
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).and_then(|e| e.parent().map(Path::to_path_buf));
    if let Some(dir) = &exe_dir
        && let Some(d) = dir.ancestors().find(|d| is_tree(d))
    {
        return d.to_path_buf();
    }
    if let Ok(cwd) = std::env::current_dir()
        && is_tree(&cwd)
    {
        return cwd;
    }
    exe_dir.unwrap_or_else(|| PathBuf::from("."))
}

pub fn get() -> &'static Paths {
    PATHS.get_or_init(|| {
        let root = find_root();
        let downloads = root.join("downloads");
        let output = root.join("output");
        Paths { downloads, backup: root.join("backup"), logs: output.join("logs"), output, work: root.join(".work"), root }
    })
}

impl Paths {
    /// Creates the base folders; backup/ is private (700).
    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [&self.downloads, &self.backup, &self.output, &self.work] {
            std::fs::create_dir_all(d)?;
        }
        private_dir(&self.backup);
        Ok(())
    }

    /// Path relative to the root (for display).
    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).display().to_string()
    }
}

/// Makes a path unreadable by other users (Unix only).
pub fn private_dir(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = p;
}
