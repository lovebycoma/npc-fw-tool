//! MediaTek XFlash Download Agent session: load the DA, then read and write the eMMC by absolute sector.
//!
//! The XFlash protocol frames every message as MAGIC (0xFEEEEEEF, LE) + data type + length, with the payload and a
//! trailing status word carried as further frames; this is the public MTK DA V5/V6 framing. The command numbers and
//! the eMMC region selection below are **not yet verified on hardware** (no device in hand): they are the shape the
//! device layer needs, and the first real run must confirm each one against docs/cleanroom/SPEC.md before any write.
//!
//! The DA is loaded in two stages: a small RAM payload sent from the BootROM satisfies the security checks, then the
//! DA proper runs and serves flash commands. The DA and payload binaries are downloaded with pinned hashes (pins.rs)
//! and only ever live in RAM.

use super::super::usb::Usb;
use anyhow::{Context, Result, bail};
use std::time::Duration;

const MAGIC: u32 = 0xFEEE_EEEF;

// XFlash data-type tags.
const DT_PROTOCOL_FLOW: u32 = 0x0000_0001;
const DT_MESSAGE: u32 = 0x0000_0002;

// XFlash command ids (public DA V5/V6 set; verify against a real DA handshake before trusting on hardware).
const CMD_SYNC: u32 = 0x0000_0001;
const CMD_SETUP_ENVIRONMENT: u32 = 0x0100_0001;
const CMD_SETUP_HW_INIT: u32 = 0x0100_0003;
const CMD_READ_FLASH: u32 = 0x0300_0002;
const CMD_WRITE_FLASH: u32 = 0x0300_0003;
const CMD_GET_EMMC_INFO: u32 = 0x0400_0001;

/// Which eMMC physical region a read/write targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Region {
    User,
    Boot1,
    Boot2,
}

impl Region {
    /// DA storage/region selector value.
    fn code(self) -> u32 {
        match self {
            Region::User => 0x08, // EMMC-USER
            Region::Boot1 => 0x10,
            Region::Boot2 => 0x18,
        }
    }
}

/// eMMC geometry reported by the DA.
#[derive(Clone, Debug, Default)]
pub struct EmmcInfo {
    /// 16-byte CID as device identity.
    pub cid: [u8; 16],
    pub user_sectors: u64,
    pub boot1_sectors: u64,
    pub boot2_sectors: u64,
}

/// Running DA session.
pub struct Da {
    usb: Usb,
    pub info: EmmcInfo,
}

impl Da {
    /// Boots the DA on a device already in BootROM mode and reads eMMC geometry.
    pub fn start(mut usb: Usb, payload: &[u8], da: &[u8]) -> Result<Da> {
        use super::brom;
        // Stage 1: RAM payload from the BootROM (satisfies security checks).
        brom::send_da(&mut usb, 0x2000_0000, payload, 0).context("send payload")?;
        brom::jump_da(&mut usb, 0x2000_0000).context("jump payload")?;
        std::thread::sleep(Duration::from_millis(300));
        // Stage 2: the DA proper. Address is carried in the DA image header in practice; 0x40000000 is the usual load point.
        brom::send_da(&mut usb, 0x4000_0000, da, 0).context("send DA")?;
        brom::jump_da(&mut usb, 0x4000_0000).context("jump DA")?;
        std::thread::sleep(Duration::from_millis(500));
        usb.set_timeout(Duration::from_secs(10));
        let mut d = Da { usb, info: EmmcInfo::default() };
        d.sync()?;
        d.setup()?;
        d.info = d.read_emmc_info()?;
        Ok(d)
    }

    // ------------------------------------------------------------- framing ---

    fn send_u32(&mut self, dt: u32, v: u32) -> Result<()> {
        self.usb.write(&MAGIC.to_le_bytes())?;
        self.usb.write(&dt.to_le_bytes())?;
        self.usb.write(&4u32.to_le_bytes())?;
        self.usb.write(&v.to_le_bytes())?;
        Ok(())
    }

    fn send_bytes(&mut self, dt: u32, data: &[u8]) -> Result<()> {
        self.usb.write(&MAGIC.to_le_bytes())?;
        self.usb.write(&dt.to_le_bytes())?;
        self.usb.write(&(data.len() as u32).to_le_bytes())?;
        self.usb.write(data)?;
        Ok(())
    }

