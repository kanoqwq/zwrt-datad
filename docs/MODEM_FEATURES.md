# 基带特性项（NR RRC 能力控制）适配文档

特性方案源自「A弟」。datad 负责网页接入、EFS 操作、备份与校验。

最新固件布局结论见 [SDX62 四项配方核对（2026-12-19）](SDX62-FEATURE-LAYOUTS-20261219.zh-CN.md)：
CSI-RS 为 195 B，SRS v2 为 1276 B，两项门限都是 4 B 且编码不同，`rxlevmin_threshold` 位于大写 `RRC`。
这些发现已落实到当前代码：CSI-RS 195 B、NR 自定义门限 `4b 00 00 00`（−150 dBm）。
id 8 不再允许启用，仅按原小写路径恢复旧备份，不把旧备份重定向到大写 RRC。
正确的大写 RRC 参数以新 id 10 提供，采用 `b5 ff ff ff`（int32 LE −75、2 dB 步进），
与旧 id 8 分别备份恢复。最终门限取本地与网络广播值中较高的一方。
此前有效性核对见 [SDX62 特性审计（2026-12-19）](SDX62-FEATURE-AUDIT-20261219.zh-CN.md)。
下文历史表中的“已验证”仅涉及字符串/路径依据，不代表当前配方及优化效果已经实机验证；
尤其 CSI-RS 的公开配置长度与当前配方不同，不能按名称存在就认定全部可用。

网页名称统一按方案的优化用途展示：下载优化、信道测量优化、多天线优化、上传优化、
多载波上行探测优化、弱信号驻网优化、弱信号选网优化。
原始键名保留在配置详情中，不把 `disable`、`limit` 直接当作开关的实际效果。
以下技术表中的键名和作用推断供核对使用；写入并回读成功与实际无线效果分别记录。

datad 不需要新的写入器。U60 那套 `u60_nvflash` 做的事只有一件：经设备上的 `libdiag`（DCI）
把固定的字节写进 EFS 特性文件，再回读校验。这正是 datad 现有 `efs-worker` 已经实现的
EFS2 协议（见 [EFS.md](EFS.md)）。要做的只是在 `Efs::execute` 之上加一层
“特性目录 + 备份 + 回读校验 + 恢复”。

本文给出机制、两套平台的特性目录、建议的实现流程与未验证项。协议细节不再重复，
以 `rust/efs_worker.c` 为准。

## 结论

| 项目 | 结论 |
| --- | --- |
| 适用机型 | 仅 U50Pro（sdxlemur / SDX62）。U50S 未核对，先返回不支持 |
| 可用特性 | 7 项可启用：NR RRC 5 项、弱信号门限 2 项；另保留 id 8 的旧配置恢复，不提供 3DLCA SRS 和高速移动优化项 |
| SDX75 专属、SDX62 没有 | 5 项：FDD UL MIMO 两项、SRS+UL MIMO 控制、SWUL 两项 |
| LTE 特性表 | 不纳入。SDX62 上路径不同，默认值与位含义都和 SDX75 那张表不是一回事 |
| 默认状态 | 特性覆盖文件不存在时使用基带默认行为。仅在明确提交写入时，逐级创建固定特性路径下缺失的目录（含 `nr5g`、`RRC`、`rrc`）；读取状态不创建目录 |
| 写入方式 | 复用 `Operation::Write`，省略 offset（截断替换）；不需要改 worker |
| 生效 | 写入后提示手动重启；apply 成功仅表示已写入并回读校验，实验项是否生效取决于固件，不自动重启 |

写入前要求 `/nv/item_files/modem` 已存在且为目录；之后仅按服务端固定特性路径逐级检查、
创建缺失目录，每次创建后核对目录类型。继续使用 worker 的路径保护，不跟随链接写入，
不替换同名文件，不提供任意路径建目录，也不在恢复时删除目录。

## 机制

这些“特性”是调制解调器在特定时刻读取的 EFS 文件，不是传统数字 NV：

- `/nv/item_files/modem/nr5g/RRC/cap_*`：NR5G RRC 组装 UE 能力时读取（开机、模式切换）。
- `/nv/item_files/modem/nr5g/rrc/q_rxlevmin_custom` 等：小区选择/驻网门限。
- `_Subscription01` 后缀是副卡实例；U50Pro 单卡，默认不同步。

默认不存在时基带用编译内置值。写入后以 EFS 文件为准；删除文件即回到默认。
按 MCFG 的加载机制，运营商配置只在自己的条目缺失时补写，不会覆盖或删除这些项，
换卡后应当保留；这一点未在真机上验证。

