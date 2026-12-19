# 用 U60 / X75 资料筛选 U50 Pro / X62 优化方向

## 范围与结论

目标设备仍是 U50 Pro / SDX62。X75 数据用于寻找候选项，不跨设备导入整份 XQCN，
也不把文件名中的 Enhanced 当作每个条目都已修改、已增强的依据。
资料解析与比对没有写 NV、EFS、射频配置或分区。后续代码修正见下文实施记录。

主要结论：

1. 增强 XQCN 中的两项弱网配置在 LTE 侧，并不是当前 NR 的两个单字节 `4b` 配方。
2. XQCN 中的 NR 改动线索主要涉及 FDD UL MIMO、三/四载波组合和 feature-set 配置；
   目前未在 X62 已还原的 200 项 NR RRC 注册表中找到这些同名项，不能直接接入。
3. 对 X62 更有依据的方向是先修正已确认的格式，再研究本机已有的 SRS、LTE 弱网策略及
   功率等级控制；不把硬件不存在的能力包装成开关。

## 输入与解析验证

- `U60PRO_Enhanced_RF_XQCN_20250923.xqcn`，2,393,809 B。
- SHA256：`477bc44e73c7435a68f7154064d60974d12ef0c050789995ee6154ea984f909d`。
- U60 dump 包中的 `mmcblk0_full.7z`：只读解析 GPT，从原始镜像偏移 64 MiB 提取
  300 MiB 的 modem 分区作为本地参考，没有展开完整用户数据分区。
- modem 分区 SHA256：`b2b6c24744e74b7cca7809ea75b1064df8ddaf892c04e52045b8ed6aeddf081b`。
- modem 分区提取出 `modem.mdt`、分段固件及部分参考配置；MDT 为 Hexagon ELF、37 个段。

XQCN 是 XML 存储树，解析得到：

| 内容 | 数量 |
| --- | --- |
| EFS_Backup 文件记录 | 30 |
| Provisioning_Item_Files 文件记录 | 567 |
| NV_Items 文件记录 | 1 |
| 编号 NV 记录（主实例） | 259 |
| 编号 NV 记录（SIM_1） | 16 |
| 编号 NV 记录（SIM_2） | 0 |

所有 Stream 的声明长度与实际 HEX 长度一致；EFS 路径流和数据流按 ID 配对完整；
编号 NV 记录按自带长度遍历后恰好消费整个数组，没有截断。
这验证了文件解析完整性，不代表各项无线语义已经解码。

没有同设备、同版本的“修改前 XQCN”，所以不能从单份备份判定哪些记录由作者更改。
编号 NV 中也可能包含射频/功率相关数据，未解析这些项目不等于证明它们没有被调整。
原始数据和中间 JSON 仅保存在 Git 忽略的本地报告目录，不纳入部署包或公开提交。

## XQCN 中的实际线索

### LTE 弱网

| 文件 | 实际长度 | 原始值 | 对 X62 的结论 |
| --- | --- | --- | --- |
| `/nv/item_files/modem/lte/rrc/efs/q_rxlevmin_custom_v2` | 1 B | `46` | 是十进制 70，但不能不查 LTE 解析代码就按 NR 的规则换算；这份文件本身也不支持“必然是按频段列表”这一说法 |
| `/nv/item_files/modem/lte/rrc/efs/q_rxlevmin_optmz_params` | 2 B | `01 06` | 新的优化策略线索，尚未确认两字节字段、单位及 X62 支持方式 |

还存在 32 B 的 `lte_feature_enable`、`lte_feature_disable`（后者含 Subscription01），
本包使用 `lte/rrc/efs/` 路径，不能与另一份工具使用的 `lte/ML1/` 表直接混用。
具体 bit 对应功能尚未还原，不整段搬到 X62。

### NR 能力与载波组合

| 文件（均在 `/nv/item_files/modem/nr5g/RRC/`） | 值 | 备注 |
| --- | --- | --- |
| `cap_control_fdd_ul_mimo` | `01 00` | 主实例 |
| `cap_control_fdd_ul_mimo_Subscription01` | `01 01` | 与主实例不同，不应自动同步到单卡 U50 Pro |
| `cap_control_nrca_3x_t_plus_t_band_combos` | `01` | 不接入 U50 Pro 三载波开关 |
| `cap_control_nrca_4x_f_plus_t_band_combos` | `01 01 01` | 不接入 U50 Pro 四载波开关 |
| `cap_feature_per_features_set_params_v2` | `1c 00 00 00 00 00 00 00 00 00 01 01 01 00 00 00` | 16 B，X62 同名布局未确认 |

本包没有 NR `q_rxlevmin_custom`、`rxlevmin_threshold`、CSI-RS 或 SRS v2 的对应文件。
不能用这份增强包证明现有 NR 配方的值有效。

### 功率与射频

