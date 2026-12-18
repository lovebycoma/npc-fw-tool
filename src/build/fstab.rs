//! Adapt the stock vendor fstab for the GSI (ref: kyseong00/toss-front-lineageos-builder).
//!
//! - Kept logical partitions (system, vendor, odm): drop avb, avb=..., avb_keys=...
//! - Other logical partition lines (product, system_ext): removed
//! - /data: drop dirsync (stock kernel rejects it on the final mount) and encryption/checkpoint options
//!   (the GSI starts with unencrypted userdata)
//!
//! Unchanged lines are kept byte-for-byte.

use anyhow::{Result, bail};

const DROP_LOGICAL: &[&str] = &["avb", "avb=", "avb_keys="];
const DROP_DATA_FLAGS: &[&str] =
    &["fileencryption=", "keydirectory=", "metadata_encryption=", "checkpoint=", "encryptable=", "forceencrypt=", "forcefdeorfbe="];

fn drop<'a>(items: &[&'a str], prefixes: &[&str]) -> (Vec<&'a str>, Vec<&'a str>) {
    items.iter().partition(|it| !prefixes.iter().any(|p| **it == *p || (p.ends_with('=') && it.starts_with(p))))
}

/// (new fstab, description of changes)
pub fn patch(stock: &str, keep: &[&str]) -> Result<(String, Vec<String>)> {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let mut seen = Vec::new();
    let mut seen_data = false;
    for line in stock.lines() {
        let s = line.trim();
        let f: Vec<&str> = s.split_whitespace().collect();
        if s.is_empty() || s.starts_with('#') || f.len() < 5 {
            out.push(line.to_string());
            continue;
        }
        let (dev, mnt, typ, opts, flags) = (f[0], f[1], f[2], f[3], f[4]);
        let fl: Vec<&str> = flags.split(',').collect();
        if fl.contains(&"logical") {
            if !keep.contains(&dev) {
                notes.push(format!("dropped logical partition line: {dev}"));
                continue;
            }
            let (fl, gone) = drop(&fl, DROP_LOGICAL);
            if !gone.is_empty() {
                notes.push(format!("{dev}: removed {}", gone.join(",")));
            }
            seen.push(dev);
            out.push(format!("{dev} {mnt} {typ} {opts} {}", fl.join(",")));
            continue;
        }
        if mnt == "/data" {
            let ol: Vec<&str> = opts.split(',').collect();
            let (ol, gone_o) = drop(&ol, &["dirsync"]);
            let (fl, gone_f) = drop(&fl, DROP_DATA_FLAGS);
            if !gone_o.is_empty() || !gone_f.is_empty() {
                notes.push(format!("/data: removed {}", [gone_o, gone_f].concat().join(",")));
            }
            seen_data = true;
            out.push(format!("{dev} {mnt} {typ} {} {}", ol.join(","), fl.join(",")));
            continue;
        }
        out.push(line.to_string());
    }
    let missing: Vec<&&str> = keep.iter().filter(|k| !seen.contains(k)).collect();
    if !missing.is_empty() {
        bail!("stock fstab has no line for: {missing:?}");
    }
    if !seen_data {
        bail!("stock fstab has no /data line");
    }
    let text = out.join("\n") + "\n";
    for l in text.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 5 && f[4].contains("logical") && f[4].split(',').any(|t| t.starts_with("avb")) {
            bail!("avb flag left on a logical partition");
        }
        if f.len() >= 5 && f[1] == "/data" && (l.contains("dirsync") || l.contains("fileencryption=")) {
            bail!("/data still has dirsync or encryption");
        }
    }
    Ok((text, notes))
}

/// Pad with a trailing comment line to the original length (for a same-size overwrite inside ext4).
/// fs_mgr skips lines starting with '#'.
pub fn pad_to(text: &str, len: usize) -> Result<Vec<u8>> {
    let mut b = text.as_bytes().to_vec();
    if b.len() > len {
        bail!("patched fstab is longer than the original");
    }
    match len - b.len() {
        0 => {}
        1 => b.push(b'\n'),
        d => {
            b.extend(std::iter::repeat_n(b'#', d - 1));
            b.push(b'\n');
        }
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOCK: &str = "# comment\n\
system /system ext4 ro,barrier=1 wait,avb=vbmeta,logical,first_stage_mount\n\
product /product ext4 ro wait,avb,logical,first_stage_mount\n\
/dev/block/by-name/userdata /data f2fs noatime,nosuid,dirsync latemount,wait,fileencryption=aes-256-xts,checkpoint=fs\n\
vendor /vendor ext4 ro wait,avb,logical\n\
odm /odm ext4 ro wait,avb_keys=/x,logical\n";

    #[test]
    fn patches_and_pads() {
        let (t, notes) = patch(STOCK, &["system", "vendor", "odm"]).unwrap();
        assert!(!t.contains("product"));
        assert!(t.contains("system /system ext4 ro,barrier=1 wait,logical,first_stage_mount\n"));
        assert!(t.contains("/data f2fs noatime,nosuid latemount,wait\n"));
        assert_eq!(notes.len(), 5);
        let p = pad_to(&t, STOCK.len()).unwrap();
        assert_eq!(p.len(), STOCK.len());
        assert!(String::from_utf8(p).unwrap().ends_with("#\n"));
        // Already patched: keep (idempotent)
        assert_eq!(patch(&t, &["system", "vendor", "odm"]).unwrap().0, t);
    }
}
