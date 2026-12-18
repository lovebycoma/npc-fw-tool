//! Android boot.img (header v0-v2) parse/rebuild, newc cpio, gzip.
//! Replaces unpack_bootimg / mkbootimg; the id field is the same SHA-1 as mkbootimg.

use anyhow::{Result, bail};
use sha1::{Digest, Sha1};
use std::io::{Read, Write};

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn pad(n: usize, page: usize) -> usize {
    n.div_ceil(page) * page
}

#[derive(Clone, Debug)]
pub struct BootImage {
    /// First page; to_bytes only updates the sizes and id.
    pub header: Vec<u8>,
    pub version: u32,
    pub page: usize,
    pub kernel: Vec<u8>,
    pub ramdisk: Vec<u8>,
    pub second: Vec<u8>,
    pub recovery_dtbo: Vec<u8>,
    pub dtb: Vec<u8>,
}

impl BootImage {
    pub fn parse(data: &[u8]) -> Result<BootImage> {
        if data.len() < 1660 || &data[..8] != b"ANDROID!" {
            bail!("not an Android boot image");
        }
        let version = u32le(data, 40);
        if version > 2 {
            bail!("boot header v{version} is not supported");
        }
        let page = u32le(data, 36) as usize;
        if !page.is_power_of_two() || !(2048..=16384).contains(&page) {
            bail!("unexpected page size {page}");
        }
        let mut off = page;
        let mut take = |size: usize| -> Result<Vec<u8>> {
            let Some(s) = data.get(off..off + size) else { bail!("boot image truncated") };
            off += pad(size, page);
            Ok(s.to_vec())
        };
        let kernel = take(u32le(data, 8) as usize)?;
        let ramdisk = take(u32le(data, 16) as usize)?;
        let second = take(u32le(data, 24) as usize)?;
        let recovery_dtbo = if version >= 1 { take(u32le(data, 1632) as usize)? } else { vec![] };
        let dtb = if version == 2 { take(u32le(data, 1648) as usize)? } else { vec![] };
        Ok(BootImage { header: data[..page].to_vec(), version, page, kernel, ramdisk, second, recovery_dtbo, dtb })
    }

    fn sections(&self) -> Vec<&[u8]> {
        let mut v: Vec<&[u8]> = vec![&self.kernel, &self.ramdisk, &self.second];
        if self.version >= 1 {
            v.push(&self.recovery_dtbo);
        }
        if self.version == 2 {
            v.push(&self.dtb);
        }
        v
    }

    /// Serialize with updated sizes and id (each section page-aligned).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut h = self.header.clone();
        h[8..12].copy_from_slice(&(self.kernel.len() as u32).to_le_bytes());
        h[16..20].copy_from_slice(&(self.ramdisk.len() as u32).to_le_bytes());
        h[24..28].copy_from_slice(&(self.second.len() as u32).to_le_bytes());
        if self.version >= 1 {
            h[1632..1636].copy_from_slice(&(self.recovery_dtbo.len() as u32).to_le_bytes());
        }
        if self.version == 2 {
            h[1648..1652].copy_from_slice(&(self.dtb.len() as u32).to_le_bytes());
        }
        let mut sha = Sha1::new();
        for s in self.sections() {
            sha.update(s);
            sha.update((s.len() as u32).to_le_bytes());
        }
        h[576..608].fill(0);
        h[576..596].copy_from_slice(&sha.finalize());
        let mut out = h;
        for s in self.sections() {
            out.extend_from_slice(s);
            out.resize(pad(out.len(), self.page), 0);
        }
        out
    }
}

// ------------------------------------------------------------------ cpio ---

/// newc cpio entry. `fields` are the 13 header values (ino, mode, uid, gid, nlink, mtime, filesize,
/// devmajor, devminor, rdevmajor, rdevminor, namesize, check).
#[derive(Clone, Debug)]
pub struct CpioEntry {
    pub fields: [u32; 13],
    pub name: String,
    pub data: Vec<u8>,
}

