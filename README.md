![Skyward Recovery](assets/hero.jpg)

# Skyward for the Redmi 9A

**English** | [简体中文](README.zh-CN.md)

A ready-to-flash recovery for the **Redmi 9A / 9A Sport** (`dandelion`, MediaTek MT6765, A-only,
720×1600), built on [kirklin/skyward](https://github.com/kirklin/skyward) — a recovery written in
Rust from scratch.

**[Download the latest image](https://github.com/Simlalsy/skyward-dandelion/releases)** ·
[What the port had to solve](docs/dandelion.md)

## What works on this phone

Verified on the author's Redmi 9A (M2006C3LI) running crDroid Android 11, with `f2fs` userdata
encrypted by FBE v1.

| What | How it was verified |
|---|---|
| Touch screen, tap-to-wake, Chinese UI | 16 languages; touch read from `/dev/input/event2` |
| Decrypting `/data` | `/data` opens as f2fs after every cold boot, once `binderfs` is mounted |
| File transfer over MTP | 2 MiB written and read back with a matching SHA-256 |
| Deleting over MTP | `DeleteObject` answered `0x2001`; the object and its file went |
| MTP edge cases | empty file, Chinese names and nested folders copied; over-long names refused |
| Installing packages | an install-script zip ran to `Ran { wipe_cache: false }` |
| Backup and restore | boot, dtbo, vbmeta, vbmeta_system, vbmeta_vendor, recovery: restored with `all but []` |
| Mounting, file manager | super, system, vendor and `/sdcard` mounted from the UI |
| ADB | root shell while the recovery runs |
| Who built it | About page: built by Simlalsy, original Skyward by kirklin |

The installer, the module loader, dual boot and the rest of the recovery are the upstream
project's work; its features are documented in
[kirklin/skyward](https://github.com/kirklin/skyward).

## Known limits

- **A-only, no slots.** Dual boot, OTA/snapshot merging, virtual A/B and fastbootd are not available
  on this phone, and the recovery does not offer them.
- **Key material.** Only crDroid's FBE v1 was brought through. The stock Android 11 ROM's scrypt
  key material is not supported.
- **`ro.build.user` / `ro.build.host`.** The vendor's `init` sets them once; the recovery reports
  its own build information in `ro.skyward.*` instead.
- **Clock.** This phone's `persist` has no `time/ats_2`, so the clock comes from the RTC alone.
- **MTP size in Shell COM.** Windows' Shell `Size` property reads 0 for every MTP object; `System.Size`
  and Explorer's own column show the file's real size.
- **Untested.** OTG drives and microSD cards were not exercised (no hardware at hand).

## Attribution and licence

The port is built by **[Simlalsy](https://github.com/Simlalsy)**. The original project,
**[kirklin/skyward](https://github.com/kirklin/skyward)**, is by
**[kirklin](https://github.com/kirklin)** and its contributors; every upstream commit is kept here
with its original author and date.

The port's changes are released under the same **GPL-3.0** licence — see [LICENSE](LICENSE) and
[NOTICE](NOTICE). The engineering record, including what was measured on hardware, is in
[docs/dandelion.md](docs/dandelion.md).
