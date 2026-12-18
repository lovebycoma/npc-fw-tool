//! Android dynamic partitions (super, liblp metadata v10.0). Replaces lpunpack / lpmake / lpdump.
//!
//! Layout: 0..4096 reserved, 4096 primary geometry, 8192 backup geometry, primary metadata slots from 12288,
//! then backup slots; partition data from the 1 MiB-aligned first_logical_sector.
//! Byte-identical to lpmake (--metadata-size 65536 --metadata-slots 2, default 1 MiB alignment).

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const GEOMETRY_MAGIC: u32 = 0x616c_4467;
const HEADER_MAGIC: u32 = 0x414c_5030;
const RESERVED: u64 = 4096;
const GEOMETRY_SIZE: u64 = 4096;
const ATTR_READONLY: u32 = 1;
const ALIGN: u64 = 1 << 20;
pub const METADATA_MAX: u32 = 65536;
pub const SLOTS: u32 = 2;

#[derive(Clone, Debug)]
pub struct Partition {
    pub name: String,
    pub attributes: u32,
    pub group: usize,
    /// (start sector, sector count); linear only
    pub extents: Vec<(u64, u64)>,
}

impl Partition {
    pub fn size(&self) -> u64 {
        self.extents.iter().map(|e| e.1).sum::<u64>() * 512
    }
}

#[derive(Clone, Debug)]
pub struct Metadata {
    pub metadata_max: u32,
    pub slots: u32,
    pub partitions: Vec<Partition>,
    pub groups: Vec<(String, u64)>,
    /// (name, first_logical_sector, size)
    pub block_devices: Vec<(String, u64, u64)>,
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn cstr(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or(&[])).into_owned()
}

impl Metadata {
    pub fn part(&self, name: &str) -> Option<&Partition> {
        self.partitions.iter().find(|p| p.name == name)
    }

    /// Read slot 0 metadata from a super image (or its first 1 MiB).
    pub fn read(r: &mut (impl Read + Seek)) -> Result<Metadata> {
        let mut g = vec![0u8; 52];
        r.seek(SeekFrom::Start(RESERVED))?;
        r.read_exact(&mut g)?;
        if u32le(&g, 0) != GEOMETRY_MAGIC {
            bail!("no LP geometry (not a super image)");
        }
        if u32le(&g, 4) != 52 {
            bail!("unexpected LP geometry size");
        }
        let mut chk = g.clone();
        chk[8..40].fill(0);
        if Sha256::digest(&chk)[..] != g[8..40] {
            bail!("LP geometry checksum mismatch");
        }
        let (max, slots) = (u32le(&g, 40), u32le(&g, 44));
        r.seek(SeekFrom::Start(RESERVED + GEOMETRY_SIZE * 2))?;
        let mut m = vec![0u8; max as usize];
        r.read_exact(&mut m)?;
        if u32le(&m, 0) != HEADER_MAGIC || u16le(&m, 4) != 10 {
            bail!("unsupported LP metadata header");
        }
        let hsize = u32le(&m, 8) as usize;
        let mut h = m[..hsize].to_vec();
        h[12..44].fill(0);
        if Sha256::digest(&h)[..] != m[12..44] {
            bail!("LP header checksum mismatch");
        }
        let tsize = u32le(&m, 44) as usize;
        let tables = m.get(hsize..hsize + tsize).context("LP tables truncated")?;
        if Sha256::digest(tables)[..] != m[48..80] {
            bail!("LP tables checksum mismatch");
        }
        let desc = |i: usize| {
            let o = 80 + i * 12;
            (u32le(&m, o) as usize, u32le(&m, o + 4) as usize, u32le(&m, o + 8) as usize)
        };
        let table = |i: usize| -> Result<Vec<&[u8]>> {
            let (off, n, size) = desc(i);
            (0..n).map(|k| tables.get(off + k * size..off + (k + 1) * size).context("LP table entry out of range")).collect()
        };
        let extents: Vec<(u64, u32, u64)> = table(1)?.iter().map(|e| (u64le(e, 0), u32le(e, 8), u64le(e, 12))).collect();
        let mut partitions = Vec::new();
        for e in table(0)? {
            let (first, num) = (u32le(e, 40) as usize, u32le(e, 44) as usize);
            let mut ex = Vec::new();
            for &(n, ty, data) in extents.get(first..first + num).context("LP extent index out of range")? {
                if ty != 0 {
                    bail!("only linear extents are supported");
                }
                ex.push((data, n));
            }
            partitions.push(Partition { name: cstr(&e[..36]), attributes: u32le(e, 36), group: u32le(e, 48) as usize, extents: ex });
        }
        let groups = table(2)?.iter().map(|e| (cstr(&e[..36]), u64le(e, 40))).collect();
        let block_devices = table(3)?.iter().map(|e| (cstr(&e[24..60]), u64le(e, 0), u64le(e, 16))).collect();
        Ok(Metadata { metadata_max: max, slots, partitions, groups, block_devices })
    }

