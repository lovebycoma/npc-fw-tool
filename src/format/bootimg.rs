//! Android boot.img (header v0-v4), vendor_boot.img (v3-v4), newc cpio, gzip, lz4-legacy.
//! Replaces unpack_bootimg / mkbootimg; the v0-v2 id field is the same SHA-1 as mkbootimg.

use super::erofs;
use anyhow::{Result, bail};
use sha1::{Digest, Sha1};
use std::io::{Read, Write};

const LZ4_LEGACY_MAGIC: [u8; 4] = [0x02, 0x21, 0x4c, 0x18];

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
        if version > 4 {
            bail!("boot header v{version} is not supported");
        }
        let (page, kernel_sz, ramdisk_sz, second_sz, dtbo_sz, dtb_sz) = if version >= 3 {
            (4096usize, u32le(data, 8) as usize, u32le(data, 12) as usize, 0usize, 0usize, 0usize)
        } else {
            let page = u32le(data, 36) as usize;
            if !page.is_power_of_two() || !(2048..=16384).contains(&page) {
                bail!("unexpected page size {page}");
            }
            (
                page,
                u32le(data, 8) as usize,
                u32le(data, 16) as usize,
                u32le(data, 24) as usize,
                if version >= 1 { u32le(data, 1632) as usize } else { 0 },
                if version == 2 { u32le(data, 1648) as usize } else { 0 },
            )
        };
        let mut off = page;
        let mut take = |size: usize| -> Result<Vec<u8>> {
            let Some(s) = data.get(off..off + size) else { bail!("boot image truncated") };
            off += pad(size, page);
            Ok(s.to_vec())
        };
        let kernel = take(kernel_sz)?;
        let ramdisk = take(ramdisk_sz)?;
        let second = take(second_sz)?;
        let recovery_dtbo = take(dtbo_sz)?;
        let dtb = take(dtb_sz)?;
        Ok(BootImage { header: data[..page].to_vec(), version, page, kernel, ramdisk, second, recovery_dtbo, dtb })
    }

    fn sections(&self) -> Vec<&[u8]> {
        if self.version >= 3 {
            return vec![&self.kernel, &self.ramdisk];
        }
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
        if self.version >= 3 {
            h[12..16].copy_from_slice(&(self.ramdisk.len() as u32).to_le_bytes());
        } else {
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
        }
        let mut out = h;
        for s in self.sections() {
            out.extend_from_slice(s);
            out.resize(pad(out.len(), self.page), 0);
        }
        out
    }
}

/// Android `vendor_boot.img` (v3/v4): supports replacing the first (platform) ramdisk entry cleanly.
#[derive(Clone, Debug)]
pub struct VendorBootImage {
    pub header: Vec<u8>,
    pub version: u32,
    pub page: usize,
    pub platform_ramdisk: Vec<u8>,
    pub tail_ramdisks: Vec<u8>,
    pub dtb: Vec<u8>,
    pub table: Vec<u8>,
    pub table_entry_size: usize,
    pub bootconfig: Vec<u8>,
}

