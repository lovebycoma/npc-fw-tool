#!/system/bin/sh
# Reduce the hiss after playback ends (default tf-fw-tool module).
# AudioFlinger keeps the output open, sending silence, for ro.audio.flinger_standbytime_ms (default 3000) after
# the last sound; meanwhile the ES8316 driver keeps the speaker amp (spk-con GPIO) on, so the noise floor is audible.
# A shorter standby makes the HAL close the PCM (codec mute -> amp off) sooner. Too short may clip starts or pop.
# Config file (defaults if missing): /data/adb/npc/audio-fix.conf
#   STANDBY_MS=300
# The value is applied twice: Magisk loads system.prop after post-fs-data scripts (no PATH dependency),
# and resetprop here in case system.prop loading is skipped.
MODDIR=${0%/*}
STANDBY_MS=300
CONF=/data/adb/npc/audio-fix.conf
[ -f $CONF ] && . $CONF
case "$STANDBY_MS" in
  ''|*[!0-9]*) STANDBY_MS=300 ;;
esac
P=ro.audio.flinger_standbytime_ms
printf '%s=%s\n' $P "$STANDBY_MS" > $MODDIR/system.prop
if command -v resetprop >/dev/null 2>&1; then
  resetprop -n $P "$STANDBY_MS"
else
  /data/adb/magisk/magisk resetprop -n $P "$STANDBY_MS"
fi
echo "npc-audio-fix: $P=$STANDBY_MS (now $(getprop $P))" > /dev/kmsg
