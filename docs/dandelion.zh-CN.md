# Skyward 适配 Redmi 9A (dandelion) — 进度与续作指南

[English](dandelion.md) | **简体中文**


Skyward 面向 **Redmi 9A / 9A Sport（dandelion，MediaTek MT6765，A-only，720x1600）** 构建，目标平台是 blossom 的 crDroid 16（Android 16）社区构建。

本文档是本次移植的工程记录：Skyward 对一台手机作了哪些假设、这台设备实际如何表现、对代码树做的每一处改动，以及哪些已在实机上验证通过。

从 https://github.com/kirklin/skyward 分叉（GPL-3.0）。所有改动都沿用同一许可证。

> 状态：**移植完成，功能逐项实机验证通过，解密也在其中**。显示（fbdev 后端）、触摸（含触摸唤醒）、TEE/keymaster/gatekeeper（TWRP Android 11 库集 + 真实 linker64）、super 挂载、`/metadata`（`md_udc`）、BCB（`misc→para`）、备份/恢复、卡刷、格式化、中文 UI 全部在 Redmi 9A 上跑通。解密方面：查明了 `keymaster_key_blob` 的 `pKMblob` 只是 keystore2 `km_compat` 打的 8 字节标记（不是容器），代码已按「剥掉标记 + 带标记兜底」实现，重新加密过的 `/data` 随后做到，整条链路已在实机上打通（§23、§24）。2026-12-11 之后构建的镜像里 keymaster 起不来（§39），所以那次验证属于 r15；要在这之后的新镜像上解密，得先把这个服务重新弄好。
> 目标范围：**B 完整移植含解密**。本文档保留全部已查明的技术事实，续作时无需重新调研。

## 1. 已达成（可启动 + root adb）

- **构建环境就绪**：Rust 1.100.0（default + aarch64-linux-android + clippy）、cargo-ndk v4.1.2、NDK r29 解压于 `work/ndk\android-ndk-r29`。
  - 设 `$env:ANDROID_NDK_HOME='work/ndk\android-ndk-r29'`（及 ANDROID_NDK_ROOT）。
  - lz4.exe v1.7.5 在 `ADB\lz4.exe`（支持 -l legacy；gzip 路径不需要它）。
- **recovery 镜像已生成并验证**：`work/skyward-dandelion-recovery.img`（64MB，v2，gzip ramdisk 31.7MB/解压53MB，921条目，SHA1哈希正确，AVB footer）。
- **实机验证**：刷入后 recovery **成功启动，adb 以 root 枚举**（`uid=0 context=u:r:su:s0`），日志确认 `dandelion 0.5.2 recovery up ... asking for Menu`。
- **A-only 适配完成**（代码已改，见 §4）。

## 2. 关键发现（决定续作方向）

### 2.1 显示是 mtkfb 帧缓冲，不是 DRM/KMS（最大障碍）
- dandelion 内核 **4.19.127-perf（MT6762G）** 显示走 **MediaTek mtkfb framebuffer**（dmesg: `disp_probe`/`mtkfb_probe`/`disphal_allocate_fb`），节点 `/dev/graphics/fb0`(29,0)。
- `/dev/dri/card0`(226,0) 是 **PowerVR GPU**（dmesg: `[drm] Initialized pvr ... for 13000000.mfg_doma`），**无 KMS 显示资源**（无 CRTC/connector/panel）。
- skyward-ui 仅支持 DRM/KMS atomic（`KmsSurface`）。**需自写 fbdev 显示后端**。
- 好消息：`skyward-ui/src/surface.rs:7` 有干净的 `pub trait Surface { fn size; fn present(&Canvas); fn settle; }`，Canvas.data 是 RGBA8888。但 `skyward/src/ui.rs:1141` 的 `Pages.surface: KmsSurface` 还用了固有方法 `rest/turn_off/is_on/is_off/speed_up/describe`（电源管理）。续作需：写 `FbSurface`（FBIOGET_VSCREENINFO=0x4600/FBIOGET_FSCREENINFO=0x4602/FBIOPAN_DISPLAY=0x4606/FBIOBLANK=0x4611/FBIO_WAITFORVSYNC=0x4620，mmap fb0，RGBA→fb像素格式），并用枚举包装 Kms/Fb 供 ui.rs 运行时选择（无DRM面板时回退fbdev）。
- DRM 探测有延迟：card0 节点在 recovery 启动后约30s才出现。已在 `ui.rs:1262` 前加 `skyward_sys::wait_file("/dev/dri/card0", 30s)`（对fbdev路径无用，但保留）。

### 2.2 解密：crDroid16 用 FBE v1 + Keymaster4.0 HIDL（非KeyMint）
实机(su)与ROM解剖确认：
- **FBE v1**：fstab `/data` f2fs `fileencryption=aes-256-xts`（无`:v2`），**无 metadata_encryption**，`inlinecrypt` 但**无 wrappedkey_v0**（非inline硬件包裹，不需 convertStorageKeyToEphemeral）。
- **kernel 4.19 无 fscrypt v2 ioctl**（`FS_IOC_ADD_ENCRYPTION_KEY` 0xc0506617 不存在）。需 **v1 加钥**：keyring `add_key("logon","fscrypt:<hex descriptor>",raw)` syscall。`fscrypt.rs::unlocked()` 已能识别v1策略（GET_POLICY 0xc0096616，policy[8]版本，v1描述符policy[12..20]）。
- **Keymaster@4.0 HIDL beanpod**（`vendor.keymaster-4-0-beanpod`，class early_hal，user system，group system drmrpc），**无 KeyMint AIDL、无 Weaver**。Gatekeeper@1.0 HIDL（`vendor.gatekeeper-1-0`）。
- **keymaster@4.0 事务码**（IKeymasterOperation@4.0 不存在，begin/update/finish/abort 都在 IKeymasterDevice，**uint64 OperationHandle**）：getHardwareInfo=1, getKeyCharacteristics=9, upgradeKey=12, **begin=16, update=17, finish=18, abort=19**。
  - begin(KeyPurpose i32, vec<u8> keyBlob, vec<KeyParameter> inParams, HardwareAuthToken)→(ErrorCode i32, vec<KeyParameter> outParams, OperationHandle u64)
  - update(u64, vec<KeyParameter>, vec<u8> input, HardwareAuthToken, VerificationToken)→(ErrorCode, u32 inputConsumed, vec<KeyParameter>, vec<u8> output)
  - finish(u64, vec<KeyParameter>, vec<u8> input, vec<u8> signature, HardwareAuthToken, VerificationToken)→(ErrorCode, vec<KeyParameter>, vec<u8> output)
  - HardwareAuthToken HIDL struct: u64 challenge,userId,authenticatorId; u32 authenticatorType; u64 timestamp; vec<u8> mac。KeyParameter=struct{Tag i32, KeyParameterValue union(u32判别+arm)}。
  - .hal 存 `work/IKeymasterDevice-4.0.hal`。
- **密钥目录实证**（无 stretching → keystore.rs 不会拒绝）：
  - CE `/data/misc/vold/user_keys/ce/0/current/` = encrypted_key(92)+version(1) **仅2文件 → 软件包裹 Unwrap::Secret**。
  - DE `/data/misc/vold/user_keys/de/0/` = encrypted_key(92)+keymaster_key_blob(424)+secdiscardable(16384)+version → **硬件包裹 Unwrap::Hardware(keymaster GCM)**。
  - spblob `/data/system_de/0/spblob/` = `69c7a3fb14123cab.spblob`(186)+`.secdis`(16384)（**无.weaver → Secdiscardable+Gatekeeper**），`0000000000000000.e0`(60)+`.p1`(32)，无.pwd。
- **keystore2** `/data/misc/keystore/persistent.sqlite`（已拉到 `work/persistent.sqlite`）：keyentry(alias **BLOB**,namespace...)+blobentry(subcomponent_type,keyentryid,blob)。`synthetic_password_69c7a3fb14123cab` 在 namespace 103。**keystore2.rs 查询须把 alias 绑成字节/CAST(?1 AS BLOB)**（现绑字符串不匹配BLOB列）。
- **scrypt 已实现**（user.rs，RFC7914）。合成密码全套已实现（protector_secret/open_inner/file_secret/secret_gatekeeper_password）。Gatekeeper HIDL 后端已存在（gatekeeper.rs，可作 Keymaster HIDL 模板）。
- **续作解密需**：① 写 Keymaster4.0 HIDL 后端（仿 keymint.rs 的 gcm_decrypt，用 hidl.rs；hidl.rs 无通用 struct/vec-of-struct/union 写器，需扩展或手工构造 KeyParameter buffer）；② fscrypt v1 加钥；③ keystore2 alias BLOB 修正；④ 让 recovery 启动 keymaster/gatekeeper early_hal 服务（查 skyward-programs/secure.rs、skyward/src/secure.rs、keys.rs 的服务发现）。

### 2.3 super/metadata A-only 挂载待修
- recovery 日志：`partitions not mounted: /dev/block/by-name/metadata holds none of erofs/ext4/f2fs`。`mount_partitions`(skyward-vab/partitions.rs:114) 先挂 /metadata 失败即返回 Err，导致 super 未映射。
- dandelion super 存在(mmcblk0p38)，A-only 动态分区(system/vendor/product/odm/system_ext)。/metadata 可能未格式化。续作：让 /metadata 挂载失败时容错继续映射 super（A-only 无 OTA 快照）。
- 分区布局：group main 6977231872；system2159132672/vendor620290048/product708890624/odm1515520/system_ext720142336。misc→**para**分区（by-name/misc 不存在）。by-name前缀 `/dev/block/platform/bootdevice/by-name/`。

## 3. 已解决的关键坑（务必保留）

1. **静态链接（最关键）**：官方 skyward 是 64位动态链接(PT_INTERP=/system/bin/linker64)，但 dandelion 原厂 recovery ramdisk **只有32位 linker（system/bin/linker + system/lib，无 linker64/lib64）**，原厂 recovery 二进制是**静态**的。动态 skyward → init `cannot execv('/system/bin/recovery'): No such file or directory` → 重启循环。**解法：静态编译 skyward**（`-C target-feature=+crt-static`），无需解释器。
2. **bootimg v2**：skyward-bootimg 原仅支持 v3/v4。已扩展支持 v0/v1/v2（abootimg-oxide 0.5.2 原生支持，用 HeaderV0::full_write）。
3. **gzip ramdisk**：原厂 ramdisk 是 gzip（非lz4），kernel **仅 CONFIG_RD_GZIP=y**（RD_LZ4 未设）。已让 Ramdisk::decode/encode 自动识别 gzip/lz4 并保持原格式（flate2）。
4. **SHA1 哈希重算**：legacy boot header 的 hash_digest 是 SHA1（20B+12零），算法=对[kernel,ramdisk,second,recovery_dtbo,dtb]每段 update(data)+update(u32LE size)，缺段补0。已用 sha1 crate 重算（验证可复现原厂 id `d4f232f9a837fbcf87195f513d716b7e60762a7b`）。
5. **A-only**：Slot::None(suffix"",number0)、booted_slot 回退、bcb read/clear 容错 NotFound、keep.rs None臂。
6. **设备解锁**：fastboot `unlocked:yes secure:no product:dandelion`（系统里 ro.boot.flash.locked=1 是 ROM/Magisk 伪装）。

## 4. 已改代码（skyward，commit f1a8297 基础上）

- `crates/skyward-bootimg/src/image.rs`：重写 BootImage 持 Header枚举+second/recovery_dtbo/dtb段；parse接受V0；to_bytes V0用full_write+重算SHA1+resize到boot_image_size。
- `crates/skyward-bootimg/src/ramdisk.rs`：加 `Compression{Lz4Legacy,Gzip}`枚举+Ramdisk.compression字段(derive Default)；decode识别gzip(1f8b)/lz4；encode按格式(flate2 GzEncoder best / lz4_tool)；Unix函数(unpack/set_time/c_path+imports)加#[cfg(unix)]门控。
- `crates/skyward-bootimg/src/lib.rs`：导出 Compression。
- `crates/skyward-bootimg/Cargo.toml`：加 flate2="1.1"、sha1="0.11"。
- `crates/skyward-pack/Cargo.toml`：rust-fs-core/rust-fs-erofs/skyward-programs 移到 [target.'cfg(unix)'.dependencies]（仅Described用，Windows host不编）。
- `crates/skyward-pack/src/main.rs`：`mod described`+Described命令变体+match臂加#[cfg(unix)]；list()的 osversionpatch 字段→方法()。
- `crates/skyward-vab/src/lib.rs`：Slot 加 None 变体（suffix""/letter""/number0/other None）。
- `crates/skyward/src/main.rs`：booted_slot() 回退 Slot::None。
- `crates/skyward-sys/src/bcb.rs`：read/clear 容错 NotFound（A-only无misc）。
- `crates/skyward-install/src/keep.rs`：match current 加 Slot::None臂。
- `crates/skyward/src/ui.rs:1262`：KmsSurface::open 前加 wait_file(card0,30s)。
- `devices/dandelion.toml`：新建（device codename/brand/model/ab=false/soc Helio G25/os_version_prop；display 720x1600 density320 diagonal6.53；modules sources=["vendor"] load=[]；backup.efs=nvram/nvdata/nvcfg/protect1/protect2/persist）。

## 5. 构建与打包命令（PowerShell）

```powershell
$env:ANDROID_NDK_HOME='work/ndk\android-ndk-r29'; $env:ANDROID_NDK_ROOT=$env:ANDROID_NDK_HOME
cd skyward
# 手机端 skyward（静态！关键）
$env:RUSTFLAGS='-C target-feature=+crt-static'
cargo ndk -t arm64-v8a --platform 30 build --release -p skyward --target-dir target/static
# system-init（静态）
cargo ndk -t arm64-v8a --platform 30 build --release -p skyward-system-init --target-dir target/system-init
# host 打包器（Windows，已门控）
cargo build --release -p skyward-pack
# 打包（gzip在进程内压缩，无需lz4）
$stock='dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn_f9cc332c85\dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn\images\recovery.img'
.\target\release\skyward-pack.exe recovery --stock $stock `
  --binary target\static\aarch64-linux-android\release\skyward `
  --system-init target\system-init\aarch64-linux-android\release\system-init `
  --config devices\dandelion.toml --font resources\fonts\MiSansVF.ttf `
  --mono resources\fonts\KirkMono-Regular.ttf --mono-license resources\fonts\KirkMono-OFL.txt `
  --out work/skyward-dandelion-recovery.img
