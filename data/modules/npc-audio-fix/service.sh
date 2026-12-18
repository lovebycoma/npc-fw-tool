#!/system/bin/sh
# After boot, show in the Magisk app (module description) whether AudioFlinger actually uses the short standby,
# so it can be checked without adb. Also kept in /data/adb/npc/audio-fix.status.
MODDIR=${0%/*}
until [ "$(getprop sys.boot_completed)" = 1 ]; do sleep 5; done
sleep 5
want=$(sed -n 's/^ro.audio.flinger_standbytime_ms=//p' $MODDIR/system.prop)
prop=$(getprop ro.audio.flinger_standbytime_ms)
ns=$(dumpsys media.audio_flinger 2>/dev/null | sed -n 's/.*Standby delay ns=\([0-9]*\).*/\1/p' | head -n 1)
if [ -n "$ns" ]; then
  af="$((ns / 1000000)) ms"
else
  af=unknown
fi
if [ -n "$ns" ] && [ "$((ns / 1000000))" = "$want" ]; then
  st="OK: output standby $af"
else
  st="NOT APPLIED: prop=${prop:-unset}, AudioFlinger standby=$af, wanted $want ms"
fi
desc="Removes the ~3 s speaker hiss after a sound ends (standby 3 s -> ${want} ms). Settings: /data/adb/npc/audio-fix.conf. Status: $st"
sed -i "s|^description=.*|description=$desc|" $MODDIR/module.prop
mkdir -p /data/adb/npc
echo "$(date) $st" > /data/adb/npc/audio-fix.status
echo "npc-audio-fix: $st" > /dev/kmsg
