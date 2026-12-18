//! Minimal ext4 reader (replaces debugfs / dumpe2fs).
//!
//! Supports extent files, linearly readable directories (incl. htree), 32/64-bit group descriptors.
//! The only write is a same-size content overwrite: only data blocks change, inodes, xattrs (SELinux labels)
//! and bitmaps stay, so the filesystem stays consistent (data blocks have no checksums).
//! Overwriting is refused on shared_blocks (deduplicated) images.

use anyhow::{Context, Result, bail};
use std::io::{Read, Seek, SeekFrom, Write};

const INCOMPAT_EXTENTS: u32 = 0x40;
const INCOMPAT_64BIT: u32 = 0x80;
const INCOMPAT_FILETYPE: u32 = 0x2;
const RO_COMPAT_SHARED_BLOCKS: u32 = 0x4000;
const EXTENTS_FL: u32 = 0x80000;
const INLINE_DATA_FL: u32 = 0x1000_0000;

/// Superblock info for diagnostics (needs only the first 2 KiB).
#[derive(Clone, Debug)]
pub struct Super {
    pub volume_name: String,
    pub mkfs_time: u32,
    pub mount_time: u32,
    pub write_time: u32,
    pub mount_count: u16,
    pub blocks: u64,
    pub block_size: u64,
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

/// Superblock summary if the image head (at least 2048 bytes) is ext4.
pub fn probe(head: &[u8]) -> Option<Super> {
    let sb = head.get(1024..2048)?;
    if u16le(sb, 56) != 0xEF53 {
        return None;
    }
    let incompat = u32le(sb, 96);
    let hi = if incompat & INCOMPAT_64BIT != 0 { u32le(sb, 0x150) as u64 } else { 0 };
    Some(Super {
        volume_name: String::from_utf8_lossy(sb[120..136].split(|&c| c == 0).next().unwrap_or(&[])).into_owned(),
        mkfs_time: u32le(sb, 0x108),
        mount_time: u32le(sb, 44),
        write_time: u32le(sb, 48),
        mount_count: u16le(sb, 52),
        blocks: u32le(sb, 4) as u64 | hi << 32,
        block_size: 1024 << u32le(sb, 24),
    })
}

pub struct Ext4<R> {
    r: R,
    bs: u64,
    inodes_per_group: u64,
    inode_size: u64,
    desc_size: u64,
    gdt: u64,
    incompat: u32,
    pub ro_compat: u32,
    pub sb: Super,
}

#[derive(Clone, Debug)]
pub struct Inode {
    pub mode: u16,
    pub size: u64,
    flags: u32,
    block: [u8; 60],
}

impl Inode {
    pub fn is_dir(&self) -> bool {
        self.mode & 0xF000 == 0x4000
    }
    pub fn is_file(&self) -> bool {
        self.mode & 0xF000 == 0x8000
    }
}

impl<R: Read + Seek> Ext4<R> {
    pub fn open(mut r: R) -> Result<Self> {
        let mut head = vec![0u8; 2048];
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut head)?;
        let sb = probe(&head).context("not an ext4 image")?;
        let s = &head[1024..];
        let incompat = u32le(s, 96);
        if incompat & INCOMPAT_EXTENTS == 0 {
            bail!("ext4 without extents is not supported");
        }
        let bs = sb.block_size;
        let first_data = u32le(s, 20) as u64;
        let inode_size = if u32le(s, 76) == 0 { 128 } else { u16le(s, 88) as u64 };
        let desc_size = if incompat & INCOMPAT_64BIT != 0 { u16le(s, 254).max(32) as u64 } else { 32 };
        Ok(Ext4 {
            r,
            bs,
            inodes_per_group: u32le(s, 40) as u64,
            inode_size,
            desc_size,
            gdt: (first_data + 1) * bs,
            incompat,
            ro_compat: u32le(s, 100),
            sb,
        })
    }

    fn read_at(&mut self, off: u64, len: usize) -> Result<Vec<u8>> {
        let mut b = vec![0u8; len];
        self.r.seek(SeekFrom::Start(off))?;
        self.r.read_exact(&mut b)?;
        Ok(b)
    }

    pub fn inode(&mut self, ino: u32) -> Result<Inode> {
        if ino == 0 {
            bail!("inode 0");
        }
        let g = (ino as u64 - 1) / self.inodes_per_group;
        let idx = (ino as u64 - 1) % self.inodes_per_group;
        let d = self.read_at(self.gdt + g * self.desc_size, self.desc_size as usize)?;
        let mut table = u32le(&d, 8) as u64;
        if self.desc_size >= 64 {
            table |= (u32le(&d, 0x28) as u64) << 32;
        }
        let b = self.read_at(table * self.bs + idx * self.inode_size, 128)?;
        Ok(Inode {
            mode: u16le(&b, 0),
            size: u32le(&b, 4) as u64 | (u32le(&b, 0x6C) as u64) << 32,
            flags: u32le(&b, 0x20),
            block: b[0x28..0x28 + 60].try_into().unwrap(),
        })
    }

    /// (logical block, physical block, length, initialized)
    pub fn extents(&mut self, inode: &Inode) -> Result<Vec<(u64, u64, u64, bool)>> {
        if inode.flags & INLINE_DATA_FL != 0 {
            bail!("inline data is not supported");
        }
        if inode.flags & EXTENTS_FL == 0 {
            bail!("block-mapped files are not supported");
        }
        let mut out = Vec::new();
        self.walk(&inode.block, &mut out, 0)?;
        out.sort_by_key(|e| e.0);
        Ok(out)
    }