    fn recv(&mut self) -> Result<(u32, Vec<u8>)> {
        let hdr = self.usb.read_exact(12)?;
        let magic = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
        if magic != MAGIC {
            bail!("DA framing lost (magic {magic:#010x})");
        }
        let dt = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let len = u32::from_le_bytes(hdr[8..12].try_into().unwrap()) as usize;
        let data = if len > 0 { self.usb.read_exact(len)? } else { Vec::new() };
        Ok((dt, data))
    }

    fn recv_u32(&mut self) -> Result<u32> {
        let (_, d) = self.recv()?;
        if d.len() < 4 {
            bail!("DA short status ({} bytes)", d.len());
        }
        Ok(u32::from_le_bytes(d[0..4].try_into().unwrap()))
    }

    fn expect_ok(&mut self, what: &str) -> Result<()> {
        let s = self.recv_u32()?;
        if s != 0 {
            bail!("{what}: DA status {s:#010x}");
        }
        Ok(())
    }

    // -------------------------------------------------------------- setup ---

    fn sync(&mut self) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SYNC)?;
        self.expect_ok("DA sync")
    }

    fn setup(&mut self) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SETUP_ENVIRONMENT)?;
        self.expect_ok("DA setup environment")?;
        self.send_u32(DT_PROTOCOL_FLOW, CMD_SETUP_HW_INIT)?;
        self.expect_ok("DA hw init")
    }

    fn read_emmc_info(&mut self) -> Result<EmmcInfo> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_GET_EMMC_INFO)?;
        let (_, d) = self.recv()?;
        self.expect_ok("get emmc info")?;
        // Layout: CID (16) then user/boot1/boot2 sizes in bytes (u64 LE each). Verify field order on first run.
        if d.len() < 16 + 24 {
            bail!("eMMC info too short ({} bytes)", d.len());
        }
        let u64at = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
        let mut cid = [0u8; 16];
        cid.copy_from_slice(&d[..16]);
        Ok(EmmcInfo { cid, user_sectors: u64at(16) / 512, boot1_sectors: u64at(24) / 512, boot2_sectors: u64at(32) / 512 })
    }

    pub fn region_sectors(&self, r: Region) -> u64 {
        match r {
            Region::User => self.info.user_sectors,
            Region::Boot1 => self.info.boot1_sectors,
            Region::Boot2 => self.info.boot2_sectors,
        }
    }

    // ---------------------------------------------------------- read/write ---

    /// Reads `count` sectors from `start` in `region`, feeding each chunk to `sink`.
    pub fn read(&mut self, region: Region, start: u64, count: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.send_u32(DT_PROTOCOL_FLOW, CMD_READ_FLASH)?;
        self.send_u32(DT_MESSAGE, region.code())?;
        self.send_bytes(DT_MESSAGE, &(start * 512).to_le_bytes())?;
        self.send_bytes(DT_MESSAGE, &(count * 512).to_le_bytes())?;
        self.expect_ok("read_flash start")?;
        let mut left = count * 512;
        self.usb.set_timeout(Duration::from_secs(30));
        while left > 0 {
            let (_, chunk) = self.recv()?;
            if chunk.is_empty() {
                bail!("read_flash returned no data with {left} bytes left");
            }
            let take = chunk.len().min(left as usize);
            sink(&chunk[..take])?;
            left -= take as u64;
        }
        self.usb.set_timeout(Duration::from_secs(10));
        self.expect_ok("read_flash end")
    }

    /// Writes `data` (whole sectors) to `start` in `region`.
    pub fn write(&mut self, region: Region, start: u64, data: &[u8]) -> Result<()> {
        if !data.len().is_multiple_of(512) {
            bail!("write not sector-aligned ({} bytes)", data.len());
        }
        self.send_u32(DT_PROTOCOL_FLOW, CMD_WRITE_FLASH)?;
        self.send_u32(DT_MESSAGE, region.code())?;
        self.send_bytes(DT_MESSAGE, &(start * 512).to_le_bytes())?;
        self.send_bytes(DT_MESSAGE, &(data.len() as u64).to_le_bytes())?;
        self.expect_ok("write_flash start")?;
        self.usb.set_timeout(Duration::from_secs(60));
        for chunk in data.chunks(512 * 1024) {
            self.send_bytes(DT_MESSAGE, chunk)?;
            self.expect_ok("write_flash chunk")?;
        }
        self.usb.set_timeout(Duration::from_secs(10));
        self.expect_ok("write_flash end")
    }

    /// Reboots the device.
    pub fn reboot(&mut self) -> Result<()> {
        // DA shutdown-with-reboot; exact command unverified. Fall back to dropping the connection.
        let _ = self.send_u32(DT_PROTOCOL_FLOW, 0x0000_0002);
        Ok(())
    }
}
