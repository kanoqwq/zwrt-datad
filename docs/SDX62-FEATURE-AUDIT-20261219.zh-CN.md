# U50 Pro / SDX62 剩余特性核对

核对日期：2026-12-19。特性方案源自「A弟」。

后续离线逆向已确认若干布局，见 [四项配方核对](SDX62-FEATURE-LAYOUTS-20261219.zh-CN.md)。
其中 CSI-RS 的 195 B 长度、SRS v2 的 1276 B 长度、两项门限的 4 B 格式以及
`rxlevmin_threshold` 的大写路径已有代码证据；下表保留此前核对过程，不再代表最新布局结论。

结论：剩余 7 项均能在本地 U50 Pro 基带镜像中找到相关名称，但这不能证明当前配方的每个字节
都被 SDX62 正确解释，也不能证明比基带默认行为更优。当前没有一项完成了写入前后 UE 能力、
调度或驻网行为的实机对照验证。此次核对没有写入设备 EFS，也没有自动调整配方。

## 逐项结果

本地依据：`extracted/fs_modem/image/modem.b20`。下表偏移为该文件内偏移。
字段提取结果保存在忽略的 `build/reports/sdx62-remaining-feature-strings.json`。

| ID / 用途 | SDX62 镜像证据 | 当前配方与可用性结论 |
| --- | --- | --- |
| 1 / 下载 256QAM | 项名 @ `0x3a04bd`；镜像中有大写 RRC 公共前缀 | 硬件支持 256QAM；公开运营商配置使用同名项。但不能仅凭公开页面显示的整数确认本配方 `01 01 00` 的各字节语义，不能称为已验证提速 |
| 2 / 32 端口 CSI-RS | 项名 @ `0x3a069a` | 公开运营商配置有同名项，展示长度为 195 B；当前配方为 196 B。可能涉及平台/版本差异，必须查明 SDX62 读取长度，不能直接认定正确，也不能照其他平台删一个字节 |
| 3 / MIMO | 完整路径 `/nv/item_files/modem/nr5g/RRC/cap_limit_rf_mimo` @ `0x1bf6f6`，独立项名 @ `0x3a0a6b` | 公开工具使用相同路径、44 B 布局，可佐证布局。其禁用 UL MIMO 的值以 `01 01` 开头；本配方是 44 B 全零，二者不同。全零不等于硬件新增天线，也不保证比默认值更快 |
| 4 / 上传 256QAM | 项名 @ `0x3a070b` | 同名项见公开运营商配置，X62 产品资料支持 256QAM。但 `disable` 项的三个字节不能仅从名称或十进制展示值推导，当前值的控制方向未完成实机验证 |
| 5 / 多载波 SRS | 项名 @ `0x3a0c12` | Qualcomm 的 X62 设备说明提及 SRS 天线切换；公开配置存在同名 `v2` 项。但硬件支持 SRS 不等于确认本配方 1276 B 的版本、PLMN 条件、布局和作用 |
| 7 / 弱信号驻网 | 完整路径 `/nv/item_files/modem/nr5g/rrc/q_rxlevmin_custom`，项名 @ `0x3814da` | 路径有直接依据；单字节 `4b` 的单位、范围及是否被采纳仍未确认，未找到针对 SDX62 的独立公开实测 |
| 8 / 弱信号选网 | 独立项名 @ `0x3a12ec`；另有更长名称中的子串 @ `0x3a1594` | 镜像有项名，但本项小写 `rrc` 路径为推断；`4b` 的格式与效果也无独立证据，是剩余项目中依据最弱的一项 |

## 公开资料与适用边界

- [Qualcomm X62 产品简报](https://www.qualcomm.com/content/dam/qcomm-martech/dm-assets/documents/qualcomm-snapdragon-x62-5g-modem-rf-system-product-brief.pdf)：说明 sub-6 256QAM、4×4 MIMO 等硬件能力，不公开上述 EFS 配方格式。
- [Qualcomm 对搭载 X62/X65 的 MiFi X Pro 说明](https://www.qualcomm.com/networking-infrastructure/device-finder/inseego-mifi-x-pro-5g-mobile-hotspot)：提及 SRS 天线切换，不是 U50 Pro 固件配方验证。
- [carrier-explode 的运营商配置](https://carrierexplode.com/ios/carriers/ATT_FirstNet_US/74.0/files/overrides_D93_D94_D47_D48.der.pri)：可交叉核对同名项、路径与某些长度，属于其他设备/固件的解析结果，不能直接作为 SDX62 布局规范。
- [qcom-efs-browser 固定提交的 FeatureDef.kt](https://github.com/catxeon/qcom-efs-browser/blob/2cb426f655a525776726bcd360c30451c6e92c89/android/app/src/main/java/dev/qcom/efs/features/FeatureDef.kt)：MIMO 项的 44 B 布局和几种不同控制值。源码说明及状态匹配不代表已经验证本设备的无线效果。

## 后续验证需要什么

需要先明确 SDX62 的解析长度及字段定义，再逐项记录写入前后的 UE Capability、对应网络下发的
配置和实际调度/驻网行为。目录创建成功、文件回读一致、HTTP 成功和重启成功都只验证了配置
存取链路，不能替代这些对照。恢复应继续使用原始备份或移除固定覆盖文件，不改硬件校准项。