    fn walk(&mut self, node: &[u8], out: &mut Vec<(u64, u64, u64, bool)>, level: u32) -> Result<()> {
        if level > 8 || u16le(node, 0) != 0xF30A {
            bail!("bad extent header");
        }
        let n = u16le(node, 2) as usize;
        let depth = u16le(node, 6);
        for i in 0..n {
            let e = node.get(12 + i * 12..24 + i * 12).context("extent entry out of range")?;
            if depth == 0 {
                let mut len = u16le(e, 4) as u64;
                let init = len <= 32768;
                if !init {
                    len -= 32768;
                }
                let phys = (u16le(e, 6) as u64) << 32 | u32le(e, 8) as u64;
                out.push((u32le(e, 0) as u64, phys, len, init));
            } else {
                let leaf = (u16le(e, 8) as u64) << 32 | u32le(e, 4) as u64;
                let child = self.read_at(leaf * self.bs, self.bs as usize)?;
                self.walk(&child, out, level + 1)?;
            }
        }
        Ok(())
    }

    /// Inode content (at most `limit` bytes).
    pub fn read_inode(&mut self, inode: &Inode, limit: u64) -> Result<Vec<u8>> {
        if inode.size > limit {
            bail!("file too large ({} bytes)", inode.size);
        }
        let mut data = vec![0u8; inode.size as usize];
        for (lb, pb, len, init) in self.extents(inode)? {
            if !init {
                continue;
            }
            let start = lb * self.bs;
            if start >= inode.size {
                continue;
            }
            let n = (len * self.bs).min(inode.size - start) as usize;
            let chunk = self.read_at(pb * self.bs, n)?;
            data[start as usize..start as usize + n].copy_from_slice(&chunk);
        }
        Ok(data)
    }

    /// Directory entries (name, inode).
    pub fn list(&mut self, dir: &Inode) -> Result<Vec<(String, u32)>> {
        if !dir.is_dir() {
            bail!("not a directory");
        }
        let data = self.read_inode(dir, 64 << 20)?;
        let filetype = self.incompat & INCOMPAT_FILETYPE != 0;
        let mut out = Vec::new();
        let mut o = 0usize;
        while o + 8 <= data.len() {
            let ino = u32le(&data, o);
            let rec = u16le(&data, o + 4) as usize;
            let nlen = if filetype { data[o + 6] as usize } else { u16le(&data, o + 6) as usize };
            if rec < 8 || o + rec > data.len() {
                break;
            }
            if ino != 0 && nlen > 0 && o + 8 + nlen <= data.len() {
                out.push((String::from_utf8_lossy(&data[o + 8..o + 8 + nlen]).into_owned(), ino));
            }
            o += rec;
        }
        Ok(out)
    }

    /// Path -> inode number. Symlinks are not followed.
    pub fn lookup(&mut self, path: &str) -> Result<Option<u32>> {
        let mut ino = 2u32;
        for comp in path.split('/').filter(|c| !c.is_empty()) {
            let node = self.inode(ino)?;
            if !node.is_dir() {
                return Ok(None);
            }
            match self.list(&node)?.into_iter().find(|(n, _)| n == comp) {
                Some((_, i)) => ino = i,
                None => return Ok(None),
            }
        }
        Ok(Some(ino))
    }

    pub fn exists(&mut self, path: &str) -> Result<bool> {
        Ok(self.lookup(path)?.is_some())
    }

    /// Read a regular file (max 64 MiB).
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let ino = self.lookup(path)?.with_context(|| format!("{path}: not found"))?;
        let node = self.inode(ino)?;
        if !node.is_file() {
            bail!("{path}: not a regular file");
        }
        self.read_inode(&node, 64 << 20)
    }

    /// Names in a directory.
    pub fn list_path(&mut self, path: &str) -> Result<Vec<String>> {
        let ino = self.lookup(path)?.with_context(|| format!("{path}: not found"))?;
        let node = self.inode(ino)?;
        let mut v: Vec<String> = self.list(&node)?.into_iter().map(|e| e.0).filter(|n| n != "." && n != "..").collect();
        v.sort();
        Ok(v)
    }
}

impl<R: Read + Write + Seek> Ext4<R> {
    /// Overwrite a file with same-length `new` (data blocks only).
    pub fn overwrite_same_size(&mut self, path: &str, new: &[u8]) -> Result<()> {
        if self.ro_compat & RO_COMPAT_SHARED_BLOCKS != 0 {
            bail!("refusing to write into an image with shared_blocks");
        }
        let ino = self.lookup(path)?.with_context(|| format!("{path}: not found"))?;
        let node = self.inode(ino)?;
        if !node.is_file() || node.size != new.len() as u64 {
            bail!("{path}: size differs ({} vs {})", node.size, new.len());
        }
        for (lb, pb, len, init) in self.extents(&node)? {
            let start = lb * self.bs;
            if start >= node.size {
                continue;
            }
            if !init {
                bail!("{path}: uninitialized extent");
            }
            let n = (len * self.bs).min(node.size - start) as usize;
            self.r.seek(SeekFrom::Start(pb * self.bs))?;
            self.r.write_all(&new[start as usize..start as usize + n])?;
        }
        self.r.flush()?;
        Ok(())
    }
}

/// One value from a build.prop-style file.
pub fn prop(text: &[u8], key: &str) -> Option<String> {
    String::from_utf8_lossy(text).lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')).map(|v| v.trim().to_string()))
}
