# Redmi 9A (dandelion) port of Skyward

**English** | [简体中文](dandelion.zh-CN.md)

Skyward built for the **Redmi 9A / 9A Sport (dandelion, MediaTek MT6765, A-only, 720x1600)**,
targeting the crDroid 16 (Android 16) community build for blossom.

This document is the port's engineering record: what Skyward assumes about a phone, what this
device does instead, every change made to the tree, and what was verified on real hardware.

Forked from https://github.com/kirklin/skyward (GPL-3.0). All changes stay under the same licence.

> Status: **port complete, each feature verified on hardware one by one, decryption included**. Display (fbdev backend), touch (including touch wake), TEE/keymaster/gatekeeper (TWRP Android 11 library set + real linker64), super mount, `/metadata` (`md_udc`), BCB (`misc→para`), backup/restore, installing a zip, formatting, and the Chinese UI all run on the Redmi 9A. On decryption: we established that `pKMblob` in `keymaster_key_blob` is only an 8-byte marker stamped by keystore2's `km_compat` (not a container); the code is implemented as strip-the-marker with a fallback that keeps it, and a re-encrypted `/data` was later produced and decrypted end to end on hardware (§23, §24). The images built since 2026-12-11 do not get the keymaster up (§39), so that verification belongs to r15 and the service needs to be put right again before decryption works on a new image.
> Target scope: **B — complete port including decryption**. This document keeps every technical fact already established, so later work needs no re-investigation.

## 1. Achieved (boots + root adb)

- **Build environment ready**: Rust 1.100.0 (default + aarch64-linux-android + clippy), cargo-ndk v4.1.2, NDK r29 unpacked at `work/ndk\android-ndk-r29`.
  - Set `$env:ANDROID_NDK_HOME='work/ndk\android-ndk-r29'` (and ANDROID_NDK_ROOT).
  - lz4.exe v1.7.5 at `ADB\lz4.exe` (supports -l legacy; the gzip path does not need it).
- **Recovery image generated and verified**: `work/skyward-dandelion-recovery.img` (64MB, v2, gzip ramdisk 31.7MB / 53MB unpacked, 921 entries, SHA1 hash correct, AVB footer).
- **On-hardware verification**: after flashing, recovery **boots successfully and adb enumerates as root** (`uid=0 context=u:r:su:s0`); the log confirms `dandelion 0.5.2 recovery up ... asking for Menu`.
- **A-only adaptation done** (code changed, see §4).

## 2. Key findings (they set the direction of later work)

### 2.1 The display is an mtkfb framebuffer, not DRM/KMS (biggest obstacle)
- The dandelion kernel, **4.19.127-perf (MT6762G)**, drives the display through the **MediaTek mtkfb framebuffer** (dmesg: `disp_probe`/`mtkfb_probe`/`disphal_allocate_fb`), node `/dev/graphics/fb0`(29,0).
- `/dev/dri/card0`(226,0) is the **PowerVR GPU** (dmesg: `[drm] Initialized pvr ... for 13000000.mfg_doma`), with **no KMS display resources** (no CRTC/connector/panel).
- skyward-ui only supports DRM/KMS atomic (`KmsSurface`). **A hand-written fbdev display backend is needed**.
- Good news: `skyward-ui/src/surface.rs:7` has a clean `pub trait Surface { fn size; fn present(&Canvas); fn settle; }`, and Canvas.data is RGBA8888. But `Pages.surface: KmsSurface` at `skyward/src/ui.rs:1141` also uses the inherent methods `rest/turn_off/is_on/is_off/speed_up/describe` (power management). Later work needs: write `FbSurface` (FBIOGET_VSCREENINFO=0x4600/FBIOGET_FSCREENINFO=0x4602/FBIOPAN_DISPLAY=0x4606/FBIOBLANK=0x4611/FBIO_WAITFORVSYNC=0x4620, mmap fb0, RGBA→fb pixel format), and wrap Kms/Fb in an enum so ui.rs can choose at run time (fall back to fbdev when there is no DRM panel).
- DRM probing is delayed: the card0 node appears only about 30s after recovery starts. Added `skyward_sys::wait_file("/dev/dri/card0", 30s)` before `ui.rs:1262` (useless for the fbdev path, but kept).

### 2.2 Decryption: crDroid16 uses FBE v1 + Keymaster4.0 HIDL (not KeyMint)
Confirmed on hardware (su) and by dissecting the ROM:
- **FBE v1**: fstab `/data` is f2fs with `fileencryption=aes-256-xts` (no `:v2`), **no metadata_encryption**, `inlinecrypt` but **no wrappedkey_v0** (not inline hardware wrapping, so no convertStorageKeyToEphemeral needed).
- **kernel 4.19 has no fscrypt v2 ioctl** (`FS_IOC_ADD_ENCRYPTION_KEY` 0xc0506617 does not exist). **v1 key addition** is required: keyring `add_key("logon","fscrypt:<hex descriptor>",raw)` syscall. `fscrypt.rs::unlocked()` can already recognise v1 policies (GET_POLICY 0xc0096616, policy[8] version, v1 descriptor at policy[12..20]).
- **Keymaster@4.0 HIDL beanpod** (`vendor.keymaster-4-0-beanpod`, class early_hal, user system, group system drmrpc), **no KeyMint AIDL, no Weaver**. Gatekeeper@1.0 HIDL (`vendor.gatekeeper-1-0`).
- **keymaster@4.0 transaction codes** (IKeymasterOperation@4.0 does not exist; begin/update/finish/abort all live on IKeymasterDevice, **uint64 OperationHandle**): getHardwareInfo=1, getKeyCharacteristics=9, upgradeKey=12, **begin=16, update=17, finish=18, abort=19**.
  - begin(KeyPurpose i32, vec<u8> keyBlob, vec<KeyParameter> inParams, HardwareAuthToken)→(ErrorCode i32, vec<KeyParameter> outParams, OperationHandle u64)
  - update(u64, vec<KeyParameter>, vec<u8> input, HardwareAuthToken, VerificationToken)→(ErrorCode, u32 inputConsumed, vec<KeyParameter>, vec<u8> output)
  - finish(u64, vec<KeyParameter>, vec<u8> input, vec<u8> signature, HardwareAuthToken, VerificationToken)→(ErrorCode, vec<KeyParameter>, vec<u8> output)
  - HardwareAuthToken HIDL struct: u64 challenge,userId,authenticatorId; u32 authenticatorType; u64 timestamp; vec<u8> mac. KeyParameter=struct{Tag i32, KeyParameterValue union(u32 discriminant+arm)}.
  - The .hal is stored at `work/IKeymasterDevice-4.0.hal`.
- **Key directory evidence** (no stretching → keystore.rs will not refuse):
  - CE `/data/misc/vold/user_keys/ce/0/current/` = encrypted_key(92)+version(1), **only 2 files → software wrapping Unwrap::Secret**.
  - DE `/data/misc/vold/user_keys/de/0/` = encrypted_key(92)+keymaster_key_blob(424)+secdiscardable(16384)+version → **hardware wrapping Unwrap::Hardware(keymaster GCM)**.
  - spblob `/data/system_de/0/spblob/` = `69c7a3fb14123cab.spblob`(186)+`.secdis`(16384) (**no .weaver → Secdiscardable+Gatekeeper**), `0000000000000000.e0`(60)+`.p1`(32), no .pwd.
- **keystore2** `/data/misc/keystore/persistent.sqlite` (already pulled to `work/persistent.sqlite`): keyentry(alias **BLOB**,namespace...)+blobentry(subcomponent_type,keyentryid,blob). `synthetic_password_69c7a3fb14123cab` is in namespace 103. **keystore2.rs queries must bind the alias as bytes / CAST(?1 AS BLOB)** (currently it binds a string, which does not match a BLOB column).
- **scrypt is implemented** (user.rs, RFC7914). The full synthetic-password set is implemented (protector_secret/open_inner/file_secret/secret_gatekeeper_password). The Gatekeeper HIDL backend already exists (gatekeeper.rs, usable as a Keymaster HIDL template).
- **Later work for decryption needs**: ① write a Keymaster4.0 HIDL backend (modelled on the gcm_decrypt in keymint.rs, using hidl.rs; hidl.rs has no generic struct/vec-of-struct/union writer, so it must be extended or the KeyParameter buffer built by hand); ② fscrypt v1 key addition; ③ fix the keystore2 alias BLOB; ④ make recovery start the keymaster/gatekeeper early_hal services (check the service discovery in skyward-programs/secure.rs, skyward/src/secure.rs, keys.rs).

### 2.3 super/metadata A-only mount still to fix
- Recovery log: `partitions not mounted: /dev/block/by-name/metadata holds none of erofs/ext4/f2fs`. `mount_partitions`(skyward-vab/partitions.rs:114) mounts /metadata first and returns Err as soon as that fails, so super is never mapped.
- dandelion has super (mmcblk0p38), A-only dynamic partitions (system/vendor/product/odm/system_ext). /metadata may be unformatted. Later work: tolerate a failed /metadata mount and continue mapping super (A-only has no OTA snapshots).
- Partition layout: group main 6977231872; system 2159132672/vendor 620290048/product 708890624/odm 1515520/system_ext 720142336. misc→**para** partition (by-name/misc does not exist). by-name prefix `/dev/block/platform/bootdevice/by-name/`.

## 3. Key pitfalls already solved (keep these)

1. **Static linking (most critical)**: official skyward is a 64-bit dynamically linked binary (PT_INTERP=/system/bin/linker64), but the dandelion stock recovery ramdisk **has only a 32-bit linker (system/bin/linker + system/lib, no linker64/lib64)**, and the stock recovery binary is **static**. A dynamic skyward → init `cannot execv('/system/bin/recovery'): No such file or directory` → reboot loop. **Fix: build skyward statically** (`-C target-feature=+crt-static`), no interpreter needed.
2. **bootimg v2**: skyward-bootimg originally supported only v3/v4. Extended to support v0/v1/v2 (abootimg-oxide 0.5.2 supports them natively, using HeaderV0::full_write).
3. **gzip ramdisk**: the stock ramdisk is gzip (not lz4) and the kernel has **only CONFIG_RD_GZIP=y** (RD_LZ4 unset). Ramdisk::decode/encode now auto-detect gzip/lz4 and keep the original format (flate2).
4. **SHA1 hash recomputation**: the legacy boot header's hash_digest is SHA1 (20B + 12 zeros); the algorithm is update(data)+update(u32LE size) for each of [kernel,ramdisk,second,recovery_dtbo,dtb], with missing segments padded with 0. Recomputed with the sha1 crate (verified by reproducing the stock id `d4f232f9a837fbcf87195f513d716b7e60762a7b`).
5. **A-only**: Slot::None(suffix "", number 0), booted_slot fallback, bcb read/clear tolerating NotFound, the None arm in keep.rs.
6. **Device unlock**: fastboot `unlocked:yes secure:no product:dandelion` (ro.boot.flash.locked=1 inside the system is ROM/Magisk camouflage).

## 4. Code changed (in skyward, on top of commit f1a8297)

- `crates/skyward-bootimg/src/image.rs`: rewrote BootImage to hold a Header enum plus second/recovery_dtbo/dtb segments; parse accepts V0; to_bytes V0 uses full_write + SHA1 recomputation + resize to boot_image_size.
- `crates/skyward-bootimg/src/ramdisk.rs`: added a `Compression{Lz4Legacy,Gzip}` enum plus a Ramdisk.compression field (derive Default); decode recognises gzip(1f8b)/lz4; encode follows the format (flate2 GzEncoder best / lz4_tool); Unix functions (unpack/set_time/c_path + imports) gated with #[cfg(unix)].
- `crates/skyward-bootimg/src/lib.rs`: export Compression.
- `crates/skyward-bootimg/Cargo.toml`: added flate2="1.1", sha1="0.11".
- `crates/skyward-pack/Cargo.toml`: moved rust-fs-core/rust-fs-erofs/skyward-programs to [target.'cfg(unix)'.dependencies] (used only by Described, not compiled on a Windows host).
- `crates/skyward-pack/src/main.rs`: `mod described` + Described command variant + #[cfg(unix)] on the match arm; list()'s osversionpatch field → method().
- `crates/skyward-vab/src/lib.rs`: added a None variant to Slot (suffix ""/letter ""/number 0/other None).
- `crates/skyward/src/main.rs`: booted_slot() falls back to Slot::None.
- `crates/skyward-sys/src/bcb.rs`: read/clear tolerate NotFound (A-only has no misc).
- `crates/skyward-install/src/keep.rs`: added a Slot::None arm to the match on current.
- `crates/skyward/src/ui.rs:1262`: added wait_file(card0, 30s) before KmsSurface::open.
- `devices/dandelion.toml`: new file (device codename/brand/model/ab=false/soc Helio G25/os_version_prop; display 720x1600 density 320 diagonal 6.53; modules sources=["vendor"] load=[]; backup.efs=nvram/nvdata/nvcfg/protect1/protect2/persist).

## 5. Build and packaging commands (PowerShell)

```powershell
$env:ANDROID_NDK_HOME='work/ndk\android-ndk-r29'; $env:ANDROID_NDK_ROOT=$env:ANDROID_NDK_HOME
cd skyward
# device-side skyward (static! critical)
$env:RUSTFLAGS='-C target-feature=+crt-static'
cargo ndk -t arm64-v8a --platform 30 build --release -p skyward --target-dir target/static
# system-init (static)
cargo ndk -t arm64-v8a --platform 30 build --release -p skyward-system-init --target-dir target/system-init
# host packer (Windows, already gated)
cargo build --release -p skyward-pack
# packaging (gzip compresses in-process, no lz4 needed)
$stock='dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn_f9cc332c85\dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn\images\recovery.img'
.\target\release\skyward-pack.exe recovery --stock $stock `
  --binary target\static\aarch64-linux-android\release\skyward `
  --system-init target\system-init\aarch64-linux-android\release\system-init `
  --config devices\dandelion.toml --font resources\fonts\MiSansVF.ttf `
  --mono resources\fonts\KirkMono-Regular.ttf --mono-license resources\fonts\KirkMono-OFL.txt `
  --out work/skyward-dandelion-recovery.img
