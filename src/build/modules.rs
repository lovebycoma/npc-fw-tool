//! Optional modules for the Magisk build (chosen at build time, build::Extra). Stored in npc_magisk as `mod-<id>.zip`;
//! on first boot npc-boot.sh unpacks them to /data/adb/modules/<id> (Magisk applies them in the same boot).
//!
//! - npc-microg : microG Services + Companion (FakeStore), latest GitHub release at build time (microg.rs)
//!
//! There are no bundled modules yet: the Toss Front tool's audio and backlight fixes were specific to that
//! hardware (ES8316 codec, Rockchip backlight node) and do not apply here. Device-specific modules go into
//! data/modules/<id>/ and are listed in BUNDLED once we know what this terminal needs.

use anyhow::{Result, bail};

/// A module (id, zip).
pub struct Module {
    pub id: &'static str,
    pub zip: Vec<u8>,
}

#[allow(unused_macros)] // used again as soon as a device-specific module is added
macro_rules! embed {
    ($id:literal, [$($p:literal),* $(,)?]) => {
        ($id, &[$(($p, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/modules/", $id, "/", $p)) as &[u8])),*])
    };
}

/// Files in a module (path inside the module, content).
type Files = &'static [(&'static str, &'static [u8])];

/// Bundled module (id, files).
const BUNDLED: &[(&str, Files)] = &[];

/// Bundled modules.
pub fn bundled() -> Result<Vec<Module>> {
    BUNDLED
        .iter()
        .map(|(id, files)| {
            let files: Vec<(String, Vec<u8>)> = files.iter().map(|(p, d)| (p.to_string(), d.to_vec())).collect();
            Ok(Module { id, zip: zip_store(&files)? })
        })
        .collect()
}

/// One bundled module.
pub fn bundled_one(id: &str) -> Result<Module> {
    match bundled()?.into_iter().find(|m| m.id == id) {
        Some(m) => Ok(m),
        None => bail!("no bundled module {id}"),
    }
}

/// update-binary for installing from the Magisk app (Magisk's standard module installer).
const UPDATE_BINARY: &str = "#!/sbin/sh\numask 022\nui_print() { echo \"$1\"; }\nOUTFD=$2\nZIPFILE=$3\n. /data/adb/magisk/util_functions.sh\ninstall_module\nexit 0\n";

impl Module {
    /// Zip installable via the Magisk app on a device that already has Magisk (same content + META-INF/com/google/android/...).
    pub fn installable_zip(&self) -> Result<Vec<u8>> {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("META-INF/com/google/android/update-binary".into(), UPDATE_BINARY.as_bytes().to_vec()),
            ("META-INF/com/google/android/updater-script".into(), b"#MAGISK\n".to_vec()),
        ];
        files.extend(crate::build::magisk::unzip_where(&self.zip, &|n| !n.starts_with("META-INF/"))?);
        zip_store(&files)
    }
}

/// Uncompressed (stored) zip, readable by busybox unzip and Magisk.
pub fn zip_store(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        if name.starts_with('/') || name.contains("..") || name.contains('\\') {
            bail!("bad zip entry name {name}");
        }
        let size = u32::try_from(data.len())?;
        let offset = u32::try_from(out.len())?;
        let mut c = flate2::Crc::new();
        c.update(data);
        let crc = c.sum();
        let n = name.as_bytes();
        // Fixed time 1980-01-01 00:00 (reproducible zip)
        let common = |v: &mut Vec<u8>| {
            v.extend_from_slice(&0u16.to_le_bytes()); // flags
            v.extend_from_slice(&0u16.to_le_bytes()); // method: stored
            v.extend_from_slice(&0u16.to_le_bytes()); // time
            v.extend_from_slice(&0x21u16.to_le_bytes()); // date
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&(n.len() as u16).to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes()); // extra
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&10u16.to_le_bytes()); // version needed
        common(&mut out);
        out.extend_from_slice(n);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&0x0314u16.to_le_bytes()); // made by: unix
        central.extend_from_slice(&10u16.to_le_bytes());
        common(&mut central);
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        central.extend_from_slice(&((0o100644u32) << 16).to_le_bytes()); // external attr
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(n);
    }
    let cd_off = u32::try_from(out.len())?;
    let count = u16::try_from(files.len())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&u32::try_from(central.len())?.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_roundtrip() {
        let files = vec![("module.prop".to_string(), b"id=x\n".to_vec()), ("system/etc/a.xml".to_string(), vec![7u8; 5000])];
        let z = zip_store(&files).unwrap();
        let names = ["module.prop", "system/etc/a.xml"];
        let got = crate::build::magisk::unzip(&z, &names).unwrap();
        assert_eq!(got["module.prop"], b"id=x\n");
        assert_eq!(got["system/etc/a.xml"], vec![7u8; 5000]);
    }

    #[test]
    fn bundled_modules_have_props() {
        for m in bundled().unwrap() {
            let got = crate::build::magisk::unzip(&m.zip, &["module.prop"]).unwrap();
            let prop = String::from_utf8(got["module.prop"].clone()).unwrap();
            assert!(prop.lines().any(|l| l == format!("id={}", m.id)), "{} module.prop id", m.id);
        }
    }

    #[test]
    fn installable_zip_has_installer() {
        // Built here rather than taken from BUNDLED: there are no bundled modules for this device yet.
        let files = vec![
            ("module.prop".to_string(), b"id=npc-test\nname=test\n".to_vec()),
            ("service.sh".to_string(), b"#!/system/bin/sh\n".to_vec()),
        ];
        let m = Module { id: "npc-test", zip: zip_store(&files).unwrap() };
        let z = m.installable_zip().unwrap();
        let got = crate::build::magisk::unzip_where(&z, &|_| true).unwrap();
        assert_eq!(got["META-INF/com/google/android/updater-script"], b"#MAGISK\n");
        assert!(got["META-INF/com/google/android/update-binary"].starts_with(b"#!/sbin/sh\n"));
        let orig = crate::build::magisk::unzip_where(&m.zip, &|_| true).unwrap();
        for (k, v) in &orig {
            assert_eq!(&got[k], v);
        }
        assert_eq!(got.len(), orig.len() + 2);
    }
}