```
产物：skyward静态 `target/static/aarch64-linux-android/release/skyward`(~10.85MB,无PT_INTERP)；system-init `target/system-init/aarch64-linux-android/release/system-init`；打包器 `target/release/skyward-pack.exe`。
注：cargo 的 stderr 进度会被 PowerShell 当错误显示 exit1，但 "Finished" 即成功。

## 6. 刷入与测试

```powershell
$fb='ADB\fastboot.exe'; $adb='ADB\adb.exe'
$adb reboot bootloader   # 或长按 音量下+电源
$fb flash recovery work/skyward-dandelion-recovery.img
$fb reboot recovery      # MTK 支持
$adb devices             # 应见 recovery；adb shell id = root
$adb shell cat /skyward/run/recovery.log   # 诊断日志
```
- 恢复原厂：`$fb flash recovery $stock`（$stock见上）。
- 读崩溃日志（系统下su）：`/sys/fs/pstore/console-ramoops-0`、`/proc/last_kmsg`。
- 设备序列号 <serial redacted>；root 走 `adb shell su -c`（user版 adb root 不可用，Magisk su）。

## 7. 续作待办（按建议顺序）

1. ✅ **fbdev 显示后端**（已实现编译，见§9）。
2. ✅ **super/metadata A-only 挂载容错**（已实现编译）。
3. ✅ **Keymaster4.0 HIDL 后端 + KeyMint 枚举**（已实现编译；HIDL线格式待实机验证）。
4. ✅ **fscrypt v1 加钥 + keystore2 alias BLOB + unlocked v1 容错**（已实现编译；v1描述符来源待实机验证）。
5. ⏳ **实机刷入验证迭代**（手机回来后）：显示→触摸→super挂载→解密。

## 8. 关键路径速查

- 仓库 `skyward`；工作区 `work`（crdroid解剖、persistent.sqlite、IKeymasterDevice-4.0.hal、ndk、各种验证脚本）。
- 原厂recovery.img：`dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn_f9cc332c85\dandelion_images_V12.5.21.0.RCDCNXM_20230411.0000.00_11.0_cn\images\recovery.img`（64MB,v2,page2048,kernel13077096@0x40080000,ramdisk@0x51b00000,cmdline`bootopt=64S3,32N2,64N2 androidboot.selinux=permissive androidboot.usbconfigfs=true`,rdtbo144994,dtb133668@0x47880000）。
- crDroid包 `crDroidAndroid-16.0-20250909-blossom-v12.0.zip`；vendor解剖 `work/crdroid\vendor-x\`。
- 字体 `resources\fonts\{MiSansVF.ttf(20MB),KirkMono-Regular.ttf,KirkMono-OFL.txt}`。
- 工具 `ADB\{adb,fastboot,mkbootimg,unpack_bootimg,repack_bootimg,mkbootfs,lz4}.exe`；Python/Node 在 `<runtime>\`。

## 9. 离线实现进度（手机不在手边期间，全部已编译并打包）

新镜像 `work/skyward-dandelion-recovery.img`（67108864B，kernel13077096，gzip ramdisk31705979）已含以下全部修复。静态 skyward `target/static/aarch64-linux-android/release/skyward`（10870640B，无PT_INTERP）。

### 新增/修改代码
- `crates/skyward-ui/src/surface.rs`：新增 `pub mod fb`（FbSurface：open /dev/graphics/fb0，FBIOGET_VSCREENINFO=0x4600/FBIOGET_FSCREENINFO=0x4602/FBIOPAN_DISPLAY=0x4606/FBIOBLANK=0x4611，mmap，按 red.offset>blue.offset 判 RGBA/BGRA swizzle，present 写行+pan，rest/turn_off=FB_BLANK_POWERDOWN，speed_up=no-op）；新增 `pub enum Display{Kms,Fb}` 委托全部方法，`Display::open()` 先试 KmsSurface(card0) 失败回退 FbSurface(fb0)。ioctl 常量类型用 `libc::Ioctl`(i32)。
- `crates/skyward/src/ui.rs`：`use skyward_ui::surface::Display`；`Pages.surface: Display`；`Display::open()`（去掉 card0 wait_file）；移除 unused Surface import。
- `crates/skyward-vab/src/partitions.rs:115`：/metadata 挂载改 `let _ = mount_ro(...)`（失败容错继续映射 super；snapshot_state 未挂载返回 Unknown，Snapshots::lock NotFound→None）。
- `crates/skyward-binder/src/hidl.rs`：address() 重构为 buffer(at,len,parent:Option<(idx,offset)>) 支持 parent_offset；新增 align/raw/hold/struct_vec(array,count,nested)/embedded_struct(bytes,nested)；Answer 新增 u64()；text() 改 pub。
- `crates/skyward-crypto/src/keymaster.rs`（新建）：Keymaster4.0 HIDL 后端。事务码 begin16/update17/finish18/abort19/upgradeKey12/getHardwareInfo1。KeyParameter=40B{tag u32@0,pad4,f union16@8(disc u32@8,pad4,payload8@16),blob frame16@24}；IntegerParams 判别码 blockMode1/paddingMode2/purpose7/integer12；BYTES tag(NONCE/APPLICATION_ID) 走 blob，f 置零。HardwareAuthToken=56B(challenge/userId/authenticatorId u64,authenticatorType u32@24,pad4,timestamp u64@32,mac vec@40) 用 embedded_struct。VerificationToken 空56B。Refused(i32) 错误类型供 KEY_REQUIRES_UPGRADE(-62) 升级判定。ephemeral_storage_key=identity(非inline包裹)。authorizations 暂返回空(诊断用,未实现HIDL解析)。
- `crates/skyward-crypto/src/keymint.rs`：原 KeyMint struct 改名 Aidl；新增 `pub enum KeyMint{Aidl,Hidl}` 委托 hardware/ephemeral_storage_key/authorizations/gcm_decrypt(5arg)/usable；`KeyMint::open(binder,hardware)` 先 AIDL(service::find) 否则 HIDL。
- `crates/skyward-crypto/src/lib.rs`：加 `pub mod keymaster`(cfg android)。Decryptor impl for KeyMint 不变(委托)。
- `crates/skyward-crypto/src/fscrypt.rs`：add_key 签名加 `descriptor:Option<&[u8;8]>`；先试 v2 ioctl(0xc0506617)，ENOTTY/EOPNOTSUPP 回退 v1 keyring `syscall(SYS_add_key,"logon","fscrypt:"+hex(desc),raw,len,KEY_SPEC_PROCESS_KEYRING=-3)`，返回 desc 填充16B。新增 policy_descriptor(dir)(v1 GET_ENCRYPTION_POLICY=0x800c6615u32,12B buf,desc=[4..12])。recorded_name 接受8或16B(8填充16)。unlocked() ENOTTY 回退 v1 policy(加密返回 false=locked,无法查 presence)。
- `crates/skyward-crypto/src/keystore2.rs`：query 绑 `alias.as_bytes()`(BLOB列)。
- `crates/skyward-crypto/src/data.rs`：open_shared 先读 ref→desc[0..8] 传 add_key；open_users 传 policy_descriptor(/data/user_de/<u>)；open_user_files 传 policy_descriptor(/data/user/<u>)。
- `crates/skyward/src/decrypt.rs`、`main.rs`：KeyMint::open(&binder,&hardware)（加 Binder::hardware()）。
- `crates/skyward/src/backup.rs`、`wipe.rs`：测试调用 add_key 加 None 第4参。

### 待实机验证的关键假设（可能需迭代）
1. **HIDL线格式**：KeyParameter union/struct 布局、embedded_struct(authToken/verificationToken 作为 buffer object) 是否正确——beanpod 服务实机应答验证。若 begin 返回 INVALID_ARGUMENT(-38) 多半是 marshalling 错。
2. **fscrypt v1描述符来源**：shared 用 ref[0..8]，DE 用 /data/user_de/<u> 策略，CE 用 /data/user/<u> 策略。若 descriptor 不匹配则 add_key 后文件仍乱码。v1 ioctl 号(0x800c6615)与 keyring 机制需实机确认。
3. **fbdev像素格式/pan**：mtkfb 的 bpp/位域/yres_virtual，FBIOPAN_DISPLAY 是否刷新。若黑屏查 recovery.log 的 "fbdev ..." 描述。
4. **keymaster/gatekeeper early_hal服务启动**：recovery 是否自动起 vendor.keymaster-4-0-beanpod/vendor.gatekeeper-1-0（class early_hal）。若未起需查 skyward-programs 服务启动逻辑。

### 编译/打包备注
- host 单测(cargo test -p skyward-binder/-crypto)在 Windows 跑不了：依赖 skyward-block 的 Unix API(statvfs/as_bytes)。只能 android 目标编译验证；hidl 布局测试需 Linux/实机。
- ioctl 常量 >0x7fffffff 必须显式 u32 再 `as libc::Ioctl`(i32)，否则字面量溢出 i32 编译错。

## 10. 第二轮离线验证与修正（对照 AOSP/vold 权威源码）

手机仍不在手边。本轮对照 LineageOS 镜像的权威源码验证并修正了三处，全部编译通过、镜像已重打包。

### A. 服务启动 blocker（已修，关键）
`skyward-programs/src/secure.rs::steps()` 原来 `ensure!(described(Kind::Aidl, KEYS))` **强制要求 KeyMint AIDL**，且 `offered(BOOT).context(...)?` **强制要求 boot control**。dandelion 两者皆无（keymaster@4.0 HIDL + A-only 无 IBootControl）→ steps() 直接 bail → prepare() 拿不到 steps → **keymaster/gatekeeper 永不启动 → 解密必失败**。
修正：KEYS 常量拆为 KEYMINT/KEYMASTER 两个 (package,interface)；`offered(KEYMINT).or_else(|| offered(KEYMASTER))` 取键服务（AIDL 优先，否则 HIDL keymaster）；boot control 改 `let boot = offered(BOOT)` 可选（A-only 跳过）；hwservicemanager 在任何 HIDL 服务之前启动（keys_kind==Hidl 也需要它）；键服务 behind 匹配 `keymint||keymaster`。AIDL 官方机型路径不变。

### B. fscrypt v1 改为与 vold 完全一致（已修，关键）
对照 `system/vold/KeyUtil.cpp installKeyLegacy` + `FsCrypt.cpp`（LineageOS lineage-22.2）发现原 v1 实现三处错误，已重写 `fscrypt.rs::add_key_v1`：
1. **描述符**＝raw key 的**双重 SHA512 前 8 字节**（`generateKeyRef`；wrapped 取前半），不再从目录 policy 读（更稳健，无需 ioctl）。add_key 恢复 3 参（mount,raw,wrapped），data.rs/backup/wipe 调用同步回退。
2. **payload 是 struct fscrypt_key（72B：mode u32=0 + raw[64] + size u32）**，不是裸 key。
3. **keyring 是 session 里名为 "fscrypt" 的专用 keyring**（keyctl_search SESSION "keyring" "fscrypt"，无则 add_key 创建），不是 process keyring；且 key 名要加 **ext4:/f2fs:/fscrypt: 三个前缀**（dandelion /data 是 f2fs，内核按 "f2fs:<desc>" 查找！原来只加 fscrypt: 会找不到）。
`/data/unencrypted/ref` 确为 key_raw_ref（v1=8B 描述符），recorded_name 接受 8/16B 正确。unlocked() v1 回退保留。

### C. Keymaster HIDL 线格式对照 types.hal 验证（布局正确）
对照 `keymaster/4.0/types.hal`：KeyParameter={Tag(4)+pad4+IntegerParams union(16:disc4+pad4+payload8)+blob vec(16)}=40B ✓；IntegerParams 判别码按声明序 blockMode=1/paddingMode=2/purpose=7/integer=12 ✓；HardwareAuthToken=56B(challenge/userId/authenticatorId u64 + authenticatorType u32@24 + pad4 + timestamp u64@32 + mac vec@40) ✓；VerificationToken 空=56 零字节 ✓。begin/update/finish 回包解析顺序正确。gcm_params 去掉冗余 TAG_PURPOSE（purpose 已是 begin 首参）。**剩余唯一不确定**：hidl.rs 的 buffer-object 编码（struct_vec/embedded_struct 的 parent_offset）——布局已对，编码沿用 gatekeeper 同款 pointed() 模式，需实机应答最终确认。

### 本轮产物
静态 skyward 重编（含 A/B/C），镜像 `work/skyward-dandelion-recovery.img` 重打包。host 预览(skyward-preview)与单测在 Windows 仍跑不了（skyward-lp/skyward-block 用 Unix FileExt read_exact_at/write_all_at/statvfs），非本次改动引入。

## 11. 实机迭代（手机已连）——UI/TEE/keymaster 全通，解密卡在 begin HIDL 编组

### 已实机跑通
- **完整中文 UI 渲染 + 触摸可用**（fbdev 后端，event2 NVTCapacitiveTouchScreen，tap.sh 模拟点击）。
- **TEE 稳定**：teei_daemon 运行；keymaster@4.0(beanpod) 与 gatekeeper@1.0 注册成功（recovery.log 确认 gatekeeper ready、MTP 会话开）。
- 修掉的硬骨头：32位 linker64 缺失→静态链接；TWRP Android11 库集(--libs)；linker64 TLS 崩溃(--linker 用 TWRP linker64)；libc++ 符号缺失(删 TWRP libc++.so 用 vendor Android16)；binderfs 挂载；loop 4.19 回退；A-only BCB 容错；背光路径；fstab 高通硬编码→扫描 fstab.*；KeyMint::open 回退 Keymaster HIDL。
- skyward-pack 新增 `--libs <dir>`（装 Android11 库到 system/lib64）与 `--linker <file>`（装 linker64）。TWRP 库在 `work/twrp\lib64\`，linker64 在 `work/twrp\linker64`。

### 解密 blocker：begin 被 keymaster 退回 -22（TF_STATUS_CODE）
系统性隔离实验（均重编刷入测 /skyward/run/test.result）：
- **事务码正确**（按 .hal 方法序：getHardwareInfo1…getKeyCharacteristics9…upgradeKey12…begin16/update17/finish18/abort19）。
- **vec 编组格式正确**：`getKeyCharacteristics`(code9, keyBlob bytes+2空bytes, 3vec 无purpose)→**ok**。说明 frame-as-buffer-object 格式 keymaster 能解析。
- **parcel 结构逐项符合 binder 驱动**（python 解析 test.parcel 确认）：keyBlob frame A length16/data B length424 parent0poff0；params frame length16/array200 parent2poff0；appid blob64 parent3poff144；nonce12 parent3poff184；内联 token 56零。pointed=736=sum rounded。
- **触发点=purpose u32**：无 purpose 的 code9 成功；begin 在 vec 前加 purpose u32 即 -22。换 align(8)、token 内联/buffer object、params 只留3enum去嵌套blob，均仍 -22。
- 结论：-22 是 **keymaster libhidlbase onTransact 解析 parcel 拒绝**（非驱动拒绝、非密钥业务错误）。

### 已对照的 AOSP 源码（关键事实）
- `libhwbinder/Parcel.cpp`(android11-release)：writeInterfaceToken=writeCString（无 strict-mode 前缀）；writeUint32=writeAligned(4对齐)；writeObject BINDER_TYPE_PTR 记 mObjects；ipcBufferSize=所有 PTR buffer length 8对齐求和。
- `libhidl/transport/HidlBinderSupport.cpp`+`.h`：**hidl_vec/hidl_string writeEmbeddedToParcel = parcel->writeEmbeddedBuffer(data, size, handle, parentHandle, parentOffset+kOffsetOfBuffer)**。即数据 buffer 用 HAS_PARENT 嵌套，帧(mBuffer ptr+mSize+mOwnsBuffer)由 hidl-gen 生成代码另写。readEmbeddedFromParcel=readNullableEmbeddedBuffer。
- `libhwbinder/Parcel.h`：writeBuffer(top-level,flags0)/writeEmbeddedBuffer(HAS_PARENT)/readBuffer/readEmbeddedBuffer/verifyBufferObject/validateBufferParent。
- keymaster `types.hal`：KeyParameter/HardwareAuthToken 布局已验证正确（见§10C）。

### 下一步（续作入口）
取 **hidl-gen 生成的 BpHwKeymasterDevice::begin / BnHwKeymasterDevice::onTransact** 确切编组代码（或 libhidlbase hidl_vec 帧写法），核对「purpose 标量之后 vec 帧」的写法差异。最可能：HIDL 顶层 vec 帧是**内联**(ptr占位8+count4+owns4)＋数据 buffer 以 writeEmbeddedBuffer 嵌套到 parcel root，而当前 hidl.rs framed() 把帧写成独立 buffer object。find/code9 能过可能是 readBuffer 宽松路径。修正后移除 keymaster.rs begin 的 TEST 块（已清理）、driver.rs 日志（已清理）。
打包命令见§9（含 --libs/--linker）。设备当前刷的是干净镜像，UI 正常。

## 12. 重大更正：解密卡在 keystore2 层，不是 keymaster 参数（已实机证实）

> **后续更正（见 §20）**：本节「必须走 keystore2」的结论只对了一半。AOSP 源码显示 `pKMblob\0` 是 keystore2 `km_compat` 给**硬件 keymaster 拥有的 blob** 打的 8 字节标记，标记之后就是原始 keymaster blob。因此不需要 keystore2 全栈：剥掉 8 字节即可交给 `IKeymasterDevice`。代码已按此实现。

### 结论（一句话）
`/data/unencrypted/key/keymaster_key_blob` **不是 keymaster 原生 blob，而是 keystore2 的 `pKMblob` 容器**。把它送进 keymaster@4.0 `begin()` 必然被 TEE 判为 `INVALID_KEY_BLOB(-33)`。要继续解密必须走 keystore2（`IKeystoreService`），不是继续调 keymaster。

### 证据链
1. **-22 已彻底解决**：KeyParameter 真实线格式由实机二维扫描测出——只命中 **`size32 off16`**：
   `tag u32@0 + 判别码 u32@4 + 值 u64@8 + blob 帧(ptr8+count4+owns4)@16 = 32B`。
   （此前按 C++ 内存布局猜的 40B/blob@24 全错；HIDL 的线格式是逐字段写、按 8 对齐，不是 `offsetof`。）
   修正后 begin 不再被 libhidlbase 拒，进入 TEE。
2. **-33 是 TEE 的业务拒绝**：连**只读**的 `getKeyCharacteristics`（code 9，不传任何参数、只校验 blob 完整性）也返回 -33 → 与 app id、purpose、参数无关。
3. **blob 头部实测**（`od -t x1 /data/unencrypted/key/keymaster_key_blob`）：
   `70 4b 4d 62 6c 6f 62 00` = ASCII **"pKMblob\0"**，后跟 `01 00 00 00`(version 1) + 12B IV + 密文 + 16B tag，共 424B。
   keymaster 原生 blob 是 ASN.1 DER（以 `30 82` 开头）——完全不是一类东西。
4. 目录内容：`encrypted_key(92) / keymaster_key_blob(424) / secdiscardable(16384) / version("1")`，**无 stretching 文件**（与 Android 12+ 一致）。
5. 已排除的辅助项：`hash_with_prefix` 前缀 "Android secdiscardable SHA512" 补齐 128B 与 AOSP 一致 ✓；persist 分区已挂到 `/mnt/vendor/persist`（log 确认）但对 -33 无影响 ✗。

### 关键代码位置
- `crates/skyward-crypto/src/keymaster.rs`：`PARAM_BYTES = 32`、`PARAM_BLOB = 16`（本次实测值）；`push_enum`/`push_blob` 按 32B 布局；`verification_token` 改为 embedded_struct + 两个空子 buffer（poff 16/40）；`authorizations()` 实现为 code 9 诊断（失败时写 `/skyward/run/characteristics.txt`）。
- `crates/skyward-crypto/src/keystore.rs`：`SECDISCARDABLE_PREFIX`/`hash_with_prefix` 正确，`StoredKey::load` 已拒绝带 stretching 的旧目录（本机无 stretching，可进）。

### 续作前提（若日后要做解密）
必须实现 keystore2 路线，工作量大（与已完成的 keymaster HIDL 同级或更大），步骤：
1. 在 recovery 里拉起 `/system/bin/keystore2`（AIDL 服务，需要 servicemanager/AIDL 目录已起），数据库放 tmpfs（参考 TWRP twrp-16.0 `Decrypt.cpp::syncKeystoreDb`：先把 `/data/misc/keystore/persistent.sqlite` 同步到 `/tmp/misc/keystore/`）。
2. 写 `IKeystoreService` AIDL 客户端：`getKeyEntry(KeyDescriptor{alias,domain=SELINUX,nspace})` → `iSecurityLevel->createOperation(begin_params, true)` → `iOperation->finish(cipher)`。
3. 解 `pKMblob`：外层 keystore2 AES-GCM（12B IV + 密文 + 16B tag）→ 内层用 `personalized_hash("application-id", protector_secret)` 作密钥再解一层 AES-GCM。
4. SP 解包：`personalized_hash("fbe-key", sp_secret)`（v2 SHA512 / v3 SP800）→ 得到 disk decryption key → `fscrypt add_key v1`（已实现）。
5. CE 层：`/data/misc/vold/user_keys/ce/0/current` 只有 `encrypted_key`(92)+`version`，是**软件包裹**（`Unwrap::Secret`），配合 Gatekeeper 认证令牌即可解，这部分 skyward 已实现。

### 旁证：同平台没有先例可抄
- [twrp_device_xiaomi_dandelion](https://github.com/redmi-mt6765-dev/twrp_device_xiaomi_dandelion) 的 `BoardConfig.mk`/`device.mk`/`twrp_dandelion.mk` **完全没有 `TW_INCLUDE_CRYPTO`**，`recovery/root/init.recovery.mt676*.rc` 里**没有任何 keymaster/gatekeeper/teei_daemon 服务** → 该设备的公开 TWRP **不做解密**。
- 另外该 BoardConfig 的 `TW_SCREEN_BLANK_ON_BOOT := true` 印证了"启动后屏幕不亮是它自己也这样"。
- TWRP 的现代实现 [twrp-16.0 Decrypt.cpp](https://github.com/TWRP-Test/android_system_vold/blob/twrp-16.0/Decrypt.cpp) 全程走 `IKeystoreService`，与上面结论一致。

## 13. 功能打磨（用户选择「先暂停解密，打磨其余功能」）

### 已修：触摸无法唤醒屏幕（实机验证通过）
- 原行为照搬手机系统：`App::touch` 首行 `if !self.display_on { return Vec::new(); }`，只有电源键能亮屏。息屏 2 分钟后必须按电源键。
- 改为：**手指落下即唤醒**，且这一下只唤醒、不触发任何条目（沿用 `Drag::Waking`，与 `just_woke` 同款语义）。
- 文件：`crates/skyward-ui/src/app/input.rs:7`。
- 实机验证：等 150s（超过默认 2 分钟息屏）后发一次 tap → 屏幕亮起（fb0 非黑像素 1,134,259），界面停在主页面、未误触任何条目。

### 配置改动
- `devices/dandelion.toml` 新增 `[partitions] mounted = ["persist"]`（TEE 需要 `/mnt/vendor/persist`；已确认挂载成功，对 -33 无影响但让 TEE 环境完整）。

### 遗留待查（下一次实机）
- **唤醒后文字重影**：触摸唤醒后首帧的截图上，文字出现约 40px 的纵向重影（图标正常），且连续两次抓帧像素数完全相同（说明已固化进 fb 缓冲）。怀疑是 `FbSurface::present` 的 `yoffset`/双缓冲处理，或唤醒淡入（`curtain`）没走完最后几帧。建议：对比"电源键唤醒"是否同样重影；检查 `surface.rs` FbSurface `present`/`settle` 的 yoffset 与 `FBIOPAN_DISPLAY`。

## 14. 功能打磨第二轮：A-only 槽位修复（挂载页已实机验证通过）

### 修掉的功能性故障：A-only 上整片功能报错
根因：多处调用写死 `let slot = skyward_vab::current_slot()?.context("not an A/B phone")?;`。`current_slot()` 在 A-only 返回 `None`，`.context(...)` 把它变成错误 → 整项失败，用户看到英文 "not an A/B phone"。
受影响且已修（共 15 处，统一改为 `.unwrap_or(skyward_vab::Slot::None)`，后缀为空正好对应 A-only 普通分区名）：
- `crates/skyward/src/ui.rs` 8 处 —— 含 `read_mounts`（挂载页，ui.rs:976）与 `detach`（卡刷前卸载分区，ui.rs:1039）
- `crates/skyward/src/backup.rs` 2 处（备份/恢复取 slot）
- `crates/skyward/src/systems.rs` 1 处
- `crates/skyward-install/src/run.rs` 4 处（安装流程取 slot）
`skyward_vab::Slot::None` 的 `suffix()` 为空、`letter()`/`number()` 为 None，因此 `mounted_partitions`/`mount_point`/`release_partitions` 都按无后缀的普通分区名工作。

### 实机验证（挂载页）
刷入后点「挂载」，页面正常列出 super 内全部分区及其挂载点与占用者：
- system `/mnt/system` — 使用中（gatekeeper@1.0-service、keymaster@4.0-service.beanpod、hwservicemanager）
- vendor `/vendor` — 使用中（gatekeeper、keymaster.beanpod、teei_daemon）
- product `/product`
- odm `/odm`
- system_ext `/mnt/system_ext` — 使用中（hwservicemanager）
页脚正确显示「仅显示 super 中的分区，挂载后均为只读」。截图 `work/mount.png`。

### 重影问题的最新定位（比上一轮更明确）
- **与唤醒方式无关**：电源键唤醒与触摸唤醒抓到的画面像素完全一致（非黑像素均 1,134,259）→ 不是我们新加的触摸唤醒引入的。
- **是合成时画进画布的**：换页（打开挂载页）后重影仍在，且每次抓帧像素数不变 → 不是 fb 呈现/抓帧时机问题，而是 `compose()` 产出的那一帧本身就画了两份内容（约 20–40px 纵向偏移，偏移量随元素不同）。
- 判断：**页面切换/淡入动效停留在起始帧**，把"旧位置"和"新位置"的内容一起画了，之后没有新帧（`deadline()` 没再排帧）导致固化。
- 下次入手点：`crates/skyward-ui/src/app/nav.rs` 的 `turn`/`end_turn` 与 `app/mod.rs` 的 `deadline()`（`SCREEN_OFF`/动效截止时间是否覆盖转场），以及 `wake()` 里 `curtain.set(true, now)` 之后是否还需要一帧。

### 重影的进一步证据（推翻"动效停滞"假设）
- **刚开机、零交互**抓帧同样有重影，且非黑像素数与"唤醒后"完全一致（1,134,259）→ 与唤醒、转场都无关，**第一帧就有**。
- 换页后仍在（挂载页同样重影）→ 不是某一页的局部问题。
- 代码里**没有文字阴影/描边机制**（`shadow` 仅用于圆角卡片投影；`rim` 仅用于图标与滑杆）→ 不是设计风格。
- 结论修正：`compose()` 单次调用内把文字画了两份（偏移随字号变化 20–40px）。下一步应直接在 `skyward-ui/src/app/draw.rs:184 compose()` 与 `canvas.rs` 的文字绘制路径上打点（统计每帧 compose 调用次数、以及文字 run 的绘制次数），而不是继续猜 fb 层。注意 `eprintln!` 的 "frame ..." 日志既不在 recovery.log 也不在 dmesg，需要换输出目标（写文件）才能观察。

### 仍待办（下一轮）
1. **「无法读取更新状态」→ 拒绝写 super**：`/dev/block/by-name/metadata` 挂不上（log：`holds none of erofs, ext4, f2fs`）。该机 fstab 里 /metadata 的源是 `md_udc`（ext4），不是 `by-name/metadata`。需让 metadata 的挂载走 fstab 条目而不是写死分区名，否则卡刷写 super 会被拒。

## 15. 卡刷门槛已解除：/metadata 走 md_udc（实机验证通过）

### 实测证据
- `/dev/block/by-name/md_udc` → `mmcblk0p13`，`/dev/block/by-name/metadata` → `mmcblk0p14`（**两个都在，是不同分区**）。
- crDroid 的 fstab 里 `/metadata` 的源是 `md_udc`（`ext4, noatime,nosuid,nodev,discard,data=journal,commit=1`，`wait,check,formattable,first_stage_mount`）。
- 所以 skyward 挂 `by-name/metadata` 时不是"文件不存在"，而是"这个分区里没有 ext4/f2fs"→ 静默失败 → 更新状态读不到 → 拒绝写 super。

### 改动
- `crates/skyward-vab/src/lib.rs`：新增 `pub(crate) const METADATA_NAMES: [&str; 2] = ["md_udc", "metadata"];`（MTK 用 `md_udc`，其余用 `metadata`）。
- `crates/skyward-vab/src/partitions.rs::mount_partitions`（原 115-121 行）：由写死 `by-name/metadata` 改为按 `METADATA_NAMES` 依次尝试，首个成功即止。
- `crates/skyward-vab/src/partitions.rs::unmount_partitions`（原 496-500 行）：原来 `devnum(by-name/metadata)?` 既会因分区缺失报错，又会因挂的其实是 md_udc 而漏卸载；改为在候选名里找实际设备，找不到就不动作。

### 实机结果
- 日志出现 **`the settings are kept`**（原来这里是 `the settings were not read: ... holds none of erofs, ext4, f2fs`）。
- 主页面「无法读取更新状态 / 读取到更新状态前，暂不刷写 super 中的分区」**整条消失**，截图 `work/md.png`。
- 结论：**super 的写入限制解除，卡刷的硬前提已满足**。

## 16. 重影：又排除两个方向，范围收窄到分带渲染

- **不是上一帧残留**：在 `ui.rs::show` 里于 `compose` 前加 `self.screen.data.fill(0)` 清空画布，重影依旧，非黑像素数一像素不差（1,136,696）→ 单次 `compose` 内部就把文字画了两遍。
- **动画确实开始跑了**：同一次改动里让 `show` 在 `deadline(now) == Some(0)`（有东西在动）时也出帧，改前两次抓帧字节完全相同、改后不同 → 之前动效是"画一帧就冻住"，现在会继续出帧。**这个改动本身是对的，保留。**
- 剩下的怀疑对象：分带渲染路径 `app/draw.rs::draw_ahead` → `draw_rows`/`draw_cols` → `pages::render(screen, &cx)` 带 `band: Some(Band{rows, cols})`，画完 `canvas.replace(&part)` 合并。若 band 的渲染没有把文字平移到 band 原点（或 `replace` 按并集而非覆盖合并），就会出现"同一段文字在 y 与 y+band偏移 两处"——正好解释"偏移量随行变化"。
- **下一步（二分）**：临时让 `draw_ahead` 直接 `return false`（禁用分带预绘），看首帧是否干净。若干净即锁定分带路径；否则再查 `pages::render` 是否被调用两次。

**已在 §36 解决。** 分带路径不是原因：`a_page_drawn_a_band_at_a_time_is_the_page_drawn_whole` 现在会在测试里把每个页面画两遍——一次整页、一次逐带——并断言两者字节相同。真正的重复来自面板在 `present` 替换行的同时把这些行读了出去。

## 17. 格式化 data 之后：未加密分区的打开逻辑（已实机验证）

用户确认是测试机、无重要数据后执行了「清除数据 → 全部数据」（`data` + `cache` 清除，`metadata` 失败）。

### 过程与事实
1. **skyward 的「已清除」只是抹空白**：擦除后 `userdata` 分区的 f2fs 魔数（offset 1024 应为 `10 20 f5 f2`）与 ext4 魔数（offset 1080 应为 `53 ef`）**全是 0** → 分区里没有文件系统，`/data` 挂不上。
2. 用 ramdisk 自带工具建 fs：`/system/bin/make_f2fs -f /dev/block/by-name/userdata` → `format successful`（96812 MB），随后 `mount -t f2fs` 成功，容量 95G。
   （分区名是 **`userdata`**，不是 `data`；`by-name` 里同时有 `md_udc`/`metadata`/`para`/`cache`。）
3. **缺 `misc` 导致 metadata 清除失败**：结果页显示「metadata 分区 未完成 / 清除 metadata 分区失败。open /dev/block/by-name/misc: No such file or directory (os error 2)」，`data`、`cache` 均显示「已清除」。该机 A-only 用 `para` 做 misc，`by-name/misc` 不存在；且英文原文直接显示给用户。**待修**。

### 根治：未加密分区应当能直接打开
- 现象：`解密`页报 **「未能打开 data 分区 / read /data/unencrypted/mode: No such file or directory」**。`/data/unencrypted/mode` 是 FBE 记录加密模式的元数据，**全新格式化、系统未启动过的 /data 里不存在**。
- 原逻辑只按 fstab 判断（fstab 写着 `fileencryption=aes-256-xts` → 认为要解密），于是必然去读 mode 并失败。
- 修复（`crates/skyward-crypto/src/data.rs::open_without_credential`，紧随 `!encryption::files(&entries)` 分支之后）：
  ```rust
  if !Path::new(FILE_MODE).exists() {
      if Path::new(SHARED_STORAGE).join(OWNER.to_string()).is_dir() { show_owner_storage()?; }
      return Ok(Opening { mounted, closed: Vec::new() });
  }
  ```
  语义：分区里没有加密元数据，说明它还没有被加密，按明文分区处理。
- **实机验证**：打开「解密」页 → **「data 分区已解锁 / 你可以在「文件管理」中查看本机文件」**；`mount` 确认 `/dev/block/mmcblk0p41 on /data type f2fs (rw,...)`。截图 `work/d4.png`。

### 仍未验证 / 待修
- **备份曾经报「储存空间不足」→ 已修并实机验证通过（见 §18）**：解锁前滑动备份会被拒（用户实测看到「请先完成解密」），解锁后第一次尝试报空间不足。
- **`misc`/`para`**：擦除流程里写 BCB 的那一步要按 A-only 用 `para`，并把错误文案接入 `fmt`（现在直接抛英文 IO 错误）。
- 设备现状：recovery 内，`/data` 已格式化为空 f2fs，系统下次启动会走恢复出厂设置、并重新做 FBE 加密。

## 18. 备份报「储存空间不足」的根因与修复（已实机验证通过）

### 根因
`/sdcard` 没有绑到数据分区。`show_owner_storage()`（`crates/skyward-crypto/src/data.rs`）原本只在 `/data/media/0` **已存在**时才做 bind，而**全新格式化的 /data 里根本没有 `/data/media`**（那是 Android 首次启动时由 vold 建的）。
于是 `/sdcard/...` 这条路径不存在，`free_bytes()`（`crates/skyward/src/backup.rs:352`，逻辑是 `path.ancestors().find(|p| p.exists())` 找到第一个存在的祖先再 statvfs）一路上溯到 `/`，而 `/` 是 recovery 的 **tmpfs（约 2.8G）** → 免费空间被算成 2.8G，备份要写的东西超过它 → 报「储存空间不足」。

### 修复
1. `show_owner_storage()` 里先建目录再 bind：
   ```rust
   let dir = Path::new(SHARED_STORAGE).join(OWNER.to_string());
   if !dir.is_dir() { std::fs::create_dir_all(&dir)?; }
   mount::bind(&dir, at)
   ```
2. 两处原本 `if ... is_dir() { show_owner_storage()?; }` 的门控改成直接调用（分区新格式化时目录不存在也要建）。

### 实机验证（AI 自动 + 用户手动各一次，均成功）
- `mount` 确认：`/dev/block/mmcblk0p41 on /data type f2fs (rw, ...)` 且 `/dev/block/mmcblk0p41 on /sdcard type f2fs (rw, ...)`，`df` 为 **95G 可用 93G**。
- 备份产物落盘：`/data/media/0/Skyward/backups/20261208-002400/`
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
- 日志：`backup saved in /sdcard/Skyward/backups/20261208-002400`，UI 显示完成。
- 用户手动备份一次同样正常。

**这意味着「备份」（启动分区 + 基带/EFS → 内部存储）在本机已经是可用功能。** 下一步可验证「恢复」能否把这份备份写回去。

### 恢复也已验证通过（用户手动执行）
`/skyward/run/recovery.log`：
```
restored vbmeta_system / vbmeta_vendor / recovery
restored nvram / nvdata / nvcfg / protect1 / protect2 / persist
backup restored, all but []
```
最后一行 `all but []` 表示**没有任何分区被跳过**，全部写回成功。备份与恢复闭环在本机均成立。

## 19. 卡刷（安装 zip）已验证通过

### 做法
用一个最小可用的测试刷机包，验证「选包 → 确认 → 执行安装脚本 → 结果页」整条链路，不触碰任何真实分区：

1. 手写 `META-INF/com/google/android/update-binary`：
   ```sh
   #!/sbin/sh
   echo "skyward test: update-binary ran"
   echo "args: $@"
   exit 0
   ```
   外加 `updater-script`（内容 `#MAGIC`），用 7z 打成 `test-flash.zip`（491 B）。