impl VendorBootImage {
    pub fn parse(data: &[u8]) -> Result<VendorBootImage> {
        if data.len() < 2128 || &data[..8] != b"VNDRBOOT" {
            bail!("not a vendor_boot image");
        }
        let version = u32le(data, 8);
        if !(3..=4).contains(&version) {
            bail!("vendor_boot header v{version} is not supported");
        }
        let page = u32le(data, 12) as usize;
        if !page.is_power_of_two() || !(2048..=16384).contains(&page) {
            bail!("unexpected vendor_boot page size {page}");
        }
        let vr_sz = u32le(data, 24) as usize;
        let hdr_sz = pad(u32le(data, 2096) as usize, page);
        let dtb_sz = u32le(data, 2100) as usize;
        let (tbl_sz, tbl_num, tbl_esz, bc_sz) = if version == 4 {
            (u32le(data, 2112) as usize, u32le(data, 2116) as usize, u32le(data, 2120) as usize, u32le(data, 2124) as usize)
        } else {
            (0, 0, 0, 0)
        };
        let mut off = hdr_sz;
        let mut take = |size: usize| -> Result<Vec<u8>> {
            let Some(s) = data.get(off..off + size) else { bail!("vendor_boot truncated") };
            off += pad(size, page);
            Ok(s.to_vec())
        };
        let vr = take(vr_sz)?;
        let dtb = take(dtb_sz)?;
        let table = take(tbl_sz)?;
        let bootconfig = take(bc_sz)?;
        let split = if tbl_num > 0 && table.len() >= tbl_esz { u32le(&table, 0) as usize } else { vr.len() };
        if split > vr.len() {
            bail!("vendor_boot platform ramdisk exceeds vendor_ramdisk_size");
        }
        Ok(VendorBootImage {
            header: data[..hdr_sz].to_vec(),
            version,
            page,
            platform_ramdisk: vr[..split].to_vec(),
            tail_ramdisks: vr[split..].to_vec(),
            dtb,
            table,
            table_entry_size: tbl_esz,
            bootconfig,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let total_vr = self.platform_ramdisk.len() + self.tail_ramdisks.len();
        let mut h = self.header.clone();
        h[24..28].copy_from_slice(&(total_vr as u32).to_le_bytes());

        let mut tbl = self.table.clone();
        if self.table_entry_size >= 8 && tbl.len() >= self.table_entry_size {
            let old_sz = u32le(&tbl, 0) as i64;
            let delta = self.platform_ramdisk.len() as i64 - old_sz;
            tbl[0..4].copy_from_slice(&(self.platform_ramdisk.len() as u32).to_le_bytes());
            let mut pos = self.table_entry_size;
            while pos + 8 <= tbl.len() {
                let old_off = u32le(&tbl, pos + 4) as i64;
                tbl[pos + 4..pos + 8].copy_from_slice(&((old_off + delta) as u32).to_le_bytes());
                pos += self.table_entry_size;
            }
        }

        let mut out = h;
        out.extend_from_slice(&self.platform_ramdisk);
        out.extend_from_slice(&self.tail_ramdisks);
        out.resize(pad(out.len(), self.page), 0);
        for s in [&self.dtb, &tbl, &self.bootconfig] {
            if !s.is_empty() {
                out.extend_from_slice(s);
                out.resize(pad(out.len(), self.page), 0);
            }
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RamdiskKind {
    Gzip,
    Lz4Legacy,
}

pub fn decompress_ramdisk(data: &[u8]) -> Result<(Vec<u8>, RamdiskKind)> {
    if data.get(..2) == Some(&[0x1f, 0x8b]) {
        return Ok((gunzip(data)?, RamdiskKind::Gzip));
    }
    if data.get(..4) == Some(&LZ4_LEGACY_MAGIC) {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 4 <= data.len() {
            if data[i..i + 4] == LZ4_LEGACY_MAGIC {
                i += 4;
                continue;
            }
            let bsz = u32le(data, i) as usize;
            i += 4;
            if i + bsz > data.len() {
                bail!("truncated lz4-legacy ramdisk block");
            }
            out.extend_from_slice(&erofs::lz4_decompress_block(&data[i..i + bsz], 8 << 20)?);
            i += bsz;
        }
        return Ok((out, RamdiskKind::Lz4Legacy));
    }
    bail!("unsupported ramdisk compression")
}

pub fn compress_ramdisk(data: &[u8], kind: RamdiskKind) -> Vec<u8> {
    match kind {
        RamdiskKind::Gzip => gzip(data),
        RamdiskKind::Lz4Legacy => {
            const BLOCK: usize = 8 << 20;
            let mut out = Vec::new();
            out.extend_from_slice(&LZ4_LEGACY_MAGIC);
            for chunk in data.chunks(BLOCK) {
                let comp = erofs::lz4_compress_block(chunk);
                out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
                out.extend_from_slice(&comp);
            }
            out
        }
    }
}

pub fn ramdisk_bytes_file(ramdisk: &[u8], name: &str) -> Result<Vec<u8>> {
    let (raw, _) = decompress_ramdisk(ramdisk)?;
    let entries = cpio_parse(&raw)?;
    match entries.into_iter().find(|e| e.name == name) {
        Some(e) => Ok(e.data),
        None => bail!("{name} not in ramdisk"),
    }
}

pub fn replace_ramdisk_bytes(ramdisk: &[u8], name: &str, content: &[u8]) -> Result<Vec<u8>> {
    let (raw, kind) = decompress_ramdisk(ramdisk)?;
    let mut entries = cpio_parse(&raw)?;
    let hits: Vec<_> = entries.iter_mut().filter(|e| e.name == name).collect();
    if hits.len() != 1 {
        bail!("{name} not found exactly once in the ramdisk");
    }
    for e in hits {
        e.data = content.to_vec();
    }
    Ok(compress_ramdisk(&cpio_build(&entries), kind))
}

/// One file from the boot.img ramdisk (gzip or lz4-legacy cpio).
pub fn ramdisk_file(img: &BootImage, name: &str) -> Result<Vec<u8>> {
    ramdisk_bytes_file(&img.ramdisk, name)
}

/// New boot image with one ramdisk file replaced (other sections and header values unchanged).
pub fn replace_ramdisk_file(img: &BootImage, name: &str, content: &[u8]) -> Result<BootImage> {
    let mut out = img.clone();
    out.ramdisk = replace_ramdisk_bytes(&img.ramdisk, name, content)?;
    Ok(out)
}
