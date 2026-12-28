# X-CAN 控制接口协议（v1）

接口 1（`wIndex = 1`）专用于 X-CAN 控制与诊断，仅使用 EP0 厂商控制传输（`bmRequestType` 类型为 Vendor、收件人为 Interface），无数据端点。所有多字节字段均为小端序（Little-Endian）、定长载荷。

## 请求表

| bRequest | 名称 | 方向 | wValue | 载荷长度 | v1 状态 |
| --- | --- | --- | --- | --- | --- |
| `0x01` | `GET_INFO` | IN (D2H) | `0` | 24 B | 支持 |
| `0x02` | `GET_STATUS` | IN (D2H) | `0` | 20 B | 支持 |
| `0x03` | `GET_CAN_DIAG` | IN (D2H) | `0` | 64 B | 支持（由 `capabilities.bit2` 指示） |
| `0x10` | `ENTER_BOOT` | OUT (H2D) | `0` | 0 B | 支持（由 `capabilities.bit0` 指示） |
| `0x20`～`0x2F` | 错误注入请求 | 保留 | `0` | 保留 | 保留，STALL |

## 载荷布局

### `0x01 GET_INFO`（24 字节）

| 偏移 | 长度 | 类型 | 字段 | 说明 |
| --- | --- | --- | --- | --- |
| `0` | 2 | `u16` | `protocol_version` | 协议版本，固定为 `1` |
| `2` | 2 | `u16` | `reserved0` | 保留，固定为 `0` |
| `4` | 1 | `u8` | `fw_major` | 固件主版本 |
| `5` | 1 | `u8` | `fw_minor` | 固件次版本 |
| `6` | 1 | `u8` | `fw_patch` | 固件修订号 |
| `7` | 1 | `u8` | `hw_revision` | 硬件修订号 |
| `8` | 4 | `u32` | `capabilities` | 能力位图：`bit0` = `ENTER_BOOT`，`bit1` = `INJECT`，`bit2` = `CAN_DIAG`；未实现位恒为 `0` |
| `12` | 12 | `u8[12]` | `device_id` | 芯片 96 位唯一 ID（原样字节序） |

### `0x02 GET_STATUS`（20 字节）

| 偏移 | 长度 | 类型 | 字段 | 说明 |
| --- | --- | --- | --- | --- |
| `0` | 4 | `u32` | `uptime_ms` | 系统运行时间（ms，自然回绕） |
| `4` | 1 | `u8` | `termination_on` | 终端电阻开关：`0` = 关，`1` = 开 |
| `5` | 1 | `u8` | `clock_fault` | 时钟故障标志：`0` = 正常，`1` = 故障 |
| `6` | 1 | `u8` | `can_state` | `0`=ERROR_ACTIVE，`1`=ERROR_WARNING，`2`=ERROR_PASSIVE，`3`=BUS_OFF，`4`=STOPPED |
| `7` | 1 | `u8` | `reserved0` | 保留，固定为 `0` |
| `8` | 4 | `u32` | `can_rx_dropped` | CAN 启动至今接收丢帧计数 |
| `12` | 4 | `u32` | `usb_rx_rejected` | USB 拒绝的非法主机帧计数 |
| `16` | 4 | `u32` | `log_dropped` | 调试日志丢弃计数 |

### `0x03 GET_CAN_DIAG`（64 字节）

仅当 `GET_INFO.capabilities` 的 `bit2`（`CAN_DIAG`）置位时有效；未置位时回复 `STALL`。除当前错误状态与 TEC/REC 外，累计计数从最近一次 CAN 启动起算，按 `u32` 自然回绕。

| 偏移 | 长度 | 类型 | 字段 | 说明 |
| --- | --- | --- | --- | --- |
| `0` | 1 | `u8` | `can_state` | `0`=ERROR_ACTIVE，`1`=ERROR_WARNING，`2`=ERROR_PASSIVE，`3`=BUS_OFF，`4`=STOPPED |
| `1` | 1 | `u8` | `reserved0` | 保留，固定为 `0` |
| `2` | 2 | `u16` | `bus_load_permille` | 最近 1 秒总线负载千分比（`0`～`1000`）；按 ISO 11898-1 理论位数计算，不含动态填充位，为下限估计 |
| `4` | 4 | `u32` | `tx_errors` | 发送错误计数（TEC） |
| `8` | 4 | `u32` | `rx_errors` | 接收错误计数（REC） |
| `12` | 4 | `u32` | `rx_dropped` | CAN 启动至今接收丢帧计数 |
| `16` | 4 | `u32` | `tx_failed` | 单次发送模式下发送失败计数（注：gs_usb 数据通道为防发送槽泄漏仍会回送 `echo_id`，Linux 会将其计入已发送，真实失败数以本字段为准） |
| `20` | 4 | `u32` | `bus_off_count` | CAN 启动至今进入 BUS_OFF 的次数 |
| `24` | 4 | `u32` | `err_stuff` | 位填充错误计数 |
| `28` | 4 | `u32` | `err_form` | 格式错误计数 |
| `32` | 4 | `u32` | `err_ack` | 应答错误计数 |
| `36` | 4 | `u32` | `err_bit_recessive` | 隐性位错误计数（发隐性读到显性） |
| `40` | 4 | `u32` | `err_bit_dominant` | 显性位错误计数（发显性读到隐性） |
| `44` | 4 | `u32` | `err_crc` | CRC 错误计数 |
| `48` | 4 | `u32` | `rx_frames` | CAN 启动至今累计接收帧数 |
| `52` | 4 | `u32` | `tx_frames` | CAN 启动至今累计发送帧数 |
| `56` | 4 | `u32` | `rx_fps` | 最近 1 秒接收帧率（帧/秒） |
| `60` | 4 | `u32` | `tx_fps` | 最近 1 秒发送帧率（帧/秒） |

### `0x10 ENTER_BOOT`（0 字节）

仅当 `GET_INFO.capabilities` 的 `bit0`（`ENTER_BOOT`）置位时有效；未置位时回复 `STALL`。请求须为 OUT 方向、`wValue = 0`、`wLength = 0`，任何其他形式（IN、非零 `wValue` 或非零 `wLength`）一律回复 `STALL`。

设备在 USB 中断中接受请求并先完成 USB 状态阶段，随后在任务上下文中停止 CAN、使收发器进入待机，在备份交接区登记进入 Boot 并触发系统复位；从收到请求到复位的总耗时不超过 500 ms。

## 错误行为

- 以下情况一律回复 USB `STALL`：
  - 接口号不是 `1`；
  - `wValue != 0`；
  - 传输方向错误（如对 `GET_INFO`/`GET_STATUS`/`GET_CAN_DIAG` 发 OUT，或对 `ENTER_BOOT` 发 IN）；
  - `ENTER_BOOT` 的 `wLength != 0`；
  - 保留请求（`0x20+`）或未知 `bRequest`。
- IN 请求的 `wLength` 处理遵循 USB 惯例：
  - `wLength < 载荷长度`：返回前 `wLength` 字节的截断前缀（`wLength == 0` 返回 0 字节）；
  - `wLength >= 载荷长度`：返回完整定长载荷（短包结束）。

## 兼容规则

- 同一主协议版本内，只允许在既有载荷**尾部追加新字段**，禁止修改、删除或重排已有字段的偏移与含义。
- 新增可选请求必须分配新的 `bRequest` 并在 `GET_INFO.capabilities` 中对应置位；未置位时设备返回 `STALL`。
- 主机应按实际返回字节数解析已知前缀，忽略尾部未知扩展字节；若发生不兼容变更须递增 `protocol_version`。