U60 原工具的行为（已核对源码与其内嵌 payload 一致）：

1. 通过 DCI 发 EFS2 命令打开文件（`O_WRONLY|O_CREAT|O_TRUNC` = `0x241`，模式 `0666`）。
2. 分块写入固定字节。
3. 重新只读打开，逐字节回读比较，长度多一字节也算失败。
4. 任一项失败立即停止，之前已写入的项不回滚。

datad 的 worker 与之等价：`write` 省略 offset 时同样用 `0x241` 打开并截断，按 150 字节分块。

## 特性目录：U50Pro / SDX62

值沿用 SDX75 原工具写入的同一份字节。路径大小写敏感：前 5 项在大写 `RRC` 目录，
id 7 在小写 `rrc` 目录。id 8 的小写路径仅为旧版本恢复兼容，不是基带实际参数路径。

| id | 键 | 目录 | 值 | 含义（按名称推断） | 路径可信度 |
| --- | --- | --- | --- | --- | --- |
| 1 | `cap_control_dl_256qam` | `RRC` | `01 01 00` | 强制下行 256QAM 能力 | 已验证 |
| 2 | `cap_csi_rs_32_port_control` | `RRC` | 195 字节：`01 01 00 ff ff ff` + 189 × `00` | CSI-RS 能力配置；长度已由 X62 注册表和使用代码确认 | 已验证 |
| 3 | `cap_limit_rf_mimo` | `RRC` | 44 × `00` | 恢复与固件内置默认相同的 MIMO 配置 | 已验证 |
| 4 | `cap_disable_ul_256qam` | `RRC` | `01 01 00` | 上行 256QAM 控制（项名是 disable） | 已验证 |
| 5 | `cap_srs_carrier_switch_per_plmn_control_v2` | `RRC` | 1276 字节：`01 ff ff ff 01 01` + 1270 × `00` | 按 PLMN 的 SRS 载波切换 | 已验证 |
| 7 | `q_rxlevmin_custom` | `rrc` | `4b 00 00 00` | int32 LE 75，内部换算 −150 dBm | 已验证 |
| 10 | `rxlevmin_threshold` | `RRC` | `b5 ff ff ff` | int32 LE −75；最终 `2 × max(本地值, 网络广播值)` | 已验证 |
| 8 | `rxlevmin_threshold` | 旧版 `rrc` | 旧版 `4b`，禁止启用 | 仅恢复旧配置；实际参数位于大写 RRC，采用另一种有符号编码 | 仅恢复 |

目录全路径：`/nv/item_files/modem/nr5g/RRC/` 与 `/nv/item_files/modem/nr5g/rrc/`。

原 id 6（3DLCA SRS）及 id 9（高速移动优化）已移除，其余 id 保持不变，避免旧备份错配；批量恢复不包含这两项，不自动改动历史文件。

“已验证”的依据只来自基带镜像（`modem.b20`）：`RRC` 目录有同组 `cap_*` 项的完整路径串
（`/nv/item_files/modem/nr5g/RRC/cap_limit_rf_mimo` 等），`q_rxlevmin_custom` 有自己的完整路径串。
进一步还原注册表后已确认实际 `rxlevmin_threshold` 在大写 RRC，默认 int32(-70)。
它与网络值取最大值后乘 2，id 10 使用负数 −75，不再复用正数 75 的旧配方。
所有项目仍需区分格式/路径确认和实际无线收益，没有默认批量启用组合。

EFS 分区镜像里能搜到几十份路径清单。那些是缓存在 EFS 里的配置包（运营商 MCFG、厂家 NV 包）
的索引，只说明“某套包会写哪些文件”，不是设备上的实际目录，不能用来判断某项是否已存在。
某项是否在设备上，只能列真机目录确认。

原工具把两项都写为单字节 `0x4b`（75）；这与已核对的 X62 读取代码不一致，当前不再照搬。

配置包清单里还有一批 LTE 侧的高铁条目（`hst_scan_params`、`hst_opt_params`、`pref_nr_hst_param`、
`x2l_redir_hst_nr5g_opt_params`）。它们是否已落到设备 EFS 取决于对应的包是否应用过，真机目录里可能没有。
这些 LTE 参数不在本次特性目录内；NR 侧的 `hst` 也不再作为 U50 Pro 可用特性提供。

## 特性目录：SDX75（U60Pro，ARM64 参照）

目录 `/nv/item_files/modem/nr5g/RRC/`，值来自 `u60_nvflash_no_xqcn_data.h`。

