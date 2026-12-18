#!/system/bin/sh
# Turn the backlight off while the whole screen is black (default tf-fw-tool module).
# Compares the raw screencap (RGBA) to an all-black reference with cmp, which stops at the first differing byte,
# so it is cheap on normal screens and reads everything only when the screen is black.
# No capture while the screen is off (brightness 0). If Android changes brightness while we dimmed it, follow that value.
# Config file (defaults if missing): /data/adb/npc/black-backlight.conf
#   INTERVAL=2      # check interval while lit (s)
#   DIM_INTERVAL=1  # check interval while dimmed (s)
#   HOLD=2          # consecutive black checks before dimming

INTERVAL=2
DIM_INTERVAL=1
HOLD=2
CONF=/data/adb/npc/black-backlight.conf
[ -f $CONF ] && . $CONF

log() { echo "npc-black-backlight: $*" > /dev/kmsg; }

until [ "$(getprop sys.boot_completed)" = 1 ]; do sleep 5; done
sleep 10

BL=
for d in /sys/class/backlight/*; do
  if [ -w "$d/brightness" ]; then
    BL=$d/brightness
    break
  fi
done
if [ -z "$BL" ]; then
  log "no backlight found"
  exit 0
fi

W=/dev/npc-black-backlight
rm -rf $W
mkdir -p $W
chmod 700 $W

# References: screen-sized black pixels (alpha ff and 00). Header (width, height, format...) length is hl
make_refs() {
  screencap > $W/cap 2>/dev/null || return 1
  set -- $(od -An -tu4 -N8 $W/cap)
  w=$1 h=$2
  [ -n "$w" ] && [ -n "$h" ] && [ "$w" -gt 0 ] && [ "$h" -gt 0 ] || return 1
  px=$((w * h * 4))
  size=$(stat -c %s $W/cap)
  hl=$((size - px))
  [ $hl -ge 12 ] && [ $hl -le 64 ] || return 1
  for a in 377 000; do
    printf "\\000\\000\\000\\$a" > $W/p
    while [ $(stat -c %s $W/p) -lt $px ]; do
      cat $W/p $W/p > $W/p2
      mv -f $W/p2 $W/p
    done
    head -c $px $W/p > $W/ref$a
  done
  rm -f $W/p $W/cap
  echo $hl > $W/hl
  echo $size > $W/size
  log "backlight $BL, screen ${w}x${h}, header $hl"
}

# Compare pixels only, skipping the header (toybox cmp FILE1 FILE2 SKIP1 SKIP2)
black() {
  screencap > $W/cap 2>/dev/null || return 1
  [ "$(stat -c %s $W/cap)" = "$(cat $W/size)" ] || { make_refs; return 1; }
  hl=$(cat $W/hl)
  cmp -s $W/cap $W/ref377 $hl 0 || cmp -s $W/cap $W/ref000 $hl 0
}

until make_refs; do sleep 30; done

dimmed=0
saved=0
count=0
while :; do
  cur=$(cat $BL)
  if [ $dimmed = 1 ]; then
    if [ "$cur" != 0 ]; then
      # Android changed brightness (screen on / brightness adjust): follow it
      dimmed=0
      count=0
    elif ! black; then
      echo $saved > $BL
      dimmed=0
      count=0
    fi
    rm -f $W/cap
    sleep $DIM_INTERVAL
    continue
  fi
  if [ "$cur" -gt 0 ] 2>/dev/null && black; then
    count=$((count + 1))
    if [ $count -ge $HOLD ]; then
      saved=$cur
      echo 0 > $BL
      dimmed=1
    fi
  else
    count=0
  fi
  rm -f $W/cap
  sleep $INTERVAL
done
