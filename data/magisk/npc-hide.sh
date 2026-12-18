#!/system/bin/sh
# Naver Pay Connect - after boot_completed, every boot (background).
# 1) Install the Magisk app once (never again after the user removes it).
#    Apps chosen at build time (/data/adb/npc/apps/app-<id>.apk + .conf) are installed once too; root=1 pre-grants root.
# 2) Root hiding: while DenyList enforcement is on, add every user app without root access to the DenyList.
#    Apps the user removed from the DenyList are not re-added (record: /data/adb/npc/hidden).
#    To stop: Magisk app -> Settings -> turn off 'Enforce DenyList'.

T=${0%/*}
M=$T/magisk
P=/data/adb/npc

log() { echo "npc-magisk: $*" > /dev/kmsg; }

# Install the APK via stdin (pm may not be able to read the path from the magisk domain)
install_apk() {
  cat "$1" | pm install -S "$(stat -c %s "$1")" > /dev/null 2>&1
}

# ------------------------------------------------------------ 1) apps
pending=0
[ -f $P/magisk.apk ] && [ ! -f $P/app-installed ] && pending=1
for a in $P/apps/app-*.apk; do
  [ -f "$a" ] && pending=1
done
[ $pending = 1 ] && sleep 15

if [ -f $P/magisk.apk ] && [ ! -f $P/app-installed ]; then
  if pm path com.topjohnwu.magisk > /dev/null 2>&1; then
    touch $P/app-installed
  elif install_apk $P/magisk.apk; then
    touch $P/app-installed
    log "Magisk app installed"
  else
    log "Magisk app install failed"
  fi
fi
[ -f $P/app-installed ] && rm -f $P/magisk.apk

# Chosen apps: install (keep if present) -> if root=1 grant root to its uid (policy 2 = allow, until 0 = forever) -> record, delete APK.
# On failure, retry next boot.
for a in $P/apps/app-*.apk; do
  [ -f "$a" ] || continue
  id=${a##*/app-}
  id=${id%.apk}
  conf=$P/apps/app-$id.conf
  pkg=$(sed -n 's/^package=//p' $conf 2> /dev/null)
  root=$(sed -n 's/^root=//p' $conf 2> /dev/null)
  case "$pkg" in
    ''|*[!A-Za-z0-9._]*)
      log "app $id: bad package name"
      continue
      ;;
  esac
  if pm path "$pkg" > /dev/null 2>&1; then
    log "app $id ($pkg) already installed"
  elif install_apk "$a"; then
    log "app $id ($pkg) installed"
  else
    log "app $id ($pkg) install failed"
    continue
  fi
  if [ "$root" = 1 ]; then
    uid=$(pm list packages -U "$pkg" 2> /dev/null | grep -F "package:$pkg uid:" | sed 's/.* uid://; s/[^0-9].*//' | head -n 1)
    case "$uid" in
      ''|*[!0-9]*)
        log "app $id: uid not found, root not granted"
        continue
        ;;
    esac
    if $M --sqlite "REPLACE INTO policies (uid,policy,until,logging,notification) VALUES($uid,2,0,1,1)" > /dev/null 2>&1; then
      log "app $id: root granted to uid $uid"
    else
      log "app $id: root grant failed"
      continue
    fi
  fi
  touch $P/app-$id.installed
  rm -f "$a" $conf
done

# ------------------------------------------------------------ 2) DenyList
touch $P/hidden
while :; do
  if $M --denylist status > /dev/null 2>&1; then
    # Hidden (renamed) Magisk app
    req=$($M --sqlite "SELECT value FROM strings WHERE key='requester'" 2> /dev/null | sed -n 's/^value=//p')
    # UIDs granted root
    granted=$($M --sqlite "SELECT uid FROM policies WHERE policy=2" 2> /dev/null | sed -n 's/^uid=//p')
    have=$($M --denylist ls 2> /dev/null | cut -d'|' -f1)
    pm list packages -3 -U 2> /dev/null > $P/pkgs
    while read -r l; do
      pkg=${l#package:}
      pkg=${pkg%% *}
      uid=${l##*uid:}
      uid=${uid%%,*}
      [ -z "$pkg" ] && continue
      [ "$pkg" = com.topjohnwu.magisk ] && continue
      [ -n "$req" ] && [ "$pkg" = "$req" ] && continue
      echo "$have" | grep -qxF "$pkg" && continue
      grep -qxF "$pkg" $P/hidden && continue
      echo "$granted" | grep -qxF "$uid" && continue
      $M --denylist add "$pkg" > /dev/null 2>&1 && echo "$pkg" >> $P/hidden
    done < $P/pkgs
    # Drop uninstalled apps from the record (re-hidden if reinstalled)
    sed 's/^package://; s/ .*//' $P/pkgs > $P/pkgnames
    if [ -s $P/pkgnames ]; then
      grep -xFf $P/pkgnames $P/hidden > $P/hidden.new
      mv -f $P/hidden.new $P/hidden
    fi
  fi
  sleep 30
done
