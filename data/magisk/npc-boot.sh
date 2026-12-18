#!/system/bin/sh
# Naver Pay Connect - post-fs-data, every boot, before Magisk's post-fs-data.
# 1) If the npc_magisk index changed (first boot / reinstall), extract files:
#    /data/adb/magisk binaries (replaces the app's 'additional setup'), Magisk app, chosen modules
#    (mod-<id>.zip -> /data/adb/modules/<id>), chosen apps (app-<id>.apk/.conf -> /data/adb/npc/apps, installed by npc-hide.sh)
# 2) Once: enable Zygisk and DenyList
# 3) Every boot: make userdebug/unlock props look stock (before zygote starts)

T=${0%/*}
M=$T/magisk
D=/data/adb
P=$D/npc
VER=@MAGISK_VER_CODE@

log() { echo "npc-magisk: $*" > /dev/kmsg; }

mkdir -p $P
chmod 700 $D

payload() {
  if [ -b /dev/block/mapper/npc_magisk ]; then
    echo /dev/block/mapper/npc_magisk
    return
  fi
  for d in /sys/block/dm-*; do
    if [ "$(cat $d/dm/name 2>/dev/null)" = npc_magisk ]; then
      echo /dev/block/${d##*/}
      return
    fi
  done
}

# Install a module with the same perms and SELinux labels as the Magisk app would.
# Skip if unchanged; don't reinstall a module the user removed (only a changed version); keep user-disabled modules disabled.
module() {
  zip=$1
  id=${zip##*/mod-}
  id=${id%.zip}
  sum=$(sha256sum $zip | cut -d' ' -f1)
  [ "$(cat $P/mod-$id 2>/dev/null)" = "$sum" ] && return
  dir=$D/modules/$id
  if [ -f $P/mod-$id ] && [ ! -d $dir ]; then
    echo $sum > $P/mod-$id
    log "module $id was removed by the user, not reinstalling"
    return
  fi
  off=0
  [ -f $dir/disable ] && off=1
  rm -rf $dir
  mkdir -p $dir
  if $D/magisk/busybox unzip -oq $zip -d $dir; then
    [ $off = 1 ] && touch $dir/disable
    chown -R 0:0 $dir
    find $dir -type d -exec chmod 755 {} +
    find $dir -type f -exec chmod 644 {} +
    find $dir -type f \( -name '*.sh' -o -path '*/bin/*' \) -exec chmod 755 {} +
    chcon -R u:object_r:system_file:s0 $dir
    echo $sum > $P/mod-$id
    log "module $id installed"
  else
    rm -rf $dir
    log "module $id: unzip failed"
  fi
}

# ------------------------------------------------------------ 1) files
dev=$(payload)
if [ -z "$dev" ]; then
  log "npc_magisk partition not found"
else
  dd if=$dev of=$P/index bs=4096 count=1 2>/dev/null
  if ! cmp -s $P/index $P/index.done || ! grep -qxF "MAGISK_VER_CODE=$VER" $D/magisk/util_functions.sh 2>/dev/null; then
    tmp=$P/new
    rm -rf $tmp
    mkdir -p $tmp
    ok=0
    while read -r name off size sum; do
      case "$name" in
        NPCMAGISK) ok=1; continue ;;
        END) break ;;
        ''|*/*) ok=0; break ;;
      esac
      dd if=$dev of=$tmp/$name bs=4096 skip=$off count=$(( (size + 4095) / 4096 )) 2>/dev/null
      truncate -s $size $tmp/$name
      if [ "$(sha256sum $tmp/$name | cut -d' ' -f1)" != "$sum" ]; then
        log "checksum mismatch: $name"
        ok=0
        break
      fi
    done < $P/index
    if [ $ok = 1 ] && [ -f $tmp/magisk.apk ] && [ -f $tmp/busybox ]; then
      [ -f $P/app-installed ] || mv -f $tmp/magisk.apk $P/magisk.apk
      rm -f $tmp/magisk.apk
      # Chosen apps (app-<id>.apk + .conf): hand only not-yet-installed ones to npc-hide.sh
      for a in $tmp/app-*.apk; do
        [ -f "$a" ] || continue
        id=${a##*/app-}
        id=${id%.apk}
        if [ ! -f $P/app-$id.installed ] && [ -f $tmp/app-$id.conf ]; then
          mkdir -p $P/apps
          mv -f $a $tmp/app-$id.conf $P/apps/
        fi
      done
      rm -f $tmp/app-*
      mkdir -p $tmp/mods $D/modules
      mv -f $tmp/mod-*.zip $tmp/mods/ 2>/dev/null
      rm -rf $D/magisk
      mkdir -p $D/magisk
      cp -f $tmp/* $D/magisk/ 2>/dev/null
      chmod 755 $D/magisk/*
      chown -R 0:0 $D/magisk
      log "installed Magisk $VER into $D/magisk"
      for z in $tmp/mods/mod-*.zip; do
        [ -f "$z" ] && module "$z"
      done
      cp -f $P/index $P/index.done
    else
      log "bad npc_magisk payload"
    fi
    rm -rf $tmp
  fi
  rm -f $P/index
fi

# ------------------------------------------------------------ 2) settings
if [ ! -f $P/configured ] && [ -f $D/magisk/busybox ]; then
  $M --daemon
  if $M --sqlite "REPLACE INTO settings (key,value) VALUES('zygisk',1)" &&
     $M --sqlite "REPLACE INTO settings (key,value) VALUES('denylist',1)"; then
    touch $P/configured
    log "zygisk and denylist enabled"
  fi
fi

# ------------------------------------------------------------ 3) props
# Change only existing props, and only if different
rp() {
  v=$(getprop "$1")
  if [ -n "$v" ] && [ "$v" != "$2" ]; then
    $M resetprop -n "$1" "$2"
  fi
}
rp ro.debuggable 0
rp ro.secure 1
rp ro.adb.secure 1
rp ro.build.type user
rp ro.build.tags release-keys
rp ro.boot.vbmeta.device_state locked
rp ro.boot.verifiedbootstate green
rp ro.boot.flash.locked 1
rp ro.boot.veritymode enforcing
rp ro.boot.warranty_bit 0
rp ro.warranty_bit 0
rp ro.vendor.boot.warranty_bit 0
rp ro.vendor.warranty_bit 0
rp ro.secureboot.lockstate locked
rp vendor.boot.vbmeta.device_state locked
rp vendor.boot.verifiedbootstate green
# userdebug / test-keys inside build strings (fingerprint, description, flavor, ...)
getprop | grep -E 'userdebug|test-keys|dev-keys' | while IFS= read -r l; do
  k=${l#\[}
  k=${k%%\]*}
  v=${l#*\]: \[}
  v=${v%\]}
  case "$k" in
    ro.*) ;;
    *) continue ;;
  esac
  n=$(echo "$v" | sed 's/userdebug/user/g; s/test-keys/release-keys/g; s/dev-keys/release-keys/g')
  $M resetprop -n "$k" "$n"
done