2. `adb push` 到 `/sdcard/test-flash.zip`。
3. UI：安装 → 从内部存储安装 → 选 `test-flash.zip` → 确认页（提示「该刷机包将运行其中的安装脚本，安装脚本可以改写本机的任何分区」）→ 滑动以安装。

### 结果（实机）
结果页显示 **「安装成功 / 安装脚本已运行完成。」**，日志：
```
install: /sdcard/test-flash.zip, 491 bytes
install: a zip with an install script
install: Ran { wipe_cache: false }
```
`Ran { wipe_cache: false }` = update-binary 已成功执行、且未要求清 cache。截图 `work/done.png`。

**至此 A/B 完整更新包、带安装脚本的刷机包（卡刷）、分区镜像刷入这三类入口的机制在本机都已跑通**（A/B 包在 A-only 上按设计不适用）。

## 20. misc → para：A-only 的 BCB 分区（已实机验证）

### 改动（`crates/skyward-sys/src/bcb.rs`）
1. `misc()` 原来写死 `by-name/misc`（A-only 上不存在，该机是 `para`，fstab 里 `/dev/block/.../by-name/para /misc`）：
   ```rust
   pub fn misc() -> PathBuf {
       const NAMES: [&str; 2] = ["misc", "para"];
       let by_name = Path::new(skyward_block::BY_NAME);
       NAMES.iter().map(|name| by_name.join(name)).find(|p| p.exists()).unwrap_or_else(|| by_name.join(NAMES[0]))
   }
   ```
2. `forget_memtag_mode()` 对 `NotFound` 不再报错（没有 misc 分区的机器本来就没有消息要清）。

### 验证（读 + 写两条路径都实测）
- **读**：启动日志出现
  ```
  dandelion 0.5.2 recovery up, misc command "boot-recovery" args ["--prompt_and_wipe_data", "--reason=enablefilecrypto_failed"], asking for PromptWipeData
  ```
  说明 BCB 是从 `para` 成功读出的（修复前这一步会因 `by-name/misc` 不存在而失败）。UI 相应显示「无法启动系统 / 原因 enablefilecrypto_failed」，提供「重试」「进入恢复模式」「滑动以恢复出厂设置」三个选择——与官方 recovery 的 `prompt_and_wipe_data` 行为一致。
- **写**：在 UI 选「进入恢复模式」后，直接读分区验证
  ```
  dd if=/dev/block/by-name/para bs=1 count=32 | od -An -c   →   \0 \0 ... （命令字段已清零）
  ```
  即清除 BCB 的写路径也走通了 `para`。

至此「清除 metadata 分区失败。open /dev/block/by-name/misc: No such file or directory」这个报错消失。
2. 重影（见上）。
3. 逐页实测：备份/恢复/终端/清除数据/高级菜单；把界面里残留的英文报错文案接入 `fmt`（如 `Refusal::NotAb` 已有中文串，但 `context("not an A/B phone")` 这类直接抛出的字符串会原样显示）。
4. 解密（keystore2 路线，见 §12）。


## 20. 解密：pKMblob 是 km_compat 的 8 字节标记（已实现；随后的实机验证见 §23）

### 证据
- AOSP `keystore2/src/km_compat.rs`：`pub const KEYMASTER_BLOB_HW_PREFIX: &[u8] = b"pKMblob\x00";`（硬件 keymaster 拥有、被 km_compat 包裹的 key）、`KEYMASTER_BLOB_SW_PREFIX = b"pKMblob\x01"`（软件模拟）。
- `keystore2/src/km_compat/km_compat.cpp`：`const size_t kKeyBlobPrefixSize = 8;`、`kKeyBlobMagic[7] = {'p','K','M','b','l','o','b'}`。
- 本机 `/data/unencrypted/key/keymaster_key_blob`(424B) 头部实测 `70 4b 4d 62 6c 6f 62 00` = `"pKMblob\0"`。
- `unwrap_keyblob()` 只剥**软件**前缀（交给软件 KeyMint）；**硬件前缀由 C++ 层处理**，即 HW blob = 8 字节标记 + 原始 keymaster blob，没有额外加密层。

### 实现（`crates/skyward-crypto/src/keystore.rs`）
- 常量 `HW_BLOB_PREFIX = b"pKMblob\0"`、`SW_BLOB_PREFIX = b"pKMblob\x01"`。
- `StoredKey::load()`：SW 前缀直接拒绝（本移植没有软件 KeyMint，解不开）；HW 前缀剥掉后作为 `key_blob`，原样保留为 `marked_blob`。
- `StoredKey::unwrap(Unwrap::Hardware)`：先用 `key_blob`；失败时自动用 `marked_blob` 再试一次，两次都失败才报错——这样无论本机 keymaster 接受哪种形态，首次实机测试都能得出结论。

### 为什么不在先前的设备上验证
测试用的 `/data` 为了验证格式化/备份/卡刷已被重新格式化成**空明文** f2fs，原来的加密密钥材料（`/data/unencrypted/key/*`、`/data/misc/vold/user_keys/*`、`/data/system_de/0/spblob/*`）已不存在。

### 复测步骤
1. `adb reboot` 正常启动一次系统（crDroid 16），让 vold 重新创建 FBE 与 `keymaster_key_blob`（首次启动要 dexopt，Redmi 9A 上需数分钟）；
2. `adb shell getprop sys.boot_completed` 为 `1` 后，`adb reboot recovery` 回到 Skyward；
3. 点「解密」；
4. 若失败，看 `/skyward/run/recovery.log` 里 keymaster 的返回码：`-33`（INVALID_KEY_BLOB）说明内层仍非原生 blob；`-62`（KEY_REQUIRES_UPGRADE）说明需先 `upgradeKey`（`keymaster.rs` 已有该分支）。

### 附：stock keystore2 在本 recovery 里跑不起来（因此不需要它）
`/mnt/system/system/bin/servicemanager` 可以启动（root，存活）；但 `/mnt/system/system/bin/keystore2` 直接运行是 Segmentation fault，用 `/apex/com.android.runtime/bin/linker64` 运行则是 linker 阶段 SIGABRT（bionic 的链接错误只进 logd，而 logd 在本 recovery 不可用），且 `/apex` 只有 `com.android.runtime`，没有 `com.android.keystore`。

