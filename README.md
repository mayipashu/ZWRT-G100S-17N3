# ZWRT v2.2.1 · 中兴 G100-17N3 与 G100P-17N6

[![Release v2.2.1](https://img.shields.io/badge/release-v2.2.1-2563eb)](https://github.com/Heroicus/ZWRT-G100S-17N3/releases/tag/v2.2.1) [![Base iStoreOS 25.12.6](https://img.shields.io/badge/iStoreOS-25.12.6-0f766e)](https://github.com/istoreos/istoreos) [![Kernel Linux 7.3.8](https://img.shields.io/badge/Linux-7.3.8-334155)](https://heroicus.github.io/ZWRT-G100S-17N3/kmods/v2.2.1/packages.adb)

基于 iStoreOS 25.12.6 和 Linux 7.3.8 的社区固件，面向采用 ZX279133 平台（512M 运行内存 + MT7993 Wi-Fi 7 + ZX279201 下联光口）的中兴 G100-17N3 系列光猫（提供 512M 闪存与 256M 闪存双版）。内置统一纯浅色 `ZWRT` 全局界面主题、全光首页、离线验签一键在线升级、纯配置光猫管理页、按需启动的多制式纯开源下联光口、内核级 `ksmbd` 共享，以及光纤接入、Wi-Fi 7、硬件加速、智能漫游和硬件流控。

**[下载 v2.2.1](https://github.com/Heroicus/ZWRT-G100S-17N3/releases/tag/v2.2.1)** · [文件校验清单][sums] · [v2.2.1 内核软件源][kmods-v2] · [OTA 更新清单][ota-manifest] · [架构文档](docs/architecture/PATCH-INDEX.md) · [无线实测](docs/G100_WIFI_VALIDATION_ZH.md) · [问题反馈](https://github.com/Heroicus/ZWRT-G100S-17N3/issues)

> [!WARNING]
> **先核对板型，再核对容量。G100P-17N6（vid=11）只用 `zte,g100p-17n6`。** 虽然它与 G100S-17N3 的闪存布局及兼容版本相同，光模块和设备树不同，禁止互刷。N6 目前仅有源码适配，**不在上方 v2.2.0 下载包中**，尚未完成实机验证。
>
> **以下按容量选包的规则仅适用于 17N3。** G100S-17N3 与 G100P-17N3 主控、512M 运行内存、Wi-Fi 7、双光口与 2.5G + 千兆网口完全相同，仅板载 **SPI-NAND 闪存容量（512M / 256M）**（对应 UBI 分区布局 464M / 213M，不能互刷）与 **RJ11 语音口数量**（G100P 为 4 口、G100S 为 1 口；开源固件当前均维持 SLIC 安全复位不启用 VoIP，专项逆向评估中）不同。为兼容既有设备一键在线 OTA，底层 `.bin` 文件名维持不变（512M 闪存选 `zte_g100s-17n3` / `g100s-17n3`，256M 闪存选 `zte_g100p-17n3-256m` / `g100p-17n3-256m`）。其他 ZX279133 机型也不适用。

## 按板型和闪存大小选对固件

| 闪存版本 | 闪存 / UBI（均 512M 内存） | 对应文件名关键字（兼容 OTA 维持不变） | 已迁移设备的板型标识 | 兼容版本 | 升级镜像与指南 |
| --- | --- | --- | --- | --- | --- |
| **17N3 · 512M 闪存版** | 512 / 464 MiB | `g100s-17n3` | `zte,g100s-17n3` | `2.0` | [下载 512M 闪存版 .bin][s-bin] · [安装指南](docs/INSTALL_GUIDE_ZH.md) |
| **17N3 · 256M 闪存版** | 256 / 213 MiB | `g100p-17n3-256m` | `zte,g100p-17n3-256m` | `1.0` | [下载 256M 闪存版 .bin][p-bin] · [安装指南](docs/G100P_256M_PORT_ZH.md) |
| **G100P-17N6 · VID 11** | 512 / 464 MiB | `g100p-17n6` | `zte,g100p-17n6` | `2.0` | [先做 RAM 中转验证](docs/INSTALL_GUIDE_ZH.md#n6-transit)，无正式下载 |

N6 的擦除块为 256 KiB，启动内核上限为 15 MiB，TCF 默认关闭。GN28L96 的出厂文件分别对应对称 10G-EPON、XGS-PON 和 XG-PON；有校准文件不代表已通过运营商注册或业务测试。见[光模块与板级验证](docs/architecture/03-zx279201-miniolt-and-10gepon.md)。

**验证范围**
- **实机验证（256M 闪存版）**：基于 ZWRT 2.0 同源 Linux 7.3.8 内核、内核级 `ksmbd` 文件共享与回收后的保留内存布局（`idm_reserved=3M`）完成实机刷入与压测——有线实测 **1,740 Mbps**，移除 `quickstart` 前整机内存占用 **37%**，运行温度 **48.5°C**，内核全程 **0 oops**。
- **v2.2.1 正式版增强与验证**：
  - **下联光口（Mini-OLT）实机点亮与安全加固**：精准识别已完成 7 区出厂校准的板载焊接 BoB (`UX3326S`) 并放行其 `pon_abs=1`（同时保留可插拔 SFP 笼子缺模块拦截，已在 G100P-17N3 真机点亮 `+3.55 dBm / 25.5 mA / 3.21 V / 38.6°C` Class B+ 激光）；加固内核 `765` 寄存器读回与 `zwrt-olt` 关光确认逻辑，寄存器读写失败严禁误报关光。
  - **Wi-Fi 7 MLO 底层防抖、5G 主链路优先与防锁死**：重构 `mt7996e` / `zte_woe` 与内核 `778` 的 MLO 休眠仲裁（40 ms 非对称唤醒防抖、固件/RX 状态冲突裁决、解绑保留延迟唤醒、固定预唤醒包边界排空移交、`-EAGAIN` 250 ms 可取消退避重试、关联级硬件槽位退回诊断与自动补领）；在 `hostapd`（补丁 `806`）新增默认开启的 MLO 5 GHz 主链路优先引导（同时覆盖泛扫与已保存热点广播扫频、120 s 滑动兜底窗口，零影响纯 2.4 GHz 智能家居）；新增托管 MLO 掉电可恢复的 `DTIM=1 / U-APSD=0` 事务迁移；修复用户手动修改无线配置后 MLO 开关永久锁死变灰的问题，并新增 5 GHz `channel='auto'` 断链防呆保护。
  - **Wi-Fi 7 MRU 全生命周期加固**：新增 `preinit/91_zte_mru` 确保保配置升级在 `kmodloader` 加载 `mt7996e` 之前写好 `zte_mru=1`，修复 L1 SER 复位后 ACK 假在线、全复位残留旧 BSS 位图、跨 PHY 信道切换丢 MRU 激活、以及 `mac80211` 补丁 `386` 清理 EHT 退回 HE 残留能力标志。
  - **验证**：已通过全仓 Rust 单元测试（`-D warnings`、`aarch64-unknown-linux-musl` 交叉编译）、61/61 宿主机门禁、74/74 WoE、37/37 Wi-Fi 7、45/45 发布校验、222 个内核/mt76/WoE/hostapd 补丁零偏移应用、265 个 `7.3.8-r17` 签名包逐包验签、`cfg80211` 内核 ABI 校验、真实 `usign` 离线签发与双板镜像解包复核。

<details>
<summary>查看 v2.2.1 两个升级镜像的 SHA-256</summary>

| 闪存版本 | 文件名 | 大小 | SHA-256 |
| --- | --- | ---: | --- |
| **512M 闪存版（464M 可用单分区）** | `istoreos-zte-zx279133-zte_g100s-17n3-squashfs-sysupgrade.bin` | 29,246,112 B | `72230e6462b67a56a25b4d8372fbf08eab9b216263f3b0d7780bd571488ca2d6` |
| **256M 闪存版（213M 可用单分区）** | `istoreos-zte-zx279133-zte_g100p-17n3-256m-squashfs-sysupgrade.bin` | 29,245,846 B | `a1dfbc3d60f37b7e8c4a4219df4ab4c77e11a5b5de3a5eefe048ef630eee9a7b` |

镜像中的系统标识为 `iStoreOS 25.12.6 ZWRT-2.2.1`（构建源码提交 `79207be120`）。对应的[固件源码](https://github.com/Heroicus/ZWRT-G100S-17N3/commit/79207be1205adea07da009f2747d36366f67d296)与发布提交差异仅涉及 README；265 个软件源包（252 个 `7.3.8-r17` 内核模块与 13 个按需防火墙兼容包）均使用官方发布私钥逐包签署并发布至 `gh-pages`，同时完整保留 `v2.1.1`、`v2.1.2` 与 `v2.2.0` 软件源。过渡镜像与工具的校验值见[完整清单][sums]。

</details>

已经运行 OpenWrt 或 iStoreOS 的用户，可以在设备上只读核对下列信息（确认闪存容量与分区布局）。

```sh
cat /tmp/sysinfo/board_name
cat /proc/mtd
uci -q get 'system.@system[0].compat_version'
```

两个闪存版本的 `kernel` 分区大小均为 `01000000`。512M 闪存版的 `ubi` 应为 `1d000000`（464M），256M 闪存版应为 `0d500000`（213M）。若有额外的 `rescue` 分区、仍在使用原厂双系统，或闪存容量与兼容版本对不上，请先阅读对应迁移指南，停止常规升级。

### 怎么用 v2.2.0 发布页里的文件（仅 17N3）

- **同布局升级**按本机闪存容量选择对应的 `*-squashfs-sysupgrade.bin`（文件名中 `g100s-17n3` 为 512M 闪存版，`g100p-17n3-256m` 为 256M 闪存版，保持不变以兼容一键 OTA）。下载后对照 [SHA256SUMS.txt][sums] 中的完整文件名和 SHA-256。Linux 使用 `sha256sum 文件名`，macOS 使用 `shasum -a 256 文件名`，Windows 使用 `Get-FileHash 文件名 -Algorithm SHA256`。
- **首次迁移或恢复**按对应闪存版本的指南选择 `*-transit-464m-initramfs.itb`（512M 闪存）或 `*-transit-initramfs.itb`（256M 闪存）和迁移工具。`.itb` 用来启动内存过渡系统，不能上传到日常升级页面。首次迁移会覆盖原厂分区，请先把完整备份保存到电脑并验证可读性。
- **核对软件包**可查看 [512M 闪存版清单][s-packages] 或 [256M 闪存版清单][p-packages]。`SHA256SUMS-464m.txt`、`SHA256SUMS-256m.txt` 和 `SHA256SUMS.tools.txt` 分别对应两组闪存版本文件和共用工具。

## 同板型、同布局升级（已发布的 17N3）

- **已运行 v2.0.0 及以后版本**：可直接在首页使用内置**一键在线 OTA**（自动查询 [OTA 更新清单][ota-manifest]，通过板型与分区布局校验、内存安全余量检查、流式 SHA-256 与 `sysupgrade -T` 干跑预检、刷写前二次复核等五重防变砖保护后再保留配置刷写）。
- **从 v1.5.0 / v1.x 升级到 v2.2.1**：按以下步骤通过网页或 SSH 同布局无损直刷（可保留配置）：

1. 使用网线直连 LAN 口，先在 **系统 → 备份与升级** 导出配置。电脑同时连接光猫 Wi-Fi 和网线时，确认管理流量走网线。
2. 核对下载文件的校验值。在 **系统 → 备份与升级** 上传 `.bin`，按页面提示核对兼容性。系统拒绝镜像时不要强制刷写。
3. 同布局升级可选择保留配置。开始写入后保持供电。重启会暂时中断有线、无线和宽带连接。
4. 重新获取 DHCP 地址，优先访问实际网关。保留配置时通常沿用原 LAN 地址。全新安装的默认地址由[首次启动配置](package/zte/zte-pon-tools/files/99-zte-onu-network)决定，512M 闪存版（`g100s-17n3`）为 `192.168.100.1`，256M 闪存版（`g100p-17n3-256m`）为 `192.168.1.1`。若管理地址与现有路由器冲突，可先单独直连光猫。首次登录后请设置自己的管理密码。

熟悉 SSH 的用户可以将已核对的镜像上传到设备的 `/tmp/sysupgrade.bin`，再**在光猫上**执行下列命令。第一条命令只做预检，成功后第二条才会写入并重启。默认保留配置，`-k` 另存已安装软件包列表。

```sh
sysupgrade -T /tmp/sysupgrade.bin && sysupgrade -k /tmp/sysupgrade.bin
```

## 首页、光猫管理与系统瘦身

v2.0.0 使用原生轻量首页取代原 `quickstart`，用内核级 `ksmbd` 替代 `samba4` / `unishare`，并把状态与配置分离：日常监控和一键在线升级集中在首页，**光猫管理**下仅保留 4 个干净的纯配置页面，固件体积由约 44 MB 降至约 30 MB，显著节省内存与闪存空间。

| LuCI 页面 | 功能说明 |
| --- | --- |
| **网络总览（首页）** | 原生极速全光首页，一屏查看光纤光功率、宽带状态、Wi-Fi 7、端口速率、终端活跃度、应用流量与**一键在线 OTA 升级**，不再依赖常驻内存的 `quickstart`。 |
| **光猫管理 → 光猫配置** | 按设备能力选择接入制式，配置认证、WAN、VLAN、NAT 及设备标识。出厂标识可先回填到表单，核对后再应用。 |
| **光猫管理 → 下联光口（Mini-OLT）** | 按需启停纯开源多制式下联光口服务（默认关闭、零常驻进程），支持 GPON / XG(S)-PON / 1G&10G-EPON 切换、透明桥接与监控客户端隔离一键切换、实时光功率/温度/偏置监控及在线从光猫清单与光衰告警。 |
| **光猫管理 → 硬件加速** | 配置 NPU 硬件流表、无线硬件卸载、MRU、MLO、TCP 加速、`688–1200 MHz` 固定轨调频与八级硬件队列 SQM（内置 103 款应用识别、国内反射源自动降速及无 RTC 历史持久化）。 |
| **光猫管理 → 全光无缝漫游** | 统一管理 `usteer` 802.11k/11v/802.11r 智能频段引导与跨 AP 漫游策略（提供均衡/积极等预设，默认保护 MLO 与老旧终端）。 |
| **光猫管理 → 诊断维护** | 查看运行事件、诊断数据与适用制式的 OMCI 记录，导出配置备份。重注册、校准和停用光口可能中断业务。 |
| **状态 → 应用流量** | 按具体应用和终端展示实时速率、使用时长、今日流量与 24 小时趋势。 |
| **服务 → 网络共享（ksmbd）** | 由内核态 `ksmbd` 提供 SMB 局域网文件共享，大幅降低常驻内存与闪存占用。 |

接入制式要与运营商线路一致。XG-PON 显示 O5 时还需检查业务就绪和 WAN 地址。FTTR 下行 Mini-OLT 配备 ZX279201 双寄存器硬件激光互锁，服务停止或异常退出时自动关断 1490nm 发射；无物理从光猫接入时无法核对从设备注册与下行转发。各字段的来源和限制见[光猫模块核对记录](docs/PON_VALIDATION_ZH.md)。

**下联从光猫认证**：原生 `zwrt-olt` 默认沿用 `legacy`，升级后不强制认证。GPON / XG(S)-PON 可选仅校验 LOID、同时校验密码或 `accept_any`。自动模式先试电信 CTC 65530（`0xFFFA`），再试 ONU-G 256（`0x0100`）。支持电信 FTTR 预设（`ct_fttr`：`subGateway` / `0000000000`）和自定义资料。`AuthPending` 期间只开放管理通道；密码经 `0600` 文件载入，不在命令行或状态页显示。已通过 `mock_ont` 仿真，仍待中国电信 FTTR 从光猫实机验证。详见[认证流程和放行条件](docs/architecture/03-zx279201-miniolt-and-10gepon.md#downstream-loid)。

## Wi-Fi 7 与硬件加速

**v1.4.0 默认启用双频 MLD 硬件无线卸载（MLD WOE Direct）与省电协同保护。** 符合条件的单链及 5 GHz 初始关联 MLO 下行流量由 NPU 经 TCF 队列直送无线发送环，CPU 负责回收、接收、省电暂存与管理帧。实际状态以运行时读数为准。

| 功能 | 行为与限制 |
| --- | --- |
| **WOE / MLD Direct** | `woe-hw-d16` 表示硬件发送路径已启用，`idm-direct-d15` 表示主机发送路径。v1.4.0 支持按站点独立的省电暂存与排空屏障，且禁止双链 MLO 站点绑定到 2.4 GHz WOE；非对称 MLO 省电场景下主机队列自动路由至唤醒中的 5 GHz 链路。 |
| **160 MHz 与射频编辑** | 全新未配置且硬件和主信道支持时，5 GHz 可预设 EHT160。v1.4.0 在 **网络 → 无线** 的射频行新增独立「编辑射频」入口，仅修改 `wifi-device` 信道/频宽/功率而不触碰 MLO 托管接口快照，并限制 2.4 GHz 不允许选择超过 40 MHz 的非法频宽。 |
| **MRU** | 独立控制原厂 5 GHz 开关对应的自动前导码打孔策略。界面显示固件确认结果，单帧是否使用仍取决于空口条件。 |
| **MLO** | 默认关闭。开启时原位合并同名、同口令的 2.4 GHz 和 5 GHz 主热点，沿用原名称，不新增 SSID。需要 WPA3-SAE 和强制 PMF，仅支持 WPA2 的设备会断开。双链终端按单播规则择优转发，不叠加双链峰值吞吐；关闭后恢复原配置。 |

切换 MLO 请使用有线管理，等待两个频段完成重载。两条接入点链路已启动，也需要终端支持并实际关联才能使用多链路。详见 [MRU 与 MLO 开关](docs/WIFI7_SWITCHES_ZH.md)和[漫游与 Mesh](docs/WIFI7_MLO_MESH_GUIDE_ZH.md)。

### 实测与适用范围

在 G100S 开发阶段，使用同一版驱动、5 GHz 普通热点、160 MHz 带宽和 `performance` 策略，分别关闭和开启 WOE。LAN1 向无线终端发送 400 Mbps UDP，每轮 250,000 包，每包 1,400 字节，每组 6 轮。

| 指标 | WOE 关 | WOE 开 |
| --- | ---: | ---: |
| 应用层实收速率中位数 | 382.67 Mbps | 399.86 Mbps |
| 整机 CPU 忙碌率中位数 | 40.76% | 6.72% |
| 实收包数 / 发送包数 | 1,228,074 / 1,500,000 | 1,499,922 / 1,500,000 |

测试中双流 HE 终端在 80 MHz 下显示 1200.9 Mbps，切换到 160 MHz 后双向显示 2401.9 Mbps。这些是链路速率。上表测量局域网下行，未测出宽带或 2.5G 电口的吞吐上限。各轮结果和丢包记录见[无线测试报告](docs/G100_WIFI_VALIDATION_ZH.md)。

## 开源架构文档与源码导览（按芯片分模块）

本项目按芯片与子系统开源全部内核补丁、用户态守护进程、测试框架与工程设计文档，便于开发者审计、复现或移植到其他 ZX279133 / MT7993 / ZX279201 设备：

| 文档 | 覆盖芯片 / 子系统 | 核心内容 |
| --- | --- | --- |
| [**技术总览与实战文章**](docs/COMMUNITY-POST.md) | 全平台总览 | 芯片级工程实践、实测数据、边界说明与开源构建指引 |
| [**01 · ZX279133 NPU / SQM / CPUFreq**](docs/architecture/01-zx279133-npu-sqm-cpufreq.md) | `ZX279133` SoC | 硬件转发数据面、八级硬件队列 SQM 与应用识别、无 RTC 历史持久化、稳定性加固与固定供电轨调频 |
| [**02 · MT7993 WOE 省电与 Wi-Fi 7 MLO**](docs/architecture/02-mt7993-woe-ps-and-wifi7-mlo.md) | `MT7993` / `mt76` / `mac80211` | 无线硬件卸载省电暂存与排空屏障、双频 MLD 硬件卸载与非对称省电降速修复 |
| [**03 · ZX279201 Mini-OLT 与 10G-EPON**](docs/architecture/03-zx279201-miniolt-and-10gepon.md) | `ZX279201` + 光模块 | 下行 FTTR 1490nm 双寄存器硬件激光互锁、10G-EPON OAM 与对称/非对称校准路由 |
| [**04 · FTTR 802.11k/v 智能漫游**](docs/architecture/04-fttr-roaming.md) | `hostapd` + `usteer` | Beacon 信道报告、三级 11k 探测、11v 漫游引导、防乒乓与平滑切换 |
| [**05 · LuCI 页面体系与前端演进**](docs/architecture/05-luci-single-entry-and-quickstart-card.md) | LuCI 25.12 + iStoreOS | 光猫管理模块、应用流量视图与 MLO 安全射频编辑设计记录 |
| [**07 · 一键在线 OTA 引擎与接口契约**](docs/architecture/07-zte-ota-api.md) | `zte-ota` / `luci.zte-ota` | 零常驻内存纯 Rust OTA 引擎、五重防变砖校验、`ubus/rpcd` 接口与清单发布规范 |
| [**补丁与软件包总索引（PATCH-INDEX）**](docs/architecture/PATCH-INDEX.md) | 全仓库速查 | 按芯片分类的内核补丁、用户态包版本、构建/迁移工具与自动化测试入口 |

## 常见问题

**原厂设备标识修改后，PON SN 显示无效怎么办？**

TR-069 设备标识可能覆盖出厂标签 512。系统优先使用手工配置的 `pon.main.serial_number`；出厂值无效时会尝试合并标签 2176、2177。仍无有效值时，请在 **光猫管理 → 光猫配置 → 基础接入与认证** 输入本机 PON SN：12 位（4 位 ASCII 字母或数字 + 8 位十六进制），或 16 位纯十六进制。不要截取设备标识，也不要把真实认证信息贴到反馈中。

**LAN1 显示 1000 Mbps，是否代表 2.5G 没有工作？**

先在光猫上运行 `ethtool lan1`，对照本机和对端的通告能力以及最终 `Speed`。内部 2500BASE-X 已连接时，外部电口仍可与千兆对端协商为 1000 Mbps。拿不到 DHCP 地址时，可从其他 LAN 口进入管理页核对 LAN1 链路状态。

**怎样判断无线下行是否走硬件？**

在有流量时和空闲时各读取一次。`stas` 是登记站点数，`hw_free` 是硬件发送缓冲区回收计数。最终收包情况要在终端测量。

```sh
head -n 1 /sys/kernel/debug/zx279133_wifi
cat /sys/module/mt7996e/parameters/zte_qidx
iw dev | grep -E 'Interface|channel'
```

**怎样退回普通发送路径？**

通过有线登录，先备份 `/etc/modules.d/mt7996e`。把该行的 `zte_woe_en=1` 改为 `zte_woe_en=0`，保留 MRU 等其他参数，重启后核对运行模式。重新开启时改回 `1` 并重启。不要混装不同构建的 `mt76`、`mt7996e` 或 `npu` 模块。

**更新软件包时提示签名或内核依赖不匹配怎么办？**

核对 `/etc/apk/repositories.d/g100s-kmods.list` 与本机固件版本。旧版软件源继续保留，旧设备无需改指向最新版。请勿关闭签名检查或强装不匹配的内核模块。

## 软件源、OTA 与构建

[软件源目录](https://heroicus.github.io/ZWRT-G100S-17N3/kmods/) · [v2.2.1 签名索引][kmods-v2] · [OTA 更新清单][ota-manifest] · [构建工作流](.github/workflows/build-istoreos-g100s.yml)

发布流程为仓库内的 kernel 和 kmod APK 逐包签名，同时签署软件源索引。固件和过渡镜像用下载页的 SHA-256 清单核对。APK 公钥的 DER SHA-256 指纹为 `56b9ce0342b6c975d5223b160d7a9ec4b76953600908d3a165b1a2b680f12f2c`。

<details>
<summary>从源码构建三个板型</summary>

使用独立的 Linux 构建目录。参考工作流安装依赖及 Go / Rust（`aarch64-unknown-linux-musl`）工具链。[G100S 配置](configs/g100s-17n3-istoreos-25.12.defconfig)、[G100P-17N3 配置](configs/g100p-17n3-256m-istoreos-25.12.defconfig)和 [G100P-17N6 配置](configs/g100p-17n6-istoreos-25.12.defconfig)共用一次内核编译。调频准备脚本先核对上游文件指纹，再更新此构建目录里的原生调频服务。

```bash
git clone https://github.com/Heroicus/ZWRT-G100S-17N3.git
cd ZWRT-G100S-17N3
set -euo pipefail
./scripts/feeds update -a
./scripts/feeds install -a
tools/g100s-17n3/prepare-cpufreq.sh
tools/g100s-17n3/prepare-luci-wireless.sh
tools/g100s-17n3/prepare-ttyd.sh
work=$(mktemp -d)
printf 'CONFIG_GOLANG_EXTERNAL_BOOTSTRAP_ROOT="%s"\n' "$(go env GOROOT)" > "$work/go.config"
tools/g100s-17n3/prepare-dual-profile.sh "$work/dual.config" "$work/go.config"
cp "$work/dual.config" .config
make defconfig
make -j4 download
make -j4
fingerprint=$(openssl pkey -pubin -in public-key.pem -outform DER | sha256sum | cut -d' ' -f1)
tools/g100s-17n3/stage-dual-release.sh "$work/result" "$fingerprint"
```

三个板型的正式镜像与过渡镜像均须通过独立的设备树校验，不能用容量代替身份。打包阶段的校验和只覆盖当时的文件；离线签署升级镜像后，应对最终的镜像、软件包清单、过渡镜像和迁移工具重新生成各板型校验清单（包括 `SHA256SUMS-17n6.txt`）及 `SHA256SUMS.txt`，再验证签名与 `ota/latest.json`、`ota/latest.json.sig` 的一致性。

首次本地构建会生成本地签名密钥。不要提交或分享私钥。自编译镜像应使用自己签名且与内核匹配的软件源。`$work/result/release` 包含镜像、工具及校验清单，`$work/result/kmods` 包含软件包和索引。

- [无线驱动与补丁](package/kernel/mt76/woe/) · [平台内核补丁](target/linux/zte/patches-7.3/) · [光猫软件包](package/zte/)
- [构建、迁移与验证工具](tools/g100s-17n3/) · [无线测试](tests/woe/) · [LuCI 测试](tests/accel/) · [发布检查](tests/release/)

</details>

## 反馈与许可

提交问题时请注明机型、固件版本、安装方式、复现步骤和对应的运行状态。请遮盖光猫序列号、LOID、拨号账户、无线口令及设备地址。不要公开上传整机备份或原始配置。

基于 [iStoreOS](https://github.com/istoreos/istoreos)、[OpenWrt](https://openwrt.org/) 和 [ZWRT](https://github.com/fxfall/ZWRT) 的工作。感谢 [Allen-1002](https://github.com/Allen-1002) 对平台、G100P 和 Wi-Fi 转发的贡献。项目按 [GPL-2.0-only](COPYING) 发布，各组件遵循其适用许可。

[s-bin]: https://github.com/Heroicus/ZWRT-G100S-17N3/releases/download/v2.2.1/istoreos-zte-zx279133-zte_g100s-17n3-squashfs-sysupgrade.bin
[p-bin]: https://github.com/Heroicus/ZWRT-G100S-17N3/releases/download/v2.2.1/istoreos-zte-zx279133-zte_g100p-17n3-256m-squashfs-sysupgrade.bin
[s-packages]: https://github.com/Heroicus/ZWRT-G100S-17N3/releases/download/v2.2.1/istoreos-zte-zx279133-zte_g100s-17n3.manifest
[p-packages]: https://github.com/Heroicus/ZWRT-G100S-17N3/releases/download/v2.2.1/istoreos-zte-zx279133-zte_g100p-17n3-256m.manifest
[sums]: https://github.com/Heroicus/ZWRT-G100S-17N3/releases/download/v2.2.1/SHA256SUMS.txt
[kmods-v2]: https://heroicus.github.io/ZWRT-G100S-17N3/kmods/v2.2.1/packages.adb
[ota-manifest]: https://heroicus.github.io/ZWRT-G100S-17N3/ota/latest.json
