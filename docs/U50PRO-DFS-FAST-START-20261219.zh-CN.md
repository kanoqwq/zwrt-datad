# U50 Pro：80 MHz 快启后切换 160 MHz 的可行性

## 结论

当前实机驱动没有可用的 Agile DFS 后台检测实现，传统 pre-CAC 路径又明确要求已有热点位于 2.4 GHz。因此不能只在 datad 中增加一个 60 秒定时器，就实现“5 GHz 非 DFS 80 MHz 持续服务，同时检测相邻 DFS 频段，然后平滑扩展到 160 MHz”。

单纯在 80 MHz 运行 60 秒，不等于已经对额外频段完成 CAC。随后切到含 DFS 频段的 160 MHz，仍可能进入停发等待。最终是否可免再次 CAC，要由对应信道的有效检测状态决定，不能由 datad 的墙钟定时器代替。

## 实机只读证据

- 设备序列号：`MU5120ZTED0000000`。
- 内核：`5.4.226`。
- 驱动：`/usr/lib/modules/5.4.226/extra/wlan.ko`，6,963,465 字节。
- SHA-256：`61ba8f0409f412e21273794f6ca6126359776ac37657cfe4417ee9b8a9682c77`。
- 检查时 Wi-Fi 处于关闭状态，没有可用 wiphy；没有为了查询能力启动热点或改变现有配置。

驱动 ELF 保留了函数符号和重定位，已从当前设备拉取文件离线核对，以下均为 `.text` 内偏移。

| 函数 | 偏移 | 实际行为 |
| --- | --- | --- |
| `tgt_dfs_agile_precac_start` | `0xef84c` | 只有 `mov r0, #0; bx lr`，未启动检测 |
| `tgt_dfs_set_agile_precac_state` | `0xef854` | 同为空实现 |
| `target_send_agile_ch_cfg_cmd` | `0xf0d84` | 同为空实现，未发送配置 |
| `ucfg_dfs_get_agile_precac_enable` | `0xefc54` | 正常对象路径将输出 enable 写为 0；不是实际可启用的后台检测路径 |
| `wlan_hdd_request_pre_cac` | `0x7d850` | 先要求 DBS 能力；在 `0x7dae8` 调用 `wlan_reg_is_24ghz_ch_freq`，非 2.4 GHz 进入拒绝分支 |

传统 pre-CAC 拒绝分支通过重定位指向真实字符串：`pre CAC alllowed only when SAP is in 2.4GHz:%d`。这不是仅凭二进制中出现关键词判断支持或不支持。

## 可选方向及验证边界

1. 使用设备当前监管域允许的非 DFS 信道运行 80 MHz，可以避免该信道初次启动时的 DFS CAC；自动选到 DFS 信道则不成立。
2. 保持 2.4 GHz 提供连接，同时让 5 GHz 完成 CAC 后上线，是另一种方案；目前只确认驱动中有受条件限制的传统 pre-CAC 路径，尚未做双频启停及终端连接测试，不能宣称已经完成。
3. 5 GHz 80 MHz 在线服务期间检测其他频段，需要真正可用的后台检测能力。当前发现的空实现不能通过添加 hostapd 配置项修复，也不修改驱动跳过检测。

hostapd 对后台雷达检测的说明同样要求驱动及射频支持：
[hostapd.conf](https://android.googlesource.com/platform/external/wpa_supplicant_8/+/refs/heads/master/hostapd/hostapd.conf)。

离线反汇编证据保存在忽略目录 `build/reports/`：`u50-agile-dfs-stubs.asm`、`u50-agile-channel-stub.asm`、`u50-agile-dfs-enable.asm`、`u50-precac-request.asm`。本次没有修改 datad、Wi-Fi 配置或设备运行状态。
