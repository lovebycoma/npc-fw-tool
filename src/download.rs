//! Pinned-hash downloads: every external file goes to downloads/ and is checked with SHA-256.
//! Resumes interrupted downloads (.part); a hash mismatch deletes and re-downloads.

use crate::ui::Ctx;
use crate::{hash, tr};
use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct Pinned {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        // With a non-browser UA, SourceForge redirects straight to a mirror.
        .user_agent("Wget/1.21")
        .http_status_as_error(false)
        .build()
        .into()
}

/// Small text response (JSON etc.).
pub fn get_text(url: &str) -> Result<String> {
    let mut r = agent().get(url).call().with_context(|| url.to_string())?;
    if r.status().as_u16() != 200 {
        bail!("HTTP {} {url}", r.status().as_u16());
    }
    Ok(r.body_mut().with_config().limit(16 << 20).read_to_string()?)
}

/// Only checks an already downloaded file (None if missing).
pub fn cached(p: &Pinned, dir: &Path) -> Option<PathBuf> {
    let dest = dir.join(p.name);
    dest.is_file().then_some(dest)
}

/// Downloads and returns the path; reuses an existing file whose hash matches.
pub fn fetch(ctx: &Ctx, p: &Pinned, dir: &Path) -> Result<PathBuf> {
    fetch_named(ctx, p.name, p.url, Some(p.sha256), dir)
}

/// sha256 None skips verification (hash from the same source, e.g. kernel sha256sums; the caller checks).
pub fn fetch_named(ctx: &Ctx, name: &str, url: &str, sha256: Option<&str>, dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let dest = dir.join(name);
    if dest.is_file() {
        if let Some(want) = sha256 {
            let size = std::fs::metadata(&dest)?.len();
            let label = tr!("dl-verify", name);
            let got = hash::sha256_file(&dest, &mut |d| {
                ctx.progress(&label, d, size);
                ctx.check()
            })?;
            ctx.progress_clear();
            if got == want {
                ctx.ok(tr!("dl-cached", name));
                return Ok(dest);
            }
            ctx.warn(tr!("dl-hash-redownload", name));
        } else {
            return Ok(dest);
        }
        std::fs::remove_file(&dest)?;
    }
    let part = dir.join(format!("{name}.part"));
    let mut last_err = None;
    for attempt in 1..=4 {
        ctx.check()?;
        match download_once(ctx, name, url, &part) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                if e.is::<crate::ui::Cancelled>() {
                    return Err(e);
                }
                ctx.warn(tr!("dl-retry", name, &attempt.to_string(), &format!("{e:#}")));
                last_err = Some(e);
                ctx.sleep(Duration::from_secs(3))?;
            }
        }
    }
    if let Some(e) = last_err {
        return Err(e.context(tr!("dl-failed", url)));
    }
    ctx.progress_clear();
    if let Some(want) = sha256 {
        let size = std::fs::metadata(&part)?.len();
        let label = tr!("dl-verify", name);
        let got = hash::sha256_file(&part, &mut |d| {
            ctx.progress(&label, d, size);
            ctx.check()
        })?;
        ctx.progress_clear();
        if got != want {
            let bad = dir.join(format!("{name}.bad"));
            let _ = std::fs::rename(&part, &bad);
            bail!(tr!("dl-hash-mismatch", name, want, &got));
        }
    }
    std::fs::rename(&part, &dest)?;
    ctx.ok(tr!("dl-done", name));
    Ok(dest)
}

fn download_once(ctx: &Ctx, name: &str, url: &str, part: &Path) -> Result<()> {
    let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let mut req = agent().get(url);
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let mut resp = req.call().map_err(|e| anyhow!("{e}"))?;
    let status = resp.status().as_u16();
    let (append, offset) = match status {
        206 => (true, have),
        200 => (false, 0),
        416 if have > 0 => return Ok(()), // already complete
        s => bail!("HTTP {s}"),
    };
    let len: Option<u64> = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
    let total = len.map(|l| l + offset).unwrap_or(0);
    let mut f = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(part)?;
    let mut r = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = offset;
    let label = tr!("dl-progress", name);
    loop {
        ctx.check()?;
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        done += n as u64;
        ctx.progress(&label, done, total);
    }
    f.flush()?;
    if total > 0 && done != total {
        bail!("short download ({done} of {total} bytes)");
    }
    Ok(())
}

/// Quietly checks an existing file's hash (no progress).
pub fn verify_quiet(path: &Path, sha256: &str) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).is_ok() && hash::hex(&h.finalize()) == sha256
}