impl CpioEntry {
    pub fn new(name: &str, mode: u32, data: Vec<u8>) -> Self {
        let nlink = if mode & 0o170000 == 0o040000 { 2 } else { 1 };
        CpioEntry { fields: [0, mode, 0, 0, nlink, 0, 0, 0, 0, 0, 0, 0, 0], name: name.into(), data }
    }
}

pub fn cpio_parse(raw: &[u8]) -> Result<Vec<CpioEntry>> {
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        if raw.get(i..i + 6) != Some(b"070701") {
            bail!("ramdisk is not a newc cpio archive");
        }
        let mut f = [0u32; 13];
        for (k, v) in f.iter_mut().enumerate() {
            let s = std::str::from_utf8(&raw[i + 6 + 8 * k..i + 14 + 8 * k])?;
            *v = u32::from_str_radix(s, 16)?;
        }
        let (namesize, filesize) = (f[11] as usize, f[6] as usize);
        let Some(nb) = raw.get(i + 110..i + 110 + namesize.saturating_sub(1)) else { bail!("cpio truncated") };
        let name = String::from_utf8_lossy(nb).into_owned();
        let j = (i + 110 + namesize + 3) & !3;
        let Some(body) = raw.get(j..j + filesize) else { bail!("cpio truncated") };
        i = (j + filesize + 3) & !3;
        let end = name == "TRAILER!!!";
        out.push(CpioEntry { fields: f, name, data: body.to_vec() });
        if end {
            return Ok(out);
        }
    }
}

/// Write entries as newc cpio, appending TRAILER!!! if missing and numbering empty inodes in order.
pub fn cpio_build(entries: &[CpioEntry]) -> Vec<u8> {
    let mut b = Vec::new();
    let trailer = CpioEntry::new("TRAILER!!!", 0, vec![]);
    let need_trailer = entries.last().is_none_or(|e| e.name != "TRAILER!!!");
    let mut ino = 300000u32;
    for e in entries.iter().chain(need_trailer.then_some(&trailer)) {
        let mut f = e.fields;
        f[6] = e.data.len() as u32;
        f[11] = e.name.len() as u32 + 1;
        if f[0] == 0 && e.name != "TRAILER!!!" {
            ino += 1;
            f[0] = ino;
        }
        b.extend_from_slice(b"070701");
        for v in f {
            b.extend_from_slice(format!("{v:08X}").as_bytes());
        }
        b.extend_from_slice(e.name.as_bytes());
        b.push(0);
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend_from_slice(&e.data);
        b.resize(b.len().next_multiple_of(4), 0);
    }
    b
}

pub fn gunzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(data).read_to_end(&mut out)?;
    Ok(out)
}

/// gzip at max compression with mtime 0 (reproducible).
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::best());
    e.write_all(data).expect("write to Vec");
    e.finish().expect("write to Vec")
}

/// One file from the boot.img ramdisk (gzip cpio).
pub fn ramdisk_file(img: &BootImage, name: &str) -> Result<Vec<u8>> {
    let entries = cpio_parse(&gunzip(&img.ramdisk)?)?;
    match entries.into_iter().find(|e| e.name == name) {
        Some(e) => Ok(e.data),
        None => bail!("{name} not in ramdisk"),
    }
}

/// New boot image with one ramdisk file replaced (other sections and header values unchanged).
pub fn replace_ramdisk_file(img: &BootImage, name: &str, content: &[u8]) -> Result<BootImage> {
    if img.ramdisk.get(..2) != Some(&[0x1f, 0x8b]) {
        bail!("ramdisk is not gzip compressed");
    }
    let mut entries = cpio_parse(&gunzip(&img.ramdisk)?)?;
    let hits: Vec<_> = entries.iter_mut().filter(|e| e.name == name).collect();
    if hits.len() != 1 {
        bail!("{name} not found exactly once in the ramdisk");
    }
    for e in hits {
        e.data = content.to_vec();
    }
    let mut out = img.clone();
    out.ramdisk = gzip(&cpio_build(&entries));
    Ok(out)
}