```
Artifacts: static skyward `target/static/aarch64-linux-android/release/skyward` (~10.85MB, no PT_INTERP); system-init `target/system-init/aarch64-linux-android/release/system-init`; packer `target/release/skyward-pack.exe`.
Note: cargo's stderr progress is shown by PowerShell as an error with exit1, but "Finished" means success.

## 6. Flashing and testing

```powershell
$fb='ADB\fastboot.exe'; $adb='ADB\adb.exe'
$adb reboot bootloader   # or hold Volume Down + Power
$fb flash recovery work/skyward-dandelion-recovery.img
$fb reboot recovery      # supported on MTK
$adb devices             # should show recovery; adb shell id = root
$adb shell cat /skyward/run/recovery.log   # diagnostic log
```
- Restore stock: `$fb flash recovery $stock` ($stock as above).
- Read crash logs (su in the system): `/sys/fs/pstore/console-ramoops-0`, `/proc/last_kmsg`.
- Device serial <serial redacted>; root goes through `adb shell su -c` (adb root is unavailable on the user build, Magisk su).

## 7. Later-work TODO (suggested order)

1. ✅ **fbdev display backend** (implemented and compiles, see §9).
2. ✅ **super/metadata A-only mount tolerance** (implemented and compiles).
3. ✅ **Keymaster4.0 HIDL backend + KeyMint enum** (implemented and compiles; HIDL wire format still to be verified on hardware).
4. ✅ **fscrypt v1 key addition + keystore2 alias BLOB + unlocked v1 tolerance** (implemented and compiles; source of the v1 descriptor still to be verified on hardware).
5. ⏳ **On-hardware flash-and-verify iterations** (once the phone is back): display→touch→super mount→decryption.

## 8. Key paths quick reference

- Repository `skyward`; workspace `work` (crdroid dissection, persistent.sqlite, IKeymasterDevice-4.0.hal, ndk, assorted verification scripts).
- Stock recovery.img: `dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn_f9cc332c85\dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn\images\recovery.img` (64MB,v2,page2048,kernel13077096@0x40080000,ramdisk@0x51b00000,cmdline`bootopt=64S3,32N2,64N2 androidboot.selinux=permissive androidboot.usbconfigfs=true`,rdtbo144994,dtb133668@0x47880000).
- crDroid package `crDroidAndroid-16.0-20250909-blossom-v12.0.zip`; vendor dissection `work/crdroid\vendor-x\`.
- Fonts `resources\fonts\{MiSansVF.ttf(20MB),KirkMono-Regular.ttf,KirkMono-OFL.txt}`.
- Tools `ADB\{adb,fastboot,mkbootimg,unpack_bootimg,repack_bootimg,mkbootfs,lz4}.exe`; Python/Node under `<runtime>\`.

## 9. Offline implementation progress (everything compiled and packaged while the phone was out of reach)

The new image `work/skyward-dandelion-recovery.img` (67108864B, kernel13077096, gzip ramdisk31705979) already contains all of the fixes below. Static skyward `target/static/aarch64-linux-android/release/skyward` (10870640B, no PT_INTERP).

### New/modified code
- `crates/skyward-ui/src/surface.rs`: added `pub mod fb` (FbSurface: open /dev/graphics/fb0, FBIOGET_VSCREENINFO=0x4600/FBIOGET_FSCREENINFO=0x4602/FBIOPAN_DISPLAY=0x4606/FBIOBLANK=0x4611, mmap, RGBA/BGRA swizzle decided by red.offset>blue.offset, present writes rows + pan, rest/turn_off=FB_BLANK_POWERDOWN, speed_up=no-op); added `pub enum Display{Kms,Fb}` delegating every method, `Display::open()` first tries KmsSurface(card0) and falls back to FbSurface(fb0) on failure. The ioctl constant type is `libc::Ioctl`(i32).
- `crates/skyward/src/ui.rs`: `use skyward_ui::surface::Display`; `Pages.surface: Display`; `Display::open()` (card0 wait_file removed); removed the unused Surface import.
- `crates/skyward-vab/src/partitions.rs:115`: the /metadata mount changed to `let _ = mount_ro(...)` (tolerate failure and keep mapping super; snapshot_state returns Unknown when not mounted, Snapshots::lock NotFound→None).
- `crates/skyward-binder/src/hidl.rs`: address() refactored to buffer(at,len,parent:Option<(idx,offset)>) to support parent_offset; added align/raw/hold/struct_vec(array,count,nested)/embedded_struct(bytes,nested); Answer gained u64(); text() made pub.
- `crates/skyward-crypto/src/keymaster.rs` (new): Keymaster4.0 HIDL backend. Transaction codes begin16/update17/finish18/abort19/upgradeKey12/getHardwareInfo1. KeyParameter=40B{tag u32@0,pad4,f union16@8(disc u32@8,pad4,payload8@16),blob frame16@24}; IntegerParams discriminant codes blockMode1/paddingMode2/purpose7/integer12; BYTES tags (NONCE/APPLICATION_ID) go through blob with f zeroed. HardwareAuthToken=56B(challenge/userId/authenticatorId u64,authenticatorType u32@24,pad4,timestamp u64@32,mac vec@40) written with embedded_struct. VerificationToken empty 56B. Refused(i32) error type for the KEY_REQUIRES_UPGRADE(-62) upgrade decision. ephemeral_storage_key=identity (not inline-wrapped). authorizations currently returns empty (diagnostic only, HIDL parsing not implemented).
- `crates/skyward-crypto/src/keymint.rs`: the original KeyMint struct renamed to Aidl; added `pub enum KeyMint{Aidl,Hidl}` delegating hardware/ephemeral_storage_key/authorizations/gcm_decrypt(5arg)/usable; `KeyMint::open(binder,hardware)` tries AIDL (service::find) first, otherwise HIDL.
- `crates/skyward-crypto/src/lib.rs`: added `pub mod keymaster` (cfg android). The Decryptor impl for KeyMint is unchanged (it delegates).
- `crates/skyward-crypto/src/fscrypt.rs`: the add_key signature gained `descriptor:Option<&[u8;8]>`; it tries the v2 ioctl (0xc0506617) first and falls back on ENOTTY/EOPNOTSUPP to the v1 keyring `syscall(SYS_add_key,"logon","fscrypt:"+hex(desc),raw,len,KEY_SPEC_PROCESS_KEYRING=-3)`, returning desc filled to 16B. Added policy_descriptor(dir) (v1 GET_ENCRYPTION_POLICY=0x800c6615u32, 12B buf, desc=[4..12]). recorded_name accepts 8 or 16B (8 padded to 16). unlocked() falls back to the v1 policy on ENOTTY (encrypted returns false=locked, presence cannot be queried).
- `crates/skyward-crypto/src/keystore2.rs`: query binds `alias.as_bytes()` (BLOB column).
- `crates/skyward-crypto/src/data.rs`: open_shared reads ref first → passes desc[0..8] to add_key; open_users passes policy_descriptor(/data/user_de/<u>); open_user_files passes policy_descriptor(/data/user/<u>).
- `crates/skyward/src/decrypt.rs`, `main.rs`: KeyMint::open(&binder,&hardware) (added Binder::hardware()).
- `crates/skyward/src/backup.rs`, `wipe.rs`: the test calls to add_key pass None as the 4th argument.

### Key assumptions awaiting on-hardware verification (may need iteration)
1. **HIDL wire format**: whether the KeyParameter union/struct layout and embedded_struct (authToken/verificationToken as buffer objects) are correct — verify against live replies from the beanpod service. If begin returns INVALID_ARGUMENT(-38), it is most likely a marshalling error.
2. **fscrypt v1 descriptor source**: shared uses ref[0..8], DE uses the /data/user_de/<u> policy, CE uses the /data/user/<u> policy. If the descriptor does not match, files stay garbled after add_key. The v1 ioctl number (0x800c6615) and the keyring mechanism need on-hardware confirmation.
3. **fbdev pixel format/pan**: mtkfb's bpp/bitfields/yres_virtual, and whether FBIOPAN_DISPLAY actually refreshes. If the screen goes black, check the "fbdev ..." description in recovery.log.
4. **keymaster/gatekeeper early_hal service startup**: whether recovery starts vendor.keymaster-4-0-beanpod/vendor.gatekeeper-1-0 by itself (class early_hal). If not, inspect the service startup logic in skyward-programs.

### Build/package notes
- host unit tests (cargo test -p skyward-binder/-crypto) cannot run on Windows: they depend on skyward-block's Unix API (statvfs/as_bytes). Only the android target build can verify; hidl layout tests need Linux/hardware.
- ioctl constants >0x7fffffff must be explicitly u32 and then `as libc::Ioctl`(i32), otherwise the literal overflows i32 and the build fails.

## 10. Second offline verification round and corrections (against the authoritative AOSP/vold sources)

The phone is still out of reach. This round verified and corrected three places against the authoritative sources in the LineageOS image; everything compiles and the image has been repackaged.

### A. Service startup blocker (fixed, critical)
`skyward-programs/src/secure.rs::steps()` originally did `ensure!(described(Kind::Aidl, KEYS))`, **forcing KeyMint AIDL**, and `offered(BOOT).context(...)?`, **forcing boot control**. dandelion has neither (keymaster@4.0 HIDL + A-only with no IBootControl) → steps() bails immediately → prepare() gets no steps → **keymaster/gatekeeper never start → decryption is bound to fail**.
Fix: the KEYS constant is split into KEYMINT/KEYMASTER, two (package,interface) pairs; `offered(KEYMINT).or_else(|| offered(KEYMASTER))` picks the key service (AIDL first, otherwise HIDL keymaster); boot control becomes the optional `let boot = offered(BOOT)` (skipped on A-only); hwservicemanager starts before any HIDL service (also needed when keys_kind==Hidl); the keys service behind match is `keymint||keymaster`. The official AIDL device path is unchanged.

### B. fscrypt v1 made fully consistent with vold (fixed, critical)
Comparing against `system/vold/KeyUtil.cpp installKeyLegacy` + `FsCrypt.cpp` (LineageOS lineage-22.2) turned up three errors in the original v1 implementation; `fscrypt.rs::add_key_v1` has been rewritten:
1. **The descriptor** is the **first 8 bytes of the double SHA512** of the raw key (`generateKeyRef`; for wrapped, take the first half), no longer read from the directory policy (more robust, no ioctl needed). add_key returns to 3 arguments (mount,raw,wrapped), and the call sites in data.rs/backup/wipe are reverted to match.
2. **The payload is struct fscrypt_key (72B: mode u32=0 + raw[64] + size u32)**, not the bare key.
3. **The keyring is a dedicated keyring named "fscrypt" in the session** (keyctl_search SESSION "keyring" "fscrypt", created with add_key if absent), not the process keyring; and the key name must carry **all three prefixes ext4:/f2fs:/fscrypt:** (dandelion /data is f2fs, and the kernel looks up "f2fs:<desc>"! Adding only fscrypt: would make it unfindable).
`/data/unencrypted/ref` is indeed key_raw_ref (v1=8B descriptor), so recorded_name accepting 8/16B is correct. The unlocked() v1 fallback is kept.

### C. Keymaster HIDL wire format verified against types.hal (layout correct)
Against `keymaster/4.0/types.hal`: KeyParameter={Tag(4)+pad4+IntegerParams union(16:disc4+pad4+payload8)+blob vec(16)}=40B ✓; IntegerParams discriminant codes follow declaration order blockMode=1/paddingMode=2/purpose=7/integer=12 ✓; HardwareAuthToken=56B(challenge/userId/authenticatorId u64 + authenticatorType u32@24 + pad4 + timestamp u64@32 + mac vec@40) ✓; VerificationToken empty=56 zero bytes ✓. The begin/update/finish reply parse order is correct. gcm_params drops the redundant TAG_PURPOSE (purpose is already begin's first argument). **The only remaining uncertainty**: the buffer-object encoding in hidl.rs (parent_offset of struct_vec/embedded_struct) — the layout is right and the encoding follows the same pointed() pattern as gatekeeper, but a live reply is needed for final confirmation.

### Output of this round
Static skyward rebuilt (including A/B/C), image `work/skyward-dandelion-recovery.img` repackaged. The host preview (skyward-preview) and unit tests still cannot run on Windows (skyward-lp/skyward-block use the Unix FileExt read_exact_at/write_all_at/statvfs), which is not introduced by this change.

## 11. On-hardware iteration (phone connected) — UI/TEE/keymaster all pass, decryption stuck in begin HIDL marshalling

### Verified on hardware
- **Full Chinese UI rendering + working touch** (fbdev backend, event2 NVTCapacitiveTouchScreen, simulated taps via tap.sh).
- **TEE stable**: teei_daemon running; keymaster@4.0(beanpod) and gatekeeper@1.0 registered successfully (recovery.log confirms gatekeeper ready, MTP session opened).
- Hard problems fixed: 32-bit linker64 missing → static linking; TWRP Android11 library set (--libs); linker64 TLS crash (--linker uses the TWRP linker64); missing libc++ symbols (delete TWRP libc++.so, use vendor Android16); binderfs mount; loop 4.19 fallback; A-only BCB tolerance; backlight path; fstab Qualcomm hard-coding → scan fstab.*; KeyMint::open falls back to Keymaster HIDL.
- skyward-pack adds `--libs <dir>` (install Android11 libs into system/lib64) and `--linker <file>` (install linker64). TWRP libs are in `work/twrp\lib64\`, linker64 in `work/twrp\linker64`.

### Decryption blocker: begin is rejected by keymaster with -22 (TF_STATUS_CODE)
Systematic isolation experiments (each one rebuilt, flashed and measured via /skyward/run/test.result):
- **Transaction codes correct** (following the .hal method order: getHardwareInfo1…getKeyCharacteristics9…upgradeKey12…begin16/update17/finish18/abort19).
- **vec marshalling format correct**: `getKeyCharacteristics` (code9, keyBlob bytes+2 empty bytes, 3vec with no purpose) → **ok**. This shows keymaster can parse the frame-as-buffer-object format.
- **parcel structure matches the binder driver item by item** (confirmed by parsing test.parcel with python): keyBlob frame A length16/data B length424 parent0poff0; params frame length16/array200 parent2poff0; appid blob64 parent3poff144; nonce12 parent3poff184; inline token 56 zero. pointed=736=sum rounded.
- **Trigger point = purpose u32**: code9 without a purpose succeeds; begin returns -22 as soon as a purpose u32 is put in front of the vec. Switching to align(8), inlining the token / using a buffer object, keeping only the 3 enums in params and dropping the nested blob — all still -22.
- Conclusion: -22 is **keymaster's libhidlbase onTransact rejecting the parcel while parsing** (not a driver rejection, not a key business error).

### AOSP sources consulted (key facts)
- `libhwbinder/Parcel.cpp`(android11-release): writeInterfaceToken=writeCString (no strict-mode prefix); writeUint32=writeAligned(4-byte aligned); writeObject BINDER_TYPE_PTR records mObjects; ipcBufferSize=sum of all PTR buffer lengths aligned to 8.
- `libhidl/transport/HidlBinderSupport.cpp`+`.h`: **hidl_vec/hidl_string writeEmbeddedToParcel = parcel->writeEmbeddedBuffer(data, size, handle, parentHandle, parentOffset+kOffsetOfBuffer)**. That is, the data buffer is nested via HAS_PARENT, while the frame (mBuffer ptr+mSize+mOwnsBuffer) is written separately by hidl-gen generated code. readEmbeddedFromParcel=readNullableEmbeddedBuffer.
- `libhwbinder/Parcel.h`: writeBuffer(top-level,flags0)/writeEmbeddedBuffer(HAS_PARENT)/readBuffer/readEmbeddedBuffer/verifyBufferObject/validateBufferParent.
- keymaster `types.hal`: the KeyParameter/HardwareAuthToken layouts are verified correct (see §10C).

### Next step (entry point for later work)
Obtain the exact marshalling code of the **hidl-gen generated BpHwKeymasterDevice::begin / BnHwKeymasterDevice::onTransact** (or libhidlbase's hidl_vec frame writing) and check the difference in how the "vec frame after the purpose scalar" is written. Most likely: the HIDL top-level vec frame is **inline** (ptr placeholder 8 + count 4 + owns 4) and the data buffer is nested into the parcel root with writeEmbeddedBuffer, whereas the current hidl.rs framed() writes the frame as a separate buffer object. find/code9 passing may be down to readBuffer's lenient path. After the fix, remove the TEST block in keymaster.rs begin (already cleaned up) and the driver.rs logging (already cleaned up).
For the packaging commands see §9 (including --libs/--linker). The device currently runs a clean image and the UI is normal.

## 12. Major correction: decryption is stuck in the keystore2 layer, not in keymaster parameters (proven on hardware)

> **Later correction (see §20)**: this section's conclusion that "keystore2 must be used" is only half right. AOSP sources show that `pKMblob\0` is the 8-byte marker keystore2's `km_compat` puts on **blobs owned by the hardware keymaster**, and the raw keymaster blob follows the marker. So the full keystore2 stack is not needed: strip the 8 bytes and hand it to `IKeymasterDevice`. The code has been implemented accordingly.

### Conclusion (one sentence)
`/data/unencrypted/key/keymaster_key_blob` **is not a native keymaster blob but a keystore2 `pKMblob` container**. Feeding it into keymaster@4.0 `begin()` is guaranteed to be judged `INVALID_KEY_BLOB(-33)` by the TEE. Continuing decryption requires keystore2 (`IKeystoreService`), not more keymaster calls.

### Evidence chain
1. **-22 is fully solved**: the real wire format of KeyParameter was measured on hardware with a 2-D scan — only **`size32 off16`** hit:
   `tag u32@0 + discriminant u32@4 + value u64@8 + blob frame(ptr8+count4+owns4)@16 = 32B`.
   (The earlier 40B/blob@24 guessed from the C++ memory layout was entirely wrong; HIDL's wire format is written field by field, aligned to 8, not `offsetof`.)
   After the fix begin is no longer rejected by libhidlbase and reaches the TEE.
2. **-33 is a business rejection by the TEE**: even the **read-only** `getKeyCharacteristics` (code 9, no parameters at all, only verifying blob integrity) returns -33 → unrelated to app id, purpose or parameters.
3. **blob header measured** (`od -t x1 /data/unencrypted/key/keymaster_key_blob`):
   `70 4b 4d 62 6c 6f 62 00` = ASCII **"pKMblob\0"**, followed by `01 00 00 00`(version 1) + 12B IV + ciphertext + 16B tag, 424B in total.
   A native keymaster blob is ASN.1 DER (starting with `30 82`) — a completely different kind of thing.
4. Directory contents: `encrypted_key(92) / keymaster_key_blob(424) / secdiscardable(16384) / version("1")`, **no stretching file** (consistent with Android 12+).
5. Auxiliary items ruled out: the `hash_with_prefix` prefix "Android secdiscardable SHA512" padded to 128B matches AOSP ✓; the persist partition is already mounted at `/mnt/vendor/persist` (confirmed in the log) but has no effect on -33 ✗.

### Key code locations
- `crates/skyward-crypto/src/keymaster.rs`: `PARAM_BYTES = 32`, `PARAM_BLOB = 16` (values measured this round); `push_enum`/`push_blob` follow the 32B layout; `verification_token` changed to embedded_struct + two empty child buffers (poff 16/40); `authorizations()` implemented as a code 9 diagnostic (writes `/skyward/run/characteristics.txt` on failure).
- `crates/skyward-crypto/src/keystore.rs`: `SECDISCARDABLE_PREFIX`/`hash_with_prefix` correct, `StoredKey::load` already rejects old directories that carry stretching (this device has none, so it proceeds).

### Prerequisites for later work (if decryption is picked up later)
The keystore2 route must be implemented, which is a large effort (comparable to or larger than the completed keymaster HIDL). Steps:
1. Start `/system/bin/keystore2` inside recovery (an AIDL service, requiring servicemanager/the AIDL directory to be up) and put the database in tmpfs (cf. TWRP twrp-16.0 `Decrypt.cpp::syncKeystoreDb`: first sync `/data/misc/keystore/persistent.sqlite` to `/tmp/misc/keystore/`).
2. Write an `IKeystoreService` AIDL client: `getKeyEntry(KeyDescriptor{alias,domain=SELINUX,nspace})` → `iSecurityLevel->createOperation(begin_params, true)` → `iOperation->finish(cipher)`.
3. Unwrap `pKMblob`: outer keystore2 AES-GCM (12B IV + ciphertext + 16B tag) → the inner layer uses `personalized_hash("application-id", protector_secret)` as the key for another AES-GCM layer.
4. SP unwrap: `personalized_hash("fbe-key", sp_secret)` (v2 SHA512 / v3 SP800) → yields the disk decryption key → `fscrypt add_key v1` (already implemented).
5. CE layer: `/data/misc/vold/user_keys/ce/0/current` holds only `encrypted_key`(92)+`version`, i.e. a **software wrap** (`Unwrap::Secret`), which unwraps together with a Gatekeeper auth token; skyward already implements this part.

### Corroborating evidence: no precedent to copy on the same platform
- [twrp_device_xiaomi_dandelion](https://github.com/redmi-mt6765-dev/twrp_device_xiaomi_dandelion) has **no `TW_INCLUDE_CRYPTO` at all** in `BoardConfig.mk`/`device.mk`/`twrp_dandelion.mk`, and `recovery/root/init.recovery.mt676*.rc` contains **no keymaster/gatekeeper/teei_daemon service whatsoever** → the public TWRP for that device **does not do decryption**.
- That BoardConfig's `TW_SCREEN_BLANK_ON_BOOT := true` also confirms that "the screen not lighting up after boot happens on its own build too".
- TWRP's modern implementation [twrp-16.0 Decrypt.cpp](https://github.com/TWRP-Test/android_system_vold/blob/twrp-16.0/Decrypt.cpp) goes through `IKeystoreService` throughout, consistent with the conclusion above.

## 13. Feature polish (the user chose 「先暂停解密，打磨其余功能」(pause decryption first, polish the other features))

### Fixed: touch cannot wake the screen (verified on hardware)
- The original behaviour copied the phone's system: the first line of `App::touch` was `if !self.display_on { return Vec::new(); }`, so only the power key lit the screen. After 2 minutes with the screen off you had to press the power key.
- Changed to: **a finger landing wakes the screen**, and that touch only wakes, it triggers no item (reusing `Drag::Waking`, the same semantics as `just_woke`).
- File: `crates/skyward-ui/src/app/input.rs:7`.
- On-hardware verification: waited 150s (beyond the default 2-minute screen-off), then sent one tap → the screen lit up (non-black pixels on fb0 1,134,259), the UI stayed on the main page and no item was mis-triggered.

### Configuration changes
- `devices/dandelion.toml` adds `[partitions] mounted = ["persist"]` (the TEE needs `/mnt/vendor/persist`; the mount is confirmed successful, it has no effect on -33 but makes the TEE environment complete).

### Open items (next hardware session)
- **Text ghosting after wake**: in the screenshot of the first frame after touch-wake, the text shows about 40px of vertical ghosting (icons are normal), and two consecutive frame grabs have exactly the same pixel count (meaning it is already baked into the fb buffer). Suspect the `yoffset`/double-buffer handling in `FbSurface::present`, or the wake fade-in (`curtain`) not finishing its last few frames. Suggested: compare whether "power-key wake" ghosts the same way; check the yoffset and `FBIOPAN_DISPLAY` in `surface.rs` FbSurface `present`/`settle`.

## 14. Feature polish, second round: A-only slot fix (mount page verified on hardware)

### Functional fault fixed: whole features error out on A-only
Root cause: many call sites hard-coded `let slot = skyward_vab::current_slot()?.context("not an A/B phone")?;`. `current_slot()` returns `None` on A-only, and `.context(...)` turns that into an error → the whole item fails and the user sees the English "not an A/B phone".
Affected and fixed (15 places in total, all changed to `.unwrap_or(skyward_vab::Slot::None)`, whose empty suffix is exactly the plain partition name on A-only):
- `crates/skyward/src/ui.rs` 8 places — including `read_mounts` (mount page, ui.rs:976) and `detach` (unmount partitions before installing a zip, ui.rs:1039)
- `crates/skyward/src/backup.rs` 2 places (get the slot for backup/restore)
- `crates/skyward/src/systems.rs` 1 place
- `crates/skyward-install/src/run.rs` 4 places (get the slot in the install flow)
`skyward_vab::Slot::None` has an empty `suffix()` and `letter()`/`number()` are None, so `mounted_partitions`/`mount_point`/`release_partitions` all work on plain partition names without a suffix.

### On-hardware verification (mount page)
After flashing, tapping 「挂载」(Mount) lists every partition inside super with its mount point and its users:
- system `/mnt/system` — in use (gatekeeper@1.0-service, keymaster@4.0-service.beanpod, hwservicemanager)
- vendor `/vendor` — in use (gatekeeper, keymaster.beanpod, teei_daemon)
- product `/product`
- odm `/odm`
- system_ext `/mnt/system_ext` — in use (hwservicemanager)
The footer correctly shows 「仅显示 super 中的分区，挂载后均为只读」(Only partitions in super are listed; all are read-only once mounted). Screenshot `work/mount.png`.

### Latest localization of the ghosting issue (clearer than the previous round)
- **Independent of the wake method**: power-key wake and touch wake produce exactly the same pixels (non-black 1,134,259) → not introduced by the touch wake we added.
- **It is drawn into the canvas during composition**: after switching pages (opening the mount page) the ghosting is still there, and the pixel count is unchanged between grabs → not an fb presentation/frame-grab timing problem; the frame `compose()` produces itself contains the content twice (~20–40px vertical offset, the offset varies per element).
- Assessment: **the page transition/fade-in animation is stuck on its starting frame**, drawing the "old position" and the "new position" content together, and no new frames follow (`deadline()` schedules nothing more), so it gets baked in.
- Next entry points: `turn`/`end_turn` in `crates/skyward-ui/src/app/nav.rs` and `deadline()` in `app/mod.rs` (whether `SCREEN_OFF`/animation deadlines cover the transition), plus whether a frame is still needed after `curtain.set(true, now)` in `wake()`.

### Further evidence on ghosting (refutes the "animation stalled" hypothesis)
- **Right after boot with zero interaction** a frame grab shows the same ghosting, and the non-black pixel count is exactly the same as "after wake" (1,134,259) → unrelated to wake and transitions, **it is there in the very first frame**.
- Still present after switching pages (the mount page ghosts too) → not a local problem of one page.
- There is **no text shadow/outline mechanism** in the code (`shadow` is only used for rounded card drop shadows; `rim` only for icons and sliders) → not a design style.
- Corrected conclusion: a single `compose()` call draws the text twice (offset varies with font size, 20–40px). The next step should instrument `skyward-ui/src/app/draw.rs:184 compose()` and the text drawing path in `canvas.rs` directly (count compose calls per frame and draw calls per text run), instead of guessing at the fb layer any further. Note that the `eprintln!` "frame ..." log appears neither in recovery.log nor in dmesg, so the output target must be changed (write to a file) before it can be observed.

### Still TODO (next round)
1. **「无法读取更新状态」(Cannot read update status) → super writes refused**: `/dev/block/by-name/metadata` cannot be mounted (log: `holds none of erofs, ext4, f2fs`). In this device's fstab the source of /metadata is `md_udc` (ext4), not `by-name/metadata`. The metadata mount must go through the fstab entry instead of a hard-coded partition name, otherwise installing a zip that writes super will be refused.

## 15. Zip-install gate removed: /metadata goes through md_udc (verified on hardware)

### Measured evidence
- `/dev/block/by-name/md_udc` → `mmcblk0p13`, `/dev/block/by-name/metadata` → `mmcblk0p14` (**both exist and are different partitions**).
- In crDroid's fstab the source of `/metadata` is `md_udc` (`ext4, noatime,nosuid,nodev,discard,data=journal,commit=1`, `wait,check,formattable,first_stage_mount`).
- So when skyward mounts `by-name/metadata` it is not "the file does not exist" but "this partition holds no ext4/f2fs" → silent failure → update status unreadable → super writes refused.

### Changes
- `crates/skyward-vab/src/lib.rs`: added `pub(crate) const METADATA_NAMES: [&str; 2] = ["md_udc", "metadata"];` (MTK uses `md_udc`, everyone else uses `metadata`).
- `crates/skyward-vab/src/partitions.rs::mount_partitions` (previously lines 115-121): instead of the hard-coded `by-name/metadata` it now tries each name in `METADATA_NAMES` in order and stops at the first success.
- `crates/skyward-vab/src/partitions.rs::unmount_partitions` (previously lines 496-500): `devnum(by-name/metadata)?` both errored when the partition was absent and missed the unmount because the real mount was md_udc; now it finds the actual device among the candidate names and does nothing if none is found.

### On-hardware result
- The log shows **`the settings are kept`** (previously `the settings were not read: ... holds none of erofs, ext4, f2fs`).
- The main page banner 「无法读取更新状态 / 读取到更新状态前，暂不刷写 super 中的分区」(Cannot read update status / partitions in super will not be written until the update status has been read) **disappears entirely**, screenshot `work/md.png`.
- Conclusion: **the write restriction on super is lifted; the hard prerequisite for installing a zip is met**.

## 16. Ghosting: two more directions ruled out, scope narrowed to banded rendering

- **Not residue from the previous frame**: adding `self.screen.data.fill(0)` in `ui.rs::show` to clear the canvas before `compose` leaves the ghosting in place, with not one pixel of difference in the non-black count (1,136,696) → a single `compose` call draws the text twice internally.
- **The animation really is running now**: in the same change `show` also emits a frame when `deadline(now) == Some(0)` (something is moving); before the change two frame grabs were byte-identical, after it they differ → the animation used to "draw one frame and freeze", now it keeps emitting frames. **This change is correct in itself; keep it.**
- The remaining suspect: the banded rendering path `app/draw.rs::draw_ahead` → `draw_rows`/`draw_cols` → `pages::render(screen, &cx)` with `band: Some(Band{rows, cols})`, then `canvas.replace(&part)` merges the result. If band rendering does not translate the text to the band origin (or `replace` merges by union rather than overwriting), you get "the same text at y and at y+band offset" — which is exactly the "offset varies per row" behaviour.
- **Next step (bisect)**: temporarily make `draw_ahead` `return false` (disable band pre-rendering) and see whether the first frame is clean. If it is, the banded path is confirmed; otherwise check whether `pages::render` is called twice.

**Resolved, in §36.** The banded path was not the culprit: `a_page_drawn_a_band_at_a_time_is_the_page_drawn_whole` now renders every page of the shell twice in the test suite, once whole and once a band at a time, and asserts the two are the same bytes. The doubling was the panel reading rows out of the page `present` was replacing at the same moment.

## 17. After formatting data: the open logic for unencrypted partitions (verified on hardware)

After the user confirmed it is a test device with no important data, they ran 「清除数据 → 全部数据」(Wipe data → All data) (`data` + `cache` wiped, `metadata` failed).

### Process and facts
1. **skyward's 「已清除」(Wiped) only zeroes the start**: after the erase, the f2fs magic of the `userdata` partition (offset 1024 should be `10 20 f5 f2`) and the ext4 magic (offset 1080 should be `53 ef`) **are all 0** → there is no filesystem in the partition and `/data` cannot be mounted.
2. Build the fs with the ramdisk's own tools: `/system/bin/make_f2fs -f /dev/block/by-name/userdata` → `format successful` (96812 MB), then `mount -t f2fs` succeeds, capacity 95G.
   (The partition name is **`userdata`**, not `data`; `by-name` also contains `md_udc`/`metadata`/`para`/`cache`.)
3. **The missing `misc` makes the metadata wipe fail**: the result page shows 「metadata 分区 未完成 / 清除 metadata 分区失败。open /dev/block/by-name/misc: No such file or directory (os error 2)」(metadata partition incomplete / failed to wipe the metadata partition...), while `data` and `cache` both show 「已清除」(Wiped). This A-only device uses `para` for misc, so `by-name/misc` does not exist; and the raw English text is shown to the user as is. **TODO**.

### Root fix: unencrypted partitions should open directly
- Symptom: the `解密` (Decrypt) page reports **「未能打开 data 分区 / read /data/unencrypted/mode: No such file or directory」**(failed to open the data partition...). `/data/unencrypted/mode` is the metadata in which FBE records the encryption mode, and it **does not exist in a freshly formatted /data that has never booted the system**.
- The original logic judged from fstab alone (fstab says `fileencryption=aes-256-xts` → assume decryption is needed), so it inevitably went on to read mode and failed.
- Fix (`crates/skyward-crypto/src/data.rs::open_without_credential`, immediately after the `!encryption::files(&entries)` branch):
  ```rust
  if !Path::new(FILE_MODE).exists() {
      if Path::new(SHARED_STORAGE).join(OWNER.to_string()).is_dir() { show_owner_storage()?; }
      return Ok(Opening { mounted, closed: Vec::new() });
  }
  ```
  Semantics: the partition holds no encryption metadata, which means it has not been encrypted yet; treat it as a plaintext partition.
- **On-hardware verification**: opening the 「解密」(Decrypt) page → **「data 分区已解锁 / 你可以在「文件管理」中查看本机文件」**(data partition unlocked / you can browse the device files in File manager); `mount` confirms `/dev/block/mmcblk0p41 on /data type f2fs (rw,...)`. Screenshot `work/d4.png`.

### Not yet verified / TODO
- **Backup once reported 「储存空间不足」(Not enough storage) → fixed and verified on hardware (see §18)**: swiping to back up before unlocking is refused (the user actually saw 「请先完成解密」(Please complete decryption first)); the first attempt after unlocking reported not enough space.
- **`misc`/`para`**: the step in the wipe flow that writes the BCB must use `para` on A-only, and the error text must go through `fmt` (right now the raw English IO error is surfaced).
- Device state: in recovery, `/data` is formatted as an empty f2fs; the next system boot will go through factory reset and redo FBE encryption.

## 18. Root cause and fix for backup reporting 「储存空间不足」(verified on hardware)

### Root cause
`/sdcard` is not bound to the data partition. `show_owner_storage()` (`crates/skyward-crypto/src/data.rs`) only did the bind when `/data/media/0` **already existed**, and **a freshly formatted /data has no `/data/media` at all** (that is created by vold on the Android first boot).
So the path `/sdcard/...` does not exist, and `free_bytes()` (`crates/skyward/src/backup.rs:352`, whose logic is `path.ancestors().find(|p| p.exists())` to find the first existing ancestor and then statvfs) walks all the way up to `/`, and `/` is recovery's **tmpfs (~2.8G)** → free space is computed as 2.8G, the backup needs more than that → 「储存空间不足」(not enough storage).

### Fix
1. In `show_owner_storage()`, create the directory first, then bind:
   ```rust
   let dir = Path::new(SHARED_STORAGE).join(OWNER.to_string());
   if !dir.is_dir() { std::fs::create_dir_all(&dir)?; }
   mount::bind(&dir, at)
   ```
2. The two gates that used to be `if ... is_dir() { show_owner_storage()?; }` now call it directly (the directory must be created even when it does not exist on a newly formatted partition).

### On-hardware verification (one AI-automatic run plus one manual run by the user, both successful)
- `mount` confirms: `/dev/block/mmcblk0p41 on /data type f2fs (rw, ...)` and `/dev/block/mmcblk0p41 on /sdcard type f2fs (rw, ...)`, `df` shows **95G total, 93G available**.
- Backup artifacts written to disk: `/data/media/0/Skyward/backups/20261208-002400/`
  ```
  backup.toml        2,438
  boot.img.000      67,108,864
  dtbo.img.000       8,388,608
  nvcfg.img.000     33,554,432
  nvdata.img.000    67,108,864
  nvram.img.000     67,108,864
  persist.img.000   50,331,648
  protect1.img.000   8,388,608
  ```
- Log: `backup saved in /sdcard/Skyward/backups/20261208-002400`, the UI shows completion.
- A manual backup by the user worked the same way.

**This means 「备份」(Backup) (boot partitions + baseband/EFS → internal storage) is already a working feature on this device.** The next step can verify whether 「恢复」(Restore) writes this backup back.

### Restore has also been verified (run manually by the user)
`/skyward/run/recovery.log`:
```
restored vbmeta_system / vbmeta_vendor / recovery
restored nvram / nvdata / nvcfg / protect1 / protect2 / persist
backup restored, all but []
```
The last line `all but []` means **no partition was skipped**; everything was written back successfully. The backup and restore loop is complete on this device.

## 19. Installing a zip verified

### Approach
Use a minimal usable test package to verify the whole chain "pick a package → confirm → run the install script → result page", without touching any real partition:

1. Hand-write `META-INF/com/google/android/update-binary`:
   ```sh
   #!/sbin/sh
   echo "skyward test: update-binary ran"
   echo "args: $@"
   exit 0
   ```
   plus `updater-script` (content `#MAGIC`), packed with 7z into `test-flash.zip` (491 B).
