# SDX62 四项配方的固件布局核对

逆向过程没有改写实机 EFS。后续代码已修正 CSI-RS 为 195 B、自定义门限为 `4b000000`，
旧 id 8 改为仅恢复，避免继续按错误路径和编码写入。下表保留发现问题时的配方对照。
随后已将正确的大写参数接为 id 10，写入 `b5ffffff`（int32 LE −75），与旧路径独立备份。
它仍受网络广播门限约束，不承诺把最终门限强制降低到 −150 dBm。
以下结论适用于本地 U50 Pro 解包中的这份固件，不直接推广到所有 X62 固件。

## 结论

| 项目 | 这份 SDX62 固件的定义 | 现有配方的问题 |
| --- | --- | --- |
| `cap_csi_rs_32_port_control` | 大写 `RRC`，195 B (`0xc3`) | 当前 196 B 多一字节；按现有前缀保留 `01 01 00 ff ff ff` 时，尾部应是 189 个零，不能是 190 个零 |
| `cap_srs_carrier_switch_per_plmn_control_v2` | 大写 `RRC`，1276 B (`0x4fc`)；固件有直接使用代码 | 当前字节数正确。长度为 `1 + 255 × 5`，首字节为条目数，不是简单的“版本号必须为 2” |
| `q_rxlevmin_custom` | 小写 `rrc`，读取 4 B；加载后计算 `-(value << 1)` | 单字节 `4b` 不符合读取长度；若表达数值 75，对应完整文件为 `4b 00 00 00`，换算后为 −150；读取失败走内置 −118 |
| `rxlevmin_threshold` | **大写 `RRC`**，4 B 有符号整数；默认 `ba ff ff ff` = −70 | 原小写路径是错误推断；本项与上一项的编码不同，不能复用正数 75。消费端取 `max(网络值, 配置值)` 后乘 2；`4b 00 00 00` 会造成 +150 的错误门限 |

`rxlevmin_threshold` 的单位在转换前是 2 dB 步进，转换后为 dBm。
默认 −70 对应下限 −140 dBm。若配置为 −75（`b5 ff ff ff`），它仍会与合法网络值取最大值；
在本段代码校验的网络值范围 −70 至 −22 内，这不会把最终门限降低到 −150 dBm。
因此，不能把这项简单包装成“填 75 就能弱信号防踢”。

`q_rxlevmin_custom` 的 −150 是自定义门限的内部换算值，不是接收灵敏度保证；
这里没有做改写后驻网、吞吐或切换的实机对照。正确格式也不等于必然有实际收益。

## 原始证据定位

### 1. NR RRC 注册表

`modem-c1-high.bin` 同时含代码和数据，不能把它全部当成指令。
前次检查只在 low 数据中寻找表，因此漏掉了 high 中的完整名称指针。

- 注册入口：high 文件偏移 `0x1a71d68`，传入表地址 `0xd8d56250`、项数 200、公共路径前缀。
- 公共前缀：`modem.b20` VA `0xc4a4d2f8`，内容 `/nv/item_files/modem/nr5g/RRC/`。
- 表在 high 文件偏移 `0xd56250`，每项 `0x24` B。
- 每项 `+0x00`：项名指针；`+0x04`：内置默认内容指针；`+0x08`：长度。

| 索引 | 描述项地址 | 名称 | 长度 | 默认内容指针 |
| --- | --- | --- | --- | --- |
| 32 | `0xd8d566d0` | `cap_csi_rs_32_port_control` | `0xc3` | `0xc4a44855` |
| 89 | `0xd8d56ed4` | `cap_srs_carrier_switch_per_plmn_control_v2` | `0x4fc` | `0xc4a46e7c` |
| 172 | `0xd8d57a80` | `rxlevmin_threshold` | `4` | `0xc4a48ffc` |

CSI-RS 消费代码 high 偏移 `0x1a06148` 起，经访问器索引 `0x20` 取配置；
`0x1a061a8`、`0x1a061b8` 明确使用 `0xc3` 进行复制。

