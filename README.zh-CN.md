![Skyward Recovery](assets/hero.jpg)

# 面向红米 9A 的 Skyward

[English](README.md) | **简体中文**

> [!WARNING]
> **仅限 blossom 构建的类原生系统使用；32 位系统以及原版 MIUI 系统禁止刷入，否则会导致无限重启，后果自负！**
>
> For AOSP-style custom ROMs built for the blossom family only. Never flash on 32-bit systems or on the stock MIUI system — it will bootloop, and you do so at your own risk.

为 **Redmi 9A / 9A Sport**（代号 `dandelion`，联发科 MT6765，A-only，720×1600）打造的可直接刷入的
recovery，基于 [kirklin/skyward](https://github.com/kirklin/skyward)——一个从零开始用 Rust 编写的
recovery。它跑已安装系统 boot 分区里的内核，因此能解开那套系统加密的数据；内核随 recovery 镜像走（[§48](docs/dandelion.zh-CN.md#48-recovery-跑的内核就是系统跑的那个)）。

同一个镜像也面向 **blossom 一族**的其余成员——`angelica`、`angelican`、`angelicain`、`cattail`
（红米 9C、9C NFC、9 Activ、Poco C3）：它按手机在内核命令行里自报的代号命名自己，页面显示的就是
当前运行的那一台。目前只在 `dandelion` 上验过，详见 [§45](docs/dandelion.zh-CN.md#45-一个镜像服务-blossom-一族)。

**[下载最新镜像](https://github.com/Simlalsy/skyward-dandelion/releases)** ·
[移植过程中解决了什么](docs/dandelion.zh-CN.md)

## 本机可用的功能

以下均在作者的 Redmi 9A（M2006C3LI，aospa_blossom Android 17；`f2fs` userdata 使用 FBE v1 加密）
上验证。recovery 用这套系统自己的 boot 内核构建，因此它加密的数据能被打开——内核跟着 recovery
镜像走（[§48](docs/dandelion.zh-CN.md#48-recovery-跑的内核就是系统跑的那个)）。

| 功能 | 验证方式 |
|---|---|
| 触摸、点击唤醒、中文界面 | 15 种语言；触摸从面板自己的 event 节点读取（编号随内核变：原厂内核是 `event2`，系统内核是 `event3`） |
| 滑动不撕裂 | 页面通过 DRM atomic 提交呈现（上游 0.6.0 的 surface）；旧式 `fb0` 不再被写，截图必须从显示路径取 |
| 解密 `/data` | 从「解密」页进入（r20）：密钥服务向硬件服务目录注册成功，`/data` 挂上，机主自己的文件读得出来——一个 51,195,860 字节的文件经 MTP 从 `/sdcard` 取回，SHA-256 与原件一致 |
| MTP 文件传输 | 写入 2 MiB 并读回，SHA-256 一致 |
| MTP 删除 | `DeleteObject` 返回 `0x2001`，对象与文件都被移除 |
| MTP 边界情况 | 空文件、中文文件名、嵌套文件夹均可写入；超长文件名被拒绝 |
| 安装刷机包 | 带安装脚本的 zip 执行到 `Ran { wipe_cache: false }` |
| 备份与恢复 | boot、dtbo 与各 vbmeta 镜像备份带校验；一次恢复写回 vbmeta_system、vbmeta_vendor、recovery、nvram、nvdata、nvcfg、protect1、protect2、persist，结果 `backup restored, all but []`；另有 7.3 GiB 备份（system、vendor、product、odm、system_ext、data、内部存储）恢复同样 `all but []` |
| 挂载、文件管理 | 界面内挂载 super 中的 system、vendor、product、odm、system_ext；解密后 `/sdcard` 可用 |
| ADB | recovery 运行时可获得 root shell |
| 程序日志 | r23 起 recovery 的 `logd` 能跑，手机自己的程序写得进去（`logdw` 是 0222），它收下的内容写进 `/cache/recovery/log`，下一次开机时翻成 `last_log`：一个以 uid 1000 运行的程序写的行，重启之后还在。r25 起内核自己那份日志也进同一个文件，从 `/dev/kmsg` 读，开头就是内核的第一行 |
| 署名信息 | 「关于」页：构建者 Simlalsy，原著者 kirklin |

## 这个移植相对上游新增了什么

上游 Skyward 面向一批机型；本仓库是它在红米 9A 上的移植。除了设备配置，下面这些是本移植自己的活：一部分是新代码，一部分是把上游已有的功能在这台手机上真正打通。

| 本移植新增 | 作用 |
|---|---|
| 一个镜像服务 blossom 一族 | `dandelion`、`angelica`、`angelican`、`angelicain`、`cattail` 由内核命令行里的 `androidboot.hwname` 认出来，镜像按手机自报的代号称呼自己（[§45](docs/dandelion.zh-CN.md#45-一个镜像服务-blossom-一族)） |
| 联发科基带与 EFS 备份 | 备份 `nvram`、`nvdata`、`nvcfg`、`protect1`、`protect2`、`persist`：IMEI 与射频校准、运行时 NV、modem 的保护存储、WLAN 与传感器校准 |
| super 分区页 | GB / MB 两种单位输入、把实际容量记录进元数据、还原原厂 4.5 GiB 布局、还原被替换的分区表（[§46](docs/dandelion.zh-CN.md#46-super-分区的大小高级里直接改)、[§47](docs/dandelion.zh-CN.md#47-原厂-super-大小交给设备配置来说)） |
| data 分区没有文件系统时 | 页面直接说明，并提供「格式化 data 分区」；不依赖恢复出厂设置——恢复出厂会停在 recovery 放日志的 cache 分区上 |
| recovery 自带的兜底分区表 | 手机自己的分区表（`/vendor` 里的文件）读不到时，用设备配置里的 `[table]` 把 data 打开；用兜底表时拒绝擦除与格式化，并把原因写在屏幕上 |
| fsck 程序不可达时 | 打开 data 要跑 `fsck.f2fs`，这个程序只在已安装的系统里；找不到就不跑、直接挂载，由内核判定 |
| 日志落盘 | `logd` 收下的内容与内核自己的环形缓冲都写进 `/cache/recovery/log`，下一次开机翻成 `last_log`（[§42](docs/dandelion.zh-CN.md#42-日志活过重启把-logd-手里的东西写下来)、[§43](docs/dandelion.zh-CN.md#43-内核自己那份日志也进文件)） |
| 本机打通 MTP、卡刷与解密 | MTP 的传输与删除走内核自己的 `mtp.gs`（不是 functionfs）；卡刷与 `adb sideload` 走 recovery 自己的安装器；FBE v1 解密走 Keymaster 4.0 HIDL 与手机的 TEE |
| 15 种语言 | 本移植新增的页面全部译成 15 种语言，界面里可以切换 |

安装器、模块加载、双系统等其余功能来自上游项目，详见
[kirklin/skyward](https://github.com/kirklin/skyward)。

本仓库已跟上上游 **0.6.1**：文本编辑（撤销、选区、查找替换、行号）、文件管理多选与新建文件夹、带名称与备注的备份、设置里的 adb 开关、日志导出、断网续传、WLAN 记忆与网络对时、亮度曲线，以及恢复出厂设置的新选项：可保留内部存储，或只保留备份并保持锁屏不变，擦除前先显示每一部分占用多少。

## 出问题时怎么把日志发回来

页面上有异常时，一条命令就能把需要的东西收齐。手机停在 Skyward recovery 里、
电脑上有 `adb`：

```
tools\gather-logs.bat              # Windows
./tools/gather-logs.sh             # Linux、macOS
```

它会写出 `skyward-logs-<时间>.tgz` 并打印 SHA-256：recovery 自己的日志、内核日志、
logcat、属性、分区表、输入设备、手机自己的 fstab 与设备配置——不含任何能打开手机
的密钥。Windows 上 `adb` 不在 PATH 时加 `-Adb C:\path\adb.exe`，多台手机时加
`-Serial <序列号>`，想换目录用 `-OutDir <目录>`；shell 脚本对应 `-o`、`-s`，也可
用环境变量 `ADB`。

## 已知限制

- **A-only，无 A/B 槽位。** 双系统、OTA/快照合并、虚拟 A/B 与 fastbootd 在本机不可用，recovery
  也不提供这些入口。
- **密钥材料。** 只打通了 crDroid 的 FBE v1；原生 Android 11 的 scrypt 密钥材料不在支持范围。
- **`ro.build.user` / `ro.build.host`。** 厂商 `init` 只写一次；recovery 仅在这两个属性尚未被占用时写入，
  其余情况改用 `ro.skyward.*` 报告同样的构建信息。
- **时钟。** 本机 `persist` 没有 `time/ats_2`，时钟只能取自 RTC。
- **Shell 里的 MTP 大小。** Windows 的 Shell `Size` 属性对所有 MTP 对象都报 0；`System.Size` 与
  Explorer 自己的列显示文件的真实大小。
- **sideload 需要滑一下。** 用 `adb sideload` 刷带安装脚本的 zip 时，手机会停在确认页；在这之前电脑端
  不再输出任何内容，滑动之后脚本执行到 `Ran { wipe_cache: false }`。
- **设置存在 `/metadata` 上。** 上游把设置与已连的 WLAN 网络存在这里；本机的 `metadata` 分区（`mmcblk0p14`）原本是空的，已按 ext4 格式化一次给 recovery 用（系统自己是从 `md_udc` 挂 `/metadata`）。未格式化时首页会显示「未能读取设置」，并按默认值运行。
- **未实际测试。** OTG U 盘与 microSD 卡（手头没有硬件）。
- **钥匙跟着「打开分区的那个进程」。** 从 `adb shell` 读 `/data` 下的文件会得到
  `Required key not available`：钥匙是对打开分区的那个进程放进去的，而 recovery 自己的文件管理与
  MTP 服务就是那个进程。
- **日志两半都在。** `/cache/recovery/log` 里有内核自己那份、从开机第一行起
  （[§43](docs/dandelion.zh-CN.md#43-内核自己那份日志也进文件)），也有这次开机以来 `logd` 收下的
  （[§42](docs/dandelion.zh-CN.md#42-日志活过重启把-logd-手里的东西写下来)），`last_log` 是上一次的。
  内核那半是环形缓冲的最后一段——开机很久之后才开始读的话，最早的驱动行可能已被挤掉；enforcing
  构建下仍要 SELinux 允许手机自己的程序写。

## 署名与许可

移植由 **[Simlalsy](https://github.com/Simlalsy)** 完成。原项目
**[kirklin/skyward](https://github.com/kirklin/skyward)** 由
**[kirklin](https://github.com/kirklin)** 及其贡献者编写；本仓库保留全部上游提交及其原始作者与日期。

移植与上游项目均以 **AGPL-3.0-or-later** 发布，见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。工程记录（包括实机
实测数据）在 [docs/dandelion.zh-CN.md](docs/dandelion.zh-CN.md)。