2. `adb push` it to `/sdcard/test-flash.zip`.
3. UI: install → install from internal storage → pick `test-flash.zip` → confirmation page (reading 「该刷机包将运行其中的安装脚本，安装脚本可以改写本机的任何分区」 (this package will run the install script inside it, and that install script can rewrite any partition on this device)) → swipe to install.

### Result (on hardware)
The result page shows **「安装成功 / 安装脚本已运行完成。」** (Installed successfully / the install script has finished running), log:
```
install: /sdcard/test-flash.zip, 491 bytes
install: a zip with an install script
install: Ran { wipe_cache: false }
```
`Ran { wipe_cache: false }` = update-binary ran successfully, and did not ask to wipe cache. Screenshot `work/done.png`.

**At this point the mechanisms of all three entry points — A/B full update package, package carrying an install script (installing a zip), and partition image flashing — have been exercised end to end on this device** (an A/B package is by design not applicable on A-only).

## 20. misc → para: the BCB partition on A-only (verified on hardware)

### Changes (`crates/skyward-sys/src/bcb.rs`)
1. `misc()` used to hardcode `by-name/misc` (which does not exist on A-only; this device uses `para`, with `/dev/block/.../by-name/para /misc` in fstab):
   ```rust
   pub fn misc() -> PathBuf {
       const NAMES: [&str; 2] = ["misc", "para"];
       let by_name = Path::new(skyward_block::BY_NAME);
       NAMES.iter().map(|name| by_name.join(name)).find(|p| p.exists()).unwrap_or_else(|| by_name.join(NAMES[0]))
   }
   ```
2. `forget_memtag_mode()` no longer errors on `NotFound` (a machine with no misc partition has no message to clear in the first place).

### Verification (both the read and write paths measured)
- **Read**: the boot log shows
  ```
  dandelion 0.5.2 recovery up, misc command "boot-recovery" args ["--prompt_and_wipe_data", "--reason=enablefilecrypto_failed"], asking for PromptWipeData
  ```
  which shows the BCB was read out of `para` successfully (before the fix this step failed because `by-name/misc` does not exist). The UI correspondingly shows 「无法启动系统 / 原因 enablefilecrypto_failed」 (cannot boot the system / reason enablefilecrypto_failed) and offers three choices — 「重试」 (Retry), 「进入恢复模式」 (Enter recovery) and 「滑动以恢复出厂设置」 (Swipe to factory reset) — matching the `prompt_and_wipe_data` behaviour of the stock recovery.
- **Write**: after choosing 「进入恢复模式」 (Enter recovery) in the UI, read the partition directly to verify
  ```
  dd if=/dev/block/by-name/para bs=1 count=32 | od -An -c   →   \0 \0 ... （命令字段已清零）
  ```
  i.e. the write path that clears the BCB also goes through `para`.

With that, the error 「清除 metadata 分区失败。open /dev/block/by-name/misc: No such file or directory」 (failed to clear the metadata partition. open /dev/block/by-name/misc: No such file or directory) is gone.
2. Ghosting (see above).
3. Page-by-page testing: backup/restore / terminal / wipe data / advanced menu; route the English error strings left in the UI through `fmt` (e.g. `Refusal::NotAb` already has a Chinese string, but strings thrown directly such as `context("not an A/B phone")` are shown verbatim).
4. Decryption (the keystore2 route, see §12).


## 20. Decryption: pKMblob is km_compat's 8-byte marker (implemented; the hardware test that followed is §23)

### Evidence
- AOSP `keystore2/src/km_compat.rs`: `pub const KEYMASTER_BLOB_HW_PREFIX: &[u8] = b"pKMblob\x00";` (a key owned by the hardware keymaster and wrapped by km_compat), `KEYMASTER_BLOB_SW_PREFIX = b"pKMblob\x01"` (software emulation).
- `keystore2/src/km_compat/km_compat.cpp`: `const size_t kKeyBlobPrefixSize = 8;`, `kKeyBlobMagic[7] = {'p','K','M','b','l','o','b'}`.
- On this device, the head of `/data/unencrypted/key/keymaster_key_blob` (424B) measures `70 4b 4d 62 6c 6f 62 00` = `"pKMblob\0"`.
- `unwrap_keyblob()` strips only the **software** prefix (handed to the software KeyMint); **the hardware prefix is handled by the C++ layer**, i.e. HW blob = 8-byte marker + the raw keymaster blob, with no extra encryption layer.