SRS v2 消费代码 high 偏移 `0x1a34a0c` 起，经访问器索引 `0x59` 取配置；
`0x1a34a54`、`0x1a34a64`、`0x1a34b70` 明确使用 `0x4fc`。
兼容旧版 SRS 表的转换循环把旧版每条 3 B 扩为新版每条 5 B，并保留开头的条目数。
当前配方可拆成 `01` + `ff ff ff 01 01` + 1270 个零，结构长度匹配；
两个控制字节的具体无线效果仍应结合后续调度对照确认，不凭长度推断其全部语义。

### 2. q_rxlevmin_custom 的独立加载路径

该项不在上述大写 RRC 注册表中。`modem.b20` VA `0xc4a2e4bc` 是完整小写路径：

```text
/nv/item_files/modem/nr5g/rrc/q_rxlevmin_custom
```

high 文件偏移：

```text
0x19b0254–0x19b025c  r0 = 路径；r1 = 目标缓冲区；r2 = 4；调用读取包装器
0x19b0264            缺省值 r2 = -0x76（-118）
0x19b026c            r2 = memw(r17 + 0x30)
0x19b0270            r2 = 0 - (r2 << 1)
0x19b0274–0x19b0278  对换算结果做上界检查，失败取 -118
0x19b0280            保存换算后的值
```

读取包装器从 high 偏移 `0x19b0158` 跳到 `0x219bd20`，再进入 `0x219bd30`。
`0x219bee0` 起执行读操作，`0x219bf24–0x219bf34` 比较返回字节数与请求长度，
短读不是“自动用零补齐成功”。因此单个 `4b` 不能等同于完整 32 位 75。

### 3. rxlevmin_threshold 的消费方式

- 访问器 high 偏移 `0x1a7344c`，通过索引 `0xac` 访问注册项。
- high `0x196bb10–0x196bb24` 将 32 位值保存到上下文 `+0x17fa4`。
- 默认指针 `0xc4a48ffc` 处为 `ba ff ff ff`，即 `int32_le(-70)`。
- high `0x197ad80–0x197ad8c` 读取网络下发的有符号字节，校验 −70 至 −22。
- high `0x197ad94–0x197ada8` 读取本地阈值，执行 `max`，然后左移一位。

等价关键代码：

```c
int32_t local_q = read_int32_le("/nv/item_files/modem/nr5g/RRC/rxlevmin_threshold", -70);
// 此段要求 network_q 在 [-70, -22]。
int32_t effective_dbm = 2 * max(local_q, network_q);
```

这与 `q_rxlevmin_custom` 的 `-2 * value` 不是同一种编码。

## 公开资料交叉核对

- [运营商配置解析中的 CSI-RS 项](https://carrierexplode.com/ios/carriers/Verizon_LTE_US/69.1.0/files/overrides_D73_D74_D27_D28.der.pri) 显示 195 B，与本地 X62 描述和消费代码一致。
- [公开 X70 配置解析](https://carrierexplode.com/ios/builds/23G71/Mav23/configs) 有相同 SRS v2 名称和 `02 ff ff ff 00 00 ...` 内容；只能作交叉参照，本结论以 X62 本地代码为依据。
- 解压与寻址参考 [qualcomm_baseband_scripts](https://github.com/mzakocs/qualcomm_baseband_scripts) 与 [qualcomm-q6zip](https://github.com/nlitsme/qualcomm-q6zip)；没有把其他设备的固定地址直接作为本固件地址。

中间 JSON 和有界反汇编保存在忽略的 `build/reports/`：
`sdx62-feature-descriptors.json`、`q-rxlevmin-read.asm`、`csi-rs-consumer.asm`、
`srs-v2-consumer.asm`、`nr-rrc-accessors.asm`、`rxlevmin-threshold-consumer.asm`、
`rxlevmin-threshold-xrefs.asm`。这些文件不包含新的设备 EFS 写入。
