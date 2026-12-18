//! Device constants and pinned downloads.
//!
//! There is deliberately **no partition layout here**: the Naver Pay Connect's GPT, super size and eMMC size are unknown
//! and are always read from the device itself.

use crate::download::Pinned;

/// MediaTek hardware code of the MT6768/MT6769 family, reported by BootROM and preloader (GET_HW_CODE).
pub const HWCODE: u16 = 0x0707;

/// SoC code the Download Agent image keys its per-chip entries by (MT6768 = 0x6768). This is NOT the BootROM
/// `HWCODE` 0x0707: the DA file (`MTK_AllInOne_DA`) indexes entries by the marketing SoC number, so the stage-1/2
/// regions are looked up with this value.
pub const DA_CODE: u16 = 0x6768;

/// Watchdog control register; must be disabled before the DA takes over or the SoC resets mid-transfer.
pub const WDT_REG: u32 = 0x1000_7000;
/// Value the register is expected to hold (bit 0 = enabled).
pub const WDT_EXPECTED: u32 = 0x2200_0064;

/// Address the preloader image is read from in RAM (used to identify the running preloader).
pub const PRELOADER_ADDR: u32 = 0x0020_0000;
/// Header magic of a preloader image in RAM.
pub const PRELOADER_MAGIC: [u8; 8] = [0x4d, 0x4d, 0x4d, 0x01, 0x38, 0x00, 0x00, 0x00];

/// MT6768 (0x0707) BootROM kamakiri2 bypass addresses (from mtkclient `brom_config.py`, pinned to `PAYLOAD`).
pub const BROM_PAYLOAD_ADDR: u32 = 0x0010_0A00;
pub const BROM_PTR_DA: u32 = 0x0000_C650;
pub const BROM_SEND_PTR: u32 = 0x0000_C190;
pub const BROM_PAYLOAD_ACK: [u8; 4] = [0xa1, 0xa2, 0xa3, 0xa4];

/// `seccfg` holds the bootloader lock state; exactly this size on this device and only its first sector is ever written.
pub const SECCFG_SIZE: u64 = 8 << 20;

/// MediaTek Download Agent V5. Loaded into RAM only, never written to the eMMC.
/// Third-party binary (MediaTek, redistributed by the mtkclient project); downloaded, not bundled.
pub const DA: Pinned = Pinned {
    name: "MTK_DA_V5.bin",
    url: "https://raw.githubusercontent.com/bkerler/mtkclient/118a000a83ea31c4f427fe5225abfe964546e05e/mtkclient/Loader/MTK_DA_V5.bin",
    sha256: "aef234190ccb8145d2e3b8459741e9adb70f2caa8481aa216c1b25152afaca1f",
};

/// RAM-access payload for the MT6768 BootROM, needed to reach the DA with security checks satisfied.
pub const PAYLOAD: Pinned = Pinned {
    name: "mt6768_payload.bin",
    url: "https://raw.githubusercontent.com/bkerler/mtkclient/118a000a83ea31c4f427fe5225abfe964546e05e/mtkclient/payloads/mt6768_payload.bin",
    sha256: "1374139e112b7961abf6571582c8330d879d956ff33ed39bd51c882ddec8a6c5",
};

/// DA extension; only the unlock step needs it (writing a sector the stock DA refuses / SEJ hardware access).
pub const DA_EXT: Pinned = Pinned {
    name: "da_x.bin",
    url: "https://raw.githubusercontent.com/bkerler/mtkclient/118a000a83ea31c4f427fe5225abfe964546e05e/mtkclient/payloads/da_x.bin",
    sha256: "b83ebbbff36e330713080e719856241065e51f732658f4b931399df0e17e00fd",
};

/// SEJ (HACC) hardware crypto base address (MT6768 = 0x1000_A000) and eFuse base for `da_x.bin`.
pub const SEJ_BASE: u32 = 0x1000_A000;
pub const EFUSE_ADDR: u32 = 0x11CE_0000;
pub const DA_EXT_ADDR: u32 = 0x4FFF_0000;

/// WinUSB driver installer for Windows (libwdi Zadig 2.9, 2024-06-13).
pub const ZADIG: Pinned = Pinned {
    name: "zadig-2.9.exe",
    url: "https://github.com/pbatard/libwdi/releases/download/v1.5.1/zadig-2.9.exe",
    sha256: "4ecaa95df3da3621486a043aef8b3050b8bafe7c901402871e816229ef82039b",
};

/// `ro.product.model` of the stock firmware, checked where a property list is available.
pub const MODEL: &str = "Npay_connect";
