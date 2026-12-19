![Skyward Recovery](assets/hero.jpg)

# Skyward for the Redmi 9A

**English** | [简体中文](README.zh-CN.md)

> [!WARNING]
> **For AOSP-style custom ROMs built for the blossom family only. Never flash on 32-bit systems or on the stock MIUI system — it will bootloop, and you do so at your own risk.**
>
> 仅限 blossom 构建的类原生系统使用；32 位系统以及原版 MIUI 系统禁止刷入，否则会导致无限重启，后果自负！

A ready-to-flash recovery for the **Redmi 9A / 9A Sport** (`dandelion`, MediaTek MT6765, A-only,
720×1600), built on [kirklin/skyward](https://github.com/kirklin/skyward) — a recovery written in
Rust from scratch. It runs the kernel of the installed system's boot partition, so it opens the data
that system encrypted; see [§48](docs/dandelion.md#48-the-recovery-runs-the-kernel-the-system-runs).

The same image is offered for the rest of the **blossom family** — `angelica`, `angelican`,
`angelicain`, `cattail` (Redmi 9C, 9C NFC, 9 Activ, Poco C3): it calls itself by the name the phone
reports on its kernel command line, so the pages name the member the image is running on. Only
`dandelion` has been tested; see [§45](docs/dandelion.md#45-one-image-serves-the-blossom-family).

**[Download the latest image](https://github.com/Simlalsy/skyward-dandelion/releases)** ·
[What the port had to solve](docs/dandelion.md)

## What works on this phone

Verified on the author's Redmi 9A (M2006C3LI) running aospa_blossom on Android 17, with `f2fs`
userdata encrypted by FBE v1. The recovery is built on that system's own boot kernel, so the data it
encrypted opens; the kernel travels in the recovery image ([§48](docs/dandelion.md#48-the-recovery-runs-the-kernel-the-system-runs)).

| What | How it was verified |
|---|---|
| Touch screen, tap-to-wake, Chinese UI | 15 languages; touch read from the panel's own event node (its number follows the kernel: `event2` on the stock kernel, `event3` on the system's) |
| Scrolling without tearing | the pages are presented through DRM atomic commits (upstream 0.6.0's surface); the legacy `fb0` is no longer written, so a screenshot has to come from the display path |
| Decrypting `/data` | from the Decrypt page (r20): the key service registers with the hardware service directory, `/data` mounts, and the owner's files read as they are — a 51,195,860-byte file came off `/sdcard` over MTP with a matching SHA-256 |
| File transfer over MTP | 2 MiB written and read back with a matching SHA-256 |
| Deleting over MTP | `DeleteObject` answered `0x2001`; the object and its file went |
| MTP edge cases | empty file, Chinese names and nested folders copied; over-long names refused |
| Installing packages | an install-script zip ran to `Ran { wipe_cache: false }` |
| Backup and restore | boot, dtbo and the vbmeta images backed up with checksums; a restore wrote back vbmeta_system, vbmeta_vendor, recovery, nvram, nvdata, nvcfg, protect1, protect2 and persist — `backup restored, all but []`; a 7.3 GiB backup (system, vendor, product, odm, system_ext, data, internal storage) restored the same way |
| Mounting, file manager | system, vendor, product, odm and system_ext mounted from the Mount page; `/sdcard` once `/data` is decrypted |
| ADB | root shell while the recovery runs |
| Program logs | from r23 `logd` runs, the phone's own programs can write to it (`logdw` is 0222), and what it holds is written to `/cache/recovery/log` — turned over to `last_log` when the next boot starts: a program running as uid 1000 wrote a line that was still there after a reboot. From r25 the kernel's own log is in the same file, read from `/dev/kmsg` and starting at the boot's first line |
| Who built it | About page: built by Simlalsy, original Skyward by kirklin |

## What this port adds to upstream

Upstream Skyward runs on many phones; this fork is the port to one of them. Beyond the device
configuration, the work below is this fork's own: some of it is new code, and some of it is an
upstream feature this port had to bring up on this phone.

| Added here | What it does |
|---|---|
| One image for the blossom family | `dandelion`, `angelica`, `angelican`, `angelicain` and `cattail` are read from `androidboot.hwname`, and the image calls itself by the name the phone reports ([§45](docs/dandelion.md#45-one-image-serves-the-blossom-family)) |
| MediaTek baseband and EFS backup | `nvram`, `nvdata`, `nvcfg`, `protect1`, `protect2` and `persist` back up the IMEI and radio calibration, the runtime NV, the modem's protected storage, and the WLAN and sensor calibration |
| The super page | GB/MB size fields, recording the real size in the metadata, restoring the factory 4.5 GiB layout or the table the last resize replaced ([§46](docs/dandelion.md#46-supers-size-changed-from-advanced), [§47](docs/dandelion.md#47-the-factory-size-the-phone-came-with-is-the-builds-to-say)) |
| A data partition with no filesystem | the page says so, and offers formatting data without the factory reset, which would stop on the cache partition the log lives in |
| The recovery's own partition table | a `[table]` in the device configuration opens data when the phone's own table (a file of `/vendor`) is out of reach; erasing and formatting are refused while it is in use, with the reason on screen |
| A check without its program | opening data runs `fsck.f2fs`, which only the installed system carries; where it cannot be reached the mount goes ahead and the kernel decides |
| The log on disk | what `logd` holds and the kernel's own ring go to `/cache/recovery/log`, turned over to `last_log` on the next boot ([§42](docs/dandelion.md#42-the-log-survives-the-reboot-what-logd-holds-written-down), [§43](docs/dandelion.md#43-the-kernels-own-log-goes-in-the-file-too)) |
| MTP, installs and decryption on this phone | MTP transfers and deletes through the kernel's `mtp.gs` rather than functionfs, zip install and `adb sideload` through the recovery's own installer, and FBE v1 decryption through Keymaster 4.0 HIDL |
| 15 languages | every page this port adds is translated into all fifteen, and the language is chosen on screen |

The installer, the module loader, dual boot and the rest of the recovery are the upstream
project's work; its features are documented in
[kirklin/skyward](https://github.com/kirklin/skyward).

The tree follows upstream **0.6.1**: text editing (undo, selection, find and replace, line numbers),
the file manager's multi-select and new folders, named backups with notes, the adb switch in the
settings, log export, resumable updates, the WLAN memory and network time, the brightness curve,
and a factory reset that can keep internal storage or only the backups (and the screen lock) and
shows what each part takes first.

## Sending in the logs

If a page misbehaves on your phone, one command gathers everything needed to
look at it. With the phone sitting in Skyward's recovery and `adb` installed:

```
tools\gather-logs.bat              # Windows
./tools/gather-logs.sh             # Linux, macOS
```

It writes `skyward-logs-<time>.tgz` beside you and prints its SHA-256: the
recovery's own log, the kernel's, logcat, the properties, the partition table,
the input devices, the phone's fstab and the device configuration - and
nothing that could open the phone. On Windows pass `-Adb C:\path\adb.exe`
where `adb` is not on PATH, `-Serial <serial>` to pick one of several phones,
`-OutDir <dir>` to keep it elsewhere; the shell script takes `-o <dir>` and
`-s <serial>` and reads `ADB` from the environment.

## Known limits

- **A-only, no slots.** Dual boot, OTA/snapshot merging, virtual A/B and fastbootd are not available
  on this phone, and the recovery does not offer them.
- **Key material.** Only crDroid's FBE v1 was brought through. The stock Android 11 ROM's scrypt
  key material is not supported.
- **`ro.build.user` / `ro.build.host`.** The vendor's `init` sets them once; the recovery writes them
  only while they are still free, and reports the same build information in `ro.skyward.*`.
- **Clock.** This phone's `persist` has no `time/ats_2`, so the clock comes from the RTC alone.
- **MTP size in Shell COM.** Windows' Shell `Size` property reads 0 for every MTP object; `System.Size`
  and Explorer's own column show the file's real size.
- **Sideload needs a swipe.** `adb sideload` of a zip with an install script stops at the phone's
  confirmation page; the computer prints nothing more until the slider is dragged, after which the
  script runs to `Ran { wipe_cache: false }`.
- **Settings live on `/metadata`.** Upstream keeps the settings and the joined WLAN networks there; this phone's `metadata` partition (`mmcblk0p14`) came empty and is formatted once as ext4 for it (its own system mounts `/metadata` from `md_udc` instead). Unformatted, the home page says the settings could not be read and defaults are used.
- **Not exercised.** OTG drives and microSD cards (no hardware at hand).
- **Keys stay with the process that opened them.** A file under `/data` read from `adb shell`
  fails with `Required key not available`: the keys are let in for the process that opened the
  partition, and the recovery's own file manager and MTP server are that process.
- **The log holds both halves.** `/cache/recovery/log` holds the kernel's own log from the boot's first
  line ([§43](docs/dandelion.md#43-the-kernels-own-log-goes-in-the-file-too)) and what `logd` took since
  the boot ([§42](docs/dandelion.md#42-the-log-survives-the-reboot-what-logd-holds-written-down)), with
  `last_log` for the run before it. The kernel half is the ring's last part — a very long boot can lose
  its first driver lines before the recovery starts reading — and an enforcing build would still need
  SELinux to let the phone's programs write.

## Attribution and licence

The port is built by **[Simlalsy](https://github.com/Simlalsy)**. The original project,
**[kirklin/skyward](https://github.com/kirklin/skyward)**, is by
**[kirklin](https://github.com/kirklin)** and its contributors; every upstream commit is kept here
with its original author and date.

The port and the upstream project are released under the **AGPL-3.0-or-later** licence — see
[LICENSE](LICENSE) and [NOTICE](NOTICE). The engineering record, including what was measured on hardware, is in
[docs/dandelion.md](docs/dandelion.md).