    /// lpdump-like summary.
    pub fn dump(&self) -> String {
        let mut s = format!("Metadata max size: {} bytes\nMetadata slot count: {}\n", self.metadata_max, self.slots);
        for p in &self.partitions {
            let g = self.groups.get(p.group).map(|g| g.0.as_str()).unwrap_or("?");
            s += &format!("partition {} group {} attrs {:#x} size {}\n", p.name, g, p.attributes, p.size());
            for (st, n) in &p.extents {
                s += &format!("  linear super {st} .. {} ({n} sectors)\n", st + n);
            }
        }
        for (n, m) in &self.groups {
            s += &format!("group {n} maximum {m}\n");
        }
        for (n, f, sz) in &self.block_devices {
            s += &format!("block device {n} first sector {f} size {sz}\n");
        }
        s
    }
}

/// Extract one partition from a super image file (lpunpack); returns the SHA-256 of the extracted bytes.
pub fn extract(super_img: &Path, part: &Partition, dest: &Path, progress: &mut dyn FnMut(u64, u64) -> Result<()>) -> Result<String> {
    let mut r = File::open(super_img)?;
    let mut w = File::create(dest)?;
    let mut h = Sha256::new();
    let total = part.size();
    let mut done = 0u64;
    let mut buf = vec![0u8; 4 << 20];
    for &(start, n) in &part.extents {
        r.seek(SeekFrom::Start(start * 512))?;
        let mut left = n * 512;
        while left > 0 {
            let k = left.min(buf.len() as u64) as usize;
            r.read_exact(&mut buf[..k])?;
            w.write_all(&buf[..k])?;
            h.update(&buf[..k]);
            left -= k as u64;
            done += k as u64;
            progress(done, total)?;
        }
    }
    Ok(crate::hash::hex(&h.finalize()))
}

pub struct Layout {
    pub super_size: u64,
    pub group: String,
    pub group_max: u64,
    /// (name, size, start sector)
    pub parts: Vec<(String, u64, u64)>,
    pub first_sector: u64,
}

fn align(v: u64, a: u64) -> u64 {
    v.div_ceil(a) * a
}

/// Partition layout (same rules as lpmake: in order, each start 1 MiB-aligned).
pub fn plan(super_size: u64, group: &str, group_max: u64, parts: &[(&str, u64)]) -> Result<Layout> {
    let reserved = RESERVED + (GEOMETRY_SIZE + METADATA_MAX as u64 * SLOTS as u64) * 2;
    let first_sector = align(reserved, ALIGN) / 512;
    let mut cursor = first_sector;
    let mut out = Vec::new();
    let mut used = 0;
    for &(name, size) in parts {
        if size == 0 || size % 4096 != 0 {
            bail!("{name}: size {size} is not a multiple of 4096");
        }
        let start = align(cursor, ALIGN / 512);
        out.push((name.to_string(), size, start));
        cursor = start + size / 512;
        used += size;
    }
    if cursor * 512 > super_size {
        bail!("partitions do not fit in super ({} > {super_size})", cursor * 512);
    }
    if used > group_max {
        bail!("partitions exceed group size ({used} > {group_max})");
    }
    Ok(Layout { super_size, group: group.to_string(), group_max, parts: out, first_sector })
}

fn name36(s: &str) -> [u8; 36] {
    let mut b = [0u8; 36];
    b[..s.len().min(36)].copy_from_slice(&s.as_bytes()[..s.len().min(36)]);
    b
}