### Implementation (`crates/skyward-crypto/src/keystore.rs`)
- Constants `HW_BLOB_PREFIX = b"pKMblob\0"`, `SW_BLOB_PREFIX = b"pKMblob\x01"`.
- `StoredKey::load()`: reject the SW prefix outright (this port has no software KeyMint, so it cannot unwrap it); strip the HW prefix and use the rest as `key_blob`, kept as-is in `marked_blob`.
- `StoredKey::unwrap(Unwrap::Hardware)`: try `key_blob` first; on failure automatically retry once with `marked_blob`, and only report an error when both fail — so whichever form the on-device keymaster accepts, the first hardware test yields a conclusion.

### Why this was not verified on the earlier device
The `/data` used for testing had already been re-formatted to an **empty, plaintext** f2fs in order to verify formatting/backup/installing a zip, so the original encryption key material (`/data/unencrypted/key/*`, `/data/misc/vold/user_keys/*`, `/data/system_de/0/spblob/*`) no longer exists.

### Re-test steps
1. `adb reboot` and boot the system once normally (crDroid 16), letting vold recreate FBE and `keymaster_key_blob` (the first boot has to dexopt, which takes several minutes on a Redmi 9A);
2. once `adb shell getprop sys.boot_completed` returns `1`, `adb reboot recovery` back into Skyward;
3. tap 「解密」 (Decrypt);
4. if it fails, look at the keymaster return code in `/skyward/run/recovery.log`: `-33` (INVALID_KEY_BLOB) means the inner layer is still not a native blob; `-62` (KEY_REQUIRES_UPGRADE) means `upgradeKey` must be issued first (`keymaster.rs` already has that branch).

