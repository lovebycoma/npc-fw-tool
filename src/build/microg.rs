//! microG module (npc-microg): two official APKs from the latest microg/GmsCore release, installed as
//! system priv-apps. A lightweight Google services replacement (push, location, accounts) instead of GApps.
//!
//! - com.google.android.gms-<ver>.apk (microG Services), com.android.vending-<ver>.apk (microG Companion),
//!   both signed with the official microG key (NOGAPPS Project). -hw (Huawei) builds are not used.
//! - Signature spoofing: the LineageOS 23.2 GSI (userdebug) has microG-only spoofing (isMicrogSigned /
//!   fake-signature in services.jar, checked). Official key + fake-signature meta-data makes it look Google-signed.
//! - Permissions: privapp-permissions / default-permissions / sysconfig XML (same as lineageos4microg android_vendor_partner_gms).
//!   ro.control_privapp_permissions=log so boot doesn't stall if a newer microG asks for unlisted permissions.
//! - priv-apps don't get compressed native libs extracted, so they are unpacked to lib/arm64.

use crate::build::github::{self, Source};
use crate::build::magisk::unzip_where;
use crate::build::modules::{Module, zip_store};
use crate::tr;
use crate::ui::Ctx;
use anyhow::{Context, Result, bail};
use std::path::Path;

pub const ID: &str = "npc-microg";

const GMS: Source = Source {
    repo: "microg/GmsCore",
    label: "microG Services",
    matches: |n| n.starts_with("com.google.android.gms-") && n.ends_with(".apk") && !n.contains("-hw"),
};
const VENDING: Source = Source {
    repo: "microg/GmsCore",
    label: "microG Companion",
    matches: |n| n.starts_with("com.android.vending-") && n.ends_with(".apk") && !n.contains("-hw"),
};

const PRIVAPP: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<permissions>
    <privapp-permissions package="com.google.android.gms">
        <permission name="android.permission.ACCESS_BACKGROUND_LOCATION"/>
        <permission name="android.permission.CHANGE_DEVICE_IDLE_TEMP_WHITELIST"/>
        <permission name="android.permission.DUMP"/>
        <permission name="android.permission.FAKE_PACKAGE_SIGNATURE"/>
        <permission name="android.permission.FOREGROUND_SERVICE"/>
        <permission name="android.permission.INSTALL_LOCATION_PROVIDER"/>
        <permission name="android.permission.INTERACT_ACROSS_PROFILES"/>
        <permission name="android.permission.INTERACT_ACROSS_USERS"/>
        <permission name="android.permission.LOCATION_HARDWARE"/>
        <permission name="android.permission.MANAGE_USB"/>
        <permission name="android.permission.MODIFY_PHONE_STATE"/>
        <permission name="android.permission.NETWORK_SCAN"/>
        <permission name="android.permission.PACKAGE_USAGE_STATS"/>
        <permission name="android.permission.PROVIDE_DEFAULT_ENABLED_CREDENTIAL_SERVICE"/>
        <permission name="android.permission.PROVIDE_REMOTE_CREDENTIALS"/>
        <permission name="android.permission.READ_CONTACTS"/>
        <permission name="android.permission.READ_PRIVILEGED_PHONE_STATE"/>
        <permission name="android.permission.RECEIVE_SMS"/>
        <permission name="android.permission.START_ACTIVITIES_FROM_BACKGROUND"/>
        <permission name="android.permission.SYSTEM_ALERT_WINDOW"/>
        <permission name="android.permission.UPDATE_APP_OPS_STATS"/>
        <permission name="android.permission.UPDATE_DEVICE_STATS"/>
        <permission name="android.permission.WATCH_APPOPS"/>
        <permission name="android.permission.WRITE_SECURE_SETTINGS"/>
    </privapp-permissions>
    <privapp-permissions package="com.android.vending">
        <permission name="android.permission.DELETE_PACKAGES"/>
        <permission name="android.permission.FAKE_PACKAGE_SIGNATURE"/>
        <permission name="android.permission.INSTALL_PACKAGES"/>
        <permission name="android.permission.INTERACT_ACROSS_PROFILES"/>
        <permission name="android.permission.INTERACT_ACROSS_USERS"/>
        <permission name="android.permission.REQUEST_INSTALL_PACKAGES"/>
        <permission name="android.permission.UPDATE_PACKAGES_WITHOUT_USER_ACTION"/>
    </privapp-permissions>
</permissions>
"#;