impl Layout {
    /// Metadata blob (header + tables).
    fn metadata(&self) -> Vec<u8> {
        let np = self.parts.len();
        let mut parts = Vec::new();
        let mut exts = Vec::new();
        for (i, (name, size, start)) in self.parts.iter().enumerate() {
            parts.extend(name36(name));
            parts.extend(ATTR_READONLY.to_le_bytes());
            parts.extend((i as u32).to_le_bytes()); // first_extent_index
            parts.extend(1u32.to_le_bytes()); // num_extents
            parts.extend(1u32.to_le_bytes()); // group_index
            exts.extend((size / 512).to_le_bytes());
            exts.extend(0u32.to_le_bytes()); // LINEAR
            exts.extend(start.to_le_bytes());
            exts.extend(0u32.to_le_bytes()); // block device 0
        }
        let mut groups = Vec::new();
        for (name, max) in [("default", 0u64), (self.group.as_str(), self.group_max)] {
            groups.extend(name36(name));
            groups.extend(0u32.to_le_bytes());
            groups.extend(max.to_le_bytes());
        }
        let mut bdev = Vec::new();
        bdev.extend(self.first_sector.to_le_bytes());
        bdev.extend((ALIGN as u32).to_le_bytes());
        bdev.extend(0u32.to_le_bytes());
        bdev.extend(self.super_size.to_le_bytes());
        bdev.extend(name36("super"));
        bdev.extend(0u32.to_le_bytes());

        let tables = [parts.as_slice(), &exts, &groups, &bdev].concat();
        let mut h = Vec::with_capacity(128);
        h.extend(HEADER_MAGIC.to_le_bytes());
        h.extend(10u16.to_le_bytes());
        h.extend(0u16.to_le_bytes());
        h.extend(128u32.to_le_bytes());
        h.extend([0u8; 32]);
        h.extend((tables.len() as u32).to_le_bytes());
        h.extend(Sha256::digest(&tables));
        let mut off = 0u32;
        for (n, size, len) in [(np, 52u32, parts.len()), (np, 24, exts.len()), (2, 48, groups.len()), (1, 64, bdev.len())] {
            h.extend(off.to_le_bytes());
            h.extend((n as u32).to_le_bytes());
            h.extend(size.to_le_bytes());
            off += len as u32;
        }
        let c = Sha256::digest(&h);
        h[12..44].copy_from_slice(&c);
        [h, tables].concat()
    }

    fn geometry() -> Vec<u8> {
        let mut g = Vec::with_capacity(GEOMETRY_SIZE as usize);
        g.extend(GEOMETRY_MAGIC.to_le_bytes());
        g.extend(52u32.to_le_bytes());
        g.extend([0u8; 32]);
        g.extend(METADATA_MAX.to_le_bytes());
        g.extend(SLOTS.to_le_bytes());
        g.extend(4096u32.to_le_bytes());
        let c = Sha256::digest(&g);
        g[8..40].copy_from_slice(&c);
        g.resize(GEOMETRY_SIZE as usize, 0);
        g
    }

    /// Metadata area (first first_sector sectors of super).
    pub fn head(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.first_sector * 512) as usize];
        let geo = Self::geometry();
        out[RESERVED as usize..][..geo.len()].copy_from_slice(&geo);
        out[(RESERVED + GEOMETRY_SIZE) as usize..][..geo.len()].copy_from_slice(&geo);
        let md = self.metadata();
        let base = (RESERVED + GEOMETRY_SIZE * 2) as usize;
        for slot in 0..(SLOTS * 2) as usize {
            out[base + slot * METADATA_MAX as usize..][..md.len()].copy_from_slice(&md);
        }
        out
    }

    /// Write super.img; `images` in `parts` order. Returns each image's SHA-256.
    pub fn write(&self, out: &Path, images: &[&Path], progress: &mut dyn FnMut(u64, u64) -> Result<()>) -> Result<Vec<String>> {
        let mut w = File::create(out)?;
        // Gaps stay zero (holes if the filesystem supports it)
        w.set_len(self.super_size)?;
        w.write_all(&self.head())?;
        let total: u64 = self.parts.iter().map(|p| p.1).sum();
        let mut done = 0;
        let mut sums = Vec::new();
        let mut buf = vec![0u8; 4 << 20];
        for ((name, size, start), img) in self.parts.iter().zip(images) {
            let mut r = File::open(img).with_context(|| format!("open {}", img.display()))?;
            if r.metadata()?.len() != *size {
                bail!("{name}: image size changed");
            }
            w.seek(SeekFrom::Start(start * 512))?;
            let mut h = Sha256::new();
            let mut left = *size;
            while left > 0 {
                let k = left.min(buf.len() as u64) as usize;
                r.read_exact(&mut buf[..k])?;
                w.write_all(&buf[..k])?;
                h.update(&buf[..k]);
                left -= k as u64;
                done += k as u64;
                progress(done, total)?;
            }
            sums.push(crate::hash::hex(&h.finalize()));
        }
        w.sync_all()?;
        Ok(sums)
    }
}

/// Content hashes of partitions inside a super image (for verification).
pub fn hash_part(super_img: &Path, part: &Partition, progress: &mut dyn FnMut(u64, u64) -> Result<()>) -> Result<String> {
    let mut r = File::open(super_img)?;
    let mut h = Sha256::new();
    let total = part.size();
    let mut done = 0;
    let mut buf = vec![0u8; 4 << 20];
    for &(start, n) in &part.extents {
        r.seek(SeekFrom::Start(start * 512))?;
        let mut left = n * 512;
        while left > 0 {
            let k = left.min(buf.len() as u64) as usize;
            r.read_exact(&mut buf[..k])?;
            h.update(&buf[..k]);
            left -= k as u64;
            done += k as u64;
            progress(done, total)?;
        }
    }
    Ok(crate::hash::hex(&h.finalize()))
}