| 原 id | 键 | 值 |
| --- | --- | --- |
| 1 | `cap_control_dl_256qam` | `01 01 00` |
| 2 | `cap_control_fdd_ul_mimo` | `01 01` |
| 3 | `cap_control_fdd_ul_mimo_multi_ccs` | `ff ff 03 00 00 00 00 00 ff ff 03 00` |
| 4 | `cap_csi_rs_32_port_control` | 原工具 196 字节：`010100ffffff` + 190 个零；仅记录来源，不作为 X62 布局 |
| 5 | `cap_ctrl_srs_as_and_ul_mimo` | `01` |
| 6 | `cap_limit_rf_mimo` | 44 × `00` |
| 7 | `cap_disable_ul_256qam` | `01 01 00` |
| 8 | `cap_srs_carrier_switch_per_plmn_control_v2` | 1276 字节，同上 |
| 9 | `cap_srs_cs_3dlca_control` | 同上 |
| 10 | `cap_swul_control` | `01` |
| 11 | `cap_swul_type_control` | 12 × `01` |
| 12 | `hst` | 同上 |
| 13 | `q_rxlevmin_custom` | `4b` |
| 14 | `rxlevmin_threshold` | `4b` |
| 15/16 | `lte/ML1/lte_feature_enable`、`_Subscription01` | `ff ff ff ff ff ff ff ff ff ff ff fd ef ff ff ff ff ff ff ff 80` + 12 × `00` |
| 17/18 | `lte/ML1/lte_feature_disable`、`_Subscription01` | 11 × `00`，`02 10`，19 × `00` |

原工具的“推荐默认”是第 15–18 项（LTE 表），NR 项默认全不勾。

## 不纳入的项

| 项 | 原因 |
| --- | --- |
| SDX62 上的 LTE 特性表 | 路径是 `modem/lte/rrc/efs/`，运营商默认值几乎全 0（只有第 177/178 位），与 SDX75“全 1 挖洞”的表不同；位含义跟基带版本走，照抄等于乱开位 |
| 1024QAM | SDX62 基带没有这个开关，只有上下行 256QAM 两项 |
| SWUL / SUL | SDX62 基带里没有对应项名 |
| 条件切换、网络切片、终端节电 | 没有独立开关。切片在 ZTE 拨号参数里（`nssai_pdn*_switch`），节电是路由/WiFi 休眠 |
| `cap_control_pc1dot5`、`hpue_ulca_enable`、`pmax_adjust*` | 功率类，SDX62 上也有，但不提供，避免把上行功率顶到核准等级之上 |

## 历史实现草案（以“当前 Web 实现”为准）

### 复用点

`rust/src/efs.rs` 的 `Efs::execute`，全部经同一个 EFS 槽串行执行：

| 步骤 | Operation | 说明 |
| --- | --- | --- |
| 探测存在 | `Operation::Stat(path)` | 不存在返回 404，即 `absent` |
| 备份 / 回读 | `Operation::Read(ReadQuery { path, length: Some(n), offset: Some(0) })` | `data.hex / bytes / next_offset / eof` |
| 写入 | `Operation::Write(WriteRequest { path, hex, offset: None })` | 创建并截断替换整个文件 |
| 恢复默认 | `Operation::Delete(DeleteRequest { path, directory: false })` | EFS unlink |

worker 的 `--guarded` 规则只保护根目录及其直属条目，`/nv/item_files/...` 放行。

回读校验用 `length = 期望长度 + 1`：要求 `bytes == 期望长度` 且 `eof == true`，
这样长度不符（多或少）都能发现。

`execute` 每次调用各自占用和释放 EFS 槽。一项特性的“备份 → 写 → 回读”是三次调用，
中间可能被 App 的文件操作插入。建议给 `efs.rs` 加一个批量/独占入口，在整个流程期间持有槽；
拿不到时返回现有的 `409/efs_busy`。

### 数据与状态

- 目录表：编译期常量。`id`、`key`、`dir`、`group`、`hex`、`mirror`、`path_trust`、`note`。
  长值用构造函数生成（头部 + 指定数量的 `00`），不要把 1276 字节摊成字面量。
- 期望状态：`<data_dir>/modem-feature.json`，字段 `version`、`ids`、`mirror_sim2`。
- 备份：`<data_dir>/modem-feature/backup/<key>[_Subscription01].bin`，目录 0700、文件 0600，
  只在目标原本存在时生成。原工具不做备份，这里是补上的。

### 单项应用流程

