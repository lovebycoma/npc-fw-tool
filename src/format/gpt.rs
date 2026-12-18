//! Primary GPT of a raw image starting at LBA 0: parse, table, same-disk check, growing super.

use anyhow::{Result, bail};

pub const SECTOR: usize = 512;
/// Primary GPT area: protective MBR + header + 128x128-byte entries = LBA 0..33.
pub const PRIMARY_SECTORS: u64 = 34;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub start: u64,
    pub count: u64,
    /// Index in the entry array.
    index: usize,
}

#[derive(Clone, Debug)]
pub struct Gpt {
    pub disk_guid: [u8; 16],
    pub alternate_lba: u64,
    pub first_usable: u64,
    pub last_usable: u64,
    entries_lba: u64,
    num: usize,
    esize: usize,
    mbr: Vec<u8>,
    header: Vec<u8>,
    entries: Vec<u8>,
    /// Sorted by start.
    pub parts: Vec<Part>,
}

/// CRC-32 (IEEE, same as zlib).
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

impl Gpt {
    /// `head` spans LBA 0 to at least the end of the entry array (usually 34 sectors).
    pub fn parse(head: &[u8]) -> Result<Gpt> {
        if head.len() < SECTOR * 2 {
            bail!("image too small for a GPT");
        }
        let hdr = &head[SECTOR..SECTOR * 2];
        if &hdr[..8] != b"EFI PART" {
            if hdr[..8] == [0xcc; 8] {
                bail!("LBA 1 is 0xCC filler (the loader refused to read it)");
            }
            bail!("no GPT signature at LBA 1");
        }
        let hsize = u32le(hdr, 12) as usize;
        if !(92..=SECTOR).contains(&hsize) {
            bail!("bad GPT header size {hsize}");
        }
        let mut raw = hdr[..hsize].to_vec();
        raw[16..20].fill(0);
        if crc32(&raw) != u32le(hdr, 16) {
            bail!("GPT header CRC mismatch");
        }
        let entries_lba = u64le(hdr, 72);
        let num = u32le(hdr, 80) as usize;
        let esize = u32le(hdr, 84) as usize;
        if esize < 128 || num > 1024 {
            bail!("unexpected GPT entry layout");
        }
        let e0 = entries_lba as usize * SECTOR;
        let Some(entries) = head.get(e0..e0 + num * esize) else {
            bail!("partition entry array truncated (read at least 34 sectors)");
        };
        if crc32(entries) != u32le(hdr, 88) {
            bail!("partition entry array CRC mismatch");
        }
        let mut parts = Vec::new();
        for i in 0..num {
            let e = &entries[i * esize..(i + 1) * esize];
            if e[..16] == [0; 16] {
                continue;
            }
            let first = u64le(e, 32);
            let last = u64le(e, 40);
            let utf16: Vec<u16> = e[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let name: String = String::from_utf16_lossy(&utf16).split('\0').next().unwrap_or("").to_string();
            if name.is_empty() || name.len() > 36 || !name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) {
                bail!("unexpected partition name {name:?}");
            }
            if last < first {
                bail!("partition {name} has last < first");
            }
            parts.push(Part { name, start: first, count: last - first + 1, index: i });
        }
        parts.sort_by_key(|p| p.start);
        Ok(Gpt {
            disk_guid: hdr[56..72].try_into().unwrap(),
            alternate_lba: u64le(hdr, 32),
            first_usable: u64le(hdr, 40),
            last_usable: u64le(hdr, 48),
            entries_lba,
            num,
            esize,
            mbr: head[..SECTOR].to_vec(),
            header: hdr[..hsize].to_vec(),
            entries: entries.to_vec(),
            parts,
        })
    }

    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }

    /// After the last partition to disk end (incl. backup GPT): (start, sectors).
    pub fn tail_range(&self) -> (u64, u64) {
        (self.last_usable + 1, self.alternate_lba - self.last_usable)
    }

    pub fn guid_string(&self) -> String {
        let g = &self.disk_guid;
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
        )
    }

    /// "name\tstart\tcount" (decimal sectors)
    pub fn tsv(&self) -> String {
        tsv(&self.parts)
    }

    /// Human-readable table (hex).
    pub fn table(&self) -> String {
        let mut s = format!("{:<16}{:>12}{:>13}{:>12}\n", "Name", "Start", "Count", "Size");
        for p in &self.parts {
            s += &format!("{:<16}  {:#010x}   {:#010x}{:>12}\n", p.name, p.start, p.count, crate::fmt::bytes(p.count * 512));
        }
        s
    }

    /// Ok if same disk, or only the super/userdata boundary moved by `resized`; else the reason.
    pub fn same_family(&self, reference: &Gpt) -> Result<()> {
        if self.disk_guid != reference.disk_guid {
            bail!("different disk GUID");
        }
        if self.alternate_lba != reference.alternate_lba || self.parts.len() != reference.parts.len() {
            bail!("different disk layout");
        }
        for (a, b) in self.parts.iter().zip(&reference.parts) {
            if a.name != b.name {
                bail!("different partition names");
            }
            if (a.start, a.count) != (b.start, b.count) && a.name != "super" && a.name != "userdata" {
                bail!("{} differs", a.name);
            }
        }
        let (s, u) = (self.part("super"), self.part("userdata"));
        let (rs, ru) = (reference.part("super"), reference.part("userdata"));
        let (Some(s), Some(u), Some(rs), Some(ru)) = (s, u, rs, ru) else { bail!("no super/userdata") };
        if (s.start, s.count) == (rs.start, rs.count) && (u.start, u.count) == (ru.start, ru.count) {
            return Ok(());
        }
        if s.start != rs.start || s.start + s.count != u.start || u.start + u.count != ru.start + ru.count {
            bail!("super/userdata boundary is not a simple move");
        }
        Ok(())
    }

    /// New GPT growing `name` to new_count sectors and shrinking the following last partition (userdata).
    /// `tail` is the backup GPT area (tail_range). Returns (primary GPT 34 sectors, backup area, new partitions).
    pub fn resized(&self, tail: &[u8], name: &str, new_count: u64) -> Result<(Vec<u8>, Vec<u8>, Vec<Part>)> {
        let Some(i) = self.parts.iter().position(|p| p.name == name) else { bail!("no partition {name}") };
        if i + 2 != self.parts.len() {
            bail!("{name} must be the second to last partition");
        }
        let (p, n) = (&self.parts[i], &self.parts[i + 1]);
        if p.start + p.count != n.start {
            bail!("{} and {} are not adjacent", p.name, n.name);
        }
        let delta = new_count as i64 - p.count as i64;
        if delta % 2048 != 0 || delta <= 0 {
            bail!("size change must be a positive multiple of 1 MiB");
        }
        let delta = delta as u64;
        if n.count < delta + 2048 * 1024 {
            bail!("{} would become smaller than 1 GiB", n.name);
        }
        let ent_sectors = (self.num * self.esize).div_ceil(SECTOR);
        if tail.len() != (ent_sectors + 1) * SECTOR {
            bail!("backup GPT area must be {} sectors", ent_sectors + 1);
        }
        let bh = &tail[tail.len() - SECTOR..];
        if &bh[..8] != b"EFI PART" || tail[..self.entries.len()] != self.entries[..] {
            bail!("tail is not the backup GPT of this disk");
        }
        if self.last_usable + 1 + ent_sectors as u64 != self.alternate_lba || self.entries_lba != 2 {
            bail!("unexpected GPT location");
        }
        let mut ent = self.entries.clone();
        let mut set = |idx: usize, first: u64, cnt: u64| {
            let o = idx * self.esize + 32;
            ent[o..o + 8].copy_from_slice(&first.to_le_bytes());
            ent[o + 8..o + 16].copy_from_slice(&(first + cnt - 1).to_le_bytes());
        };
        set(p.index, p.start, new_count);
        set(n.index, n.start + delta, n.count - delta);
        let ecrc = crc32(&ent);
        let mut ent_bytes = ent.clone();
        ent_bytes.resize(ent_sectors * SECTOR, 0);
        let mut primary = self.mbr.clone();
        primary.extend(self.make_header(1, self.alternate_lba, 2, ecrc));
        primary.extend(&ent_bytes);
        let mut backup = ent_bytes;
        backup.extend(self.make_header(self.alternate_lba, 1, self.last_usable + 1, ecrc));
        let mut parts = self.parts.clone();
        parts[i].count = new_count;
        parts[i + 1].start += delta;
        parts[i + 1].count -= delta;
        Ok((primary, backup, parts))
    }

    fn make_header(&self, cur: u64, alt: u64, entries_lba: u64, ecrc: u32) -> Vec<u8> {
        let mut h = self.header.clone();
        h[24..32].copy_from_slice(&cur.to_le_bytes());
        h[32..40].copy_from_slice(&alt.to_le_bytes());
        h[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        h[88..92].copy_from_slice(&ecrc.to_le_bytes());
        h[16..20].fill(0);
        let c = crc32(&h);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h.resize(SECTOR, 0);
        h
    }
}

pub fn tsv(parts: &[Part]) -> String {
    parts.iter().map(|p| format!("{}\t{}\t{}\n", p.name, p.start, p.count)).collect()
}

/// tsv -> (name, start, count)
pub fn parse_tsv(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split('\t');
            Some((it.next()?.to_string(), it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect()
}