按名称筛出的 56 个功率相关 EFS 记录中，54 个 SAR 记录为零长度，另外两个为 WCDMA
`wl1ul_sar_nv`。零长度不是“值为零”，更不是“已经解除 NR 功率限制”的证据。
还有 27 个 RF 相关路径和编号 NV 数据；它们涉及的格式和硬件依赖尚未逐项识别。

不从这份备份复制天线、PA、RF 路径及校准数据到 U50 Pro。

## U60 固件对路径的补充

在这份 U60 dump 的 `modem.b24` 中，偏移 `0x345e5e` 附近存在完整路径：

```text
/nv/item_files/modem/nr5g/rrc/q_rxlevmin_custom
```

所以“X75 所有这些项都使用大写 RRC”也不成立；至少此项在这份 U60 固件中同样有小写
完整路径。不能仅按平台代际统一转换目录大小写。

## X62 优化的实施优先级

### 先纠正已证实的问题

依据 [X62 四项布局核对](SDX62-FEATURE-LAYOUTS-20261219.zh-CN.md)：

- CSI-RS 长度应为 195 B，现有 196 B 配方多一字节。
- SRS v2 的 1276 B 长度与 X62 使用代码匹配，继续研究条目条件和实际调度。
- NR `q_rxlevmin_custom` 读取 4 B，75 的完整编码是 `4b 00 00 00`，内部换算为 −150。
  这不是硬件接收灵敏度提升，不能以极低值保证弱网可用。
- `rxlevmin_threshold` 的正确路径是大写 RRC，默认 int32(-70)，取网络值与本地值的最大值后
  再乘 2；不能复用正数 75 的配方，也不能把门限变化视为必然的弱网优化。

这些格式发现现已落实到代码：CSI-RS 改为 195 B，自定义 −150 门限改为四字节编码，
旧 id 8 禁止新写入并保留旧路径恢复；部署文件须重新构建后才包含修正。
正确的大写 `rxlevmin_threshold` 另以 id 10 接入，采用有符号 −75 的四字节编码，
不再与旧路径或旧备份混用；最终以网络广播值与本地值中较高者为准。

### 避免重复写入本来就是默认值的“优化”

从本地 X62 固件注册表提取出的内置默认值：

- `cap_limit_rf_mimo`：44 B 全零，与当前配方相同。
- `cap_disable_ul_256qam`：`01 01 00`，与当前配方相同。

这不等于当前运营商配置或 EFS 运行值必然相同，但说明不能只凭写入这些值就声称解锁了能力。

### 进一步研究 X62 自己的功率等级控制

以下均在已还原的 X62 NR RRC 注册表中；只是候选，不是已经可用的功率调节接口：

| 索引 | 名称 | 长度 | 内置默认值/前缀 |
| --- | --- | --- | --- |
| 8 | `cap_adv_power_class_fb` | 1 B | `01` |
| 78 | `cap_pc2_blacklist_control` | 760 B | 全零前缀 |
| 79 | `cap_pc2_control_v2` | 1266 B | 全零前缀 |
| 87 | `cap_srs_2t4r_fallback_1t4r` | 1 B | `00` |
| 92 | `cap_srs_tx_switch_control` | 1 B | `03` |
| 93 | `cap_srs_tx_switch_impact_to_rx_control` | 1 B | `00` |

能力宣告、功率等级选择、网络 TPC 指令和射频校准是不同环节。
需要追踪这些项如何影响能力上报、条件匹配以及实际 PUSCH 功率，才能决定是否适合提供开关。
本次没有推出“增加若干 dBm”的固定补丁。

后续追踪确认 PC2 v2 有读取并输出诊断数据的函数（high 偏移 `0x1a34998`，使用 `0x4f2` 长度）；
该函数本身没有把配置复制到发射功率控制状态，不能作为实际功率调整已打通的证据。
`cap_adv_power_class_fb` 的默认 1 也进入能力标志位生成（high `0x1a06348–0x1a0636c`）。
这些证据支持它们属于能力与条件控制，尚不足以生成可移植的 PA 功率校准或绝对 dBm 补丁。

进一步的功率专项核对见 [SDX62 功率控制调查](SDX62-POWER-CONTROL-20261219.zh-CN.md)。
LTE `q_rxlevmin_optmz_params = 0106` 仍未定位 X62 的字段解析，未接入写入。

CSI-RS 的使用点 high `0x1b9a670`、`0x1b9a87c` 分别读取配置前两个控制字节；
筛选函数 `0x1b9ab50` 从配置第三字节取 PLMN 列表数量，0 表示不按列表筛选。
因此现有 `010100` 头部与这些使用点匹配；本轮修正其总长度，不猜改其他控制值。

### 弱网验证方式

后续只针对字段含义已确认的单项做对照，记录相同位置/频段下的驻网成功率、RLF、重选、
BLER、上下行吞吐、发射功率及温度。区分“更愿意驻留弱小区”和“弱网业务更稳定”，
避免把更难退出弱小区误当成改善。