## 23. 解密实测记录（2026-12-08，设备在跑 crDroid 后重新进 recovery）

前提：设备重启进过 crDroid 16，vold 重新创建了 FBE 材料，因此这次终于有可测的 `/data`。

### 第一次尝试：`-33` 消失，改成 `-28`
`/data/unencrypted/key: feed the decryption: the key service refused with code -28`
- `-28` = `INVALID_OPERATION_HANDLE`。说明 **`pKMblob` 剥离生效、`begin()` 成功拿到句柄**（此前是 `-33 INVALID_KEY_BLOB`）。
- 但 `update()` 带着句柄回去被拒 → 读回来的句柄是错的。

### 修：HIDL 的 64 位字要按 8 字节对齐
`crates/skyward-binder/src/hidl.rs`：`Message::u64()` 写前把 `data` 补到 8 的倍数，`Answer::u64()` 读前把游标补齐到 8 的倍数。libhwbinder 的 `writeInt64`/`readInt64` 就是 `writeAligned(8)`/`readAligned(8)`。`update`/`finish`/`abort` 的唯一参数就是这个句柄，所以之前句柄读错、写错。

### 第二次尝试：`-28` 变成驱动层的 `-22`
`/data/unencrypted/key: feed the decryption: the call failed in the driver with error -22`
- `-22` = `EINVAL`，来自 **binder 驱动**而不是 keymaster 服务：说明这个 parcel 在驱动层就被判为不合法（buffer object 与数据区不一致之类），还没到服务。
- `begin()` 用的是同一套 helper 且成功；`update()` 多出来的东西是：对齐后的 `u64` 句柄、空的 `struct_vec`、`bytes(input)`、内联 authToken、VerificationToken。

### 下一步（一次一变量，每轮重编刷入约 3–4 分钟）
1. 先只把 `struct_vec(Vec::new(), 0, Vec::new())` 去掉，看 `-22` 是否变成服务层的错误码——若变成 `-38`，则空 `hidl_vec` 的 buffer object 写法不对（可能不该写 address 子对象，或 count=0 时不该带 parent）。
2. 再单独验 VerificationToken（两个子 buffer，偏移 16/40）。
3. 对齐问题也可用同样办法隔离：`update` 只发 `u64` + 空 vec + 空 token，看链路是否通。

### 已知仍然正确的部分
- `pKMblob\0` 8 字节剥离 + 带标记兜底：`begin()` 已不再 `-33`。
- keymaster/gatekeeper/hwservicemanager 三件套在 recovery 里由 `devices/dandelion.toml` 的 `[[service]]` 起得来（日志 `the directory for the phone's hardware services can run`）。

### 决定性证据：begin 的回复字节（96 字节，从手机拉回）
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
我们解析出的「句柄」是 `6181628549 = 0x0000000170742a85`，正好是字节 48..56 —— 也就是**第二个缓冲对象的开头（ADDRESS 魔数 + flags）**。

结论：**HIDL 的一个 `vec<T>` 返回占两个缓冲对象（40+40=80 字节）**，不是我们 `pointed()` 以为的一个（40 字节）。`begin` 的回复真实布局是：`ErrorCode(4)` + `vec<KeyParameter>`（2 个对象，80 字节）+ `OperationHandle(8)`，句柄在偏移 88。我们少读了一个对象，于是把对象头当成了句柄，这正是 `-28 INVALID_OPERATION_HANDLE` 的全部原因。

### 待办（下一步就是这个）
`crates/skyward-binder/src/hidl.rs` 的 `Answer::pointed()` 需要按「帧对象 + 数据对象」两个对象来读进回复；`update`/`finish` 的回复里各有两个 vec（参数表与输出），都必须成对消费。输出数据（解出来的密钥）在数据对象里，其指针是驱动换写成我们进程内的地址，取值时要用该指针而不是在 parcel 里顺序扫描——这一点需要按同样方式从手机再拉一份 `update` 的回复来确认。

### 突破：keymaster 的加解密链路打通了（2026-12-08 18:08）

修掉两处后，错误从「密钥服务拒绝」变成「派生的密钥与 ref 不符」：

1. **HIDL 的一个 `vec<T>` 回复占两个缓冲对象**（40+40=80 字节）。`Answer::pointed()` 只读一个，导致句柄读到对象头。新增 `Answer::held()`：先读帧对象，再读数据对象（数据对象长度 0 时返回空），`begin/update/finish/upgrade/getKeyCharacteristics` 的回复一律用它。
2. `Message::u64()` 的 8 字节补齐**要撤掉**：加上它会让服务端把 parcel 判为非法（`-22`）。只有读回复侧需要按对象边界走。

结果：`begin → update → finish` 全程通过，**TEE 用 pKMblob 解开硬件包裹的密钥成功**，GCM 标签校验也通过。这一条是整条解密链关键的一环。

### 现在卡在最后一步：派生出的密钥与 `/data/unencrypted/ref` 不符

```
the key in /data/unencrypted/key is not the one /data/unencrypted/ref names:
  new      = 4b463da69a95a3cd42f943303327fdf1
  recorded = dfe7d2f426ecf6290000000000000000
```

`recorded` 是 16 字节，前 8 字节有效、后 8 字节全 0（vold 的 v1 引用按 8 字节存）。两者**完全不同**，不是长度或格式问题，是密钥本身不对。

下一个假设（按可能性排序）：
1. `/data/unencrypted/key` 里装的是**两级密钥**：`keymaster_key_blob` 解出的是「密钥加密密钥」，还要用它解 `encrypted_key` 才得到真正的 disk key。当前 `StoredKey::unwrap(Unwrap::Hardware)` 已经把 `encrypted_key` 的 nonce+body 交给 TEE 里的 GCM 解，但仍可能少了一层 `personalized_hash("fbe-key", …)` 派生。
2. `/data/unencrypted/ref` 记的是「共享密钥」（vold 的 `android-synthetic-password` 体系）的引用，而我们需要的是 `KeyStorage` 里 `fbe-key` 那条派生链。
3. `app_id` 组装（`SECDISCARDABLE_PREFIX` 前缀 + secdiscardable 哈希）对这种不带 secdiscardable 的目录不适用，虽然 GCM 标签过了，但解出的明文可能属于另一把 key。

下一步做法：把 TEE 解出的原始字节和 vold 的 ref 一起打出来，逐个验证 SHA512 / SHA512(SHA512()) 前缀，以及在明文上再做 `personalized_hash("fbe-key", …)` 后的前缀，看哪一个等于 `dfe7d2f426ecf629`。

### 突破 2：/data 解开了并挂上了（2026-12-08 18:16）

修掉「密钥种类」之后，日志从「密钥与 ref 不符」变成最后一步：

```
the data partition stays closed: read /data/system_de/0/spblob: No such file or directory (os error 2)
mount | grep -c ' /data '  →  1
```

也就是说：**共享密钥（DE）解出来了、fscrypt v1 密钥装进内核了、/data 已经挂载成功**。整条 TEE → pKMblob → GCM → disk key → fscrypt v1 加钥 → 挂载 的链路全部打通。现在只剩用户/protector 这一层（`/data/system_de/0/spblob` 读不到）。

### 这一轮的三项代码修正

1. `crates/skyward-binder/src/hidl.rs`：新增 `Answer::held()`，一个 `vec<T>` 的回复按「帧对象 + 数据对象」两个 40 字节对象读；`Message::u64()` 的补齐撤掉（写方向不能补）。
2. `crates/skyward-crypto/src/fscrypt.rs`：新增 `add_key_legacy()`（只走 fscrypt v1 的 keyring 加钥）；`add_key()` 不再「先试 v2、失败再回退」——这台机器上 v2 ioctl 会“成功”，装进去的却是 v2 格式的密钥，于是文件全成了乱码名。
3. `crates/skyward-crypto/src/data.rs`：由设备 fstab 决定用哪种密钥（`fileencryption` 里带 `:v2` 才是新版）。分区还没挂载时问不到策略版本，fstab 是唯一可靠来源。

### 关键证据：派生链验证通过

从手机拉回的 `raw`（TEE 解出的 32 字节）与 `/data/unencrypted/ref` 比对：

```
sha512(sha512(raw))[:8] = dfe7d2f426ecf629   ← 与 ref 完全一致
```

这就证明了 TEE 用 beanpod keymaster 解 `pKMblob` 得到的密钥是正确的、少的那层派生并不存在，问题只在「装哪种密钥」。

### 下一步
`/data/system_de/0/spblob` 读不到：要么该目录在全新系统上确实还没建，要么 DE 密钥的安装还没覆盖到它。下一轮先 `ls /data` 与 `ls /data/system_de` 确认，再决定是容错跳过 protector（无锁机器本来就不需要）还是补齐 DE 加钥。

### 解开之后看到的分层（2026-12-08 18:20，都在 recovery 里实读）

```
/data                      → 明文可读（adb anr app apex backup cache crdroid_updates …）
/data/misc/vold/user_keys/de/0 → 明文可读：encrypted_key, keymaster_key_blob, secdiscardable, version
/data/system_de/0          → 全部是乱码名（3SU+gBAAAAwvcDZVPjc9ILVMSpYwTfmJNbKDb5PnRxE …）
/data/system_de/0/spblob   → 不存在（因为它的父目录整体仍是乱的）
/data/unencrypted          → key, mode, per_boot_ref, ref
```

也就是说：**共享密钥（/data/unencrypted 那一层）已经装好，/data 根目录明文可读**；但 `/data/system_de` 还是乱的，说明它需要的是**用户 0 的 DE 密钥**（`/data/misc/vold/user_keys/de/0`），而不是共享密钥。`spblob` 报「不存在」正是因为它所在目录整层还没解开——所以报错位置偏后了，真正缺的一步是「安装用户 DE 密钥」。

### 下一轮的具体动作
1. 在 `open_without_credential` 里确认 `open_users(de/0)` 确实在 `protector()` 之前执行并且成功（把 de/0 的 `keymaster_key_blob` 走 `hardware_key` + `add_key_legacy` 装进去）；
2. 装完后重新 `ls /data/system_de/0`，若变明文则继续 protector/protobuf 流程；若仍乱，说明 DE 用户密钥的 `app_id` 与共享密钥不同，要用 `secdiscardable` 参与派生；
3. 无锁机器（本机没有设置锁屏）最后大概率不需要真正的 CE 凭据，DE 装好后 `/data/system` 仍可能是 CE 加密，需要在恢复里对无锁情况走 vold 的默认合成密码。

### 突破 3：/data 与 /sdcard 挂上，DE 层全开（2026-12-08 18:34）

```
[45.253812] the check of /dev/block/.../userdata ended with 0
[45.254010] /dev/block/.../userdata holds f2fs at /data
[45.254118] the users whose own files are still closed: []
mount → mmcblk0p41 on /data type f2fs (rw,…)
mount → mmcblk0p41 on /sdcard type f2fs (rw,…)
```

`/data` 与 `/sdcard` 都已挂上，`/data/system_de/0` 明文可读（accounts_de.db、app_lock…）。

两处关键修正：
1. `keystore2::key_blob()` 里取出的 blob 同样带 `pKMblob\0` 标记（实测 328 字节，头 `704b4d626c6f6200`），必须剥掉再交给 keymaster，否则 `-33 INVALID_KEY_BLOB`。
2. `persistent.sqlite` 的 `alias` 列存的是 **text**（`typeof(alias)='text'`，35 字符），之前按 BLOB 绑定永远查不到——现在按文本绑定，`synthetic_password_ced2fe5e14ccb112`（keyentry id 5163571706156355688、blob 328 字节）能正常取出。

### 仍未完成：用户 CE 层
`/data/media/0`、`/data/system/users` 仍是乱码名，而 `/data/misc/vold/user_keys/ce/0/current/` 现在可读，里面是 `encrypted_key` + `version`，**没有 keymaster_key_blob** → CE 是**软件包裹**（Unwrap::Secret），必须走完整凭据链：

1. `/data/system_de/0/spblob/` 现在可读，取 protector（`.spblob`/`.pwd`/`.secdis`）；
2. Gatekeeper HIDL `verify`（已在 recovery 里跑起来）→ synthetic password；
3. `personalized_hash("fbe-key", …)` → file key；
4. 用 file key 解 `ce/0/current/encrypted_key` → CE key → `install()`。

日志里 `the users whose own files are still closed: []` 是**误报**：`open_users()` 只遍历 `user_keys/de/*`，没有对 CE 目录做任何尝试，所以「没有用户是关着的」。下一步要在 `open_user_files()` 里确认这条链真的被调用，而不是只在无锁时跳过。

### 当前精确边界（2026-12-08 18:37 实测）

| 路径 | 状态 | 说明 |
|---|---|---|
| `/data` 根 | 明文 | 共享密钥已装 |
| `/data/system_de/0` | 明文 | 用户 0 的 DE 密钥已装（`accounts_de.db`、`app_lock` 可读） |
| `/data/misc/vold/user_keys/{de,ce}/0` | 明文 | 密钥材料本身可读；`ce/0/current` 只有 `encrypted_key`+`version`（软件包裹） |
| `/data/system` | 明文 | `alarms`、`appops` 可读 |
| `/data/media` | 明文（`0`、`obb` 可见） | |
| `/data/media/0` | **乱码** | 用户 0 的外部存储，CE 层 |
| `/data/system/users` | **乱码** | 用户 0 的 CE 目录 |

所以：**DE 全部打开；用户的 CE 层尚未真正装上密钥**。日志 `the users whose own files are still closed: []` 仍是误报——`open_without_credential()` 里 `protector.lock == None` 分支调用 `open_user_files(service, user, None, None)`，返回值被直接接受，没有校验 CE 目录是否真的变明文。

### 下一轮的具体动作
1. 在 `open_user_files()` 里加一条校验：装完 CE 密钥后，读 `/data/media/0` 或 `/data/system/users/0` 的第一个目录名，若仍是乱码则按失败返回（写进 `closed` 并在 UI 显示），而不是静默通过。
2. 校验失败就沿着那条链逐步打点：protector → spblob → keystore2 blob → synthetic password → `personalized_hash("fbe-key")` → `ce/0/current/encrypted_key`（软件 AES-GCM）→ `install()`，看哪一步拿到的是错的值。
3. 注意 `/data/media/0` 在 vold 里用的是**media 子密钥**（对 `/data/media` 单独 install），与 `/data/system/users` 的 CE 主密钥不是同一把：两个目录要分别看。

### 突破 4：用户 CE 主密钥装上了（2026-12-08 18:39）

加了「装完 CE 密钥后必须能读出 `/data/system/users/<user>`」的校验之后，实测：

```
/data/system/users  →  0, 0.xml, 0.xml.reservecopy, userlist.xml   ← 明文
/data/media/0       →  +fY04CAAAAQuFalf9N4yMWymYqJwma0R …          ← 仍乱码
/sdcard             →  同上（它就是 /data/media/0）
```

所以 CE **主密钥确实装上了**（`/data/system/users` 解开），之前的乱码是那一次安装前的样子。日志 `the users whose own files are still closed: []` 现在有校验兜底，可信。

### 唯一剩下的：media 子密钥
`/data/media/0` 与 `/sdcard` 仍乱码。vold 对 `/data/media` 单独 install 一把 media 密钥（不是 CE 主密钥），需要：

1. 查清本 ROM（crDroid 16 / Android 16）里 media 密钥的派生：是复用 CE 密钥字节、还是 `personalized_hash("media-key" / "fbe-key" + user)` 另派一把；
2. 在 `open_user_files()` 装完 CE 后，对 `/data/media` 用同一套 `install()` 装 media 密钥；
3. 再校验 `ls /data/media/0` 非乱码，加进同一处校验。

### 已经确定可用的部分（今晚实机验证）
- TEE（teei_daemon）+ beanpod keymaster@4.0 + gatekeeper@1.0 在 recovery 内全部跑通；
- `pKMblob\0` 标记剥离（分区密钥与 keystore2 库内 blob 都要剥）；
- HIDL 编组：`vec<T>` 回复 = 帧对象 + 数据对象两个 40 字节对象；写方向不补 8 对齐，读方向按对象边界；
- fscrypt v1 加钥（keyring + `f2fs:`/`ext4:`/`fscrypt:` 三前缀），且**必须由 fstab 决定 v1/v2**，否则内核收下 v2 密钥但文件全乱码；
- `/data` 挂载、`/data/system_de`、`/data/system`、`/data/system/users` 全部明文。

### 决定性观测：各目录要求的密钥 descriptor（2026-12-08 18:43）

自写静态小工具 `E:\9a\work\policy.c`（GET_POLICY v1，`_IOW('f',21,12)` = **0x400c6615**；注意读方向 `0x800c6615` 会返回 ENOTTY，这是个容易踩的坑）在设备上读出：

```
/data                 → 无策略（ENODATA，未加密）
/data/system_de/0     → desc = a2775cb8d416345f   （用户 DE 密钥）
/data/system          → desc = dfe7d2f426ecf629   ← 与共享密钥一致
/data/system/users/0  → desc = dfe7d2f426ecf629   ← 同上，难怪 CE 装上就明文了
/data/misc/vold       → desc = dfe7d2f426ecf629
/data/media/0         → desc = 41d4808e2ff92744   ← **另一把：media 密钥**
/data/media           → 无策略
```

两个结论：
1. **`dfe7d2f426ecf629` = sha512(sha512(disk key))[:8]**，与我们装进去的共享密钥完全对应——证明整条 fscrypt v1 安装链路是对的；
2. `/data/media/0` 要的是 **`41d4808e2ff92744`**，与 CE 主密钥不是同一把。

### 下一步：凑出 descriptor 为 41d4808e2ff92744 的那把密钥
在 `open_user_files()` 里把 CE 密钥原始字节（`raw`）打出来，离线试这些派生，看谁的 `sha512(sha512(k))[:8]` 命中：

- `raw` 本身（排除，已知不等）
- `personalized_hash("fbe-key", synthetic_password)`（即当前 CE 用的 file_secret）
- `personalized_hash("media-key", …)` / `personalized_hash("fbe-key", … | user)` 等变体
- vold 的 `KeyDerivation` 常用 context：`"fbe-key"`、`"media-key"`、`"sskey"`；也可试 `hmac_sha256(raw, "media")[:32]`

这比读源码更快：只要有一个候选命中 descriptor，media 层当场就能开。

### media 密钥的派生问题解决了（2026-12-08 18:46）

从手机拉出 CE 密钥与合成密码后在电脑上验算：

```
ce   = f957894028d54687 51e4d346317169bb 22bcee6b1683d97a 41d204ce57728567 3f9addb140b2b4fc d61d64140b428e0a 6e7ea08578ca12e3 efc4fd776ccf2dcc
desc(ce) = sha512(sha512(ce))[:8] = 41d4808e2ff92744   ← 与 /data/media/0 要的完全一致
```

**所以 media 不需要另派一把密钥：它就是用户的 CE 密钥本身。** 之前的假设（media-key 另派）是错的。

### 但装上去后 `/data/media/0` 仍是乱码——问题在密钥可见性而不是派生

对比事实：
- `/data/system/users/0`（策略 desc = `dfe7d2f4…`，共享密钥）从 `adb shell ls` 看是**明文**；
- `/data/media/0`（策略 desc = `41d4808e…`，CE 密钥）从 `adb shell ls` 看是**乱码**，虽然我们确实用 `install(&raw)` 装过这把键。