```
stat(path)
  存在 → read 全量 → 写备份
  不存在 → 记录“无备份”
write(path, 目录值)                 offset 省略
read(length = len + 1) → 必须等于目录值且 eof
  成功 → 记为 applied
  失败 → 有备份则回写备份并回读；无备份则 delete；停止，返回已完成的项
mirror_sim2 → 对 <key>_Subscription01 重复整套流程，备份文件名带后缀
```

与原工具一致：单项失败即停止，之前已成功的项保留并如实返回，不自动回滚、不自动重试。
写失败或超时可能已经改了部分内容，所以失败分支必须做恢复动作，而不是当什么都没发生。

### 恢复流程

当前实现按 `<data_dir>/modem-feature/backup/<id>.json` 中的原始记录恢复：

- 原本存在文件：回写记录的完整原始内容，并核对内容、长度及 EOF。
- 记录明确表示原本不存在文件：删除本次新增文件，并再次确认不存在。
- 没有原始记录但文件已经存在：拒绝恢复，保留文件；即使内容刚好等于配方，也不能据此认定是 datad 新增的。
- 没有原始记录且文件不存在：不操作 EFS，记录已确认的缺失状态。

恢复成功后保留记录并标记为非启用；重复启用期间不以配方覆盖最初备份。
恢复完成后再开启，会以新一轮开启前的内容为基准。自动创建的目录不会在恢复时删除，
也不递归清理目录。备份记录不包含 EFS 时间戳和其他元数据，因此内容恢复不能表述为整个分区逐字节复原。
两个状态都要在 `state` 里区分：`default`（已恢复）和 `backup_restored`。

### 状态查询

`state` 需要读 EFS，会占用槽，按需刷新，不并入周期采集。每项归类：

| 状态 | 含义 |
| --- | --- |
| `absent` | 文件不存在，基带默认行为 |
| `applied` | 内容等于目录值 |
| `other` | 文件存在但内容不同（别的工具写过，或基带版本差异） |
| `error` | 读取失败，保留 `efs_errno` |

启动时只比对期望状态与实际状态并报告 `drift`，不自动写。

### API

沿用 `/efs/*` 的约定：Bearer 鉴权、`Cache-Control: no-store`、不加入 `/control`
与云端面板动作白名单、未声明字段拒绝、路径不经 shell。

| 方法与路径 | 请求 | 用途 |
| --- | --- | --- |
| `GET /modem-features` | 无 | 目录与平台可用性；不连接调制解调器 |
| `GET /modem-features/state` | 无 | 刷新并返回每项状态与 `drift` |
| `POST /modem-features/apply` | `{"ids":[1,7],"mirror_sim2":false}` | 应用；成功返回 `reboot_required:true` |
| `POST /modem-features/restore` | `{"ids":[1,7]}` 或 `{"all":true}` | 恢复默认 |

平台不可用时返回 `{"available":false,"reason":"unsupported_model"}`；
worker 未编入时沿用 `worker_not_built` 与 503。错误码直接复用 `efs_busy`、
`efs_worker_failed`、`efs_worker_protocol` 及原有 HTTP 状态。

### 界面

分两组展示：`NR RRC`（1–5）、`弱信号优化`（7、10）。旧 id 8 仅在存在遗留内容、备份、漂移或恢复需求时显示。要点：

- 没有默认批量启用；第 8 项无启用开关，只提供旧配置恢复。
- 刷写需二次确认；面板列出每项的 EFS 路径和值预览。
- 每项与全局都有“恢复默认”，并显示备份是否存在。
- 明示“重启后生效”和“可能导致驻网、速率异常”。

## 测试

### 当前 Web 实现

- 网页入口为「设置 → 基带特性 · U50 Pro」，其他机型隐藏；服务端也独立校验机型。
- 只开放本机鉴权的四个 `/modem-features` 接口，不提供 `/control` 或 NMS 动作。
- U50 Pro 按单卡处理，拒绝 `mirror_sim2:true`。全部恢复用 `all:true`，不创建任何默认启用组合。
- 当前备份与事务记录合并为 `<data_dir>/modem-feature/backup/<id>.json`，
  包含原始 HEX 或原本不存在的记录、期望状态和中断标记。目录 0700、文件 0600，
  写 EFS 前原子保存并同步；重复应用期间保留首次原始内容。
- 正常启停 datad 不读写这些 EFS 项；进入页面自动读取一次当前状态，后续可点「刷新状态」，
  同时比对持久记录报告 drift。没有轮询或开机自动应用。
- 特性事务和现有文件管理器共用同一个 EFS 独占槽。HTTP 断开后已提交事务继续完成，
  不因页面退出释放半途写入的槽。
