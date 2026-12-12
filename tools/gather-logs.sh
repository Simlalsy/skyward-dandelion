#!/bin/sh
# Gathers everything a Skyward port needs to be debugged from one phone into
# one archive: the recovery's own log, the phone's kernel log, logcat, the
# properties, the partition table, the input devices, the phone's fstab and
# the device configuration. Nothing that could open the phone is taken: the
# control socket's key is left behind.
#
#   ./gather-logs.sh                          # adb from PATH
#   ADB=/path/to/adb ./gather-logs.sh
#   ./gather-logs.sh -s EEV845AA9LBQ8X85      # one of several phones
#   ./gather-logs.sh -o /tmp/out             # where to keep the archive
#
# Run it with the phone sitting in Skyward's recovery (adb shows "recovery").

set -eu

ADB_BIN="${ADB:-adb}"
SERIAL=""
OUT_DIR="."

while [ $# -gt 0 ]; do
    case "$1" in
        -s|--serial) SERIAL="$2"; shift 2 ;;
        -o|--out) OUT_DIR="$2"; shift 2 ;;
        -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 1 ;;
    esac
done

if ! command -v "$ADB_BIN" >/dev/null 2>&1; then
    echo "adb was not found: pass it as ADB=/path/to/adb $0" >&2
    exit 1
fi

set -- get-state
[ -n "$SERIAL" ] && set -- -s "$SERIAL" get-state
state="$("$ADB_BIN" "$@" 2>/dev/null | head -n 1 || true)"
if [ -z "$state" ]; then
    echo "no phone answers: start Skyward's recovery, plug it in, and check 'adb devices'" >&2
    exit 2
fi
echo "phone: $state"

COLLECT='
d=/tmp/skyward-logs
rm -rf "$d" /tmp/skyward-logs.tgz
mkdir -p "$d"
cp -a /skyward/run "$d/run" 2>/dev/null
rm -f "$d/run/shared.key" "$d"/run/begin.*
cp -a /cache/recovery "$d/cache-recovery" 2>/dev/null
cp /skyward/device.toml "$d/device.toml" 2>/dev/null
cp /vendor/etc/fstab.* "$d/" 2>/dev/null
dmesg > "$d/dmesg.txt" 2>&1
logcat -d -v threadtime > "$d/logcat.txt" 2>&1
getprop > "$d/props.txt" 2>&1
cat /proc/cmdline > "$d/cmdline.txt" 2>&1
uname -a > "$d/uname.txt" 2>&1
cat /proc/partitions > "$d/partitions.txt" 2>&1
ls -l /dev/block/by-name /dev/input > "$d/devices.txt" 2>&1
cat /proc/bus/input/devices > "$d/input-devices.txt" 2>&1
mount > "$d/mount.txt" 2>&1
tar -czf /tmp/skyward-logs.tgz -C /tmp skyward-logs
ls -l /tmp/skyward-logs.tgz
'

if [ -n "$SERIAL" ]; then
    "$ADB_BIN" -s "$SERIAL" shell "$COLLECT"
else
    "$ADB_BIN" shell "$COLLECT"
fi

mkdir -p "$OUT_DIR"
name="skyward-logs-$(date +%Y%m%d-%H%M%S).tgz"
out="$OUT_DIR/$name"

if [ -n "$SERIAL" ]; then
    "$ADB_BIN" -s "$SERIAL" pull /tmp/skyward-logs.tgz "$out" >/dev/null
else
    "$ADB_BIN" pull /tmp/skyward-logs.tgz "$out" >/dev/null
fi

echo ""
echo "saved: $out ($(wc -c < "$out") bytes)"
if command -v sha256sum >/dev/null 2>&1; then
    echo "sha256: $(sha256sum "$out" | cut -d' ' -f1)"
elif command -v shasum >/dev/null 2>&1; then
    echo "sha256: $(shasum -a 256 "$out" | cut -d' ' -f1)"
fi
echo "send this archive back: it holds the recovery log, dmesg, logcat,"
echo "the properties, the partition table, the input devices, the phone's"
echo "fstab and the device configuration."
