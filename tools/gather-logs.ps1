# Gathers everything a Skyward port needs to be debugged from one phone into
# one archive: the recovery's own log, the phone's kernel log, logcat, the
# properties, the partition table, the input devices, the phone's fstab and
# the device configuration. Nothing that could open the phone is taken: the
# control socket's key is left behind.
#
#   .\gather-logs.ps1                     # adb from PATH
#   .\gather-logs.ps1 -Adb C:\adb\adb.exe
#   .\gather-logs.ps1 -Serial EEV845AA9LBQ8X85
#
# Run it with the phone sitting in Skyward's recovery (adb shows "recovery").

[CmdletBinding()]
param(
    [string]$Adb = 'adb',
    [string]$Serial = '',
    [string]$OutDir = '.',
    [string]$Name = ''
)

$ErrorActionPreference = 'Stop'

$found = Get-Command $Adb -ErrorAction SilentlyContinue
if (-not $found) {
    Write-Host "adb was not found: pass it with -Adb C:\path\to\adb.exe" -ForegroundColor Red
    exit 1
}
$adbPath = $found.Source
$adbArgs = @()
if ($Serial -ne '') { $adbArgs = @('-s', $Serial) }

$state = (& $adbPath @adbArgs get-state 2>$null | Select-Object -First 1)
if ($LASTEXITCODE -ne 0 -or -not $state) {
    Write-Host "no phone answers: start Skyward's recovery, plug it in, and check 'adb devices'" -ForegroundColor Red
    exit 2
}
Write-Host "phone: $($state.Trim())" -ForegroundColor Green

# The recovery's shell does the work; adb hands the whole script over at once.
$collect = @'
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
for k in recovery-version build-date; do
    [ -r /skyward/run/$k ] && cp /skyward/run/$k "$d/$k" 2>/dev/null
done
tar -czf /tmp/skyward-logs.tgz -C /tmp skyward-logs
ls -l /tmp/skyward-logs.tgz
'@

& $adbPath @adbArgs shell $collect
if ($LASTEXITCODE -ne 0) {
    Write-Host "the phone could not build the archive (is this Skyward's recovery?)" -ForegroundColor Red
    exit 3
}

if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Path $OutDir | Out-Null }
if ($Name -eq '') {
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $Name = "skyward-logs-$stamp.tgz"
}
$out = Join-Path $OutDir $Name
& $adbPath @adbArgs pull /tmp/skyward-logs.tgz $out | Out-Null
if ($LASTEXITCODE -ne 0 -or -not (Test-Path $out)) {
    Write-Host "the archive could not be pulled to $out" -ForegroundColor Red
    exit 4
}

$size = (Get-Item $out).Length
$hash = (Get-FileHash -Algorithm SHA256 $out).Hash.ToLower()
Write-Host ""
Write-Host "saved: $out ($size bytes)" -ForegroundColor Green
Write-Host "sha256: $hash"
Write-Host "send this archive back: it holds the recovery log, dmesg, logcat,"
Write-Host "the properties, the partition table, the input devices, the phone's"
Write-Host "fstab and the device configuration."