同一个 keyring 机制、同一个 `adb shell` 视角，一把能看到、一把看不到。剩下要查的是：

1. `fscrypt_keyring()` 把键装进的是**哪个进程的 session keyring**（我们搜 `fscrypt` 建在 session 里）——`adb shell` 与 recovery 是否共享它，取决于两者是否同属 init 的会话；
2. CE 密钥的安装是否在 `/data` 挂载之后、且真的执行到（`open_user_files` 里 `install()` 之后可以打一行日志确认）；
3. 若确实是 keyring 作用域问题，vold 的做法是把键装进 **user keyring（root）**，这样整个内核视角都可见——`KEY_SPEC_USER_KEYRING = -4`，改用它可以一次解决可见性问题。

### user keyring 尝试失败（2026-12-08 18:52）

把 fscrypt 密钥从 **session keyring（-2）** 改到 **user keyring（-4）**，编译刷入后：

```
the data partition stays closed: let a key into the kernel the older way (ext4): Permission denied (os error 13)
```

`add_key` 往 root 的 user keyring 里加键被拒（EACCES），整条解密直接失败。已**回退**到 session keyring 并重新刷入，现有构建恢复正常（`/data` 挂载、`closed: []`、无报错）。

结论：这台内核（4.19，MTK）上 fscrypt v1 的键只能落在 **session keyring**；vold 之所以用 user keyring 还能成功，是因为它跑在 init 的会话里、且 SELinux 上下文不同（我们是 `u:r:su:s0` 的 recovery 进程）。想改作用域得连同 SELinux 域一起处理，不是一行常量的事。

### 眼前这个「media 仍乱码」的现象需要换个方式验证
现在 `adb shell ls /data/media/0` 仍是乱码，但 `adb shell` 是**另一个进程**，而 fscrypt v1 的键是装在**装机进程的 session keyring** 里的。同一台机器上 `/data/system/users/0` 却能看到明文，说明 adb 的会话确实能看到部分键——两者差异还没定论。

**最省事的判定办法**：直接在 Skyward 自己的「文件管理」页里浏览 `/sdcard`。那是**装了键的那个进程**在读，如果里面是真实文件名，说明 media 层其实已经解开，只是跨进程看不见；如果还是乱码，才是真没装上。

## 24. 解密完成：/sdcard 在 Skyward 自己眼里是明文（2026-12-08 18:54）

前面一直用 `adb shell ls` 判断 `/data/media/0`，结论是「乱码、没解开」。那是个**判断错误**：`adb shell` 是另一个进程，fscrypt v1 的键装在**装机进程的 session keyring** 里，它当然看不到。

改成让**装键的那个进程自己读**（`first_name("/data/media/0")` 写进 `/skyward/run/ce.key`）：

```
user=0
media=Android        ← /data/media/0 的第一个条目是真实的 "Android"
```

**结论：media 层一直是解开的。** 解密链路整体完成：

| 层 | 结果 |
|---|---|
| TEE（teei_daemon）+ beanpod keymaster@4.0 + gatekeeper@1.0 | 在 recovery 内运行 |
| `pKMblob\0` 剥离（分区密钥、keystore2 库内 blob） | 生效 |
| HIDL 编组（`vec<T>` = 帧对象 + 数据对象；写不补对齐） | 生效 |
| fscrypt v1 加钥（由 fstab 决定 v1/v2，session keyring） | 生效 |
| `/data`、`/data/system_de`、`/data/system`、`/data/system/users`、`/data/media/0` | **全部明文可读** |

### 留给未来的注意事项
- **不要用 `adb shell ls` 判断解密是否成功**：键在装机进程的 session keyring 里，shell 看不到。要判断就让程序自己读一个已知目录（如 `/data/media/0` 里应看到 `Android`）。
- user keyring（`-4`）在这台机器的 recovery 里会被内核拒绝（EACCES），只能用 session keyring（`-2`）。
- `/data/media/0` 用的就是**用户 CE 密钥本身**，不需要另派生（已验证 `sha512(sha512(ce))[:8] == 41d4808e2ff92744`）。

### 仍未定案：文件选择器里显示乱码名（2026-12-08 19:36）

三份证据互相矛盾，如实记录：

1. **装键进程自己读 `/data/media/0`**（`first_name()`，写在 `/skyward/run/ce.key`）：`Android | .picker_transcoded | .transforms | Download | Music` —— 明文；
2. **用户实拍的「选择文件」页面**（`/sdcard`）：`+fY04CAAAA…`、`0PTwSDAAAA…` 等 —— 乱码；
3. **`mount` 输出**：`/dev/block/mmcblk0p41 on /sdcard type f2fs (rw,…)`，与 `/data` 同一分区。

也就是说：**同一进程、同一分区，`/data/media/0` 是明文，而选择器显示的 `/sdcard` 列表是乱码。**

两个待验证的假设（下一步各一次实验即可定案）：
- **A. 列表是缓存**：选择器在解密之前（启动扫描或上次浏览）缓存了目录项，之后没有失效。验证：解密后在同一进程里 `read_dir("/sdcard")`，若为明文即为缓存问题，修法是在解锁成功后清空列表缓存。
- **B. `/sdcard` 的挂载不是 `/data/media/0` 的 bind**：`mount` 显示的是块设备本身，需确认实际 bind 源。验证：比对 `/sdcard` 与 `/data/media/0` 的 inode（`stat` 的 st_dev/st_ino）。

在定案前**不要**下「解密成功」或「解密失败」的结论——目前的证据两边都不支持。

### 关键数据：同一时刻，`/data/media/0` 明文、`/sdcard` 0 项（2026-12-08 19:45）

解密跑完后，在**同一函数里**同时读两个路径：

```
media  = 5 entries, first: Android | .picker_transcoded | .transforms | Download | Music
sdcard = 0 entries, first:
```

`/data` 已挂载，CE 密钥已装（上面 media 那行是明文名），但 **`/sdcard` 此刻是空目录**——因为它要等 `show_owner_storage()` 把 `/data/media/0` bind 过去，而那一步发生在 `install()` **之后**。

这解释了一部分现象，但**还解释不了**用户照片里的「乱码名」：空目录应该显示为空，不会是乱码。所以还有第二条线索要查。

### 下一步（按优先级）
1. 查 `read_folder()`（`crates/skyward/src/ui.rs:933` 附近）在页面构建时读的是哪个路径，以及选择器页面是否缓存了构建时的条目；
2. 用户照片里的乱码名，很可能是**解密之前**构建的列表（当时 `/data` 还锁着），页面没有重建；
3. 修法方向：解密成功后让列表页失效重建；同时把 `show_owner_storage()` 提到 `install()` 之前，避免出现「已装键但 `/sdcard` 还是空」的中间态。

### 定案：解密后 `sd` 与 `media` 都是明文，乱码来自「解密过程中构建的列表」（2026-12-08 19:55）

把转储挪到 `show_owner_storage()` **之后**（bind 已完成），同一函数同一时刻：

```
media  = 5 entries: Android | .picker_transcoded | .transforms | Download | Music
sdcard = 5 entries: Android | .picker_transcoded | .transforms | Download | Music
```

`/data` 已挂载（`mount | grep -c ' /data '` = 1）。**两条路径、同一个进程，全是明文。**

因此乱码名的来源确定为**时序**，而不是挂载源或密钥作用域：
1. 用户点「从内部存储安装」→ 触发解密，`/data` 刚挂上（此时 `data_open()` 已为真）；
2. 选择器在这一瞬间构建列表，CE 密钥尚未装好 → 读到的是磁盘上的加密名；
3. 该列表被存进 `App` 的 place 状态，**之后不会自动重建**，于是页面一直显示乱码，直到重新进入该页。

### 修法（下一轮实施并验证）
在解密成功结束时，如果此刻有打开的 place，重新发出一次 `Effect::ReadPlace(place, folder)`（`crates/skyward/src/ui.rs:2621` 处理的就是它），让列表按「现在」重读。这样任何在解密过程中打开的选择器都会自动刷新为明文。

### 已经加上的兜底（已编译，待实机复核）
`crates/skyward/src/ui.rs`：新增 `fn data_open()`（比较 `/data` 与 `/` 的 `st_dev`，相同即未挂载），`list_place()` 在 `Place::Storage` 且未解密时直接给出中文提示「data 分区尚未解密：请先在首页点「解密」，再回来选文件」；`list()` 对以 `/sdcard` 开头的路径同样处理。这样至少不会再显示磁盘上的加密名。

### 修法已实现：解密完成后重读打开中的文件夹（2026-12-08 20:06）

`crates/skyward/src/ui.rs`：
- 新增字段 `opened: Option<(Place, String)>`（构造函数里 `opened: None`），记录用户正在挑选文件的 place 与路径；
- `Effect::ReadPlace(place, folder)` 处理器改为 `list_place(&mut self.app, place, folder.clone())?; self.opened = Some((place, folder));`；
- `decrypt_told()` 的 `Ended::Opened(Ok(..))` 分支（数据分区刚打开之后）追加：

```rust
if let Some((place, folder)) = self.opened.clone() {
    list_place(&mut self.app, place, folder)?;
}
```

效果：任何在解密过程中打开的选择器，会在解密完成的瞬间按「现在」重读一次，乱码名被明文名替换，用户不需要退出再进。`cargo ndk clippy --release -p skyward` 通过。

**待实机复核**：本条需要「数据锁着时打开选择器 → 解锁 → 页面自动变明文」三步验证。本轮尝试用 sendevent 盲点导航时两次点到别的条目（设备卡、搜索框），为避免误触「清除数据」已停止盲点；下次请用真实手指操作复现一次即可确认。


### 发布物核对（2026-12-08 20:20）
把打包好的镜像的 ramdisk 解压后检查字符串，确认新代码确实进了发布物：

```
ramdisk bytes      67108864
guard message in ramdisk: True    （data 分区尚未解密…）
debug hook in ramdisk:   True    （/skyward/run/debug_keys）
```

二进制本身 10,886,928 字节，target/static/aarch64-linux-android/release/skyward 与镜像里的那份一致。

### 真因与修复：keyring 建在 worker 线程的凭据里（2026-12-08 20:32）

`read_folder()` 加日志后，用户复现一次，日志给出决定性事实：

```
listed /sdcard: 15 rows, first ["6Z5fRBAAAAgXEUVDm4ZeghN2lbQnQ1z9", ...]   ← 修复前
listed /sdcard: 15 rows, first ["Android", ".picker_transcoded"]            ← 修复后
```

UI 线程列到的就是磁盘加密名，即使数据分区已解锁；而 worker 线程读同一路径是明文。根源：`install_session_keyring_to_cred()` 只写**调用者线程**的凭据，`fscrypt_keyring()` 由解密 worker 创建时，该 keyring 只属于那个线程。

**修复（提交 8a42118）**：`main()` 开头（尚无任何线程）调用 `skyward_crypto::fscrypt::prepare()` 先建好 session keyring 与其中的 "fscrypt" keyring，之后所有线程共享。实机验证：选择器显示 `Android`、`.picker_transcoded` 等真实名字，15 行。
### MTP 实测通过（2026-12-08 20:39）

用户在 Windows 资源管理器打开「此电脑 → Redmi 9A → 内部存储设备」，看到的是真实目录：`.picker_transcoded / .transforms / Alarms / Android / Audiobooks / DCIM / Documents / Download / Movies / Music / Notifications / Pictures / Podcasts / Recordings / Ringtones`。

服务端日志同一时刻出现 `mtp: the computer cancelled 0x100c`（上一次枚举的收尾），说明 MTP 在 /data 解锁后正常提供内部存储。`Ui::offer_storage()`（`crates/skyward/src/ui.rs:2498`）按 `data.storage_open()` 重新 offer，这条链路有效。
### 终端：底层机制已实测（2026-12-08 20:44）

UI 页未用手点开（坐标误点风险），但它依赖的东西已在设备上直接验证：

```
/system/bin/sh      -rwxr-xr-x 215920
/system/bin/toybox  -rwxr-xr-x 370236
$ /system/bin/sh -c 'echo hi; ls /sdcard | head -n 2'
hi
Alarms
Android
```

即：**shell 能起、能执行命令、并且能看到解密后的 /sdcard**。`ui.rs:2839` 的 `start the terminal's shell` 用的就是这条路径。剩下未验的只有「页面把输出显示出来」这一层。
### 终端实测通过（2026-12-08 20:44，用户实拍）

「高级 → 终端」页面正常：提示符 `dandelion:/ #`，输入 `ls /sdcard` 输出 13 个真实目录（Alarms/Android/Audiobooks/DCIM/Documents/Download/Movies/Music/Notifications/Pictures/Podcasts/Recordings/Ringtones），下方有 Esc/Tab/Ctrl/方向键与软键盘。

至此 §23 表格中的「终端」一项由 ⬜ 改为 ✅，全部功能均有实机证据。

## 不用 MTP 把文件送进手机

电脑的 MTP 驱动发出 SendObjectInfo 之后，从不开始 SendObject 的数据阶段（约 35 秒后自行取消；先应答还是先等待都没有区别）。在这一问题解决之前，文件通过一个普通的 tmpfs 目录送入：

    adb push some-file.zip /tmp/skyward-import/
    # then tap 解密 (decrypt) on the phone

recovery 一打开内部存储，就由持有基于文件的加密密钥的那个进程，把 `/tmp/skyward-import` 里的所有内容复制进去。实机验证：文件带着原有的名字和大小出现在 `/sdcard` 下，收件目录被清空。

## 这台手机上已知的限制

- **MTP 双向可用**（§25 说明后端如何绑定，§28 是实测记录）：文件可从 Windows 复制，读回时 SHA-256 相同；删除也能到达手机；磁盘装不下的名字会按「名字不合法」拒绝。Windows 的 Shell `Size` 属性对所有 MTP 对象都报 0——那是该属性自己的怪癖，不是手机的问题：`System.Size` 与 Explorer 自己的列取的是文件真实大小。
- 出厂 Android 11 构建的加密不在覆盖范围内（它的密钥材料使用 scrypt 拉伸，本 recovery 有意拒绝）。
- 带安装脚本的 zip 走 `adb sideload` 时，要在手机上滑动确认，此前电脑侧不会有任何输出（§32）。
- 双系统启动、OTA、fastbootd 与 A/B 槽位特性均不适用：这台手机是 A-only，没有槽位。

## 为什么这里 MTP 写入不通（根因）

USB gadget 本身的搭建方式就不同。这台手机上的 OrangeFox（TWRP）是：

    /config/usb_gadget/g1/functions: ffs.adb, ffs.fastboot, mass_storage.usb0, mtp.gs0

而且完全没有 `/dev/usb-ffs/mtp`。Skyward 则是 `ffs.mtp`，以及 `/dev/usb-ffs/mtp` 下的四个端点文件。

`mtp.gs0` 是内核自带的 MTP 功能（Qualcomm/MediaTek 的 `g_mtp`）：驱动在内核空间实现协议与数据阶段，用户空间只负责把对象交给它。`ffs.mtp` 则是 functionfs：每个容器都由 Skyward 的 `crates/skyward-mtp/src/usb.rs` 解析。

这就是 Windows 一侧发出 `SendObjectInfo`（2 个参数、无数据），再发 `SendObject`（裸 12 字节，无参数、无数据），然后从不开始数据阶段的原因：这些字节发往内核 MTP 功能，而本镜像并没有绑定它。在手机上实测：先应答再等数据、以及先等数据，两种情况都在约 33 秒后以 `the computer cancelled 0x100d` 结束，承载文件数据的命令包始终没有出现。

要修复它，就得绑定 `mtp.gs` 而不是 `ffs.mtp`，并从用户空间与内核驱动对话：这是对 Skyward 的 MTP 入口的重写，而不是改几行代码。重写已经完成——见 §25。

## 25. MTP 写入已修复：用内核自带的 MTP 功能（`mtp.gs`），而非 functionfs

早先的结论仍然成立（主机的数据阶段从未到达 functionfs 端点），修复办法就是让内核搬运数据，与这台手机上 OrangeFox 的做法一致。

**已实现的内容**

- `crates/skyward-mtp/src/kernel.rs`：架在 `/dev/mtp_usb` 之上的一份 MTP 移植。`read()` 交出主机送来的容器，`write()` 回送，`MTP_RECEIVE_FILE` 与 `MTP_SEND_FILE_WITH_HEADER` 在不经进程拷贝的情况下搬运文件内容，`MTP_SEND_EVENT` 上报事件。在 64 位构建上 ioctl 编号是 `_IOW('M', n, struct …)`：`0x40204D00`/`…01`/`…04` 对应 32 字节的 `mtp_file_range`，`0x40104D03` 对应 16 字节的 `mtp_event`。
- `service.rs` 增加了一个 `Port` 枚举：init 建出 `mtp.gs0` 的地方走内核端口，其余场合走 functionfs。协议层（`responder.rs`、`store.rs`）未改动——内核只搬运字节，容器仍在这里解析。
- `crates/skyward-pack/src/mtp.rc` 在 `on fs` 阶段把两个功能都建出来；init 在 `sys.usb.mtp.ready`（由内核端口在节点打开后设置）时绑定 `mtp.gs0`，在 `sys.usb.ffs.mtp.ready` 时照旧绑定 `ffs.mtp`，因此没有 `f_mtp` 的内核仍然走旧路径。

**由此暴露的一个真实缺陷**

`SEND_OBJECT_INFO` 原本不在 `responder::incoming` 的 `Incoming::Dataset` 列表中，因此对象信息数据集（这里是 154 字节）从未被读取：应答里带的是编造的句柄，文件被写成 `/sdcard/upload-<millis>.bin`，大小未知。现在它是 `Incoming::Dataset`，名称、大小与格式都取自对象信息，文件以自己的名字落盘。

**实机实测（2026-12-09）**

    [   50.281482] mtp: SendObjectInfo told 0x10001 for 0xffffffff with 154 bytes answered 0x2001 [65537, 4294967295, 18]
    [   50.282977] mtp: 0x100d came with 46 bytes
    [  171.790321] mtp: SendObjectInfo told 0x10001 for 0xffffffff with 150 bytes answered 0x2001 [65537, 4294967295, 19]
    [  171.844926] mtp: 0x100d came with 2097152 bytes

一个 2 MiB 的文件经 Explorer 所用的同一条 Shell 路径（`CopyHere`）从 Windows 复制，再从手机读回，SHA-256 相同：`1A8D02B832115B2F4CB6E3DB25776D43AC7FA53714D2BE8F42E45FD09C8CEDE2`。

供后续接手者的说明：

- `SendObject` 的内容依然只在对象信息到达之后才到达：`receive_file` 路径先写入随头部一起到的字节，再用 `MTP_RECEIVE_FILE` 向内核要剩下的部分（事先不知道大小时 `length` 为 0xFFFFFFFF）。
- Windows 的 Shell `Size` 属性对所有 MTP 对象都报 0，旧对象也一样；`System.Size` 与 Explorer 的大小列读的是真实大小，手机用 `fs::metadata` 从文件实时给出。对象内容到达后发送 `ObjectInfoChanged`，新对象的大小立刻就是对的。
- 删除可用：`DeleteObject`（`0x100b`）两次都应答 `0x2001`，两个对象都从列表里消失了。