const DEFAULT_PERMS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<exceptions>
    <exception package="com.google.android.gms">
        <permission name="android.permission.ACCESS_BACKGROUND_LOCATION" fixed="false"/>
        <permission name="android.permission.ACCESS_COARSE_LOCATION" fixed="false"/>
        <permission name="android.permission.ACCESS_FINE_LOCATION" fixed="false"/>
        <permission name="android.permission.GET_ACCOUNTS" fixed="false"/>
        <permission name="android.permission.POST_NOTIFICATIONS" fixed="false"/>
        <permission name="android.permission.READ_EXTERNAL_STORAGE" fixed="false"/>
        <permission name="android.permission.READ_PHONE_STATE" fixed="false"/>
        <permission name="android.permission.RECEIVE_SMS" fixed="false"/>
        <permission name="android.permission.SYSTEM_ALERT_WINDOW" fixed="false"/>
        <permission name="android.permission.WRITE_EXTERNAL_STORAGE" fixed="false"/>
    </exception>
    <exception package="com.android.vending">
        <permission name="android.permission.POST_NOTIFICATIONS" fixed="false"/>
    </exception>
</exceptions>
"#;

const SYSCONFIG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<config>
    <allow-in-power-save package="com.google.android.gms"/>
    <allow-in-data-usage-save package="com.google.android.gms"/>
    <allow-unthrottled-location package="com.google.android.gms"/>
    <allow-ignore-location-settings package="com.google.android.gms" attributionTag="com.google.android.gms.thunderbird"/>
    <app-link package="com.google.android.gms"/>
    <app-link package="com.android.vending"/>
    <backup-transport-whitelisted-service service="com.google.android.gms/.backup.BackupTransportService"/>
    <backup-transport-whitelisted-service service="com.google.android.gms/.backup.component.D2dTransportService"/>
    <app-data-isolation-whitelisted-app package="com.google.android.gms"/>
</config>
"#;

/// Fetch the latest microG (verify if already downloaded) and build the module zip.
pub fn module(ctx: &Ctx, dl: &Path) -> Result<Module> {
    let gms = github::resolve(ctx, &GMS, dl)?;
    let vending = github::resolve(ctx, &VENDING, dl)?;
    let version = |n: &str| n.rsplit('-').next().and_then(|v| v.strip_suffix(".apk")).unwrap_or("?").to_string();
    let (gv, vv) = (version(&gms.name()), version(&vending.name()));
    ctx.info(tr!("build-microg", &gv, &vv));
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            "module.prop".into(),
            format!(
                "id={ID}\nname=microG (Toss Front 1.5)\nversion={gv}\nversionCode={}\nauthor=tf-fw-tool\n\
                 description=microG Services {gv} + Companion {vv} (official microg/GmsCore release). Push, location and accounts without GApps.\n",
                gv.parse::<u64>().unwrap_or(1)
            )
            .into_bytes(),
        ),
        ("system.prop".into(), b"ro.control_privapp_permissions=log\n".to_vec()),
        ("system/etc/permissions/privapp-permissions-microg.xml".into(), PRIVAPP.as_bytes().to_vec()),
        ("system/etc/default-permissions/default-permissions-microg.xml".into(), DEFAULT_PERMS.as_bytes().to_vec()),
        ("system/etc/sysconfig/microg.xml".into(), SYSCONFIG.as_bytes().to_vec()),
    ];
    for (dir, asset) in [("GmsCore", &gms), ("Companion", &vending)] {
        let apk = std::fs::read(&asset.path)?;
        files.extend(app_files(dir, apk).with_context(|| asset.name())?);
    }
    Ok(Module { id: ID, zip: zip_store(&files)? })
}

/// system/priv-app/<dir>/<dir>.apk + lib/arm64/*.so
fn app_files(dir: &str, apk: Vec<u8>) -> Result<Vec<(String, Vec<u8>)>> {
    const LIB: &str = "lib/arm64-v8a/";
    let libs = unzip_where(&apk, &|n| n.starts_with(LIB) && n.ends_with(".so") && !n[LIB.len()..].contains('/'))?;
    if !apk.starts_with(b"PK") {
        bail!("not an APK");
    }
    let mut v = vec![(format!("system/priv-app/{dir}/{dir}.apk"), apk)];
    for (name, data) in libs {
        v.push((format!("system/priv-app/{dir}/lib/arm64/{}", &name[LIB.len()..]), data));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_match_release_names() {
        assert!((GMS.matches)("com.google.android.gms-252432036.apk"));
        assert!(!(GMS.matches)("com.google.android.gms-252432036-hw.apk"));
        assert!(!(GMS.matches)("com.google.android.gms-252432036.apk.asc"));
        assert!((VENDING.matches)("com.android.vending-84022636.apk"));
        assert!(!(VENDING.matches)("org.microg.gms-252432036-user.apk"));
    }

    #[test]
    fn xml_is_well_formed_enough() {
        for x in [PRIVAPP, DEFAULT_PERMS, SYSCONFIG] {
            assert!(x.starts_with("<?xml"));
            assert_eq!(x.matches('<').count(), x.matches('>').count());
        }
    }
}
