# U50 Pro / SDX62 功率控制调查

日期：2026-12-19。范围为本地 U50 Pro 固件、已有实机只读目录结果和公开资料。
本轮没有修改实机 NV/EFS，没有新增功率写入开关。首轮 ADB 列表为空；随后出现的
MU3353（展锐）未收到 EFS 命令。用户接回 MU5120 后，已完成下文第三轮实机只读核对。

## 目前能回答到哪一步

找到了功率等级相关配置，但尚未得到可验证的 U50 Pro“增加若干 dBm”写法。
必须分别确认能力上报、网络配置、实际功率限制和射频校准；任何一层发现同名项，都不代表其他层已经打通。

实际 PUSCH 功率由功控计算结果和可用最大发射功率共同限制。
提高一个上限，只有在该上限确实是当前瓶颈时才可能改变发射功率。
网络的 P0、路径损耗补偿、TPC、资源分配与本地最大功率不是同一个参数。
依据：[TS 38.213 Rel-16，第 7.1.1 节](https://www.etsi.org/deliver/etsi_ts/138200_138299/138213/16.15.00_60/ts_138213v161500p.pdf)。

标准中，n41/n77/n78/n79 的 PC2 标称最大功率为 26 dBm，PC3 为 23 dBm；
PC2 仍受占空比、P-Max 和功率回退等条件约束。
这些是标准定义，不能据此断言 U50 Pro 射频前端支持 26 dBm。
依据：[TS 38.101-1 Rel-16，6.2.1、6.2.2、6.2.4](https://www.etsi.org/deliver/etsi_ts/138100_138199/13810101/16.15.00_60/ts_13810101v161500p.pdf)。

公开 MU5120 快速指南的欧洲版本列出的 NR 最大功率为 23 dBm。
它不能替代本机地区版本、硬件及校准数据的确认，也不能当成中国版只有 PC3 的证明。
来源：[MU5120 Quick Start Guide，第 22–23 页](https://www.manualslib.com/manual/3490584/Zte-Mu5120.html)。

## X62 本地固件确认的项目

下面长度和默认值来自 NR RRC 的 200 项注册表，不是从 X75 配方套用。
注册表地址 `0xd8d56250`，每项 36 字节，名称、默认值指针、长度分别在 +0、+4、+8。
这些项目的注册前缀是 `/nv/item_files/modem/nr5g/RRC/`。

| 索引 | 项名 | 长度 | 完整内置默认值 | 已确认与未确认 |
| --- | --- | --- | --- | --- |
| 8 | `cap_adv_power_class_fb` | 1 B | `01` | 初始化时最低位进入上下文能力标志；不是 dBm 数值 |
| 27 | `cap_control_pc1dot5` | 1 B | `01` | 名称和默认值确认；不证明设备具有 PC1.5 射频能力 |
| 78 | `cap_pc2_blacklist_control` | 760 B | 全零 | 注册表及读取接口确认；条目字段、黑名单实际判定仍未解全 |
| 79 | `cap_pc2_control_v2` | 1266 B | 全零 | 注册表及读取接口确认；实际功率等级决策的完整调用链尚未打通 |
| 105 | `cphy_power_feature` | 1 B | `01` | 名称和默认值确认；不能按名字解释成增强发射功率 |
| 145 | `llcdb_ampr_info` | 9416 B | 未完整解析 | 名称、长度确认；默认指针不在 b20，未作为可写配方 |

全零默认值不等于禁用 PC2；它也可能表示没有额外筛选规则。
反过来，已有 `01` 的默认项再写 `01`，也不能宣传为新开启的功率能力。
760 与 1266 两个长度本身不足以证明 PLMN 条目数量、字段顺序或使能值；本轮不据此生成文件。

### 读取与诊断调用点

以下 `high` 地址表示 `modem-c1-high.bin` 文件偏移，避免与装载地址混淆：

- `0x1a72768`：用索引 `0x4e` 调用配置框架，关联 PC2 blacklist。
- `0x1a72780`：用索引 `0x4f` 调用配置框架，关联 PC2 v2。
- `0x1a3492c`：取得 blacklist 数据，按 `0x2f8` 长度输出诊断数据。
- `0x1a34998`：取得 PC2 v2 数据，按 `0x4f2` 长度输出诊断数据。
  成功路径调用 `0x1577be0`；本函数未向发射功率状态复制 1266 字节数据。
- `0x1a06348–0x1a0636c`：读取索引 8，将一位插入上下文 `+0x8018` 的 bit 20。
  这里没有“+3 dB”或绝对 dBm 运算。

更正此前把 `0x1a34998` 统称为“直接消费函数”的说法：它证明配置能被读取并输出，
尚不能证明配置改变了实际 RF 功率。
已对整个 high 镜像反汇编并查找这两个 accessor 的直接 call/jump；没有因此宣称排除间接调用或其他代码段。

### 只找到名称的候选

`modem.b25` 中包含以下项名：

| 项名 | 文件偏移 |
| --- | --- |
| `pmax_adjust` | `0x1d495a` |
| `pmax_adjust_endc` | `0x1d4966` |
| `hpue_ulca_enable` | `0x1d5317` |

该区域还存在拼接/压缩字符串。当前没有确认这些项的完整路径、数据长度、
有符号单位、适用频段、数值范围和运行时使用点。不能把项名拼成 EFS 路径后直接写入。
尤其 `pmax_adjust` 的名字不能证明“一字节填几就是增加几 dBm”。

## 第二轮：原厂 LTE HPUE 开关已定位

原厂 AT 处理函数 `0xc0c28fc8` 位于未压缩的 `modem.b12`，文件偏移 `0x9cfc8`。
`modem.b20` 文件偏移 `0x1be6cc` 中的分发表把编号 `0x2f60` 关联到该函数。
处理函数的帮助文字明确为 `Function 1: HPUE setting,need reboot`。
未在实机发送命令；AT 名称/完整语法的实机回显尚未验证。

该函数处理的文件名是固件中的完整路径：

- W：`/nv/item_files/modem/lte/rrc/PC2_WHITELIST.xml`
- B：`/nv/item_files/modem/lte/rrc/BAKWHITE.xml`

| Function/Action 字符参数 | 处理行为（来自本地反汇编） |
| --- | --- |
| `1,1` | 查询：W 存在返回状态 3；W 不存在且 B 存在返回状态 2；均不存在报告不支持或 EFS 错误 |
| `1,2` | 关闭：B 存在则提示已关闭；否则要求 W 存在，并把 W 重命名为 B |
| `1,3` | 开启：W 存在则提示已开启；否则要求 B 存在，并把 B 重命名为 W |

具体分支：查询 `0xc0c29064–0xc0c290b8`，关闭 `0xc0c290bc–0xc0c29130`，
开启 `0xc0c29134–0xc0c291a8`。
文件操作跳板 `0xc0c291e4` 跳到 `0xd80d627c`；后者核对路径、文件类型、
所属文件系统，并通过文件系统方法槽 `+0x38` 处理双路径操作，符合 rename 流程。
它没有创建新的功率表、修改 RFNV 校准或写入绝对 dBm 值。

**已确认的是原厂 LTE HPUE 开关的软件动作。尚未确认本机是否有白名单内容，以及启用后的实际功率效果。**
不能把这个 LTE 路径当成 NR HPUE 开关，也不能在两个文件均缺失时虚构白名单冒充原厂恢复。

公开运营商配置也包含相同 LTE 白名单路径，XML 按 PLMN、band 组织；这是其他设备的交叉参照，
不是 U50 Pro 配方：[T-Mobile 配置差异](https://carrierexplode.com/ios/carriers/TMobile_US/58.1/changes?file=overrides_D73_D74_D27_D28.der.pri)。
LTE B41 的 PC2 使用仍受网络 P-Max 与上下行帧配置条件约束；白名单存在不能单独证明实际发射 26 dBm。
依据：[TS 36.101 Rel-16，第 6.2 节](https://www.etsi.org/deliver/etsi_ts/136100_136199/136101/16.22.00_60/ts_136101v162200p.pdf)。

`modem.b25` 中另外存在完整候选路径 `/nv/item_files/modem/lte/rrc/efs/pmax_pc2`
（文件偏移 `0x1d1cc6`）。其读取长度、单位与作用尚未确认，不能依据名字填入 26。

## 第二轮：NR ML1 / MAC 的实际配置表入口

继续绕过仅能力上报的 `cap_*` 命名，定位了底层参数的注册表。以下默认值取了完整字段长度，
未用遇到第一个 NUL 字节就截断的字符串读取方式。

| 目录 | 项名 | 长度 | 完整内置默认字节 |
| --- | --- | --- | --- |
| `nr5g/ML1/` | `rfmgr_mtpl_tx_backoff` | 1 B | `01` |
| `nr5g/ML1/` | `tx_power_backoff` | 12 B | `0300050032003200dc050000` |
| `nr5g/L2/mac/` | `mtpl_backoff` | 16 B | `01001e000f001e001e000000983a0000` |
| `nr5g/L2/mac/` | `tx_power_preset` | 8 B | `0000000000000000` |

以上目录均相对于 `/nv/item_files/modem/`。
`tx_power_preset` 的全零默认不能解释为发射 0 dBm，数据布局仍待追踪。

ML1 注册表地址 `0xd8d502a0`，92 项；注册函数 high 偏移 `0x195c12c`，
明确传入表地址、项数与 `nr5g/ML1/` 前缀。`rfmgr_mtpl_tx_backoff` 为索引 49，
`tx_power_backoff` 为索引 89。
MAC 注册函数 `0xc0ef5274` 明确传入表地址 `0xd8d69098`、37 项以及 `nr5g/L2/mac/` 前缀；
`mtpl_backoff` 为索引 18，`tx_power_preset` 为索引 31。

ML1 的 `rfmgr_mtpl_tx_backoff` accessor 为 high `0x195c668`，索引 `0x31`。
high `0x18f7020`、`0x18f704c` 是已找到的使用点：按有符号字节读取，零值走跳过分支，
非零值进入后续条件处理。尚未追完返回值到 RF 上限的调用链，因此不把写零称为解除全部功率限制。
MAC `mtpl_backoff` 的 accessor 为 `0xc0ef5510`，索引 `0x12`；字段单位和边界尚未解全。

这些是确认存在且有固定布局的研究入口，仍未形成可直接给用户写入的增强方案。

## 已有实机目录结果

此前保存的 `live-feature-efs-extra-tree.json` 中：

- `/nv/item_files/mcs/lmtsmgr/sar` 有 54 个普通文件，目录上报长度全部为 0。
- `/nv/item_files/mcs/lmtsmgr/battery` 中两个 BCL 文件也为 0 B。
- `/nv/item_files/rfnv` 有 22 个普通文件，包括较大的编号数据文件。

这是历史只读目录结果，不是本轮重新读取内容。
空 SAR 文件既不能解释为功率值为零，也不能解释为保护全部关闭。
编号 RFNV 的字段语义尚未确认，不从 X75 XQCN 复制 PA、天线、RF 路径或校准数据。

## 还差的证据

1. 在 X62 本身定位 `pmax_adjust*` 的路径构造和读取函数，确认完整数据布局。
2. 追踪 PC2 条件匹配到按频段功率能力输出，并核对本机 UE Capability 中的 `ue-PowerClass`。
3. 结合网络 P-Max、功控参数与同一次上传的功率限制/请求功率，判断当前真正限制来源。
4. 最终发射效果需要测量；DIAG 的 RF 目标功率不等同于功率计实测值。

下一次实机只读核对脚本已准备在 `build/reports/read-u50-power-config.py`。
它首先读取 `model_name` 并核对 U50 Pro/MU5120，随后只对固定路径发送 `read`，
不发送 AT 命令，不创建目录/文件，不重命名，不写 NV，不重启。
已用当前 MU3353 验证机型不匹配时在 EFS 调用前退出。

在这些证据补齐前，结论是“已找到研究入口，尚未确认可用调整配方”，不是“X62 完全不能调功率”。

## 第三轮：当前 U50 Pro 实机核对

### 真实 EFS 返回

机型读取为 `MU5120`，当时驻网 SA n78、100 MHz。
`read-u50-power-config.py` 的 11 个固定路径均返回 `OPEN: EFS errno 2`，不是权限错误或 DIAG 连接错误。
随后成功列目录作交叉检查：

- LTE `rrc` 只有 `cap`、`efs` 子目录，没有 `PC2_WHITELIST.xml`、`BAKWHITE.xml`。
- LTE `rrc/efs` 只有 `irat_sib_freq_list`、两个 release-ver 项及 `nr5g_fp_db`，没有 `pmax_pc2`。
- NR `ML1` 只有 `srch_conn` 及其 Subscription01 项，没有两个候选功率覆盖文件。
- NR `L2/mac` 目录不存在。
- NR `RRC` 目录正常，包含已接入的 QAM、MIMO、CSI-RS、SRS 配置，但没有本轮四项 `cap_*` 功率配置。

据此只能确认**这些路径当前没有外部覆盖文件**；不能把缺失等同于关闭，
也不能仅凭目录结果确定所有运行时功率限制来源。
LTE 原厂 HPUE 函数所要求的两个文件均缺失，不能直接通过其开关恢复出未知的白名单内容。

### 实机固件与旧解包并不相同

直接计算 `/firmware/image` 的 SHA-256 后发现版本差异，因此取出当前 MDT、所需分段与
`/usr/zte/zte_conf/fota/clade_meta.bin` 作离线解包。文件只保存到忽略目录
`build/reports/live-u50-firmware/`，不进入提交或安装包。

| 当前实机文件 | SHA-256 |
| --- | --- |
| `modem.mdt` | `8d6f78c9a7a18c048b649d719157c267b23914cb673647dbbda1c0f752019200` |
| `modem.b20` | `869c87144ef9bdb37977f61ff883074b18dd3a6bee8d87798f3b862c260257c1` |
| `modem.b25` | `3ad3462640254cfda36fec0f13268b361314240f42b0340959a25ec196badd5b` |

当前 C1 high 解包长度为 35,701,244 B。解包需要 b28 扩展段；缺少时原厂离线工具会崩溃，
补齐后正常退出。崩溃发生在电脑的 QEMU 离线进程，不在设备上。

已在当前 high 镜像重新匹配八项功率参数的描述符：四项 NR RRC、两个 ML1、两个 MAC。
其表位置、长度与完整内置默认字节均与上表一致；这八项布局并非只凭旧固件推测。
但代码位置并不全相同，例如当前 RRC 表注册引用在 high `0x1af2ee4`，
ML1 表注册引用在 `0x196ef60`。前两轮列出的旧版代码偏移不可盲用。
对照输出在 `live-u50-firmware/power-layout-comparison.json`。

当前 `modem.b12` 已重新反汇编 HPUE 函数：函数入口、查询/开启/关闭分支以及两个文件名仍一致，
部分被调用的库函数地址有变化。当前函数证据保存在 `live-u50-firmware/hpue-handler.asm`。

### AT 查询尝试的边界

已先检查 AT 端口进程占用，不抢占原厂使用的 `at_mdm0`、`at_mdm1`。
临时查询工具仅编入 `AT+ZENGCMD=1,1`，没有设置动作，尝试空闲 `at_mdm2` 时
`write` 返回 `EBUSY`，没有收到 AT 回显。因此没有验证到 AT 层的查询结果，不能声称命令实测成功。
该结果是端口忙，不能据此判定命令不存在。
临时 `/tmp/u50-hpue-query` 和本机临时 ADB 转发均已移除；未改端口 termios、未切网、未重拨或重启。

尚未确认的核心仍是：NR 各功率字段的单位、完整有效范围、运行时限制合成，以及本机实际 RF 输出。
本轮不把“文件存在/缺失”“表长度已确认”替代最终功率效果验证。

## 继续追踪：当前固件的 NR MAC 回退处理

以下地址只对应上面列出的当前实机固件，不套用于其他版本。

1. `c0dbd610` 调用 `c0ef55b0`，取得 `mtpl_backoff` 的 16 字节配置，并复制到 MAC 上下文 `+0x20..+0x2f`。默认字节为 `01001e000f001e001e000000983a0000`。
2. `c0dbe1f8` 处理消息 `0x1d670337`。在 `c0dbe244` 读取上下文 `+0x20` 的首字节；为零时跳过该处理流程，非零时处理消息 `+0x10` 的级别。正常分支区分级别 0、1、2，其他值进入错误路径。
3. 级别 0 清除当前回退状态并发送零值；级别 1、2 使用配置 `u16@2` 加表 `c4a6224c` 的对应项。当前表前 3 个半字为 `[0, 0, 30]`，默认计算结果分别为 30、60，随后限制在一个字节内。**这里尚未确认单位，不能把 30、60 直接标成 dB 或十分之一 dB。**
4. `c0dbfb70` 将计算值写入待发消息 `+0x14`，将配置 `u16@4` 写入消息 `+0x16`，将控制参数写入 `+0x18`，发送长度 `0x1c8`。消息头在初始化时设置为 `0x060d010c`。
5. 输入消息的构造函数是 `d98f67e4`，调用者 `d98f7d58` 从另一模块上下文 `+0x161` 取得级别；`-3` 哨兵转换为 0。该级别的最初来源仍需继续追踪。

这些证据确认了一个实际运行时回退处理开关及发送路径，但尚不足以确认最终射频限值、物理单位和适用条件。`0x060d010c` 被多个模块用于配置消息，不能仅凭编号推断为单独的“提功率命令”。`c0bb3460` 在当前固件是跳板，实际跳转到 `bfe84120`；之前沿其相邻函数查找接收端的方向不能作为接收链证据。

`tx_power_preset` 虽有名称、8 字节描述符和零默认值，但在已检查的 MAC 相邻专用访问函数中没有找到索引 31 的 getter。不能因此宣称它未使用，也不能据此设计可写预设值。

## 本机固件中的 LTE PC2 白名单样例

在原解包的非签名 MCFG 配置中找到 7 份包含 `PC2_WHITELIST.xml` 的配置：日本 KDDI、SBM、美国 TMO 的商用配置，以及中国 CMCC/CT 的 4 份实验配置。样例均列出 B41；中国实验配置的 XML 包含：

```xml
<pc2_whitelist version="1">
  <plmn id="FFF3FFF"><band id="41"></band></plmn>
  <plmn id="FFF2FF"><band id="41"></band></plmn>
</pc2_whitelist>
```

这确认了 X62 原厂资料中的 XML 结构，而不是从 X75 移植格式。实验 PLMN 的编码及匹配语义尚未核对，不把它们解释为通用通配符，也不把实验配置写入当前设备。当前实机的白名单文件仍未找到；样例存在不等于商用配置已经启用 PC2。

## 可复核材料

本地分析脚本与输出在忽略目录 `build/reports/`，不进入安装包：

- `audit-x62-power.py` / `x62-power-descriptors.json`
- `pc2-accessor-callers.asm` / `pc2-v2-consumer.asm`
- `power-class-init.asm`
- `live-feature-efs-extra-tree.json`（历史只读结果）
- `hpue-zengcmd-handler.asm` / `hpue-file-rename.asm`
- `nr-ml1-power-registration.asm` / `nr-ml1-accessors.asm`
- `nr-ml1-mtpl-consumer.asm` / `nr-mac-power-accessors.asm`
- `modem-file-slice.py` / `power-string-xrefs.py`（只读分析辅助脚本）

固件样本 SHA-256：

| 文件 | SHA-256 |
| --- | --- |
| `modem.mdt` | `291dfb7ae230e0f3c109de4565152a4f2dbce27ce9ed6063f56b9d96326cc030` |
| `modem.b20` | `d42be5c358d9453f8d67aa6905c0716e8289e6739ab9bc045cd96c8edc63c820` |
| `modem.b25` | `1fa85bc73ec345398a67c6f25b3f0ba1c59007f9a4ee9dd5fd532fcc9b749ec4` |
| `modem-c1-high.bin` | `39cc7ff4e49df596570f0e852680a3c4bd8531d01de6e94cb1a568467e58d6d7` |