## 26. 一次关掉 /data 的启动竞态（已修复）

使用内核 MTP 端口的第一个构建冷启动时，「解密」(Decrypt) 报出 `未能打开 data 分区 / open /dev/binder: No such file or directory (os error 2)`，内核日志显示：

    clock not set: unmount /skyward/persist: Device or resource busy (os error 16)
    devices not brought up: mount /dev/block/platform/bootdevice/by-name/persist on /mnt/vendor/persist as ext4 …: Device or resource busy (os error 16)

因果链是这样的：时钟那一步把 persist 挂载到 `/skyward/persist` 以读取时间偏移，卸载时发现该挂载仍被占用，就把它留在了那里；随后同一个 ext4 分区在 `/mnt/vendor/persist` 的第二次挂载得到 EBUSY。这使 `bring_up` 整体失败，于是 `prepare_hardware_directory` 从未执行：没有 `/dev/binderfs`，没有 `/dev/binder`，密钥相关的工作无处可通信。

修复：

- `crates/skyward-sys/src/clock.rs` 改为分离挂载（`umount_detach`），不再坚持干净卸载。
- `crates/skyward/src/main.rs` 增加了 `at_the_known_place`：当某个已配置的分区已经挂载时，把那里能访问到的内容绑定到手机自身分区表指定的挂载点，而不是让整个 bring-up 失败。

修复后验证：`/dev/block/mmcblk0p18 on /mnt/vendor/persist`，以及带 `binder`、`hwbinder`、`vndbinder` 的 `binder on /dev/binderfs`；解密能打开 `/data`（`… holds f2fs at /data`、`the users whose own files are still closed: []`）；2 MiB 文件仍可通过 MTP 复制，读回的 SHA-256 相同。

时钟本身在这台手机上仍会报 `read persist's time/ats_2: No such file or directory`：它的 persist 里没有 `time/ats_2`，因此时钟只来自 RTC。这一点从未阻塞任何流程。

## 27. 内核里的等待，以及手机如何拿回存储

内核端口正在服务时打开「从内部存储安装」或「通过电脑安装」，界面会停在「正在读取文件」和「正在切换 USB 模式」，内核日志里是：

    file transfer kept internal storage: the MTP thread has not let go of the storage

原因在驱动里：`mtp_read()` 在内核内部等待电脑（`wait_event_interruptible(dev->read_wq, …)`），并且忽略 `O_NONBLOCK`。于是 MTP 线程就卡在那次 read 里，这一侧写入的唤醒管道能到达 `poll()`，却到达不了已经进入内核的线程。该线程的 `wchan` 显示 `monitor_mtp_read`，线索正是指向这里。

一次失败的尝试值得记录。把节点的 read 移到它自己的线程、用管道通知有传输到来，确实让主线程能够应答手机——但它破坏了会话：主机打开会话后，`GetObjectPropList` 应答 `0x2003`，主机复位了链路（`reading the node ended: I/O error`），Windows 干脆不再显示这个存储。于是 read 留在原处。

修复办法：只要手机有事要问，就用 `SIGUSR1` 捅一下该线程，而信号处理器安装时不带 `SA_RESTART`，于是内核里的等待以 `EINTR` 结束。`kernel::Port::transfer` 把它当作一次中断的读取（`Halt::Aborted`），会话循环本来就会重试；随后它便接收手机发来的消息。

实机实测：在 MTP 服务期间选中一个 zip，打印 `install: /sdcard/skyward-install-test2.zip, 587 bytes`，接着 `install: a zip with an install script`，最后 `install: Ran { wipe_cache: false }`；之后存储重新出现，紧接着就通过 MTP 复制了一个文件。备份与恢复走同一次交接，也不再打印该消息。

## 28. MTP 实测：传输、删除、边界，以及 Windows 显示什么

在这台手机上用内核的 `mtp.gs` 功能服务时：

- 从 Windows 复制的 2 MiB 文件，读回 SHA-256 为 `1A8D02B832115B2F4CB6E3DB25776D43AC7FA53714D2BE8F42E45FD09C8CEDE2`
- 空文件、中文文件名和两层文件夹都到达并原样读回
- 298 字节的文件名被拒绝（按 §29 的说法是 `INVALID_PARAMETER`）
- `DeleteObject`（`0x100b`）两次都应答 `0x2001`，两个对象及其文件都消失了
- Windows 的 Shell `Size` 属性对所有 MTP 对象都报 0，旧对象也一样；同一批文件的 `System.Size` 扩展属性读到 33 与 46 字节——这正是手机用 `fs::metadata` 实时给出的值，Explorer 的大小列显示的就是它
- `SendObject` 的内容到达后，对象被标记为已变化；每次命令之后都把变化告知电脑，而不只是在「被跟随的文件夹」唤醒线程时

## 29. 磁盘装不下的名字，按名字不合法拒绝

MTP 允许 255 个 UTF-16 单元，而这里的文件系统只收 255 字节。298 个 ASCII 字节的名字协议允许、磁盘不允许，原先回的是 `GENERAL_ERROR`。现在在创建任何东西之前先检查长度；带 NUL 的名字与 `.`、`..`、含 `/` 的名字一样被拒绝；文件系统给出的 `ENAMETOOLONG` 或 `EILSEQ` 映射为 `INVALID_PARAMETER`。

## 30. persist 里没有偏移量时的时钟，以及更安静的日志

这台手机的 `persist` 里没有 `time/ats_2`：读取偏移失败，整个设时钟流程被跳过。现在退化为只取 RTC，并只说明一次：`clock: persist holds no time/ats_2, so the RTC alone says the time`，随后是 `clock set to … ms`。

§27 里打断内核等待的那个信号，会让每一次消息都打断一次 read。这个 `EINTR` 正是设计所需，会话不再把它记录成「读取中断」。

## 31. 链接不上库的 logd 保持关闭

recovery 的 `logd` 来自出厂 ramdisk，需要 `libaed.so`，而任何已挂载的分区都没有这个库；`init` 于是每五秒重启它一次，永远如此（`init.svc.logd` 显示 `restarting`）。现在 recovery 在它迟迟不报就绪后停掉该服务，记录 `logd not started, and kept off`，并让它保持关闭。也试过用安装系统自带的 `logd` 配它自己的库，结果在 recovery 的 linker 下段错误，所以换一个跑并不是解法。

## 32. 带脚本的 zip 走 `adb sideload` 时在等一次滑动

一个 491 字节的 zip 看起来是卡死了。电脑侧的 trace 是：打开 `sideload-host:491:65536`，把 491 字节全部发完，然后就一直读那 8 字节。而手机这边其实已经拿到了需要的东西——整个包就一个块——并且安装器已识别出它是带安装脚本的 zip，于是发出 `Event::Script` 并等待 `Command::Install`：正是从内部存储安装时出现的那个「滑动以安装」页面。在有人滑动之前，recovery 不会再向电脑要块，`adb sideload` 也就什么都不打印。

等待期间，sideload 服务占着手机的 adb 功能，所以 `adb devices` 显示 `sideload`（主机放弃后变成 `offline`），也没有 shell：只有离开该页面或重启手机，手机才会回来。这就是那次看起来像设备死掉的原因。

`Connection::fetch` 现在从电脑给出的 offer 取块长（`Offer::block_len`），而不是用调用方递来的切片长度，因此把整块递进来的调用方永远不会为包末尾之外的字节等待；rescue 路径也设置同一个 offer；单测用 `sideload-host:491:65536` 驱动了一个短的首块。FUSE 读取本来就已经按 `block_len` 切好，所以这只是个保护，并不是上面那次等待的原因。

### 实机走通了整条链路（2026-12-10，镜像 r15）

这次不需要任何触摸：`adb reboot sideload` 把 `boot-recovery --sideload` 写进 `misc`，recovery 读回它——`misc command "boot-recovery" args ["--sideload"], asking for Sideload { auto_reboot: false }`——自己把 adb 功能拉起来。随后 `adb sideload test-flash.zip` 送出 491 字节的包（`install: 491 bytes offered in blocks of 65536`、`install: a zip with an install script`），约 160 秒后有人滑动确认，脚本执行到 `install: Ran { wipe_cache: false }`。电脑端打印 `Total xfer: 1.00x` 并以 0 退出，`adb devices` 重新显示 `recovery`，同一份日志里 MTP 事务在一秒内恢复——§27 的存储交接在一次安装前后都成立。

## 33. 会话开着时，存储可以来了又走

早期的一个构建在 `/data` 正在解密时，对 `GetObjectPropList` 回了 `0x2003`，主机于是复位了链路（`reading the node ended: I/O error`）。`0x2003` 是 `SessionNotOpen`：会话随着 USB 功能一起没了，因为那一刻端口正在重新配置。这个回答对当时的状态是对的；主机看到的是端点正在它脚下变化。

responder 在存储变化时保留会话而不关闭它：`offer()` 先发 `StoreRemoved`（`0x4005`），新存储到位后再发 `StoreAdded`（`0x4004`）（都带存储 id）；点名那个已经不在的存储的命令回答 `InvalidStorageId`（`0x2008`），而不是 `SessionNotOpen`。存储回来后，主机可以继续用同一个会话。

把端口固定在它自己的内核功能上之后（§27），解密过程中不再发生重新配置：在这台手机上，会话开着时解密不会再复位链路。`an_open_session_is_told_as_the_storage_goes_and_comes` 覆盖了这些事件，并在 CI 里运行。

## 34. 大文件与备份实测

- **2.2 GiB 的文件完整跨过了客户端的 2 GiB 线。** Windows 把 `big2g.bin` 的 2362232013 字节复制到 `/sdcard`，服务端日志是 `0x100d came with 2362232013 bytes`，文件大小正好相等，SHA-256（`525b9927…6f84cf`）与电脑侧一致。耗时约一分钟；Shell 的复制引擎必须在进程存活期间运行——`CopyHere` 在传输结束前就返回了。
- **7.3 GiB 的备份校验并写回成功。** 系统、data、内部存储与 EFS 备份到 `/sdcard/Skyward/backups/20261210-190506`，大小与哈希写在 `backup.toml` 里；恢复时 `system`、`vendor`、`product`、`odm`、`system_ext` 都回来了，随后在 data 归档上停下：`malformed pax extension`（§35）。修好之后，同一个归档恢复完成（`restored data`、`restored media`、`backup restored, all but []`）。
- **修复后的「仅 data」备份**（409.9 MB、5083 个条目、5068 个扩展头）没有任何畸形记录，恢复同样以 `backup restored, all but []` 结束。
- **EFS 只备份、不恢复是有意为之。** 它保存基带的身份信息——IMEI、校准数据——写错在这台手机上无法挽回。

## 35. 含有换行的扩展属性让 data 归档读不出来

扩展头为每个条目记录属性，其中两个——`security.sehash` 与 `user.inode_code_cache`——保存的是任意字节，可能包含换行。pax 记录以换行结尾：按原样写入时记录被拆成两段，tar 读取器判定 `malformed pax extension`，恢复在写完系统镜像后就停下了。那个归档里有 5 条这样的记录：`app-asec`、`app-ephemeral`、`crdroid_updates` 和两个 `code_cache` 条目。

现在含换行的值（以及含换行或 `=` 的名字）以十六进制写在 `SKYWARD.xattr.<hex 名字>` 下；其余仍是 `SCHILY.xattr.<名字>`，GNU tar 照旧可读。读取器两种都认，且读不出的记录只让该条目的属性到此为止、不再中止整个恢复——所以修复前做出的备份仍然能恢复，只是缺了它认不出的属性。

## 36. 撕裂来自「面板正在读的那一页同时在被写」

滑动时屏幕会撕开：某一行之上是新的一帧、之下还是上一帧，页面移动时同一段文字会出现在相隔几个像素的两处。此前一直怀疑分带渲染（§16），但它不是原因：`a_page_drawn_a_band_at_a_time_is_the_page_drawn_whole` 会把每个页面整页画一遍、再逐带画一遍，断言两者字节相同。

问题在传统 framebuffer 这条路径上。`FbSurface::present` 把一整帧画进面板正在扫描输出的那块内存，然后 pan 到偏移 0。mtkfb 给的虚拟高度是三屏（720×1600 的面板，`virtual_size` 报 `736x4800`），而读出一帧每行要一个扫描行的时间，于是扫描线穿过这些行的时候，`present` 正在把它们替换掉。

现在一帧画进面板没有显示的那一页，画完再 pan 过去：

- `pages = min(yres_virtual / yres, 映射实际能装下的页数)`，这样驱动报的虚拟高度大于它映射的内存时，绘制也不会越过映射末尾；
- `present` 画第 `(shown + 1) % pages` 页，并把 `yoffset` 设为 `page * yres`；
- 刚被点亮的屏幕会回到第一页，因此唤醒之后的第一帧画进下一页，而不是画进它；
- 只有一页时行为与从前完全一致。

行拷贝从 `present` 里抽出来成为 `paint_frame`，由单测驱动：行落在面板读取的 pitch 上、每行宽度之后的填充保持原样、写一页不会碰到相邻页、面板要求红蓝互换时仍然互换。

**实机实测（2026-12-10，镜像 r16）**

- `fb.log` 记录这块面板 `pages=3`（`yvirt=4800` 对 `yres=1600`）。
- 出帧时 `/sys/class/graphics/fb0/pan` 依次回答 `0,0`、`0,1600`、`0,3200`，面板不会再被指向正在写的那一页。
- r15 与 r16 画同一页的结果一致：1600 行里只有第 36–63 行（时钟数字）不同，说明这次改动换的是「什么时候把哪一页交给面板」，不是「画了什么」。
- 修复后滑动不再撕裂，滑动之后抓到的整帧里每个字形只有一份。

### r17 上再测（2026-12-11）

- 息屏时 `pan` 是 `0,0`，点一下唤醒后变成 `0,1600`：唤醒后的第一帧画进下一页，而不是画进面板刚点亮时显示的那一页。
- 滑动时 `pan` 依次为 `0,0`、`0,1600`、`0,3200`；从帧缓冲里读出的、滑动中途的那一帧，从上边到下边属于同一个滚动位置。

## 37. 不用手机也能看页面

`cargo run --release -p skyward-preview -- out --device dandelion` 会把界面每一页按面板尺寸画进 `out/`；Build 工作流每次推送都会这么做——中文与英文各一套——并把图作为 `pages` 产物上传。这样，改了一句话、改了一行的高度，都能先在电脑上看：720 宽的面板与 1080 宽的面板断行位置不同，而这些页面走的是手机上同一套绘制代码。

这些图不是什么：它们是长截图，所以应用压在内容之上的页面标题不在图里；手机自己的读数（内存、存储、补丁级别）取自预览器里 `ported()` 给出的那台手机，而不是真机读出来的。

## 38. MTP 日志没说的，以及协议装不下的 4 GiB

守护进程为每个应答写的那一行会给出参数和失败原因，却不给随应答一起发出的数据字节数。`0x9801`（GetObjectPropsSupported）的回答是「对象有哪些属性」的列表，于是在日志里读起来像一句空回答。现在这一行会写明带了多少字节——`-> 0x2001 with 0 params, 212 bytes of data`——并由 `a_reply_carries_data_the_log_can_count` 把字节数与数据本身钉在一起。回答的内容本身没有变。

MTP 的大小字段是 32 位，所以 4 GiB 及以上的对象没法用大小来表述。Windows 发 `0xFFFFFFFF` 表示「这么大或更大」；守护进程把真实大小保留在 64 位里，在协议只给一个字段的地方把应答钳到 `u32::MAX`（`dataset.rs`、`responder.rs`），把跑到短包为止的传输当作无界读取（`kernel.rs`）。分块传输的长度本身是 32 位参数，所以「已发送字节数」按构造就不会溢出。协议唯一不允许的，是把这种文件的大小告诉电脑。

## 39. 密钥服务：挡在加密 data 前面的两处故障

2026-12-11 这天，挡在「加密的 data 能挂上」前面的有两处故障，修好了一处。

**TEE 守护进程根本加载不了。** `teei_daemon` 每秒以状态 1 退出一次——看这一眼的时间里就重启了 1600 次——手动运行才拿到日志里看不到的原因：`linker: CANNOT LINK EXECUTABLE "/vendor/bin/teei_daemon": library "liblog.so" not found`。它的配置只给了 vendor 的库目录，而 `liblog` 属于已安装系统。`devices/dandelion.toml` 现在在 vendor 之后搜索 `/mnt/system/system/lib64`；用这次改动构建的镜像（r18）上，守护进程能起来并一直活着。

**换成 keymaster 在 abort。** TEE 起来之后，手机自己 init 启动的 keymaster——`/vendor/bin/hw/android.hardware.keymaster@4.0-service.beanpod`——改为每秒以 `signal: 6 (SIGABRT)` 结束一次；手动跑它只会打出 `libc: Fatal signal 6 (SIGABRT), code -1 (SI_QUEUE)`。abort 携带的那条消息走 logd，而这个 recovery 从来没把 logd 拉起来（`logd not started, and kept off: logd.ready is None after 5000 ms`），所以原因丢了。在这个服务注册成功之前，解密页没有 keymaster 可问。

**关于 `/dev` 的一点记录。** 有一次开机后帧缓冲、输入设备和 TEE 节点全都不见了：`/dev` 里只剩七个条目，而 `/proc/self/mountinfo` 显示在它上面又叠了一个 tmpfs（id 40 盖在 init 的 id 15 上），把第一层的内容全遮住。把这两层卸掉，112 个条目回来了。本仓库里没有任何地方会挂载 `/dev`——`skyward-system-init` 会，但它只作为「某个系统的第一个程序」运行，当时并没有在跑——而之后两次开机各观察了 228 秒都完好，所以究竟是谁挂的还不清楚。但这件事值得弄清楚：同样的挂载会把它之后启动的每个程序都挡在设备节点之外。

## 40. keymaster 注册上了：它自己的库要找一个路径

§39 那条 abort 的原因本来要走 logd，而这个 recovery 没有 logd。于是换了个办法把原因读出来：一个小程序自己绑住 `/dev/socket/logdw`——每个程序的 `liblog` 都往这里写——把收到的帧打出来。keymaster 说的是：

    keymaster connect start
    km handle_=6
    cmd:48 Received 4 byte response
    hwservicemanager is not supported on the device.
    Trying to get transport of android.hardware.keymaster@4.0::IKeymasterDevice/default without hwservicemanager
    Service android.hardware.keymaster@4.0::IKeymasterDevice/default must be in VINTF manifest in order to register/get.
    Could not register service for Keymaster 4.0 (-2147483648)

TEE 是答了的（`cmd:48`），所以 §39 修守护进程那一步是成立的。失败的是向硬件服务目录注册——而解密页要问的一切都在这一步后面。

**为什么。** 手机自己的 `libhidlbase` 判断「这台设备有没有硬件服务目录」的办法，是去 recovery 自己的三条路径里找它的程序：`/system/system_ext/bin/hwservicemanager`、`/system_ext/bin/...`、`/system/bin/...`（这几串在 `/vendor/lib64/libhidlbase.so` 里）。这台手机把它装在 `system_ext`，recovery 挂在 `/mnt/system_ext`，所以三条一条都不存在：每个 HIDL 程序都据此认为这台设备没有目录，走 passthrough 那条路，又找不到「本来要向目录注册的接口」在 VINTF 清单里的条目，于是拒绝。目录自己其实在跑，也已经报过 `hwservicemanager.ready`——库根本没有去看。

