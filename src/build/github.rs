//! Downloads from the latest GitHub release (Magisk, microG).
//!
//! Each build queries releases/latest and verifies the per-asset digest (sha256) from GitHub.
//! A `<file>.sha256` sidecar lets offline builds re-verify and use the newest downloaded file.

use crate::download;
use crate::tr;
use crate::ui::Ctx;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

/// Downloaded (or just fetched) file.
#[derive(Clone, Debug)]
pub struct Asset {
    pub path: PathBuf,
}

impl Asset {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// Release asset to fetch.
pub struct Source {
    /// "owner/repo"
    pub repo: &'static str,
    /// Display name ("Magisk", "microG Services")
    pub label: &'static str,
    /// Asset name filter (also used to find downloaded files)
    pub matches: fn(&str) -> bool,
}

/// First matching asset of the latest release (name, url, sha256).
fn latest(src: &Source) -> Result<(String, String, String)> {
    let api = format!("https://api.github.com/repos/{}/releases/latest", src.repo);
    let v: serde_json::Value = serde_json::from_str(&download::get_text(&api)?)?;
    let assets = v["assets"].as_array().with_context(|| format!("no assets in the {} release", src.repo))?;
    for a in assets {
        let name = a["name"].as_str().unwrap_or_default();
        if (src.matches)(name) && !name.contains('/') && !name.contains('\\') && !name.contains("..") {
            let url = a["browser_download_url"].as_str().context("no download url")?;
            let sha = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).context("no sha256 digest")?;
            if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
                bail!("bad sha256 digest {sha}");
            }
            return Ok((name.to_string(), url.to_string(), sha.to_ascii_lowercase()));
        }
    }
    bail!("no matching file in the latest {} release", src.repo)
}

/// Version order from the numbers in a name ("Magisk-v31.1.apk" -> [31, 1]).
fn version_key(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap_or(0)).collect()
}

/// Newest downloaded file (with a matching .sha256).
pub fn newest_local(src: &Source, dir: &Path) -> Option<Asset> {
    let mut v: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (src.matches)(&n).then(|| (version_key(&n), e.path()))
        })
        .collect();
    v.sort();
    v.into_iter().rev().find_map(|(_, path)| {
        let sha = std::fs::read_to_string(sidecar(&path)).ok()?.trim().to_string();
        download::verify_quiet(&path, &sha).then_some(Asset { path })
    })
}

fn sidecar(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".sha256");
    PathBuf::from(s)
}

/// Prepare the latest file (verify if already downloaded; offline, use the cached one).
pub fn resolve(ctx: &Ctx, src: &Source, dir: &Path) -> Result<Asset> {
    match latest(src) {
        Ok((name, url, sha)) => {
            ctx.info(tr!("github-latest", src.label, &name));
            let path = download::fetch_named(ctx, &name, &url, Some(&sha), dir)?;
            std::fs::write(sidecar(&path), format!("{sha}\n"))?;
            Ok(Asset { path })
        }
        Err(e) => match newest_local(src, dir) {
            Some(a) => {
                ctx.warn(tr!("github-offline", src.label, &a.name(), &format!("{e:#}")));
                Ok(a)
            }
            None => Err(e.context(tr!("github-latest-failed", src.label))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_sort() {
        assert!(version_key("Magisk-v31.1.apk") > version_key("Magisk-v30.6.apk"));
        assert!(version_key("com.google.android.gms-250932030.apk") > version_key("com.google.android.gms-240913007.apk"));
    }
}