- 出错后只恢复当前失败项，之前成功项保留并返回 results；恢复未验证成功时保留中断标记，
  阻止再次应用，须先执行恢复。所有网络错误都不会自动重发写请求。
- 未接管且内容与目录值不同的文件，没有原始备份时禁止直接“恢复默认”，须先在 EFS 管理器核对。
- 操作弹窗沿用网站组件，保留二次确认与取消动画，不加倒计时；不自动重启。
- `restore_only:true` 的 id 8 被 apply 拒绝，但允许 restore。恢复始终定位旧小写路径，
  不迁移备份到实际大写 RRC 参数，不删除未知且无备份的自定义内容。
- 正确参数为新 id 10，使用独立的 `10.json` 备份；恢复旧 id 8 不改变新参数，恢复 id 10
  不改变旧小写路径。回归覆盖二者同时存在、分别应用与恢复。
- 从旧 CSI-RS 196 B 或旧门限单字节升级到正确配方时，仍保留首次原始备份。

回归命令（全部使用假设备/假 EFS）：

```sh
cargo test --manifest-path rust/Cargo.toml --locked modem_features::tests
cargo build --manifest-path rust/Cargo.toml --locked --bin zwrt-datad
python3 tests/modem_features_http_test.py
python3 tests/efs_http_test.py rust/target/debug/zwrt-datad
npm run build --prefix web
npm test --prefix web
python3 tests/web_modem_features_browser_test.py
```

- 目录单测：每项字节长度、长值构造结果、id 与键一一对应、路径无重复斜杠。
- 流程单测：用可注入的 EFS 实现（或现有 `ZWRT_DATAD_EFS_TEST_WORKER` 注入方式）覆盖
  `absent → 写入 → 校验`、`存在 → 备份 → 写入`、`回读不一致 → 回写备份`、
  `无备份失败 → 删除`、`恢复：回写备份`、`恢复：删除`、副卡镜像各一套。
- HTTP 测试：两个端口的鉴权、非法 id、重复 id、空列表、`efs_busy`、503、`no-store`。
- 不接触真实调制解调器。

## 真机验证步骤

1. `GET /efs/status` 确认 worker 已编入。
2. `GET /efs/list?path=/nv/item_files/modem/nr5g`：确认 DCI 通，并看清真机上现有的目录和文件。
   要写的项应当是这里没有的；已存在的项先读出来再决定是否备份覆盖。
3. 只应用第 7 项，回读为 `4b000000`；重启后核对 `state` 和驻网表现。格式校验通过不等于收益已验证。
4. 恢复第 7 项，确认 `absent`。
5. 再逐项验证其余可启用项；第 8 项只验证旧配置恢复，不能再用于新写入。

## 风险与未验证项

- 值取自 SDX75 的构建，SDX62 对这些数据结构和长度的兼容性尚未验证。
  不能保证“多写会忽略”或“长度不符只会无效”；可能出现能力上报、驻网异常或基带故障。
  EFS 回读一致只证明文件已写入，不证明基带识别该配置或实际功能已启用。
- 第 8 项已停用新写入；旧路径仅用于恢复兼容。
- 能力类条目会改变 UE 能力上报，个别网络下可能出现注册或吞吐异常；恢复方式是删除文件并重启。
- 这些 EFS 项会随 ZTE 的 EFS 备份/恢复功能一起流转，也会跨固件升级保留。
- U50S 的基带未核对，在拿到它的 modem 镜像并确认项名之前不要放开。
- 以上全部来自静态分析（U50Pro 基带镜像字符串、SDX75 工具源码；EFS 分区镜像里的路径清单只是
  配置包索引，不代表设备现状），
  真机上基带是否放行 EFS 写入尚未验证；流程里的失败分支已按“可能已写入”处理。

## 来源

- SDX75 原工具：`u60_nvflash`（ChaCha20 + memfd 加载器，payload 为 UPX 压缩的 aarch64 程序）
  及其源码 `u60_nvflash_no_xqcn*.c/h`。解密解包后的字符串与源码逐条一致，只写特性文件，
  不写 XQCN/RFNV。
- SDX62 基带镜像 `modem.b20` / `modem.b25` 的项名字符串。EFS 分区镜像里的路径清单是配置包索引，
  只用来发现项名，不代表设备现状。
- 分析产物在 `D:\随身WiFi\u50pro\`：`mcfg_tool.py`（MCFG 解析）、`mcfg_out\`（运营商 MCFG 导出）、
  `u50_nvflash\`（参考实现，可删）。