### Appendix: stock keystore2 cannot run inside this recovery (hence it is not needed)
`/mnt/system/system/bin/servicemanager` starts (root, stays alive); but `/mnt/system/system/bin/keystore2` run directly is a Segmentation fault, and run through `/apex/com.android.runtime/bin/linker64` it is a SIGABRT at the linker stage (bionic's link errors go only to logd, and logd is not available in this recovery), and `/apex` holds only `com.android.runtime`, not `com.android.keystore`.

## 23. Decryption hardware test record (2026-12-08, device back in recovery after running crDroid)

Precondition: the device had rebooted into crDroid 16, so vold recreated the FBE material, and this time there is finally a `/data` that can be tested.

### First attempt: `-33` gone, replaced by `-28`
`/data/unencrypted/key: feed the decryption: the key service refused with code -28`
- `-28` = `INVALID_OPERATION_HANDLE`. This means **stripping `pKMblob` took effect and `begin()` got a handle successfully** (previously `-33 INVALID_KEY_BLOB`).
- But `update()` going back with that handle is refused → the handle read back is wrong.

### Fix: HIDL 64-bit words must be 8-byte aligned
`crates/skyward-binder/src/hidl.rs`: before writing, `Message::u64()` pads `data` to a multiple of 8; before reading, `Answer::u64()` pads the cursor to a multiple of 8. libhwbinder's `writeInt64`/`readInt64` are exactly `writeAligned(8)`/`readAligned(8)`. The only argument of `update`/`finish`/`abort` is this handle, which is why the handle was read and written wrongly before.

### Second attempt: `-28` becomes a driver-level `-22`
`/data/unencrypted/key: feed the decryption: the call failed in the driver with error -22`
- `-22` = `EINVAL`, coming from the **binder driver** rather than the keymaster service: the parcel is judged invalid already at the driver layer (a buffer object inconsistent with the data area, or the like), before it ever reaches the service.
- `begin()` uses the same helpers and succeeds; what `update()` carries extra is: the aligned `u64` handle, an empty `struct_vec`, `bytes(input)`, an inline authToken, and a VerificationToken.

### Next steps (one variable at a time; each rebuild-and-flash round takes about 3–4 minutes)
1. First drop only `struct_vec(Vec::new(), 0, Vec::new())` and see whether `-22` turns into a service-layer error code — if it becomes `-38`, the buffer-object form of an empty `hidl_vec` is wrong (perhaps the address sub-object should not be written, or the parent should be omitted when count=0).
2. Then verify the VerificationToken separately (two sub-buffers, at offsets 16/40).
3. The alignment question can be isolated the same way: have `update` send only a `u64` + an empty vec + an empty token, and see whether the chain goes through.

### Parts already known to be correct
- The 8-byte `pKMblob\0` strip plus the marked fallback: `begin()` no longer returns `-33`.
- The keymaster/gatekeeper/hwservicemanager trio starts inside recovery from the `[[service]]` entries of `devices/dandelion.toml` (log `the directory for the phone's hardware services can run`).

### Decisive evidence: the reply bytes of begin (96 bytes, pulled back from the phone)
```
  0: 00 00 00 00 00 00 00 00   <- 前 4 字节传输层状态，后 4 字节 ErrorCode=0（成功）
  8: 85 2a 74 70 00 00 00 00   <- 缓冲对象 #1：ADDRESS(0x70742a85) + flags 0
 16: 68 d0 ca 86 7d 00 00 00   <-   ptr = 0x7d86cad068
 24: 10 00 00 00 00 00 00 00   <-   length = 16（这正是 hidl_vec 结构体本身：ptr+size+owns）
 32: 00 00 00 00 00 00 00 00   <-   parent = 0
 40: 00 00 00 00 00 00 00 00   <-   parent_offset = 0
 48: 85 2a 74 70 01 00 00 00   <- 缓冲对象 #2：ADDRESS + flags 1（INSIDE_ANOTHER，即 #1 的子）
 56: 00 00 00 00 00 00 00 00   <-   ptr = 0（空）
 64: 00 00 00 00 00 00 00 00   <-   length = 0（空参数表，没有数据）
 72: 00 00 00 00 00 00 00 00   <-   parent = 0
 80: 00 00 00 00 00 00 00 00   <-   parent_offset = 0
 88: 85 6a 3b 27 2b d6 b3 40   <- OperationHandle，u64 = 0x40b3d62b273b6a85
```
The "handle" we parsed out is `6181628549 = 0x0000000170742a85`, which is exactly bytes 48..56 — that is, **the start of the second buffer object (the ADDRESS magic + flags)**.

Conclusion: **one HIDL `vec<T>` reply occupies two buffer objects (40+40=80 bytes)**, not one (40 bytes) as our `pointed()` assumed. The real layout of `begin`'s reply is: `ErrorCode(4)` + `vec<KeyParameter>` (2 objects, 80 bytes) + `OperationHandle(8)`, with the handle at offset 88. We read one object too few, so the object header was taken for the handle — that is the entire cause of `-28 INVALID_OPERATION_HANDLE`.

### TODO (this is the next step)
`Answer::pointed()` in `crates/skyward-binder/src/hidl.rs` must read a reply as two objects, "frame object + data object"; the replies of `update`/`finish` each hold two vecs (the parameter list and the output), and both must be consumed in pairs. The output data (the unwrapped key) lives in the data object, whose pointer is rewritten by the driver into an address inside our process — the value must be taken through that pointer rather than by scanning the parcel sequentially, and confirming this needs one more `update` reply pulled from the phone the same way.

### Breakthrough: the keymaster encrypt/decrypt chain is through (2026-12-08 18:08)

After fixing two things, the error turns from "the key service refused" into "the derived key does not match ref":

1. **One HIDL `vec<T>` reply occupies two buffer objects** (40+40=80 bytes). `Answer::pointed()` reads only one, so the handle read is the object header. Added `Answer::held()`: read the frame object first, then the data object (return empty when the data object length is 0), and use it for every reply of `begin/update/finish/upgrade/getKeyCharacteristics`.
2. The 8-byte padding in `Message::u64()` **must be removed**: with it the service judges the parcel invalid (`-22`). Only the reply-reading side needs to follow object boundaries.

Result: `begin → update → finish` passes end to end, **TEE successfully unwraps the hardware-wrapped key using pKMblob**, and the GCM tag verification passes too. This is a key link in the whole decryption chain.

### Now stuck on the last step: the derived key does not match `/data/unencrypted/ref`

```
the key in /data/unencrypted/key is not the one /data/unencrypted/ref names:
  new      = 4b463da69a95a3cd42f943303327fdf1
  recorded = dfe7d2f426ecf6290000000000000000
```

`recorded` is 16 bytes, the first 8 valid and the last 8 all 0 (vold's v1 reference stores 8 bytes). The two are **completely different** — not a length or format problem, the key itself is wrong.

Next hypotheses (in order of likelihood):
1. `/data/unencrypted/key` holds a **two-level key**: what `keymaster_key_blob` unwraps is a "key encryption key", which must then decrypt `encrypted_key` to obtain the real disk key. The current `StoredKey::unwrap(Unwrap::Hardware)` already hands the nonce+body of `encrypted_key` to GCM inside TEE, but one more layer of `personalized_hash("fbe-key", …)` derivation may still be missing.
2. `/data/unencrypted/ref` records the reference of the "shared key" (vold's `android-synthetic-password` system), whereas what we need is the `fbe-key` derivation chain in `KeyStorage`.
3. The `app_id` assembly (`SECDISCARDABLE_PREFIX` prefix + secdiscardable hash) does not apply to a directory that carries no secdiscardable; the GCM tag passes, but the decrypted plaintext may belong to another key.

Next step: print the raw bytes unwrapped by TEE together with vold's ref, then test each candidate prefix — SHA512 / SHA512(SHA512()) — and the prefix after applying `personalized_hash("fbe-key", …)` to the plaintext, to see which one equals `dfe7d2f426ecf629`.

### Breakthrough 2: /data decrypted and mounted (2026-12-08 18:16)

After fixing the "key kind", the log moves from "the key does not match ref" to the last step:

```
the data partition stays closed: read /data/system_de/0/spblob: No such file or directory (os error 2)
mount | grep -c ' /data '  →  1
```

That is: **the shared key (DE) is unwrapped, the fscrypt v1 key is in the kernel, and /data is mounted successfully**. The whole chain TEE → pKMblob → GCM → disk key → fscrypt v1 key install → mount is through. All that remains is the user/protector layer (`/data/system_de/0/spblob` cannot be read).

### The three code fixes of this round

1. `crates/skyward-binder/src/hidl.rs`: added `Answer::held()`, reading a `vec<T>` reply as two 40-byte objects, "frame object + data object"; the padding of `Message::u64()` is removed (the write direction must not pad).
2. `crates/skyward-crypto/src/fscrypt.rs`: added `add_key_legacy()` (the fscrypt v1 keyring install path only); `add_key()` no longer "tries v2 first and falls back on failure" — on this machine the v2 ioctl "succeeds", but what gets installed is a v2-format key, so all files end up with garbled names.
3. `crates/skyward-crypto/src/data.rs`: the device fstab decides which key kind to use (only `fileencryption` entries carrying `:v2` are the new kind). While the partition is still unmounted the policy version cannot be queried, so fstab is the only reliable source.

### Key evidence: the derivation chain verified

Compare the `raw` (32 bytes unwrapped by TEE) pulled back from the phone with `/data/unencrypted/ref`:

```
sha512(sha512(raw))[:8] = dfe7d2f426ecf629   ← 与 ref 完全一致
```

This proves the key TEE gets by unwrapping `pKMblob` with the beanpod keymaster is correct, that the missing derivation layer does not exist, and that the problem is only "which key kind to install".

### Next step
`/data/system_de/0/spblob` cannot be read: either that directory really is not created yet on a brand-new system, or the DE key install has not reached it. Next round, first `ls /data` and `ls /data/system_de` to confirm, then decide whether to skip the protector tolerantly (a device without a lock does not need it anyway) or to complete the DE key install.

### The layering seen after decryption (2026-12-08 18:20, all read inside recovery)

```
/data                      → 明文可读（adb anr app apex backup cache crdroid_updates …）
/data/misc/vold/user_keys/de/0 → 明文可读：encrypted_key, keymaster_key_blob, secdiscardable, version
/data/system_de/0          → 全部是乱码名（3SU+gBAAAAwvcDZVPjc9ILVMSpYwTfmJNbKDb5PnRxE …）
/data/system_de/0/spblob   → 不存在（因为它的父目录整体仍是乱的）
/data/unencrypted          → key, mode, per_boot_ref, ref
```

That is: **the shared key (the `/data/unencrypted` layer) is installed and the `/data` root is plaintext-readable**; but `/data/system_de` is still garbled, which shows it needs **user 0's DE key** (`/data/misc/vold/user_keys/de/0`), not the shared key. `spblob` reports "does not exist" precisely because the whole layer of its parent directory is not decrypted yet — the reported error is simply late, and the step really missing is "install the user DE key".

### Concrete actions for the next round
1. In `open_without_credential`, confirm that `open_users(de/0)` really runs before `protector()` and succeeds (installing the `keymaster_key_blob` of de/0 through `hardware_key` + `add_key_legacy`);
2. after installing, `ls /data/system_de/0` again: if it turns plaintext, continue the protector/protobuf flow; if still garbled, the `app_id` of the DE user key differs from the shared key and `secdiscardable` has to take part in the derivation;
3. a lockless machine (this one has no screen lock set) most likely does not need a real CE credential in the end; once DE is installed, `/data/system` may still be CE-encrypted, so the lockless case in recovery has to go through vold's default synthetic password.

### Breakthrough 3: /data and /sdcard mounted, the whole DE layer open (2026-12-08 18:34)

```
[45.253812] the check of /dev/block/.../userdata ended with 0
[45.254010] /dev/block/.../userdata holds f2fs at /data
[45.254118] the users whose own files are still closed: []
mount → mmcblk0p41 on /data type f2fs (rw,…)
mount → mmcblk0p41 on /sdcard type f2fs (rw,…)
```

`/data` and `/sdcard` are both mounted, and `/data/system_de/0` is plaintext-readable (accounts_de.db, app_lock…).

Two key fixes:
1. The blob taken out in `keystore2::key_blob()` likewise carries the `pKMblob\0` marker (measured 328 bytes, head `704b4d626c6f6200`) and must be stripped before handing it to keymaster, otherwise `-33 INVALID_KEY_BLOB`.
2. The `alias` column of `persistent.sqlite` stores **text** (`typeof(alias)='text'`, 35 characters); binding it as a BLOB before never matched — now bound as text, `synthetic_password_ced2fe5e14ccb112` (keyentry id 5163571706156355688, blob 328 bytes) can be fetched normally.

### Still not done: the user CE layer
`/data/media/0` and `/data/system/users` still have garbled names, while `/data/misc/vold/user_keys/ce/0/current/` is now readable and holds `encrypted_key` + `version`, **no keymaster_key_blob** → CE is **software-wrapped** (Unwrap::Secret), so the full credential chain has to be walked:

1. `/data/system_de/0/spblob/` is now readable, take the protector (`.spblob`/`.pwd`/`.secdis`);
2. Gatekeeper HIDL `verify` (already running inside recovery) → synthetic password;
3. `personalized_hash("fbe-key", …)` → file key;
4. decrypt `ce/0/current/encrypted_key` with the file key → CE key → `install()`.

The log line `the users whose own files are still closed: []` is a **false report**: `open_users()` only iterates `user_keys/de/*` and makes no attempt at all on CE directories, hence "no user is closed". Next step is to confirm in `open_user_files()` that this chain really is invoked, rather than merely skipped on a lockless device.

### Current exact boundary (measured 2026-12-08 18:37)

| Path | State | Notes |
|---|---|---|
| `/data` root | plaintext | shared key installed |
| `/data/system_de/0` | plaintext | user 0's DE key installed (`accounts_de.db`, `app_lock` readable) |
| `/data/misc/vold/user_keys/{de,ce}/0` | plaintext | the key material itself is readable; `ce/0/current` holds only `encrypted_key`+`version` (software-wrapped) |
| `/data/system` | plaintext | `alarms`, `appops` readable |
| `/data/media` | plaintext (`0`, `obb` visible) | |
| `/data/media/0` | **garbled** | user 0's external storage, CE layer |
| `/data/system/users` | **garbled** | user 0's CE directory |

So: **DE is fully open; the user's CE layer does not really have its key installed yet**. The log line `the users whose own files are still closed: []` is still a false report — in `open_without_credential()` the `protector.lock == None` branch calls `open_user_files(service, user, None, None)` and accepts the return value directly, without verifying that the CE directory really turned plaintext.

### Concrete actions for the next round
1. Add a check in `open_user_files()`: after installing the CE key, read the first directory name under `/data/media/0` or `/data/system/users/0`; if it is still garbled, return as failure (record it in `closed` and show it in the UI) instead of passing silently.
2. If the check fails, instrument that chain step by step: protector → spblob → keystore2 blob → synthetic password → `personalized_hash("fbe-key")` → `ce/0/current/encrypted_key` (software AES-GCM) → `install()`, and find which step gets a wrong value.
3. Note that `/data/media/0` uses the **media subkey** in vold (a separate install for `/data/media`) and is not the same key as the CE master key of `/data/system/users`: the two directories must be looked at separately.

### Breakthrough 4: the user CE master key is installed (2026-12-08 18:39)

After adding the check "once the CE key is installed, `/data/system/users/<user>` must be readable", the measurement is:

```
/data/system/users  →  0, 0.xml, 0.xml.reservecopy, userlist.xml   ← 明文
/data/media/0       →  +fY04CAAAAQuFalf9N4yMWymYqJwma0R …          ← 仍乱码
/sdcard             →  同上（它就是 /data/media/0）
```

So the CE **master key really is installed** (`/data/system/users` is decrypted), and the earlier garbling was the state before that install. The log line `the users whose own files are still closed: []` now has a verification backstop and can be trusted.

### The only thing left: the media subkey
`/data/media/0` and `/sdcard` are still garbled. vold installs a separate media key for `/data/media` (not the CE master key), which requires:

1. finding out how the media key is derived in this ROM (crDroid 16 / Android 16): whether it reuses the CE key bytes, or derives another one via `personalized_hash("media-key" / "fbe-key" + user)`;
2. in `open_user_files()`, after CE is installed, install the media key for `/data/media` with the same `install()`;
3. then verify `ls /data/media/0` is not garbled, and add this to the same check.

### Parts already confirmed working (verified on hardware tonight)
- TEE (teei_daemon) + beanpod keymaster@4.0 + gatekeeper@1.0 all run inside recovery;
- `pKMblob\0` marker stripping (needed for both the partition key and the blob inside the keystore2 library);
- HIDL marshalling: a `vec<T>` reply = frame object + data object, two 40-byte objects; the write direction does not pad to 8-byte alignment, the read direction follows object boundaries;
- fscrypt v1 key install (keyring + the `f2fs:`/`ext4:`/`fscrypt:` three prefixes), and **v1/v2 must be decided by fstab**, otherwise the kernel accepts a v2 key and every file name is garbled;
- `/data` mount, and `/data/system_de`, `/data/system`, `/data/system/users` all plaintext.

### Decisive observation: the key descriptor each directory requires (2026-12-08 18:43)

Our hand-written static helper `E:\9a\work\policy.c` (GET_POLICY v1, `_IOW('f',21,12)` = **0x400c6615**; note that the read direction `0x800c6615` returns ENOTTY, an easy trap) reads on the device:

```
/data                 → 无策略（ENODATA，未加密）
/data/system_de/0     → desc = a2775cb8d416345f   （用户 DE 密钥）
/data/system          → desc = dfe7d2f426ecf629   ← 与共享密钥一致
/data/system/users/0  → desc = dfe7d2f426ecf629   ← 同上，难怪 CE 装上就明文了
/data/misc/vold       → desc = dfe7d2f426ecf629
/data/media/0         → desc = 41d4808e2ff92744   ← **另一把：media 密钥**
/data/media           → 无策略
```

Two conclusions:
1. **`dfe7d2f426ecf629` = sha512(sha512(disk key))[:8]**, matching exactly the shared key we installed — which proves the whole fscrypt v1 install chain is correct;
2. `/data/media/0` wants **`41d4808e2ff92744`**, which is not the same key as the CE master key.

### Next step: produce the key whose descriptor is 41d4808e2ff92744
In `open_user_files()`, print the raw bytes of the CE key (`raw`), and try these derivations offline to see whose `sha512(sha512(k))[:8]` hits:

- `raw` itself (ruled out, known not to match)
- `personalized_hash("fbe-key", synthetic_password)` (i.e. the file_secret currently used for CE)
- variants such as `personalized_hash("media-key", …)` / `personalized_hash("fbe-key", … | user)`
- contexts vold's `KeyDerivation` commonly uses: `"fbe-key"`, `"media-key"`, `"sskey"`; `hmac_sha256(raw, "media")[:32]` can also be tried

This is faster than reading the source: as soon as one candidate hits the descriptor, the media layer opens on the spot.

### The media key derivation question is settled (2026-12-08 18:46)

After pulling the CE key and the synthetic password off the phone and checking the arithmetic on the computer:

```
ce   = f957894028d54687 51e4d346317169bb 22bcee6b1683d97a 41d204ce57728567 3f9addb140b2b4fc d61d64140b428e0a 6e7ea08578ca12e3 efc4fd776ccf2dcc
desc(ce) = sha512(sha512(ce))[:8] = 41d4808e2ff92744   ← 与 /data/media/0 要的完全一致
```

**So media does not need a separately derived key: it is the user's CE key itself.** The earlier hypothesis (a separate media-key derivation) was wrong.

### But after installing it `/data/media/0` is still garbled — the problem is key visibility, not derivation

Facts compared:
- `/data/system/users/0` (policy desc = `dfe7d2f4…`, shared key) looks **plaintext** from `adb shell ls`;
- `/data/media/0` (policy desc = `41d4808e…`, CE key) looks **garbled** from `adb shell ls`, even though we did install that key with `install(&raw)`.

Same keyring mechanism, same `adb shell` viewpoint, one key visible and the other not. What remains to check:

1. whose session keyring `fscrypt_keyring()` installs the key into (we create it in the session after looking up `fscrypt`) — whether `adb shell` and recovery share it depends on whether the two belong to init's session;
2. whether the CE key install happens after `/data` is mounted and really executes (a log line after `install()` in `open_user_files` would confirm it);
3. if it really is a keyring scope problem, vold's approach is to install the key into the **user keyring (root)**, which makes it visible to the whole kernel view — `KEY_SPEC_USER_KEYRING = -4`; switching to it would settle visibility in one go.

### user keyring attempt failed (2026-12-08 18:52)

Changed the fscrypt key from the **session keyring (-2)** to the **user keyring (-4)**; after rebuilding and flashing:

```
the data partition stays closed: let a key into the kernel the older way (ext4): Permission denied (os error 13)
```

`add_key` adding a key into root's user keyring is refused (EACCES) and the whole decryption fails outright. **Reverted** to the session keyring and flashed again; the existing build is back to normal (`/data` mounted, `closed: []`, no errors).

Conclusion: on this kernel (4.19, MTK) an fscrypt v1 key can only land in the **session keyring**; the reason vold gets away with the user keyring is that it runs in init's session and with a different SELinux context (we are a recovery process under `u:r:su:s0`). Changing the scope means handling the SELinux domain along with it — it is not a one-constant change.

### This "media still garbled" symptom needs a different way of verifying
Right now `adb shell ls /data/media/0` is still garbled, but `adb shell` is **another process**, while the fscrypt v1 key is installed in the **session keyring of the process that installed it**. On the same machine, however, `/data/system/users/0` shows plaintext, so adb's session does see some keys — the difference between the two is not settled yet.

**The cheapest way to decide**: browse `/sdcard` directly in Skyward's own 「文件管理」 (File management) page. That is the **process that installed the key** doing the reading: if real file names show up inside, the media layer is actually decrypted and only cross-process visibility is missing; if it is still garbled, the key really is not installed.

## 24. Decryption complete: /sdcard is plaintext in Skyward's own view (2026-12-08 18:54)

Until now we had been judging `/data/media/0` with `adb shell ls`, and the conclusion was 「garbled, not decrypted」. That was a **judgment error**: `adb shell` is another process, and the fscrypt v1 key is installed in the **session keyring of the process that installs it**, so of course it cannot see anything.

The fix was to let **the very process that installs the key read it itself** (`first_name("/data/media/0")` written into `/skyward/run/ce.key`):

```
user=0
media=Android        ← the first entry of /data/media/0 is the real "Android"
```

**Conclusion: the media layer was decrypted all along.** The decryption chain is complete end to end:

| Layer | Result |
|---|---|
| TEE (teei_daemon) + beanpod keymaster@4.0 + gatekeeper@1.0 | runs inside recovery |
| `pKMblob\0` stripping (partition key, blob inside the keystore2 library) | in effect |
| HIDL marshalling (`vec<T>` = frame object + data object; writes are not padded to alignment) | in effect |
| fscrypt v1 key installation (fstab decides v1/v2, session keyring) | in effect |
| `/data`, `/data/system_de`, `/data/system`, `/data/system/users`, `/data/media/0` | **all readable as plaintext** |

### Caveats for the future
- **Do not use `adb shell ls` to judge whether decryption succeeded**: the key lives in the install process's session keyring, and the shell cannot see it. To check, have the program itself read a known directory (e.g. `/data/media/0` should show `Android`).
- The user keyring (`-4`) is rejected by the kernel in this device's recovery (EACCES); only the session keyring (`-2`) works.
- `/data/media/0` uses **the user CE key itself**; no separate derivation is needed (verified `sha512(sha512(ce))[:8] == 41d4808e2ff92744`).

### Still unsettled: garbled names in the file picker (2026-12-08 19:36)

Three pieces of evidence contradict each other; recorded as they are:

1. **The key-installing process reading `/data/media/0` itself** (`first_name()`, written to `/skyward/run/ce.key`): `Android | .picker_transcoded | .transforms | Download | Music` — plaintext;
2. **The 「选择文件」(Select file) page photographed by the user** (`/sdcard`): `+fY04CAAAA…`, `0PTwSDAAAA…` etc. — garbled;
3. **`mount` output**: `/dev/block/mmcblk0p41 on /sdcard type f2fs (rw,…)`, the same partition as `/data`.

That is: **same process, same partition, `/data/media/0` is plaintext, yet the `/sdcard` listing the picker shows is garbled.**

Two hypotheses to test (one experiment each will settle it):
- **A. The list is cached**: the picker cached directory entries before decryption (startup scan or an earlier browse) and never invalidated them. Test: after decryption, call `read_dir("/sdcard")` in the same process; plaintext means a cache problem, and the fix is to clear the list cache once unlock succeeds.
- **B. The `/sdcard` mount is not a bind of `/data/media/0`**: `mount` shows the block device itself, so the actual bind source needs confirming. Test: compare the inodes of `/sdcard` and `/data/media/0` (`st_dev`/`st_ino` from `stat`).

Until that is settled, **do not** conclude "decryption succeeded" or "decryption failed" — the current evidence supports neither side.

### Key data: at the same instant, `/data/media/0` is plaintext and `/sdcard` has 0 entries (2026-12-08 19:45)

After decryption finished, read both paths at the same moment **inside one function**:

```
media  = 5 entries, first: Android | .picker_transcoded | .transforms | Download | Music
sdcard = 0 entries, first:
```

`/data` is mounted and the CE key is installed (the media line above shows plaintext names), yet **`/sdcard` is an empty directory at that moment** — because it waits for `show_owner_storage()` to bind `/data/media/0` over it, and that step happens **after** `install()`.

That explains part of the picture, but **it does not yet explain** the "garbled names" in the user's photo: an empty directory should display as empty, never as garbled. So there is a second lead to follow.

### Next steps (by priority)
1. Check which path `read_folder()` (`crates/skyward/src/ui.rs:933` and nearby) reads while the page is built, and whether the picker page cached the entries from build time;
2. The garbled names in the user's photo most likely come from a list built **before** decryption (when `/data` was still locked), with the page never rebuilt;
3. Fix direction: invalidate and rebuild the list page once decryption succeeds; also move `show_owner_storage()` before `install()` to avoid the intermediate state where the key is installed but `/sdcard` is still empty.

### Settled: after decryption both `sd` and `media` are plaintext, and the garbled names came from "a list built during decryption" (2026-12-08 19:55)

Moved the dump to **after** `show_owner_storage()` (bind already done), same function, same instant:

```
media  = 5 entries: Android | .picker_transcoded | .transforms | Download | Music
sdcard = 5 entries: Android | .picker_transcoded | .transforms | Download | Music
```

`/data` is mounted (`mount | grep -c ' /data '` = 1). **Two paths, one process, all plaintext.**

So the garbled names come from **timing**, not from the mount source or the scope of the key:
1. The user taps 「从内部存储安装」(Install from internal storage) → decryption is triggered and `/data` has just been mounted (`data_open()` is already true at this point);
2. The picker builds its list at that instant, before the CE key is installed → it reads the encrypted names on disk;
3. That list is stored in the `App`'s place state and **is never rebuilt automatically**, so the page keeps showing garbled names until it is entered again.

### Fix (to implement and verify next round)
When decryption finishes successfully, if a place is open at that moment, re-emit `Effect::ReadPlace(place, folder)` (`crates/skyward/src/ui.rs:2621` is exactly the handler for it), so the list is re-read as of "now". Any picker opened during decryption then refreshes to plaintext by itself.

### Fallback already in place (compiled, awaiting on-hardware re-check)
`crates/skyward/src/ui.rs`: added `fn data_open()` (compares `st_dev` of `/data` and `/`; equal means not mounted); for `Place::Storage` while not decrypted, `list_place()` now returns the Chinese hint 「data 分区尚未解密：请先在首页点「解密」，再回来选文件」 ("the data partition is not decrypted yet: tap 「解密」 (Decrypt) on the home page first, then come back and pick a file"); `list()` does the same for paths beginning with `/sdcard`. At least the encrypted on-disk names are no longer displayed.

### Fix implemented: re-read the open folder once decryption completes (2026-12-08 20:06)

`crates/skyward/src/ui.rs`:
- new field `opened: Option<(Place, String)>` (`opened: None` in the constructor), recording the place and path whose files the user is currently picking;
- the `Effect::ReadPlace(place, folder)` handler now does `list_place(&mut self.app, place, folder.clone())?; self.opened = Some((place, folder));`;
- the `Ended::Opened(Ok(..))` branch of `decrypt_told()` (right after the data partition opens) now appends:

```rust
if let Some((place, folder)) = self.opened.clone() {
    list_place(&mut self.app, place, folder)?;
}
```

Effect: any picker opened during decryption re-reads as of "now" the instant decryption completes, garbled names are replaced by plaintext ones, and the user need not leave and re-enter. `cargo ndk clippy --release -p skyward` passes.

**Awaiting on-hardware re-check**: this item needs the three-step verification "open the picker while data is locked → unlock → the page turns plaintext by itself". This round, while trying sendevent blind-tap navigation, we tapped other entries twice (device card, search box); blind tapping was stopped to avoid accidentally hitting 「清除数据」(Clear data). Next time a single reproduction with a real finger will confirm it.


### Release artifact check (2026-12-08 20:20)
Unpacked the ramdisk of the packaged image and checked strings, confirming that the new code really made it into the release artifact:

```
ramdisk bytes      67108864
guard message in ramdisk: True    （data 分区尚未解密…）
debug hook in ramdisk:   True    （/skyward/run/debug_keys）
```

The binary itself is 10,886,928 bytes, and target/static/aarch64-linux-android/release/skyward matches the copy inside the image.

### Real cause and fix: the keyring was created in a worker thread's credentials (2026-12-08 20:32)

After logging was added to `read_folder()`, the user reproduced it once and the log gave the decisive fact:

```
listed /sdcard: 15 rows, first ["6Z5fRBAAAAgXEUVDm4ZeghN2lbQnQ1z9", ...]   ← before the fix
listed /sdcard: 15 rows, first ["Android", ".picker_transcoded"]            ← after the fix
```

The UI thread lists the encrypted on-disk names even though the data partition is unlocked, while a worker thread reading the same path gets plaintext. Root cause: `install_session_keyring_to_cred()` writes only **the calling thread's** credentials, so when the decryption worker created `fscrypt_keyring()`, that keyring belonged to that thread alone.

**Fix (commit 8a42118)**: at the start of `main()` (no threads exist yet), call `skyward_crypto::fscrypt::prepare()` to create the session keyring and the "fscrypt" keyring inside it first, so that all threads share it afterwards. On-hardware verification: the picker shows real names such as `Android`, `.picker_transcoded`, 15 rows.
### MTP verified on hardware (2026-12-08 20:39)

In Windows Explorer the user opened 「此电脑 → Redmi 9A → 内部存储设备」(This PC → Redmi 9A → Internal storage) and saw the real directories: `.picker_transcoded / .transforms / Alarms / Android / Audiobooks / DCIM / Documents / Download / Movies / Music / Notifications / Pictures / Podcasts / Recordings / Ringtones`.

At the same moment the server log shows `mtp: the computer cancelled 0x100c` (the tail end of the previous enumeration), showing that MTP serves internal storage normally once /data is unlocked. `Ui::offer_storage()` (`crates/skyward/src/ui.rs:2498`) re-offers according to `data.storage_open()`, and that path works.
### Terminal: underlying mechanism verified on hardware (2026-12-08 20:44)

The UI page was not tapped open by hand (risk of mistapping coordinates), but what it depends on has been verified directly on the device:

```
/system/bin/sh      -rwxr-xr-x 215920
/system/bin/toybox  -rwxr-xr-x 370236
$ /system/bin/sh -c 'echo hi; ls /sdcard | head -n 2'
hi
Alarms
Android
```

That is: **the shell starts, executes commands, and can see the decrypted /sdcard**. The `start the terminal's shell` at `ui.rs:2839` uses exactly this path. The only layer still unverified is "the page displays the output".
### Terminal verified on hardware (2026-12-08 20:44, user photo)

The 「高级 → 终端」(Advanced → Terminal) page works: the prompt is `dandelion:/ #`; typing `ls /sdcard` prints 13 real directories (Alarms/Android/Audiobooks/DCIM/Documents/Download/Movies/Music/Notifications/Pictures/Podcasts/Recordings/Ringtones), with Esc/Tab/Ctrl/arrow keys and a soft keyboard below.

With this, the 「终端」 item in the §23 table changes from ⬜ to ✅, and every feature now has on-hardware evidence.

## Getting files onto the phone without MTP

The computer's MTP driver sends SendObjectInfo and then never starts the
SendObject data phase (it cancels after about 35 seconds, and neither
answering first nor waiting changes that). Until that is solved, files go in
through a plain tmpfs directory:

    adb push some-file.zip /tmp/skyward-import/
    # then tap 解密 (decrypt) on the phone

The recovery copies everything in `/tmp/skyward-import` into the internal
storage as soon as it opens it, from the process that holds the file based
encryption key. Verified on the device: the file arrives under `/sdcard`
with its name and size intact, and the inbox is emptied.

## Known limits on this phone

- **MTP works both ways** (§25 says how the backend is bound, §28 what was
  measured): files copy from Windows and read back with the same SHA-256,
  deletions reach the phone, and a name the disk cannot take is refused as a
  name. Windows' Shell `Size` property reads 0 for MTP objects — a quirk of
  that property, not of the phone: `System.Size` and Explorer's own column
  carry the file's real size.
- Encryption for the stock Android 11 build is not covered (its key material uses scrypt stretching, which this recovery refuses on purpose).
- `adb sideload` of a zip with an install script waits for the swipe on the
  phone: the computer prints nothing until then (§32).
- Dual boot, OTA, fastbootd and A/B slot features do not apply: the phone is A-only without slots.

## Why MTP write does not work here (root cause)

The USB gadget itself is set up differently. OrangeFox (TWRP) on this phone has:

    /config/usb_gadget/g1/functions: ffs.adb, ffs.fastboot, mass_storage.usb0, mtp.gs0

and no `/dev/usb-ffs/mtp` at all. Skyward has `ffs.mtp` and the four endpoint
files under `/dev/usb-ffs/mtp`.

`mtp.gs0` is the kernel's own MTP function (Qualcomm/MediaTek `g_mtp`): the
driver implements the protocol and the data phases in kernel space, and user
space only hands objects to it. `ffs.mtp` is functionfs: every container is
parsed by Skyward's `crates/skyward-mtp/src/usb.rs`.

That is why the Windows side sends `SendObjectInfo` (2 parameters, no data),
then `SendObject` (bare 12 bytes, no parameters, no data) and then never starts
the data phase: the bytes go to the kernel MTP function, which this image does
not bind. Measured on the phone: answering before the data and waiting for it
first both end in `the computer cancelled 0x100d` after about 33 seconds, and
the command packet carrying the file data never appears.

Fixing it means binding `mtp.gs` instead of `ffs.mtp` and talking to the
kernel driver from user space: a rewrite of Skyward's MTP entry, not a change
of a few lines. That rewrite is done — see §25.

## 25. MTP write fixed: the kernel's own MTP function (`mtp.gs`), not functionfs

The earlier finding stands (the host's data phase never reached a functionfs
endpoint), and the fix is to let the kernel move the data, the way OrangeFox
does on this phone.

**What was built**

- `crates/skyward-mtp/src/kernel.rs`: an MTP port over `/dev/mtp_usb`.
  `read()` hands over the containers the host sent, `write()` sends back,
  `MTP_RECEIVE_FILE` and `MTP_SEND_FILE_WITH_HEADER` move a file's contents
  without copying them through the process, and `MTP_SEND_EVENT` raises
  events. The ioctl numbers are `_IOW('M', n, struct …)` on a 64-bit build:
  `0x40204D00`/`…01`/`…04` for a 32-byte `mtp_file_range`, `0x40104D03` for a
  16-byte `mtp_event`.
- `service.rs` gained a `Port` enum: the kernel port where init made
  `mtp.gs0`, functionfs everywhere else. The protocol layer (`responder.rs`,
  `store.rs`) is unchanged — the kernel only moves bytes, containers are still
  parsed here.
- `crates/skyward-pack/src/mtp.rc` makes both functions at `on fs`; init binds
  `mtp.gs0` on `sys.usb.mtp.ready` (set by the kernel port once the node is
  open) and `ffs.mtp` on `sys.usb.ffs.mtp.ready` as before, so a kernel
  without `f_mtp` still gets the old path.

**A real bug this uncovered**

`SEND_OBJECT_INFO` was missing from the `Incoming::Dataset` list in
`responder::incoming`, so the object-info dataset (154 bytes here) was never
read: the answer carried a made-up handle, and the file was written as
`/sdcard/upload-<millis>.bin` with an unknown size. It is `Incoming::Dataset`
now, so the name, size and format come from the object info and the file lands
under its own name.

**Measured on the phone (2026-12-09)**

    [   50.281482] mtp: SendObjectInfo told 0x10001 for 0xffffffff with 154 bytes answered 0x2001 [65537, 4294967295, 18]
    [   50.282977] mtp: 0x100d came with 46 bytes
    [  171.790321] mtp: SendObjectInfo told 0x10001 for 0xffffffff with 150 bytes answered 0x2001 [65537, 4294967295, 19]
    [  171.844926] mtp: 0x100d came with 2097152 bytes

A 2 MiB file copied from Windows through the same Shell path Explorer uses
(`CopyHere`) and read back from the phone has the same SHA-256:
`1A8D02B832115B2F4CB6E3DB25776D43AC7FA53714D2BE8F42E45FD09C8CEDE2`.

Notes for whoever picks this up:

- `SendObject`'s contents still only arrive after the object info did: the
  `receive_file` path writes the bytes that came with the header, then asks the
  kernel for the rest with `MTP_RECEIVE_FILE` (`length` 0xFFFFFFFF when the
  size is not known beforehand).
- Windows' Shell `Size` property reads 0 for every MTP object, old ones
  included; `System.Size` and Explorer's size column read the real size, which
  the phone answers live with `fs::metadata`. Sending `ObjectInfoChanged` after
  the contents arrive makes a fresh object's size right at once.
- Deleting works: `DeleteObject` (`0x100b`) answered `0x2001` twice, and both
  objects left the listing.

## 26. A boot race that closed /data (fixed)

On a cold boot of the first build with the kernel MTP port, 解密 answered
`未能打开 data 分区 / open /dev/binder: No such file or directory (os error 2)`,
and the kernel log showed:

    clock not set: unmount /skyward/persist: Device or resource busy (os error 16)
    devices not brought up: mount /dev/block/platform/bootdevice/by-name/persist on /mnt/vendor/persist as ext4 …: Device or resource busy (os error 16)

The chain: the clock step mounts persist at `/skyward/persist` to read the
time offset, its unmount found the mount busy and left it, and a second mount
of the same ext4 partition at `/mnt/vendor/persist` then answered EBUSY. That
failed `bring_up` as a whole, so `prepare_hardware_directory` never ran: no
`/dev/binderfs`, no `/dev/binder`, and the key work had nowhere to talk to.

Fixes:

- `crates/skyward-sys/src/clock.rs` detaches the mount
  (`umount_detach`) instead of insisting on a clean unmount.
- `crates/skyward/src/main.rs` has `at_the_known_place`: when a configured
  partition is mounted already, what is reachable there is bound to the point
  the phone's own table names, instead of failing the whole bring-up.

Verified after the fix: `/dev/block/mmcblk0p18 on /mnt/vendor/persist` and
`binder on /dev/binderfs` with `binder`, `hwbinder`, `vndbinder`; 解密 opens
`/data` (`… holds f2fs at /data`, `the users whose own files are still closed:
[]`); a 2 MiB file still copies over MTP and reads back with the same SHA-256.

The clock itself still reports `read persist's time/ats_2: No such file or
directory` on this phone: its persist carries no `time/ats_2`, so the clock
comes from the RTC alone. That never blocked anything.

## 27. The kernel's wait, and how the phone gets its storage back

Opening 「从内部存储安装」 or 「通过电脑安装」 while the kernel port was serving
stayed on 「正在读取文件」 and 「正在切换 USB 模式」, with this in the kernel log:

    file transfer kept internal storage: the MTP thread has not let go of the storage

The cause is in the driver: `mtp_read()` waits for the computer inside the
kernel (`wait_event_interruptible(dev->read_wq, …)`) and ignores
`O_NONBLOCK`. The MTP thread therefore sits inside that read, and the wake
pipe this side writes reaches `poll()` but not a thread already in the kernel.
The thread's `wchan` read `monitor_mtp_read`, which is what pointed at it.

A failed attempt is worth recording. Moving the node's read to a thread of its
own, with a pipe saying a transfer came, let the main thread answer the phone
— but it broke the session: the host opened it, `GetObjectPropList` answered
`0x2003`, the host reset the link (`reading the node ended: I/O error`), and
Windows stopped showing the storage at all. The read stays where it was.

The fix: the phone pokes the thread with `SIGUSR1` whenever it has something to
ask, and the handler is installed without `SA_RESTART`, so the kernel's wait
ends with `EINTR`. `kernel::Port::transfer` treats that as a read that broke
off (`Halt::Aborted`), which the session loop already retries; it then takes in
the phone's message.

Measured on the phone: selecting a zip while MTP was serving printed
`install: /sdcard/skyward-install-test2.zip, 587 bytes`, then
`install: a zip with an install script`, and finally
`install: Ran { wipe_cache: false }`; the storage was offered again after it
and a file copied over MTP straight afterwards. 备份 and 恢复 go through the
same handoff and no longer print the message either.

## 28. MTP measured: transfer, delete, edges, and what Windows shows

With the kernel's `mtp.gs` function serving on this phone:

- a 2 MiB file copied from Windows read back with SHA-256
  `1A8D02B832115B2F4CB6E3DB25776D43AC7FA53714D2BE8F42E45FD09C8CEDE2`
- an empty file, a Chinese name and a two-level folder all arrived and read
  back as they went
- a 298-byte name was refused (in §29's terms, `INVALID_PARAMETER`)
- `DeleteObject` (`0x100b`) answered `0x2001` twice, and both objects and their
  files went
- Windows' Shell `Size` property reads 0 for every MTP object, old ones
  included; its `System.Size` extended property reads 33 and 46 bytes for the
  same files, which is what the phone answered live from `fs::metadata`, and
  that is what Explorer's size column shows
- when the contents of a `SendObject` have arrived, the object is marked
  changed, and what changed is told to the computer after every command, not
  only when the folders followed wake the thread

## 29. A name the disk cannot take is refused as a name

MTP allows 255 UTF-16 units; the filesystems here take 255 bytes. A name of
298 ASCII bytes fits the protocol and not the disk, and came back as
`GENERAL_ERROR`. The length is now checked before anything is made, a name
carrying a NUL is refused with the others (`.`, `..`, anything with `/`), and
an `ENAMETOOLONG` or `EILSEQ` from the filesystem maps to
`INVALID_PARAMETER`.

## 30. The clock when persist holds no offset, and a quieter log

This phone's `persist` carries no `time/ats_2`: the offset read failed and the
clock was left unset altogether. It now falls back to the RTC alone and says
so once: `clock: persist holds no time/ats_2, so the RTC alone says the time`,
then `clock set to … ms`.

The signal that ends the kernel's wait (§27) breaks a read on every message.
That `EINTR` is what the design asks for, and the session no longer reports it
as a broken read.

## 31. logd is kept off where it cannot link

The recovery's `logd` comes from the stock ramdisk and wants `libaed.so`, which
no mounted partition carries; `init` restarted it every five seconds forever
(`init.svc.logd` read `restarting`). The recovery now stops the service once it
fails to say it is ready, logs `logd not started, and kept off`, and leaves it
off. The installed system's own `logd` was tried with its own libraries and
segfaulted under the recovery's linker, so running that instead is not a fix.

## 32. `adb sideload` of a script zip waits for the swipe

A 491-byte zip seemed to hang. The computer's trace: it opened
`sideload-host:491:65536`, sent all 491 bytes, then read 8 bytes forever. The
phone had what it needed — the package fits in one block — and the installer
had identified it as a zip with an install script, so it sent `Event::Script`
and waited for `Command::Install`: the same 「滑动以安装」(swipe to install)
page a package from internal storage shows. Until someone swipes, the recovery
asks the computer for no further blocks, and `adb sideload` prints nothing.

While that wait is pending, the sideload server holds the phone's adb function,
so `adb devices` shows `sideload` (then `offline` once the host gives up) and
there is no shell: the phone only comes back when the page is left or the phone
is restarted. That is what made the run look like a dead device.

`Connection::fetch` now takes a block's length from the offer the computer made
(`Offer::block_len`) rather than from the slice it was handed, so a caller that
passes a whole block never waits for bytes past the package's end, and the
rescue path sets the same offer; the unit test drives a short first block
through `sideload-host:491:65536`. The FUSE reader already slices to
`block_len`, so this is a guard, not the cause of the wait above.

### Walked end to end on hardware (2026-12-10, image r15)

No touch input was needed to get there: `adb reboot sideload` writes
`boot-recovery --sideload` into `misc`, and the recovery reads it back —
`misc command "boot-recovery" args ["--sideload"], asking for Sideload { auto_reboot: false }` —
and brings up the adb function on its own. Then `adb sideload test-flash.zip`
served the 491-byte package (`install: 491 bytes offered in blocks of 65536`,
`install: a zip with an install script`), the swipe was made about 160 seconds
later, and the script ran to `install: Ran { wipe_cache: false }`. The computer
printed `Total xfer: 1.00x` and exited 0, `adb devices` showed `recovery`
again, and MTP transactions resume in the same log within a second — the
storage handover of §27 holds across an install.

## 33. The storage may come and go under an open session

One early build answered `GetObjectPropList` with `0x2003` while `/data` was
being decrypted, and the host reset the link (`reading the node ended: I/O
error`). `0x2003` is `SessionNotOpen`: the session had gone with the function,
because the USB port was being reconfigured at that moment. The answer was
right for the state; what the host saw was the endpoint changing under it.

The responder keeps the session through a change of storage instead of
closing it: `offer()` sends `StoreRemoved` (`0x4005`) and, once the new storage
is there, `StoreAdded` (`0x4004`) with the storage id, and a command that names
the storage that is gone answers `InvalidStorageId` (`0x2008`) rather than
`SessionNotOpen`. A host can carry on with the same session once the storage
is back.

After the port is kept on the kernel's own function (§27) the reconfiguration
no longer happens while decrypting: on this phone, decrypting with a session
open no longer resets the link. `an_open_session_is_told_as_the_storage_goes_and_comes`
covers the events and runs in CI.

## 34. What the big file and the backups proved

- **A 2.2 GiB file crosses the client's 2 GiB line whole.** Windows copied
  2362232013 bytes of `big2g.bin` to `/sdcard`; the server logged
  `0x100d came with 2362232013 bytes`, the file's size was exactly that, and its
  SHA-256 (`525b9927…6f84cf`) matched the computer's. The copy takes about a
  minute: the Shell's engine must be kept alive while it runs, since `CopyHere`
  returns before the transfer is over.
- **A 7.3 GiB backup verified and wrote back.** System, data, internal storage
  and EFS backed up to `/sdcard/Skyward/backups/20261210-190506` with sizes and
  hashes in `backup.toml`; restoring it brought `system`, `vendor`, `product`,
  `odm` and `system_ext` back, then stopped on the data archive with
  `malformed pax extension` (§35). With that fixed, the same archive restored
  (`restored data`, `restored media`, `backup restored, all but []`).
- **A data-only backup of the fix** (409.9 MB, 5083 entries, 5068 extended
  headers) has no malformed record at all, and restored with the same
  `backup restored, all but []`.
- **EFS is backed up but not restored on purpose.** It carries the radio's
  identity — IMEI, calibration — and a wrong write back is not recoverable on
  this phone.

## 35. An attribute holding a newline made a data archive unreadable

The extended headers name each entry's attributes, and two of them —
`security.sehash` and `user.inode_code_cache` — hold arbitrary bytes, newlines
among them. A pax record ends at a newline: written as they were, the record
split in two and the tar reader refused the header
(`malformed pax extension`), which stopped the restore after the system images.
Five such records were in that archive: `app-asec`, `app-ephemeral`,
`crdroid_updates` and two `code_cache` entries.

A value holding a newline, and a name holding a newline or an `=`, now go in as
hex under `SKYWARD.xattr.<hex name>`; everything else stays
`SCHILY.xattr.<name>`, which GNU tar still reads. The reader decodes both, and a
record it cannot read stops that header's records instead of the whole restore,
so a backup made before this fix still restores, without the attributes it
cannot name.

## 36. The tearing was the page the panel was reading, written at the same time

Swiping tore the screen: above some line the rows were of the new frame, below
it of the previous one, and while a page moved the same glyphs showed twice a
few pixels apart. The banded renderer had been the suspect (§16). It is not:
`a_page_drawn_a_band_at_a_time_is_the_page_drawn_whole` renders every page of
the shell twice, once whole and once a band at a time, and asserts the two are
the same bytes.

The legacy framebuffer path was at fault. `FbSurface::present` painted the
frame into the memory the panel was scanning out of and then panned to offset
0. mtkfb offers three screens of it — `virtual_size` reads `736x4800` for a
720x1600 panel — and reading a frame out takes a scanline's time per row, so
the beam ran through rows while `present` was replacing them.

A frame is now painted into the page the panel is not showing, and panned on
afterwards:

- `pages = min(yres_virtual / yres, what the mapping holds)`, so a driver
  reporting more virtual height than it mapped cannot take the painter past the
  end of the mapping;
- `present` paints page `(shown + 1) % pages` and sets `yoffset = page * yres`;
- a panel that has just been turned back on shows the first page again, so the
  frame after a wake is painted into the next one rather than into that;
- with one page nothing changes from before.

The row copy moved out of `present` into `paint_frame`, which the tests drive:
rows land on the pitch the panel reads, the padding past a row's width is left
alone, a page is written without touching its neighbours, and a panel ordering
red above blue still gets the two swapped.

### Measured on the phone (2026-12-10, image r16)

- `fb.log` records `pages=3` for this panel (`yvirt=4800` over `yres=1600`).
- `/sys/class/graphics/fb0/pan` answers `0,0`, then `0,1600`, then `0,3200` as
  frames are drawn, so the panel is never shown the page being written.
- r15 and r16 draw the same page the same way: of 1,600 rows, only rows 36–63 —
  the clock's digits — differ between the two images, so the fix changed *when*
  a page reaches the panel, not what is drawn.
- With the fix, swiping no longer tears, and a frame grabbed after a swipe holds
  one copy of each glyph.

### Measured again on r17 (2026-12-11)

- Blanked, the panel showed `pan 0,0`; the first tap to wake panned it to
  `0,1600`: the frame after a wake goes into the next page, not into the one the
  panel comes back on.
- A swipe panned `0,0`, then `0,1600`, then `0,3200`, and a frame read out of the
  framebuffer while the list was moving held one scroll position from its top
  edge to its bottom edge.

## 37. The pages can be looked at without a phone

`cargo run --release -p skyward-preview -- out --device dandelion` draws every
page of the shell at the panel's size into `out/`, and the Build workflow does
it on every push — in Chinese and in English — uploading the pictures as the
artifact `pages`. A change to what a page says, or to how a row fits, can then
be looked at on the computer: a 720-wide panel wraps a line where a 1080-wide
one does not, and the pages go through the same drawing code the phone runs.

What the pictures are not: they are long screenshots, so the page title the app
inks over the content is left out, and the phone's own readings — memory,
storage, patch level — are the ones `ported()` in the preview gives a phone
that is not the preview's own.

## 38. What the MTP log does not say, and the 4 GiB the protocol cannot carry

The line the daemon writes for every reply gave its parameters and the reason a
transfer failed, but not the bytes of data the reply carried. `0x9801`
(GetObjectPropsSupported) answers with the list of properties an object has, so
in the log it read like an empty answer. The line now says how many bytes went
with it — `-> 0x2001 with 0 params, 212 bytes of data` — and
`a_reply_carries_data_the_log_can_count` holds the count and the dataset
together. Nothing about the answer itself changed.

The sizes MTP carries are 32 bits, so an object of 4 GiB or more cannot be named
by its size. Windows sends `0xFFFFFFFF` to mean "this big or bigger"; the daemon
keeps the real size in 64 bits, clamps the reply's field to `u32::MAX` where the
protocol has one (`dataset.rs`, `responder.rs`), and reads a transfer that runs
to a short packet as unbounded (`kernel.rs`). A partial transfer's length is a
32-bit parameter, so the count of bytes sent fits it by construction. What the
protocol does not allow is telling a computer the size of such a file.

## 39. The key service: the two faults that stood before the data partition

Two faults stood between this recovery and a decrypted data partition on
2026-12-11. One of them is mended.

**The TEE daemon could not load.** `teei_daemon` was ending with status 1 about
once a second — 1,600 restarts in the time it took to look — and running it by
hand gave the reason the log could not: `linker: CANNOT LINK EXECUTABLE
"/vendor/bin/teei_daemon": library "liblog.so" not found`. Its config named only
the vendor's directories for libraries, and `liblog` is the installed system's.
`devices/dandelion.toml` now searches `/mnt/system/system/lib64` after the
vendor's, and on the image built with that change (r18) the daemon starts and
stays up.

**The keymaster aborts instead.** With the TEE up, the keymaster the phone's own
init runs — `/vendor/bin/hw/android.hardware.keymaster@4.0-service.beanpod` — now
ends with `signal: 6 (SIGABRT)` about once a second, and run by hand it says only
`libc: Fatal signal 6 (SIGABRT), code -1 (SI_QUEUE)`. The message an abort carries
goes to logd, and this recovery never gets logd up (`logd not started, and kept
off: logd.ready is None after 5000 ms`), so the reason is lost. Until that
service registers, the decrypt page has no keymaster to ask — and §40 finds why
it did not register, and what it took to make it.

**A note on `/dev`.** On one boot the framebuffer, the input devices and the TEE
nodes were all missing: `/dev` held seven entries, and `/proc/self/mountinfo`
showed a second tmpfs mounted over it (id 40 over init's id 15), hiding
everything the first held. Unmounting the two brought back 112 entries. Nothing
here mounts `/dev` — `skyward-system-init` does, but only as a system's first
program, and it was not running — and two later boots stayed whole for the 228 s
each was watched, so what did it is not known yet. It is worth knowing: the same
mount would take the device nodes away from every program started after it.

## 40. The keymaster registers: a path its own library looks for

The abort of §39 carried its reason to logd, and this recovery has no logd. So
the reason was taken another way: a small program bound `/dev/socket/logdw`
itself — the socket every program's `liblog` writes to — and printed the frames
that arrived. The keymaster spoke:

    keymaster connect start
    km handle_=6
    cmd:48 Received 4 byte response
    hwservicemanager is not supported on the device.
    Trying to get transport of android.hardware.keymaster@4.0::IKeymasterDevice/default without hwservicemanager
    Service android.hardware.keymaster@4.0::IKeymasterDevice/default must be in VINTF manifest in order to register/get.
    Could not register service for Keymaster 4.0 (-2147483648)

The TEE answered (`cmd:48`), so §39's daemon fix holds. What failed was the
registration with the hardware service directory — and with it, everything the
decrypt page asks for.

**Why.** The phone's `libhidlbase` decides whether a device has a hardware
service directory by looking for its program at three of the recovery's own
paths: `/system/system_ext/bin/hwservicemanager`, `/system_ext/bin/...` and
`/system/bin/...` (the strings are in `/vendor/lib64/libhidlbase.so`). This
phone keeps it on `system_ext`, which a recovery mounts at `/mnt/system_ext`, so
none of the three exists and every HIDL program concludes the device runs
without a directory: it takes the passthrough road, finds no VINTF manifest
entry for an interface it would have registered with a directory, and refuses.
The directory itself was running, and had said `hwservicemanager.ready`: the
library never looked.

**The fix.** `[[service]]` in the device configuration now carries `also_at`,
the paths a program has to be found at besides its own; the recovery makes each
one a link to the program before it starts it (`services::link_where_asked`).
Dandelion names `/system/bin/hwservicemanager`. On r20 the log reads

    /mnt/system_ext/bin/hwservicemanager is also at /system/bin/hwservicemanager

and the registration is what the recovery waits for and gets: `ready with
android.hardware.keymaster@4.0::IKeymasterDevice/default` ten seconds after
boot, the same process thirty-seven minutes later, and no abort in the log.

**Decryption, end to end.** With the key service registered, 解密 opens data
(r20, 2026-12-11): the recovery mounts `/data` and the owner's own files, and
its file manager lists the phone's storage with the names it has. The evidence
is a file read rather than a screen: over MTP — served by the recovery's own
process, not by a helper — a 51,195,860-byte
`OrangeFox-R12.1_7.1-Stable-blossom.zip` came off `/sdcard` and hashed
`1A9941A9...4117A951`, the same SHA-256 as the copy that was put there.

**A caveat worth writing down.** A file of the data partition read from another
process — `adb shell`, say — still fails with `Required key not available`: the
keys are let in for the process that opened the partition, and another process
has none of them. Directory names may still read as they are for a while, out of
what the recovery has already looked up. That is not the decrypt page failing; it
is what a keyring per process means.

**logd is still off, and its whole story is known now.** The recovery's own
`logd` is 32-bit (`/system/bin/logd`, ELF class 32, ARM), while `/system/lib64`
holds the two libraries `[logd] libraries` copied there — 64-bit copies of
`libsysutils.so` and `libcap.so` — so they are neither in the folder a 32-bit
loader searches (`/system/lib`) nor of the class it takes. Its `NEEDED` list
also names `libaed.so`, a MediaTek library no partition of this phone carries
(the vendor has `libaedv.so`, another library); `logd` imports no symbol from
it, so an empty stand-in would satisfy the loader — but a recovery that ships a
stub for a vendor library is a decision, not a detail, and it is left for a
later build. Until then the reason an abort carries can be read the way this
section opened: bind `/dev/socket/logdw` yourself, and print what arrives. §41
takes that decision and makes it run.

## 41. logd runs: a folder of its own, and the frame a writer sends

§40 left logd off and named the decision it waited for: the recovery's own `logd`
names a MediaTek `libaed.so` that no partition of this phone carries, and the two
libraries `[logd] libraries` copied for it were 64-bit namesakes of 32-bit
libraries, put in `/system/lib64` where a 32-bit loader never looks.

**What made it link.** The installed system carries the 32-bit libraries the
stock recovery's `logd` was built against, in its own `/system/lib`:
`libsysutils.so`, `libcap.so`, and a `libc++.so` newer than the recovery's own.
Put beside the recovery's 32-bit libraries they would be handed to every 32-bit
program the recovery starts, `adbd` among them, and the newer C++ library would
break those for the older one's sake. So they go in a folder of their own,
`/skyward/lib32`, which only `logd` is told to search: init reads a folder's
rules in name order, so `skyward-pack` writes `system/etc/init/logd0.skyward.rc`,
which follows the stock `logd.rc` and adds `override` and
`setenv LD_LIBRARY_PATH /skyward/lib32` to the service the stock rules already
describe.

For `libaed.so` the configuration says what stands in for it:

    [logd.stand_ins]
    "libaed.so" = "/vendor/lib/libaedv.so"

`logd` imports no symbol from the library it names, so all the loader needs is
something of the right kind to open — and the vendor's later `libaedv.so` is the
phone's own library, not a stub this port invents. `[logd] folder` defaults to
`/system/lib64`, for a phone whose `logd` is 64-bit; dandelion's says
`/skyward/lib32`.

**Ready is a process, not a property.** This build's init sets no `logd.ready`
for `logd`, so the recovery's wait on that property failed even when `logd` came
up. It now looks for a process named `logd` in `/proc`, keeps the start only if
the process is still there a second later, and then sets `logd.ready` itself for
the programs that ask whether what they log goes anywhere.

**On r21 (2026-12-11),** with the image flashed and the phone booted:

    init.svc.logd=running          logd.ready=true
    /dev/socket/logd  logdr  logdw
    /skyward/lib32: libaed.so  libc++.so  libcap.so  libsysutils.so

`logd`'s own bookkeeping answered `getLogSize 0` with 262144 — its 256 KiB main
buffer — and `getLogSizeUsed 0` with 61719 bytes held. The hand-written probe
sent one frame of 53 bytes; the count became 61761, and the dump read the entry
back:

    00000000   981/  981 1796989329.235238186 4 skyward: skyward logd probe 20261211T1944

The +42 bytes are the priority byte, the eight-byte tag and the thirty-three-byte
text: the frame was taken, accounted and handed back. The same dump holds 397
entries, the oldest from boot — what the phone's programs logged while the
recovery started can now be read rather than guessed at.

**The two formats, written down, because they are not one.** A writer's frame is
eleven bytes and then the priority byte, the tag and its nul, then the text and
its nul:

    uint8  id                     which buffer (0 = main)
    uint16 tid
    uint32 seconds, uint32 nanoseconds    realtime, packed

A reader's entry is twenty-eight bytes and then the same priority/tag/text:
`len, hdr_size, pid, tid, seconds, nanoseconds, lid, uid`. Sending the reader's
header to the writer's socket gets the frame dropped without a word: its first
four bytes are read as a buffer id, and one past `LOG_ID_MAX` is refused.

Reading is two sockets of different kinds. `logdr` is a packet socket that takes
one line — `dumpAndClose lids=0` for what is held, `stream lids=0` to follow, with
` tail=`, ` start=` and ` pid=` to narrow — and answers one packet per entry. The
control socket `logd` is a stream socket that takes text (`getLogSize 0`,
`getLogSizeUsed 0`, `clear 0`) and answers once **without closing**: a client
that reads until the other end hangs up waits for ever, which is how the first
version of the probe hung. The probes are `logwrite.c` and `logread.c` in the
port's working folder.

**What is still true.** The buffer is memory. `logd` here has no file to write
to — it would need `logcatd`, which this ramdisk does not carry — so a reboot
takes the log with it, and there is no `logcat` on the phone to read it back:
the two sockets above are the whole reader. §42 gives it a file to write to.

## 42. The log survives the reboot: what logd holds, written down

§41 left `logd` running with its entries in memory, and a reboot took them.
Android's own system writes a copy to disk through a `logcatd` service this
ramdisk does not carry; the recovery now writes one itself.

**The file.** `[logs]` in the device configuration names a partition and a
folder — dandelion's says `cache` and `/cache/recovery`, where Android's own
recovery keeps its log for the same reason: cache is writable before anything
is decrypted. The recovery mounts the partition from the phone's own table,
turns what the run before left over to `last_log`, and starts a thread that
asks logd for its entries the way liblog's reader does: `dumpAndClose
lids=0,3,4` for what it holds from boot, then `stream lids=0,3,4` for what
comes after. Each entry becomes one line — time, writer, priority, tag, text —
and the file turns over to `last_log` at 4 MiB. The times are UTC, as the clock
the recovery sets from the RTC is.

**The write socket was root's alone.** `logd` came up on r21, and the phone's
own programs were still missing from its buffers: the stock `logd.rc` gives
`logdw` mode 0222 to the `logd` account, which this recovery's init cannot
resolve, so it made the three sockets `0700 root:root` — and a program running
as `system` could not write to any of them at all. What the phone's programs
logged was lost before logd ever heard it. The recovery now sets on the sockets
the modes the stock rules ask for: `logdw` 0222, `logdr` and `logd` 0666.

**On r23 (2026-12-11):**

    /dev/block/mmcblk0p40 on /cache type ext4 (rw,...)
    s-w--w--w- /dev/socket/logdw     srw-rw-rw- /dev/socket/logdr  logd

- The first boot's file held the boot itself: auditd, init, charger and the
  recovery's own lines, 296 of them.
- A program dropped to uid 1000 wrote `skyward-as: from a system account
  20261211T2012`, and the line was in the file a second later: the phone's
  programs can log now, not only root's.
- The keymaster's own threads are in it too — `[mTEE]: UUID=…` from pid 362.
- A reboot turned that run into `last_log` — 58,133 bytes, the uid-1000 line
  still in it — and started a fresh `log` with the new boot's entries (49,385
  bytes, 24 of them from `hwservicemanager`): the log survives the reboot.

**What it does not do.** The event and statistics buffers hold binary records
and are left out. SELinux still decides who may write in an enforcing build;
this recovery runs permissive. The kernel's own log is not logd's: §43 reads
it from the ring buffer and puts it in the same file.

## 43. The kernel's own log goes in the file too

§42 kept what `logd` held, and that turned out to be the user-space half. On
this phone logd's kernel buffer reads empty: logd collects kernel records only
when `ro.logd.kernel` is true, it is false here, and a read-only property set
before this recovery runs is not something the recovery can turn on. So the
boot's drivers — the half that says why a touch panel or a charger did not come
up — were not in the file.

**Read the ring, not the buffer.** `/dev/kmsg` is the kernel's own ring, and a
fresh reader gets what the ring still holds from the boot's first line. That is
better than switching logd's collector on would be: logd starts minutes into
the boot and would begin there, and every driver that came up before it would
be missing. The recovery opens `/dev/kmsg` without blocking, reads until there
is nothing more to read, keeps the last 1 MiB of it, and writes those lines
before the logd follower starts — so a file opens with the kernel's first words.
Then it clears the non-blocking flag on the same descriptor and follows: the
ring is behind the reader, and a read waits for the next record.

**The time.** A record names the microseconds since the phone started, and the
file is written in the clock the recovery sets from the RTC. Where the two meet
is the moment the phone started: `CLOCK_REALTIME` minus `CLOCK_BOOTTIME`, taken
once. The milliseconds in a kernel line are a thousand of those microseconds,
not the microseconds themselves — the first cut of this got that wrong and
every kernel line read `.000`.

**The line.** The same row as logcat's: the time, the writer, the letter, the
tag and the text. The kernel does not say which process a record is about, so
the writer's columns are zero and the tag is `kernel`; the letter comes from the
kernel's own level, its emergencies and criticals being `F`, its errors `E`, its
warnings `W`, its notices `I` and its debug lines `D`.

**Two writers, one file.** The kernel reader and the logd follower are two
threads and write the same file: each takes the count and the file under a
mutex, so a line is never cut in two, and the 4 MiB turnover is the same for
both.

**On r25 (2026-12-11):**

- The file opened with the kernel's own first line —
  `Booting Linux on physical CPU 0x0000000000 [0x410fd034]` and the
  `Linux version 4.19.127-perf-gbb0f387b2ec1 … #1 SMP PREEMPT Tue Apr 11
  13:22:31 CST 2023` line — and ran through the ISP probe, the PPM tables and
  the battery readings to the logd lines at the end.
- 6,101 lines, 5,819 of them kernel's; 6,723 kernel lines in the file carry a
  millisecond that is not `.000`.
- The last lines were still the user-space ones (`sh`, `wc` audit lines from
  logd): the two halves are in one file, as intended.

**What it does not do.** A record longer than the 8 KiB read is split by the
kernel and its continuation carries an empty text, which is dropped rather than
mangled into a line of its own; no MTK line on this phone comes close. The ring
keeps only its last part, so a boot that logs very early and then runs long can
lose its first driver lines before the recovery starts reading.

## 44. What a phone without slots is not offered

The recovery is one program for several phones, and some of what it can do only
means something on a phone with A/B slots: an update that merges into the other
slot, the snapshot left behind while it does, a second system installed beside
the first, a slot to start from next time. On this phone (`ab = false` in its
configuration, and its own properties report no slot) they are not drawn at all
rather than drawn and left empty:

- **Advanced** loses its System update row, which here could only ever have
  said there was nothing. What is left is the file manager, the terminal, the
  SELinux labels, the filesystems and the log export.
- **The home card** loses the update-notice and second-system rows, and the
  install page loses its update notice. The slot line above the reboot page's
  list was already drawn only where the phone reports a slot.
- **The search index** goes with them: typing the word for update, or for dual
  boot, finds no page the phone cannot open.

The test is the phone's own report of itself — `DeviceInfo.slot`, which a
phone without slots leaves empty — so a phone with slots keeps every one of
those rows, and a phone without them is spared the ones that would do nothing.

**On r26 (2026-12-11):** the Advanced page drew 文件管理, 终端, 修复 SELinux
上下文, 文件系统 and 导出日志, and no System update row; the home page and the
install page were unchanged, having had none of the rows to lose.

## 45. One image serves the blossom family

The Redmi 9A is not on its own. The same board and the same dynamic partition
layout carry several renamed siblings, and Lineage/crDroid and OrangeFox build
them out of one tree:

- crDroid's package asserts `dandelion`, `angelica`, `angelican`, `angelicain`,
  `cattail` and the family's own name, `blossom`;
- OrangeFox's `FOX_TARGET_DEVICES` lists exactly those and ships **one**
  `recovery.img`.

So dandelion's configuration names the family, and the image is offered as one
image for its members:

```toml
[device]
codename = "dandelion"
family = ["dandelion", "angelica", "angelican", "angelicain", "cattail"]
```

The name is not read from what the image was built on but from what the phone
says: this platform writes `androidboot.hwname=<codename>` on the kernel
command line. At boot `/proc/cmdline` is read, and

- a name equal to the configured `codename` changes nothing (the log says
  `the phone says it is a dandelion`);
- a name the `family` holds is taken: the identity properties
  (`ro.skyward.port` and the rest), the log's opening line and the terminal's
  prompt all name that phone, and the card stops showing the build's model,
  because "Redmi 9A" belongs to another member (the log says `the phone is a
  dandelion, one of the family blossom serves`);
- any other name is logged and the image goes on as the configured phone rather
  than refusing to start.

**Measured on r27 and r28.** With the shipped configuration the log reads
`the phone says it is a dandelion` and the recovery behaves as r26 did. A
temporary configuration calling itself `blossom`, with the same family, was
packed and flashed: the log read `the phone is a dandelion, one of the family
blossom serves`, `ro.skyward.port` was `dandelion`, and the home card turned
from "Blossom family" to "dandelion".

**Not verified.** The other four members are not here, and neither are their
stock recovery images: what is written above is that one image *names* them,
not that it has been seen running on their hardware. The kernel, init, adbd and
SELinux policy are still dandelion's stock Android 11 recovery, so whether it
starts there is a question of hardware, and one upstream OrangeFox image
covering the whole family is evidence that the family is close enough. To
settle it, each member's own stock image can be packed with this same
configuration.

## 46. Super's size, changed from Advanced

When super was made longer at the partition table's level and its own liblp
metadata still records the old room, a ROM that needs it fails with `Not
enough free space to expand partition`. That used to take a toolkit on a
computer and two flashable zips; it is now one page, **Advanced → Super**.

The page shows the **real size** and the **recorded size** (with a note when
they differ) and lists what can be done:

- **Record the real size** rewrites `block_device.size` and the two SHA-256
  sums in every metadata copy — slot 0 and 1, primary and backup — and reads
  each back. Nothing is erased.
- **Resize to 10, 20, 24 or 32 GiB** rewrites the partition table: super
  grows, `vbmeta`'s contents move, `cache` and `userdata` follow it, and the
  first megabyte of each is erased. The new size is then written into the
  metadata.

Before writing anything it checks the names and that the partitions are laid
back to back, refuses a size below the room the metadata records or one that
would leave userdata under 8 GiB, and keeps the old table in
`/cache/recovery/skyward-table-<time>.bin`. The kernel reads a changed table
only at the next boot, so the page says to restart into recovery. The logic is
pure bytes in `crates/skyward-super`, with ten tests on the computer.

**Measured on r29–r31.** This phone's table had super at 20 GiB while its
metadata recorded 6,476,005,376 bytes (6176 MiB). Recording the real size made
all four copies read 21,474,836,480; 10 GiB was refused with the reason; 24 GiB
was applied — super 50,331,648 sectors, vbmeta, cache and userdata moved on,
userdata 90.54 GiB ending at otp, and all four metadata copies 25,769,803,776 —
and after the restart the kernel read `/sys/class/block/mmcblk0p38/size =
50331648` and the recovery came up. Resizing erases cache and userdata: this
phone's data is gone and needs the ROM flashed again.

## 47. The factory size the phone came with is the build's to say

§46's page resized super to one of four fixed sizes. The size then moved to a
slider, and this round replaces it with a number in either of the units the
phone counts in. It also adds the factory layout the code knew and the page
could not offer: super back to the 4.5 GiB the phone shipped with.

**Two rows, one size.** Under a heading of its own, **Size adjustment**, super's
size is two rows: one in gigabytes, written to two decimals with 0.01 GB as
its smallest step; one in megabytes, the unit the partition table counts in,
written whole. Tapping either row opens the keyboard in that row's unit, with
the unit drawn at the far end of the box; the number typed is turned into
whole mebibytes, and both rows write the same size when the page comes back.
The slider, its icon and its key hint are gone. The two sizes at the top, the
room super has and the room its metadata records, now read in gigabytes to
two decimals as well. What each choice does is written under the confirm
track, at the bottom of the page.

**The factory table, put back.** **Restore the stock sizes** writes the table
back to the factory layout: super back to 4.5 GiB, vbmeta's contents at the
factory address, cache and userdata back where the scatter puts them, the
first megabyte of each erased, and super's metadata repointed to the same
room in the same pass. Unlike a resize it may go below the room the metadata
records, since that metadata is written in the same pass and nothing is left
recorded past the end of the partition.

**Where 4.5 GiB comes from.** Two independent figures agree. The stock
package's `super.img` is a sparse image whose header counts
`total_blks = 1,179,648` blocks of 4 KiB — 4,831,838,208 bytes — and the
scatter file gives `super` `partition_size = 0x120000000` and starts `vbmeta`
at `0x17d000000`, which is super's own start (`0x5d000000`, 3,047,424
sectors) plus exactly that room, 6,392,119,296 bytes.

**Put back the table it replaced.** It no longer goes through the arithmetic a
resize uses, which refuses a room below what the metadata records: it writes
the table itself, its vbmeta, and the room the metadata recorded when the
table was made, so a table of any capacity can be put back. Nothing is erased,
and cache and userdata stay as the resize left them. It checks first that the
table on the phone is the one the kept layout produced, since a table from
another layout would move partitions onto each other.

**The figure is the build's to give.** The 4,831,838,208 bytes are no longer
only a constant in the code: `devices/dandelion.toml` gives
`[super] stock = 4831838208`, `main.rs` hands it to `skyward-super` at startup
through `set_stock()`, and the page and the restore ask `stock()`. The
constant remains as the figure for a build whose configuration says nothing.
The reason is the storage size: the phone maker lays the partitions out again
for the 64 GB and 32 GB builds, so the room this recovery was measured with is
only certainly the factory's on the 128 GB build. The configuration is checked
when it is read: the room must be at least 512 MiB and a multiple of 4096.

**Measured on r32 (2026-12-11).** The page wrote the size in both units — the
gigabyte row read `24.00 GB`, and a number typed in either row filled the
other. **Restore the stock sizes** was then run: the table went back to the
scatter's addresses, and after a reboot the kernel read super as 9,437,184
sectors and put vbmeta, cache and userdata at 12,484,608, 12,500,992 and
13,385,728 — the factory scatter's own figures.

**When the metadata is gone.** A super whose metadata area has been zeroed has
no geometry table to read, and the mount says so: `both geometry copies are
damaged; primary: bad magic 0x0`. The page cannot help there: it has no table
to read. Writing back a 2 MiB head sample of the factory super, the 4.5 GiB
one, gives the partition its geometry table again. The ROM's own installer
then wrote the room it needed into the metadata — 6 GiB, which `lpdump` read
as `Size: 6442450944 bytes`.

**Nothing that erases runs from the table the recovery carries.** A phone
whose super holds nothing keeps no `/vendor`, and the table a phone keeps is a
file of that partition: the recovery then reads the one it was built with.
Erasing, the factory reset and the format-data path all stop there and say
which table is in use, since a line of the configuration is no promise of
which partition is which. Measured on r34 (2026-12-12) with super's metadata
zeroed: the wipe page's slide left the page as it was and showed the note
`手机自己的分区表读不到，正在使用 recovery 自带的表；清除与格式化已停用`.

**Whether the phone's own table is in reach is read each time.** The first
build to carry that guard asked a flag that only a table read sets, so a boot
that had read no table answered "the phone's own" and the guard let the work
through: on the phone the factory reset started and unmounted data and cache
before it stopped on a data partition it could not open. r34 reads the table
at the moment of the action instead, and a read that falls back answers that
the recovery's own table is in use. Nothing that erases had written: the data
partition still held its f2fs superblock, and cache still held its files.

## 48. The recovery runs the kernel the system runs

A recovery image carries its own kernel, and the phone boots that one when it
enters recovery: the kernel in the recovery partition, not the one the
installed system runs from its boot partition. The stock recovery a build
starts from holds the kernel of the build it came with, so a phone that has
taken a system update runs a newer kernel than its stock recovery's.

**What the older kernel cannot do.** It installs the same keys and reads back
the files it wrote itself, but the data the installed system wrote stays
closed: `/data/misc/vold/user_keys/de/0/version` reads `1` on the system and a
single wrong byte (`b7`) under the stock recovery kernel, the users' files
cannot be opened, and the page ends at `未能打开 data 分区`. Measured on
dandelion on 2026-12-12: stock recovery kernel `4.19.127-perf`, installed
system `4.19.325-cip137-st21-Nadeko`. Both have fscrypt; the newer one is the
only one that names the keys the way the newer system's vold did.

**The kernel is named at build time.** `skyward-pack recovery` takes an
optional `--kernel <image>`: the kernel of that image replaces the stock
recovery's own, and the rest of the image is built as before. The image to
give is the one the phone holds in its boot partition, the stock `boot.img`
or the one a system update installed (the same image a boot patch such as
Magisk starts from).

    skyward-pack recovery --stock recovery.img --kernel boot.img ...

**Measured on r36 (2026-12-12).** Built with the installed system's boot
image, `uname -a` inside the recovery read `4.19.325-cip137-st21-Nadeko` - the
system's own kernel - and the decrypt page opened the data partition: the
device, DE and CE keys were installed, the log said
`/dev/block/platform/bootdevice/by-name/userdata holds f2fs at /data` and
`the users whose own files are still closed: []`, `/data/system/users/`
listed `0` and `0.xml`, and `de/0/version` read `1`.

**Rebuild it when the system's kernel changes.** A recovery carries the kernel
it was built with: a phone given another system, with another kernel, is given
a recovery built from that system's boot image.

## 49. Upstream 0.6.0, and what this port kept through it

The port started from upstream 0.5.2 (`f1a8297`). Upstream has since released
**0.6.0**, 26 commits bringing text editing (undo, a selection, find and
replace, line numbers, new files, asking before leaving unsaved work), the file
manager's multi-select and new folders, backups with a name and a note, the adb
switch in the settings (with sideload, file transfer and fastboot working
either way), log export (logcat, the last start's kernel records, the phone's
details), resumable updates, the WLAN memory and network time, a brightness
curve that follows what the eye reads, and the charge an install needs.

**The merge.** 103 files changed, 12 of them conflicted in 17 hunks, all where
this port had changed the same ground upstream rebuilt. Each was resolved with
upstream's version as the base and the port's work put back:

- the super page, now drawn with upstream's `Line`-carrying text fields rather
  than `String` ones, so typing, the cursor and the keyboard work as they do
  everywhere else;
- the guard that refuses erasing from the recovery's own table, the mount
  without an fsck program, and the data page for a partition with no
  filesystem;
- `--kernel`, the recovery built on the installed system's kernel (§48);
- the A-only slot fallback in backup and restore: upstream now requires an A/B
  phone there, this phone has one slot;
- Keymaster 4.0 HIDL beside upstream's KeyMint: this phone's key service is the
  older kind, so `KeyMint::open` keeps taking the hardware driver;
- the MediaTek `mtp.gs0` path in `mtp.rc`, kept beside the functionfs one the
  new adb switch writes;
- the README, which for this repository is the port's own document.

**Presenting the pages changed underfoot.** Upstream draws through DRM atomic
commits now (`KmsSurface`), not the legacy framebuffer. The display is the
same; a screenshot read out of `/dev/graphics/fb0` is not: it holds what an
earlier boot left there, so the page, not the file, is the truth.

**Licence.** Upstream relicensed to **AGPL-3.0-or-later** (commit `891ab61`),
so the port is under it too: `Cargo.toml` gives `AGPL-3.0-or-later`, `LICENSE`
is the AGPL, and a release points at its source.

**Measured on the r39 image (2026-12-12; byte for byte the r38 build).** The merged build boots on the installed
system's kernel and its pages draw. This phone's display driver takes no
atomic modesetting - `enable atomic modesetting: Invalid argument` stopped the
first build (r37) - so `Display::open` falls back to the framebuffer backend
upstream keeps beside the KMS one. With that, the home page drew, the decrypt
page opened data (`the users whose own files are still closed: []`), and the
About page reads `Skyward 0.6.0` on `4.19.325-cip137-st21-Nadeko`.

**Settings on this phone.** 0.6.0 keeps the settings and the WLAN networks on
`/metadata`. Read early in a boot, before the phone's own table is mounted,
`settings.rs` mounts `by-name/metadata` itself; this phone's `metadata`
partition (`mmcblk0p14`, 32 MiB) was empty, so that read failed and the home
page said the settings could not be read. Formatted once as ext4
(`mkfs.ext4 -F -m 0 -L metadata`), the early read works, and the files end up
on the `/metadata` the recovery mounts from the phone's own table - here
`md_udc` (`mmcblk0p13`), which is the partition that system uses. The settings
then survive restarts (`/metadata/skyward/settings.json`, `networks.json`).

## 50. Bliss 13 (Android 13): the services, the keys, and a user without a credential

The same recovery image was then built for a phone whose installed system is Bliss 13 (the blossom build of 2024-06-17) instead of aospa 17. Its kernel is the older `4.19.127-perf-g7288046673d5`. The system's own kernel is the one a build must use (§48): with the aospa 17 kernel the device and DE keys installed and carried the right names, yet every file the system had written read back scrambled (`de/0/version` was `0x91` instead of `1`). Built from the Bliss boot image's kernel (`skyward-pack recovery --kernel bliss-boot.img`), the same keys decrypt.

**Where an older system keeps its services.**

- Bliss keeps `hwservicemanager` in the system image (`/mnt/system/system/bin/hwservicemanager`, which its scripts call `/system/bin/hwservicemanager`) rather than on system_ext as aospa 17 does. `[[service]]` now takes `elsewhere = [...]`: the first of the places that holds a file is the program started (`Service::located`), while the path given is still named in errors.
- The system image is mounted at /mnt/system as a tree where the `system/` directory is what the system calls /system; `keys::read` reads it after the other partitions so the scripts there name the services.
- Bliss's linker takes a system program's libraries from `.../lib64/bootstrap` first, and its libraries are links through `/apex/<name>`. Directory bundles (`com.android.runtime` is a directory, not an .apex file) are linked under /apex so those links resolve.
- Android 13 writes a `stretching` file beside a key: `nopassword` where the key service alone keeps it, `none` where a secret keeps it unstretched. Both are read now.

**A user who set no credential has no synthetic password on Android 13.** On this Bliss install `dumpsys lock_settings` reads `User 0 … CredentialType: None` and `/data/system_de/0/spblob` does not exist. vold stores that user's CE key in `/data/misc/vold/user_keys/ce/0/current` the way it stores the DE key: `stretching` is `nopassword`, a keymaster blob is present, and `retrieveKey` unwraps it with the key service alone (`usesKeystore()` is true for an empty secret and `stretchSecret` makes the stretched secret empty). Skyward had assumed a protector (blob and synthetic password) for every user without a lock. Now, before looking for a protector, `open_without_credential` looks at the user's CE key directories (vold's names: those beginning with c, newest first). A key whose `stretching` is `nopassword` and that has a keymaster blob is unwrapped with the hardware (`StoredKey::unwrap(Unwrap::Hardware)`), wrapped again for this boot where the mode asks it, and installed. A key kept behind a credential falls through to the synthetic-password path as before.

**Measured on r47 (2026-12-19).** `skyward data` prints `every user's own files can be read`; the decrypt page says 「data 分区已解密」 and the kernel log reads `the users whose own files are still closed: []`. File manager lists /data in plain text (`adb`, `anr`, `apex`, `app`, …). The earlier path is unchanged: on aospa 17 and crDroid 16 the keys have no stretching file, so `without_password()` is false and the protector path is taken.

## 51. One package for every kernel: the image is chosen while flashing

A recovery runs the kernel inside its own image, and on this phone the fscrypt
of that kernel decides whether the data of the installed system opens (§48,
§50). 4.19.127-perf (the original system, Bliss 13) and the newer 4.19.325
(aospa 17, crDroid 16) open their own system's data and not the other's. One
kernel cannot serve both, and neither phone kernel is built with KEXEC.

What one flashable archive can do instead is carry one image per kernel and
choose while it is flashed. `tools/universal/make_kit.py` packs it out of the
images already built:

    python3 tools/universal/make_kit.py --out skyward-dandelion-universal-flashable.zip \
        --image skyward-dandelion-recovery-r47.img \
        --image skyward-dandelion-recovery-r39.img

The script reads the Linux banner from each image's own compressed kernel and
names the image after it. The archive gets `images/kernels.txt` listing
`kernel image` on each line, the images themselves, and the update-binary in
`tools/universal/update-binary`.

That update-binary reads the installed system's kernel from its boot
partition: `dd if=/dev/block/by-name/boot bs=2048 skip=1 | gunzip -dc |
strings | grep '^Linux version ' | grep -v '%s' | head -n 1`, and takes the
word after `Linux version`. (Newer kernels also carry the format string
`Linux version %s`; that line is skipped.) From `images/kernels.txt` it takes
the image named for that kernel, unpacks just that image, writes it to the
recovery partition and reads back the size. A kernel no image is named for is
refused and nothing is written. The choice is made from the boot partition,
not from the running recovery's own kernel.

Measured on the phone (2026-12-19): in r47 with Bliss 13 installed (boot
partition banner `4.19.127-perf-g7288046673d5`), the universal update-binary
took the r47 image; the recovery partition read back SHA-256
`71c24f40f7fe5d22ff0d94253a99625ef181b223715afc4e6753d4337a455c42`, r47's
own. With the boot read from `boot-stock-aospa17.img`'s
`4.19.325-cip137-st21-Nadeko`, it took the r39 image; the partition read back
`effba0aa3f373dc4dd5bf122db8e5f5d935aa77d12d7ce794f9b60926ac07ca0`, r39's
own. The normal path again put r47 back.

The archive is `skyward-dandelion-universal-flashable.zip` (89,670,853 bytes,
SHA-256 `455ff19cc0168391725a2950b86efe7dc34a6864b7710e3bc23717c17da955b2`):
r47 (built on `4.19.127-perf-g7288046673d5`, the image of r13) and r39 (built
on `4.19.325-cip137-st21-Nadeko`, the image of r12). A system needs the
kernel it was verified with; for a kernel not in `images/kernels.txt`, build
an image with `skyward-pack recovery --kernel <boot.img>` (§48) and pack the
kit again.

## 52. Upstream 0.6.1: a factory reset that can keep storage or backups

Upstream 0.6.1 is three commits on top of the 0.6.0 this tree already followed:
`ea3d5c7` rebuilds wiping; `fdabdfe` names the release; `99785c2` adds the
GitHub issue forms and pull-request template.

**What is new.** The factory reset page can now keep the owner's internal
storage whole, or keep only the folder Skyward keeps backups in, leaving the
screen lock as it is; it can keep the second system as well. Before anything
is erased, the page measures the data partition and shows what each part takes
and what holds a reset back (an update the system has yet to finish). A reset
the system asked for (misc message `--wipe_data`, or a keeping reset with
`--reset_keeping=storage|backups` and `--keep_systems`) goes through the same
page and carries on to a start when done. The reading of a system whose keys
live in the second key service (`keystore2`) grew as well, beside the older
one this phone uses.

**How the merge went.** Six files conflicted. README.md and README.zh-CN.md
stay the port's own. In `skyward-sys/src/bcb.rs` upstream added `Keeps` (what a
keeping reset leaves: all storage or only the backups) and `reset(...)`; both
are kept, together with the port's note that this phone's misc is `para` in
MediaTek builds. `skyward-ui/src/app/mod.rs` keeps both new `Effect` variants:
upstream's `MeasureWipe` and the port's `FormatData`. `pages.rs` and `ui.rs`
import the union of both sides' names.

In `skyward/src/ui.rs` the port's guard (`own_table`) now wraps upstream's
`Effect::FactoryReset { keep, systems }` as it wraps `Wipe`: a reset or wipe
while the recovery is working from its own fallback partition table is refused
with the message the port shows. `FormatData` keeps its guard. `MeasureWipe` is
read-only and runs unrestricted. The old `reset_asked` is gone; upstream's
`reset(keep, systems, now)` (which handles keeping resets and the request in
misc) takes its place. `Cargo.lock` needed one entry of its own: the fork-only
`skyward-super` crate is now 0.6.1 like the rest of the workspace.

`cargo ndk --platform 30 clippy --locked --workspace --all-targets -- -D
warnings` passes. The images since built from it, r48 and r49, and the r15 kit are measured in
§53.

## 53. r48, r49 and the r15 kit (measured 2026-12-19)

The first images built from the 0.6.1 tree: r48 on the Bliss 13 kernel
(`4.19.127-perf-g7288046673d5`, SHA-256 `4d39e59f…d551`) and r49 on the
aospa 17 kernel (`4.19.325-cip137-st21-Nadeko`, SHA-256 `17486264…2908`).
Both started on the phone: the log reads `dandelion 0.6.1 by Simlalsy
recovery up`, and the home page drew on each.

On r48 with Bliss 13 installed, tapping 解密 opened data: the page read
`data 分区已解密`, the log `the users whose own files are still closed: []`.
The rebuilt 清除数据 page drew too (恢复出厂设置 with its subtitle that internal
storage can be kept, then the measured parts: 内部存储 44.1MB, 系统缓存 1.7MB,
应用数据, …). The reset itself was not carried out.

The r15 universal kit carries r48 and r49. In the r48 recovery, its
update-binary read the phone's own boot partition (`4.19.127…`) and chose r48;
the partition read back `4d39e59f…d551`. Reading the aospa 17 boot image as the
source, it chose r49 and the partition read back `17486264…2908`; rebooting then
started r49 (`uname -r` 4.19.325…, `dandelion 0.6.1`). The phone was flashed
back to r48 and left on Bliss 13.

Sizes and SHA-256: universal zip 89,739,335 bytes `2554398e…314d`; r48
flashable 45,708,325 `6a8c6de5…3fb6`; r49 flashable 44,031,947 `4b0ccc39…5c9e`.