**修法。** 设备配置的 `[[service]]` 现在多了 `also_at`：程序除了自己的路径之外，还必须能被找到的那些路径；recovery 在启动它之前把每一条都建成指向它的链（`services::link_where_asked`）。dandelion 写的是 `/system/bin/hwservicemanager`。r20 的日志里是

    /mnt/system_ext/bin/hwservicemanager is also at /system/bin/hwservicemanager

注册则成了 recovery 自己等的那个条件，而且等到了：开机 10 秒时 `ready with android.hardware.keymaster@4.0::IKeymasterDevice/default`，37 分钟后还是同一个进程，日志里没有一条 abort。

**解密，端到端。** 密钥服务注册上之后，菜单里的「解密」能开 data（r20，2026-12-11）：recovery 挂上 `/data` 和机主自己的文件，文件管理里列出的就是这台手机自己的存储和它原本的名字。证据是读出来的文件而不是屏上的字：走 MTP——由 recovery 自己的进程服务，不是外部助手——把一个 51,195,860 字节的 `OrangeFox-R12.1_7.1-Stable-blossom.zip` 从 `/sdcard` 拿到电脑上，SHA-256 是 `1A9941A9...4117A951`，与当初放进去的那份一致。

**一个要写下来的前提。** 从别的进程（比如 `adb shell`）去读 data 分区的文件，仍然会得到 `Required key not available`：钥匙是对「打开这个分区的那个进程」放进去的，别的进程一把都没有。目录名可能还会显示为原本的样子一阵子，因为 recovery 已经查过、落在缓存里。这不是解密页坏了，而是「每个进程一套 keyring」的意思。

**logd 仍然没起来，但它的来龙去脉现在清楚了。** recovery 自带的 `logd` 是 32 位（`/system/bin/logd`，ELF class 32、ARM），而 `/system/lib64` 里放的是 `[logd] libraries` 拷过去的那两个库——`libsysutils.so` 与 `libcap.so` 的 64 位版本——既不在 32 位 loader 会找的目录（`/system/lib`）里，类型也不对。它的 `NEEDED` 里还写着 `libaed.so`，这是任何分区都没有的 MediaTek 库（vendor 里那个叫 `libaedv.so`，是另一个库）；`logd` 没有从它导入任何符号，所以一个空的替身就能满足 loader——但「为一个 vendor 库发一个替身」是决定，不是细节，留给之后的构建。在那之前，要读 abort 带的原因，就照本节开头那样做：自己绑住 `/dev/socket/logdw`，把收到的打出来。§41 接过了这个决定，并让它跑起来。

## 41. logd 起来了：它自己的库目录，与一帧的格式

§40 把 logd 停在「没起来」，并把等着的那个决定写清楚了：recovery 自带的 `logd` 要一个任何分区都没有的 MediaTek `libaed.so`；而 `[logd] libraries` 给它拷的那两个库，是 32 位库的 64 位同名版本，被放进 32 位 loader 根本不搜的 `/system/lib64`。

**让它链接上的是什么。** 已装系统的 `/system/lib` 里带着原厂 recovery 那个 `logd` 当初链接的 32 位库：`libsysutils.so`、`libcap.so`，以及一个比 recovery 自己那份更新的 `libc++.so`。把它们和 recovery 自己的 32 位库放在一起，就等于把它们交给 recovery 启动的每一个 32 位程序（`adbd` 也在内），新 C++ 库会为了旧的而把它们弄坏。所以它们进一个自己的目录 `/skyward/lib32`，只让 `logd` 去找：init 按文件名顺序读一个目录里的规则，于是 `skyward-pack` 写 `system/etc/init/logd0.skyward.rc`——排在原厂 `logd.rc` 之后，给原厂规则已经描述好的那个服务补上 `override` 与 `setenv LD_LIBRARY_PATH /skyward/lib32`。

`libaed.so` 则由配置说明谁来顶替：

    [logd.stand_ins]
    "libaed.so" = "/vendor/lib/libaedv.so"

`logd` 没有从它点名的库里导入任何符号，所以 loader 只需要一个类型对得上的东西能打开——vendor 后来那版 `libaedv.so` 是这台手机自己的库，不是移植方凭空造的替身。`[logd] folder` 默认 `/system/lib64`（给 64 位 logd 的手机）；dandelion 写的是 `/skyward/lib32`。

**「就绪」看进程，不看属性。** 这个构建的 init 从不给 logd 设 `logd.ready`，所以即使 logd 起来了，recovery 等那个属性也一定判失败。现在它在 `/proc` 里找一个叫 `logd` 的进程，一秒后还在才算数，然后自己把 `logd.ready` 设上，给那些「我记的日志到底有没有人去收」的程序看。

**r21（2026-12-11）刷入并开机之后：**

    init.svc.logd=running          logd.ready=true
    /dev/socket/logd  logdr  logdw
    /skyward/lib32: libaed.so  libc++.so  libcap.so  libsysutils.so

`logd` 自己的记账回答 `getLogSize 0` 是 262144——它 256 KiB 的主缓冲——`getLogSizeUsed 0` 是 61719 字节。手写的探针发了一帧 53 字节，计数变成 61761，dump 把这条读了回来：

    00000000   981/  981 1796989329.235238186 4 skyward: skyward logd probe 20261211T1944

多出来的 42 字节正好是优先级 1 字节、tag 8 字节、正文 33 字节：帧被收下、记账、再原样交还。同一次 dump 里还有 397 条，最早的是开机时写的——recovery 启动期间各程序记的日志，现在读得到，不用再靠猜。

**两套格式都写下来，因为它们不是一套。** 写端的一帧是 11 字节，后面是优先级字节、tag 和它的 nul、正文和它的 nul：

    uint8  id                     进哪个缓冲（0 = main）
    uint16 tid
    uint32 seconds、uint32 nanoseconds    实时时间，packed

读端收到的一条是 28 字节，后面才是同样的优先级/tag/正文：`len, hdr_size, pid, tid, seconds, nanoseconds, lid, uid`。把读端的头发给写端 socket，帧会被无提示地丢弃：前 4 字节被当成缓冲 id，超过 `LOG_ID_MAX` 直接拒。

读取用两个不同种类的 socket。`logdr` 是包 socket，收一行文本——`dumpAndClose lids=0` 取现有的、`stream lids=0` 跟着看，可加 ` tail=`、` start=`、` pid=` 收窄——每条条目回一个包。控制 socket `logd` 是流 socket，收文本（`getLogSize 0`、`getLogSizeUsed 0`、`clear 0`），**只答一次且不关闭**：读到对端挂断为止的客户端会永远等下去，探针的第一版就是这么卡住的。探针在移植工作目录的 `logwrite.c` 与 `logread.c`。

**仍然成立的那条。** 缓冲只在内存里。这里的 `logd` 没有可写的文件——那要 `logcatd`，这个 ramdisk 没有——所以一重启日志就没了；手机上也没有 `logcat`，读回来就是上面两个 socket。§42 给了它一个可写的文件。

## 42. 日志活过重启：把 logd 手里的东西写下来

§41 把 logd 跑起来了，但条目只在内存里，一重启就没了。Android 自己的系统靠一个 `logcatd` 服务把副本写进磁盘，这个 ramdisk 没有；现在由 recovery 自己写。

**文件。** 设备配置的 `[logs]` 给出分区与目录——dandelion 写的是 `cache` 和 `/cache/recovery`，Android 原厂 recovery 把日志放这里也是同一个原因：cache 在解密之前就能写。recovery 按手机自己的表挂上这个分区（`fstab::mount`），把上一轮留下的翻成 `last_log`，然后起一个线程，照 liblog 读端的方式向 logd 要条目：先用 `dumpAndClose lids=0,3,4` 取开机以来已有的，再用 `stream lids=0,3,4` 跟着看新来的。每条变成一行——时间、写入者、优先级、tag、正文——文件涨到 4 MiB 翻成 `last_log`。时间是 UTC，与 recovery 从 RTC 设的时钟一致。

**写端 socket 只归 root。** r21 上 logd 起来了，可手机自己程序的行仍然不在它的缓冲里：原厂 `logd.rc` 把 `logdw` 按 0222 给 `logd` 账户，而这个 recovery 的 init 解析不到 `logd` 账户，于是三个 socket 全落成 `0700 root:root`——以 `system` 身份运行的程序一个都写不进来，它们记的东西在 logd 听到之前就丢了。现在 recovery 在 logd 起来之后把 socket 设回原厂要的权限：`logdw` 0222，`logdr`/`logd` 0666。

**r23（2026-12-11）实测：**

    /dev/block/mmcblk0p40 on /cache type ext4 (rw,...)
    s-w--w--w- /dev/socket/logdw     srw-rw-rw- /dev/socket/logdr  logd

- 第一次开机的文件里就是开机本身：auditd、init、charger 与 recovery 自己的行，296 条。
- 一个降到 uid 1000 的程序写了 `skyward-as: from a system account 20261211T2012`，一秒后这行就在文件里：现在不只是 root，手机自己的程序也能记。
- keymaster 自己的线程也在里面——pid 362 的 `[mTEE]: UUID=…`。
- 重启之后那一轮变成 `last_log`（58,133 字节，那行 uid 1000 还在），新的 `log` 从新开机的条目开始（49,385 字节，其中 24 条来自 `hwservicemanager`）：日志活过了重启。

**它不做的。** event 与 statistics 缓冲存的是二进制记录，不包括。SELinux 在 enforcing 构建里仍然决定谁能写；这个 recovery 跑在 permissive。内核自己那份日志不属于 logd：§43 从环形缓冲读出来，写进同一个文件。

## 43. 内核自己那份日志也进文件

§42 留下的是 logd 手里的东西，而那是用户态的那一半。这台手机上 logd 的内核缓冲读出来是空的：logd 只有在 `ro.logd.kernel` 为真时才收内核记录，这里是 false，而只读属性在 recovery 跑起来之前就定下了，recovery 改不动。于是开机那一段驱动初始化的日志——说明触摸屏或充电为什么没起来的那一半——不在文件里。

**读环形缓冲，不是读 logd 的缓冲。** `/dev/kmsg` 是内核自己的环形缓冲，新开的读者拿到的是环里保留下来的、从开机第一行起的内容。这比打开 logd 的采集器更好：logd 是开机几分钟后才起来的，从那里开始记，之前起来的每一个驱动都漏掉。recovery 以非阻塞方式打开 `/dev/kmsg`，一直读到没有为止，只留最后 1 MiB，在 logd 跟随线程启动之前就把这些行写进文件——所以文件开头就是内核的第一句话。之后在同一个描述符上清掉非阻塞标志继续跟随：环里的内容已经在读者身后，再读就是等下一条记录。

**时间。** 一条记录写的是开机以来的微秒数，而文件用的是 recovery 从 RTC 设的时钟。两者相遇的地方就是手机开机的时刻：`CLOCK_REALTIME` 减 `CLOCK_BOOTTIME`，取一次。内核行里的毫秒是这些微秒的一千倍，不是微秒本身——这版第一稿就是算错了，每条内核行都读成 `.000`。

**一行。** 和 logcat 同一种行：时间、写入者、字母、tag、正文。内核不说一条记录是哪个进程的，所以写入者两列是 0、tag 是 `kernel`；字母来自内核自己的等级，紧急与严重是 `F`，错误 `E`，警告 `W`，通知 `I`，调试 `D`。

**两个写者，一个文件。** 内核读者与 logd 跟随者是两个线程、写同一个文件：每次写都先取计数再取文件（互斥锁），一行不会被切成两半；4 MiB 翻档对两者是同一套。

**r25（2026-12-11）实测：**

- 文件开头就是内核自己的第一行——`Booting Linux on physical CPU 0x0000000000 [0x410fd034]`，以及 `Linux version 4.19.127-perf-gbb0f387b2ec1 … #1 SMP PREEMPT Tue Apr 11 13:22:31 CST 2023`——一路经 ISP probe、PPM 表、电池读数，到末尾的 logd 行。
- 共 6,101 行，其中 5,819 行是内核的；其中有 6,723 条内核行的毫秒不是 `.000`。
- 末尾仍是用户态的行（logd 收下的 `sh`、`wc` 的 audit 行）：两半在一个文件里，正是要的样子。

**它不做的。** 超过 8 KiB 读取缓冲的一条记录会被内核拆开，续段带的正文是空的，这些续段被丢掉而不是硬拼成一行；这台手机上没有这么长的 MTK 行。环只保留最后一段，所以开机很久之后才开始读的极端情形下，最早的驱动行可能已经被环挤掉。

## 44. 没有槽位的机器不显示那些功能

同一个 recovery 服务多台手机，而它的一部分功能只在有 A/B 槽位的机器上才有意义：合并到另一个槽的更新、合并期间留下的快照、装在主系统旁边的第二套系统、下次从哪个槽启动。这台手机（配置里 `ab = false`，它自己的属性也不报槽位）上，这些不是画出来再留空，而是根本不画：

- **高级**页去掉「系统更新」那一行——在这里它永远只会说「暂无」。剩下面包管理之外的：文件管理、终端、修复 SELinux 上下文、文件系统、导出日志。
- **首页的设备卡片**去掉更新提示与双系统两行，安装页去掉更新提示。重启页列表上方那一行槽位本来就只有手机报了槽位才画。
- **搜索索引**跟着一起收：搜「更新」或「双系统」都找不到这台手机打不开的页面。

判断依据是手机自己的报告——`DeviceInfo.slot`，没有槽位的机器这里是空的——所以有槽位的机型一行都不少，没有槽位的机型也不会看到做了也没用的一行。

**r26（2026-12-11）实测：** 高级页只画出 文件管理、终端、修复 SELinux 上下文、文件系统、导出日志，没有「系统更新」；首页与安装页本来就没有那几行，保持不变。

## 45. 一个镜像服务 blossom 一族

红米 9A 不是孤立的机型：同一块板子、同一套动态分区布局上还有几个改名换壳的兄弟，Lineage/crDroid 与 OrangeFox 都把她们编在一棵树里——

- crDroid 的安装包断言接受 `dandelion`、`angelica`、`angelican`、`angelicain`、`cattail` 与家族名 `blossom`；
- OrangeFox 的 `FOX_TARGET_DEVICES` 正是这几个，而且只发**一个** `recovery.img`。

所以 dandelion 的配置里多了 `family`，镜像按「一个镜像、一族机型」提供：

```toml
[device]
codename = "dandelion"
family = ["dandelion", "angelica", "angelican", "angelicain", "cattail"]
```

认机的依据不是镜像编译在谁的原厂包上，而是手机自己报的名字：这个平台的内核命令行带 `androidboot.hwname=<代号>`。启动时读 `/proc/cmdline`：

- 与配置的 `codename` 相同 → 什么都不改（日志写 `the phone says it is a dandelion`）；
- 在 `family` 里 → 把这台的代号改成它，身份属性（`ro.skyward.port` 等）、日志开头的机型、终端提示符都跟着走；卡片上的机型名也换成手机报的名字，因为「Redmi 9A」是另一台的（日志写 `the phone is a dandelion, one of the family blossom serves`）；
- 不在 `family` 里 → 记一条日志后按配置的机型继续跑，不拒绝启动。

**r27–r28 实测。** 正式配置（`codename = "dandelion"`，家族含自身）刷入后日志为 `the phone says it is a dandelion`，行为与 r26 一致。另用一份临时的「自称 blossom」配置打了镜像：日志为 `the phone is a dandelion, one of the family blossom serves`，`ro.skyward.port` 为 `dandelion`，首页卡片从「Blossom family」变成「dandelion」。

**还没验证的。** 另外四台（angelica、angelican、angelicain、cattail）既没有硬件，也没有它们的原厂 recovery：上面说的是「一个镜像按名字认它们」，不是「已在它们的硬件上跑通」。kernel、init、adbd、SELinux 策略仍来自 dandelion 的原厂 Android 11 recovery，能否启动取决于硬件是否一致（上游一个 OrangeFox 镜像覆盖全族是个旁证）。要在那些机器上确认，最直接的做法是拿各自的原厂镜像按同一份配置重打一遍。

## 46. super 分区的大小：高级里直接改

super 被 GPT 放大了、它内部 liblp 元数据却还记着旧容量时，刷大 ROM 会报 `Not enough free space to expand partition`。以前要 PC 上的工具包与两个 zip 补丁，现在在 **高级 → super 分区** 一页里做完：

- 页面显示**实际容量**与**记录的容量**（两者不同时给出说明），并把能做的事列成单选：
  - **记录实际容量**：只改每份元数据里的 `block_device.size` 与两个 SHA-256，4 份副本（slot 0/1 × primary/backup）全部重写并回读校验；不删任何数据。
  - **调整为 10 / 20 / 24 / 32 GiB**：重写 GPT（super 变长，`vbmeta` 内容搬到新位置，`cache` 与 `userdata` 跟着后移、开头各清 1 MiB），再把新容量写进元数据。
- 写入前先验：分区名与相邻关系、目标不小于元数据记录的容量、userdata 至少留 8 GiB；不满足就拒绝并说明原因，一个字节都不写。旧的分区表另存一份到 `/cache/recovery/skyward-table-<时间>.bin`。
- 改 GPT 后内核的分区表要重启才更新，所以做完要重启到 recovery；这一步页面会写在结果里。

判断依据是手机自己的 GPT 与元数据（实现见 `crates/skyward-super`，是纯字节逻辑，10 项单测在电脑上跑）。

**r29–r31 实测（2026-12-11）。** 这台机器原本 GPT 里 super 已是 20 GiB、元数据却记着 6,476,005,376 字节（6176 MiB）。在页面上「记录实际容量」之后，4 份副本全部读出 21,474,836,480；选 10 GiB 被拒绝（提示「记录的容量更大，逻辑分区放不下」）；选 24 GiB 执行后 GPT 变为 super 50,331,648 扇区、vbmeta/cache/userdata 依次后移（userdata 90.54 GiB，末端仍贴着 otp），元数据 4 份均为 25,769,803,776；重启后内核读到的新表是 `/sys/class/block/mmcblk0p38/size = 50331648`，recovery 正常启动。注意改 GPT 会把 cache 与 userdata 清空（本机数据已因此丢失，需要重新刷 ROM）。

## 47. 原厂 super 大小交给设备配置来说

§46 的页面把 super 调成 10 / 20 / 24 / 32 GiB 四个固定容量之一。后来容量放到一根滑块上；这一轮把滑块换成可以按手机自己的两种计量单位输入的数字，并加上代码一直知道、页面却给不出来的出厂布局：super 回到机器出厂时的 4.5 GiB。

**两行，同一个容量。** 「大小调整」标题下面是两行：一行 GB，写到两位小数，最小刻度 0.01 GB；一行 MB，用分区表自己的单位写整数。点哪一行，就用哪一行的单位打开键盘，单位画在输入框最右端；输入的数字先换成整 MiB，回来时两行写的是同一个容量。滑块、它的图标与按键提示都去掉了。页面顶部的两个容量——实际容量与记录的容量——也改成以 GB 计、保留两位小数。每个选项做什么，写在确认条下面、页面最下面。

