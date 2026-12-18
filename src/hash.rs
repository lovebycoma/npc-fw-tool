//! SHA-256 and SHA256SUMS files.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// Hashes a file, calling `progress(bytes_read)` periodically; an Err from it aborts.
pub fn sha256_file(path: &Path, progress: &mut dyn FnMut(u64) -> Result<()>) -> Result<String> {
    let mut f = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 4 << 20];
    let mut done = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        progress(done)?;
    }
    Ok(hex(&h.finalize()))
}

/// Parses SHA256SUMS ("<hash>  <name>" lines) into name → hash.
pub fn read_sums(path: &Path) -> Result<BTreeMap<String, String>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut m = BTreeMap::new();
    for line in text.lines() {
        let Some((h, name)) = line.split_once(' ') else { continue };
        let name = name.trim_start_matches([' ', '*']);
        if h.len() != 64 || name.is_empty() {
            bail!("bad line in {}: {line}", path.display());
        }
        m.insert(name.to_string(), h.to_string());
    }
    Ok(m)
}

pub fn write_sums(path: &Path, sums: &BTreeMap<String, String>) -> Result<()> {
    let text: String = sums.iter().map(|(n, h)| format!("{h}  {n}\n")).collect();
    std::fs::write(path, text)?;
    Ok(())
}