**原厂分区表，写回去。** 「还原官方分区大小」把分区表写回出厂布局：super 回到 4.5 GiB，vbmeta 的内容搬到原厂地址，cache 与 userdata 回到 scatter 给的位置、开头各清 1 MiB，并在同一趟里把 super 元数据指到同样的容量。它与普通调整不同，可以小于元数据记录的容量：元数据在同一趟里重写，不会留下记在分区末端之外的逻辑分区。

**4.5 GiB 从哪来。** 两个独立来源对得上：原厂包的 `super.img` 是 sparse 镜像，头里 `total_blks = 1,179,648` 个 4 KiB 块，即 4,831,838,208 字节；scatter 给 `super` 的 `partition_size` 是 `0x120000000`，并把 `vbmeta` 的起点放在 `0x17d000000`——正好是 super 自己的起点（`0x5d000000`，3,047,424 扇区）加上这段容量，6,392,119,296 字节。

**还原被替换的分区表，不再看元数据。** 它不再走普通调整那套算术（那套会拒绝小于元数据记录容量的目标），而是直接写回那张表、它的 vbmeta，以及那张表当时记录的容量，所以不论容量多大都能写回去。不擦除任何内容，cache 与 userdata 保持调整后的样子。写之前先确认手机上的表正是按那张旧表生成的：把另一套布局的表写回去，会让分区互相压住。

**这个数现在由设备配置说。** 4,831,838,208 不再只是代码里的常量：`devices/dandelion.toml` 里写着 `[super] stock = 4831838208`，`main.rs` 在启动时通过 `set_stock()` 交给 `skyward-super`，页面与还原都问 `stock()`。配置没写时，代码里的常量仍是兜底。理由是存储容量：厂商会给 64 GB / 32 GB 版本重排分区，这个 recovery 量过的 4.5 GiB 只对 128 GB 这版确定是原厂值。配置读入时校验：不得小于 512 MiB，且必须是 4096 的倍数。

**r32 实测（2026-12-11）。** 两行用两种单位写同一个容量——GB 一行是 `24.00 GB`，在任一行输入数字，另一行都会跟着换算。随后点「还原官方分区大小」：分区表回到 scatter 的地址；重启后内核读到 super 9,437,184 扇区，vbmeta、cache、userdata 的起点分别是 12,484,608、12,500,992、13,385,728——正是原厂 scatter 的数字。

**元数据没了的时候。** super 的元数据区被清空后没有几何表可读，挂载会报 `both geometry copies are damaged; primary: bad magic 0x0`。页面这时帮不上忙：它没有表可读。把原厂 4.5 GiB 的头 2 MiB 样本写回去，几何表就恢复了。随后 ROM 自己的安装脚本把需要的容量写进元数据：6 GiB，`lpdump` 读作 `Size: 6442450944 bytes`。

**擦除不从 recovery 自带的表上跑。** super 里什么都没有的手机没有 `/vendor`，而手机自己的表就是那个分区里的文件：recovery 这时读的是自己携带的那张。擦除、恢复出厂设置、格式化 data 三条路都会在这里停下，并说明当前用的是哪张表——配置里的一行并不保证哪个分区是哪个。r34（2026-12-12）在 super 元数据清零的机器上实测：清除数据页滑动之后页面原样不动，显示 `手机自己的分区表读不到，正在使用 recovery 自带的表；清除与格式化已停用`。

**手机自己的表够不够得着，每次现读。** 第一个带这道护栏的版本问的是一个只有"读过表"才会被置位的标志，于是一次还没读过表的开机答出"手机自己的表"，护栏就放行了：真机上恢复出厂设置真的跑了起来，卸载了 data 与 cache，随后停在一个打不开的 data 分区上。r34 改成在动作发生的那一刻现读表，读到兜底就答"用的是 recovery 自带的表"。这一次没有任何东西被写坏：data 分区的 f2fs 超级块还在，cache 的文件也还在。

## 48. recovery 跑的内核就是系统跑的那个

recovery 镜像自带内核，手机进 recovery 时启动的是 recovery 分区里的内核，不是已安装系统的 boot 分区里那个。构建的起点是原厂 recovery，它带的是当年那个系统的内核，所以一台升过系统的手机，系统内核比原厂 recovery 的内核新。

**旧内核做不到什么。** 它同样能装密钥、也能读回自己写下的文件，但系统写下的数据一直打不开：`/data/misc/vold/user_keys/de/0/version` 在系统里读作 `1`，在原厂 recovery 内核下读成一个错误字节（`b7`），用户文件因而无法打开，页面停在「未能打开 data 分区」。2026-12-12 在 dandelion 上实测：原厂 recovery 内核 `4.19.127-perf`，已安装系统 `4.19.325-cip137-st21-Nadeko`。两者都有 fscrypt，但只有新内核按新系统 vold 的方式认这把密钥。

**内核对构建时指定。** `skyward-pack recovery` 增加可选的 `--kernel <镜像>`：用该镜像里的内核替换原厂 recovery 自带的内核，其余部分照旧。要给的镜像就是手机 boot 分区里的那个——原厂 `boot.img`，或系统更新装进去的那个（也是 Magisk 这类补丁所用的同一个镜像）。

    skyward-pack recovery --stock recovery.img --kernel boot.img ...

**r36 实测（2026-12-12）。** 用已安装系统的 boot 镜像构建后，recovery 里 `uname -a` 读到 `4.19.325-cip137-st21-Nadeko`——就是系统自己的内核；解密页能打开 data 分区：设备密钥、DE、CE 密钥都装上了，日志为 `/dev/block/platform/bootdevice/by-name/userdata holds f2fs at /data` 与 `the users whose own files are still closed: []`，`/data/system/users/` 列出 `0` 与 `0.xml`，`de/0/version` 读作 `1`。

**系统换了内核就重做。** recovery 带的是构建时的内核；手机换成另一套系统（另一个内核），就要用那套系统的 boot 镜像重新构建 recovery。

## 49. 跟上上游 0.6.0，以及这个移植在合并里保住了什么

本移植的起点是上游 0.5.2（`f1a8297`）。上游此后发布了 **0.6.0**，26 个提交带来了文本编辑（撤销、选区、查找替换、行号、新建文件、离开前询问未保存）、文件管理的多选与新建文件夹、带名称与备注的备份、设置里的 adb 开关（sideload、文件传输、fastboot 都能用）、日志导出（logcat、上次开机的内核记录、设备信息）、断网续传、WLAN 记忆与网络对时、按眼睛感受均匀的亮度曲线，以及安装所需的电量等待。

**合并本身。** 103 个文件变化，其中 12 个文件、17 处冲突——全部落在上游重写、而本移植也动过的同一片地方。处理方式统一：以上游新版为底，把移植的东西补回去：

- super 页面改用上游带 `Line` 的文本框（原来是 `String`），输入、光标与键盘因此与其它页面一致；
- 兜底分区表上拒绝擦除的护栏、没有 fsck 程序时的挂载、无文件系统 data 页；
- `--kernel`：用已安装系统的内核构建 recovery（§48）；
- 备份与还原里的 A-only 分支：上游现在要求 A/B，这台手机只有一个槽；
- 上游的 KeyMint 之外保留 Keymaster 4.0 HIDL：本机密钥服务是旧的那一类，`KeyMint::open` 仍要接收硬件驱动；
- `mtp.rc` 里联发科的 `mtp.gs0` 路径，与新 adb 开关写入的 functionfs 路径并存；
- README 由本移植自己维护。

**呈现方式换了底。** 上游现在通过 DRM atomic 提交画页面（`KmsSurface`），不再写旧式帧缓冲。屏幕显示不受影响，但 `/dev/graphics/fb0` 里是上一次开机的残留帧：判断界面要看屏幕，不能看这个文件。

**许可证。** 上游改为 **AGPL-3.0-or-later**（提交 `891ab61`），本移植随之：`Cargo.toml` 写 `AGPL-3.0-or-later`，`LICENSE` 是 AGPL，发布页指向源码。

**r39 镜像实测（2026-12-12；与 r38 逐字节相同）。** 合并后的版本在已安装系统的内核上启动，页面能画出来。本机的显示驱动不支持 atomic modesetting——第一个版本（r37）停在 `enable atomic modesetting: Invalid argument`——于是 `Display::open` 退到上游与 KMS 并存的那套帧缓冲后端。退过去以后：首页正常绘制，解密页打开了 data（`the users whose own files are still closed: []`），「全部参数与信息」页显示 `Skyward 0.6.0` 与 `4.19.325-cip137-st21-Nadeko`。

**本机的设置存储。** 0.6.0 把设置与 WLAN 网络存在 `/metadata`。开机很早、手机自己的分区表还没挂上时，`settings.rs` 会自己挂 `by-name/metadata`；本机这个分区（`mmcblk0p14`，32 MiB）是空的，于是那次读取失败，首页提示「未能读取设置」。用 ext4 格式化一次（`mkfs.ext4 -F -m 0 -L metadata`）后早期读取成功；而实际文件落在 recovery 按手机自己的表挂上的 `/metadata`——本机是 `md_udc`（`mmcblk0p13`），也就是那套系统自己在用的分区。设置因此能跨重启保留（`/metadata/skyward/settings.json`、`networks.json`）。


## 50. Bliss 13（Android 13）：服务、密钥，以及没有凭据的用户

同一份 recovery 随后拿来构建给一台装有 Bliss 13（blossom，2024-06-17 版）的手机。它的内核是较旧的 `4.19.127-perf-g7288046673d5`。构建必须用系统自己的内核（§48）：用 aospa 17 的内核时，设备密钥与 DE 密钥都能装上、名字也对，但系统写下的文件读回来全是乱码（`de/0/version` 是 `0x91` 而不是 `1`）。改用 Bliss 的 boot 镜像内核构建（`skyward-pack recovery --kernel bliss-boot.img`）后，同样的密钥就解开了。

**旧系统把服务放在别处。**
- Bliss 把 `hwservicemanager` 放在 system 镜像里（`/mnt/system/system/bin/hwservicemanager`，它的脚本里叫 `/system/bin/hwservicemanager`），而不是 aospa 17 的 system_ext。`[[service]]` 现在有 `elsewhere = [...]`：按顺序取第一个有文件的路径作为真正启动的程序（`Service::located`），都没有时错误信息仍报配置里的路径。
- system 镜像挂在 /mnt/system，是一棵树，`system/` 目录才是系统所说的 /system；`keys::read` 把它放在其它分区之后读，那里的脚本才能叫出服务名。
- Bliss 的 linker 先到 `.../lib64/bootstrap` 找系统程序的库，系统库是指向 `/apex/<name>` 的链接。目录型 bundle（`com.android.runtime` 是目录，不是 .apex 文件）现在也在 /apex 下建链接，让这些链接能解析。
- Android 13 会在密钥旁写一个 `stretching` 文件：`nopassword` 是只由密钥服务保管，`none` 是由未拉伸的 secret 保管。两种现在都读。

**Android 13 上没有设凭据的用户没有合成密码。** 这台 Bliss 上 `dumpsys lock_settings` 读到 `User 0 … CredentialType: None`，`/data/system_de/0/spblob` 不存在。vold 把这个用户的 CE 密钥存在 `/data/misc/vold/user_keys/ce/0/current`，存法跟 DE 密钥一样：`stretching` 是 `nopassword`，有 keymaster blob，`retrieveKey` 只靠密钥服务解封（空 secret 时 `usesKeystore()` 为真，`stretchSecret` 把拉伸后的 secret 置空）。Skyward 原以为每个没设锁屏的用户都有一个 protector（blob 加合成密码）。现在 `open_without_credential` 先在用户的 CE 密钥目录（vold 的命名：以 c 开头，名字新的在前）里找：`stretching` 为 `nopassword` 且有 keymaster blob 的密钥，就用硬件解封（`StoredKey::unwrap(Unwrap::Hardware)`），模式要求时再包一次成本次启动的形态，然后安装。被凭据保管的密钥照旧落到合成密码那条路。

**r47 实测（2026-12-19）。** `skyward data` 输出 `every user's own files can be read`；解密页显示「data 分区已解密」，内核日志为 `the users whose own files are still closed: []`；文件管理里 /data 是明文（`adb`、`anr`、`apex`、`app`…）。原来的路径不受影响：aospa 17 与 crDroid 16 的密钥没有 stretching 文件，`without_password()` 为假，仍走 protector 路径。

## 51. 一个包适配不同内核：刷入时选镜像

recovery 跑的永远是它自己镜像里的内核；在这台机上，那个内核的 fscrypt 决定了能否解开已安装系统的数据（§48、§50）。4.19.127-perf（原厂系统、Bliss 13）与较新的 4.19.325（aospa 17、crDroid 16）各自只能解自己系统的数据，解不开对方的；一个内核不能同时服务两家，而两个内核都没有编 KEXEC。

一个刷机包能做的是：每个内核各带一份镜像，刷入时再选。`tools/universal/make_kit.py` 把已经建好的镜像打成这样的包：

    python3 tools/universal/make_kit.py --out skyward-dandelion-universal-flashable.zip \
        --image skyward-dandelion-recovery-r47.img \
        --image skyward-dandelion-recovery-r39.img

脚本从每个镜像自己的压缩内核里读 Linux banner，并按它给镜像命名；包里因此有一份 `images/kernels.txt`（每行「内核 镜像」）、这些镜像，以及来自 `tools/universal/update-binary` 的刷入脚本。

这份 update-binary 从 boot 分区读已安装系统的内核：`dd if=/dev/block/by-name/boot bs=2048 skip=1 | gunzip -dc | strings | grep '^Linux version ' | grep -v '%s' | head -n 1`，取 `Linux version` 后面那个词。（较新的内核还带一个格式串 `Linux version %s`，跳过那一行。）它按这个内核从 `images/kernels.txt` 取出对应的镜像，只解压这一张，写进 recovery 分区并回读大小。没有对应镜像的内核会被拒绝，什么都不写。这个选择只看 boot 分区，不看正在运行的 recovery 用的是哪个内核。

真机实测（2026-12-19）：在 r47 里、装有 Bliss 13 时（boot 分区 banner 为 `4.19.127-perf-g7288046673d5`），通用 update-binary 取的是 r47 镜像；recovery 分区回读的 SHA-256 是 `71c24f40f7fe5d22ff0d94253a99625ef181b223715afc4e6753d4337a455c42`（r47 自己的）。把 boot 改从 `boot-stock-aospa17.img` 的 `4.19.325-cip137-st21-Nadeko` 读，取的是 r39 镜像；回读 `effba0aa3f373dc4dd5bf122db8e5f5d935aa77d12d7ce794f9b60926ac07ca0`（r39 自己的）。再走一次正常路径就换回 r47。

这个包是 `skyward-dandelion-universal-flashable.zip`（89,670,853 字节，SHA-256 `455ff19cc0168391725a2950b86efe7dc34a6864b7710e3bc23717c17da955b2`）：r47（建在 `4.19.127-perf-g7288046673d5` 上，r13 的镜像）和 r39（建在 `4.19.325-cip137-st21-Nadeko` 上，r12 的镜像）。系统要对应它验证过的内核；`images/kernels.txt` 里没有的内核，用 `skyward-pack recovery --kernel <boot.img>` 重新建一份镜像再加进来（§48）。

## 52. 上游 0.6.1：可以保留内部存储或只保留备份的恢复出厂设置

上游 0.6.1 是在本树已跟随的 0.6.0 之上的三个提交：`ea3d5c7` 重做擦除页，`fdabdfe` 发版，`99785c2` 加上 GitHub 的 issue 表单与 PR 模板。

**新东西。** 恢复出厂设置页现在可以把机主的内部存储整个保留，或只保留 Skyward 存放备份的那个文件夹（锁屏不变）；还可以保留第二套系统。擦除之前页面会测量 data 分区，显示每一部分占多少，以及是什么挡住了重置（系统还要先完成的更新）。系统请求的重置（misc 消息 `--wipe_data`，或带 `--reset_keeping=storage|backups` 与 `--keep_systems` 的保留式重置）走同一个页面，完成后继续开机。读取密钥存在第二套密钥服务（`keystore2`）的系统的那部分也扩了，与本机用的旧一套并存。

**合并怎么做。** 六个文件冲突。README.md 与 README.zh-CN.md 保持本移植自己的。`skyward-sys/src/bcb.rs` 里上游加了 `Keeps`（保留式重置留下什么：全部存储还是只留备份）和 `reset(...)`，两者都保留，并保留本移植的说明：本机 misc 在联发科构建里叫 `para`。`skyward-ui/src/app/mod.rs` 两个新 `Effect` 变体都留：上游的 `MeasureWipe` 与本移植的 `FormatData`。`pages.rs` 与 `ui.rs` 的导入取双方并集。

`skyward/src/ui.rs` 里本移植的护栏（`own_table`）现在既套在 `Wipe` 上，也套在上游新的 `Effect::FactoryReset { keep, systems }` 上：recovery 正在用自带的兜底分区表工作时，重置或擦除被拒绝并显示本移植的提示。`FormatData` 保留护栏；`MeasureWipe` 只读，不受限制。旧的 `reset_asked` 没有了——由上游的 `reset(keep, systems, now)` 接替（它处理保留式重置，也处理 misc 里的系统请求）。`Cargo.lock` 补了一行属于本 fork 的条目：仅本 fork 才有的 `skyward-super` 也随之是 0.6.1。

`cargo ndk --platform 30 clippy --locked --workspace --all-targets -- -D warnings` 通过。从这棵树建出的 r48、r49 与 r15 通用包见 §53。

## 53. r48、r49 与 r15 通用包（2026-12-19 实测）

从 0.6.1 代码树建出的第一批镜像：r48 用 Bliss 13 的内核（`4.19.127-perf-g7288046673d5`，SHA-256 `4d39e59f…d551`），r49 用 aospa 17 的内核（`4.19.325-cip137-st21-Nadeko`，SHA-256 `17486264…2908`）。两张都在手机上启动过：日志为 `dandelion 0.6.1 by Simlalsy recovery up`，各自都画出了首页。

在装着 Bliss 13 的 r48 上点「解密」打开了 data：页面显示 `data 分区已解密`，日志为 `the users whose own files are still closed: []`。重做后的「清除数据」页也画出来了（「恢复出厂设置」副标题写着可保留内部存储，下面是测量到的各部分：内部存储 44.1MB、系统缓存 1.7MB、应用数据……）。没有真的执行重置。

r15 通用包带的是 r48 与 r49。在 r48 的 recovery 里，它的 update-binary 读手机自己的 boot 分区（`4.19.127…`）选了 r48，分区回读 `4d39e59f…d551`；把 aospa 17 的 boot 镜像当作来源，它选了 r49，分区回读 `17486264…2908`；重启后 r49 启动（`uname -r` 为 4.19.325…，日志 `dandelion 0.6.1`）。之后把手机刷回 r48，留在 Bliss 13 上。

大小与 SHA-256：通用 zip 89,739,335 字节 `2554398e…314d`；r48 卡刷包 45,708,325 `6a8c6de5…3fb6`；r49 卡刷包 44,031,947 `4b0ccc39…5c9e`。
