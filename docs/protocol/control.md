# X-CAN 控制接口协议（v1）

接口 1（`wIndex = 1`）专用于 X-CAN 控制与诊断，仅使用 EP0 厂商控制传输（`bmRequestType` 类型为 Vendor、收件人为 Interface），无数据端点。所有多字节字段均为小端序（Little-Endian）、定长载荷。

## 请求表

| bRequest | 名称 | 方向 | wValue | 载荷长度 | v1 状态 |
| --- | --- | --- | --- | --- | --- |
| `0x01` | `GET_INFO` | IN (D2H) | `0` | 24 B | 支持 |
| `0x02` | `GET_STATUS` | IN (D2H) | `0` | 20 B | 支持 |
| `0x03` | `GET_CAN_DIAG` | IN (D2H) | `0` | 64 B | 支持（由 `capabilities.bit2` 指示） |
| `0x10` | `ENTER_BOOT` | OUT (H2D) | `0` | 0 B | 支持（由 `capabilities.bit0` 指示） |
| `0x20` | `INJECT_UNLOCK` | OUT (H2D) | 秒数 1～60 | 4 B | 由 `capabilities.bit1` 指示 |
| `0x21` | `INJECT_START` | OUT (H2D) | `0` | 16 B | 同上 |
| `0x22` | `INJECT_LOCK` | OUT (H2D) | `0` | 0 B | 同上 |
| `0x23` | `INJECT_STATUS` | IN (D2H) | `0` | 32 B | 同上 |
| `0x24`～`0x2F` | 保留 | - | - | - | STALL |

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

### 错误注入（`0x20`～`0x23`）

仅当 `bit1`（`INJECT`）置位时有效。**注入会破坏总线通信，只能用于测试总线。** 硬件只能把总线拉为显性。上电时上锁；解锁后才接受 `INJECT_START`。

- `INJECT_UNLOCK`：载荷为 `u32` = `0x4B4C4E55`（`"UNLK"`），`wValue` 为解锁秒数。CAN 未启动时 STALL。已解锁时重新计时，不影响运行中的任务。
- `INJECT_START`：要求已解锁、CAN 已启动且没有任务运行，否则 STALL。
- `INJECT_LOCK`：任何状态均接受。停止任务并上锁。
- 解锁超时、CAN 停止、USB 断开或挂起、进入 Boot 时，设备自动停止任务并上锁。超时的检查周期不超过 100 ms。
- 请求被接受后由任务上下文执行，主机轮询 `INJECT_STATUS`。接受 `INJECT_START` 后，`state` 立即报告 `2`。

`INJECT_START` 载荷（16 B）：

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u8` | `mode`：0 = 立即，1 = 帧同步 |
| 1 | `u8` | 保留，0 |
| 2 | `u16` | `count`：1～256，立即模式必须为 1 |
| 4 | `u32` | `width_ns`：100～500000 |
| 8 | `u32` | `delay_ns`：0～10000000，从帧起始沿到脉冲开始；立即模式必须为 0 |
| 12 | `u32` | 保留，0 |

`INJECT_STATUS` 应答（32 B）：

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u8` | `state`：0 = 上锁，1 = 已解锁，2 = 运行中 |
| 1 | `u8` | `lock_reason`：最近一次上锁原因。0 = 上电，1 = 主机，2 = 超时，3 = CAN 停止或 USB 断开，4 = 驱动拒绝启动 |
| 2 | `u16` | `remaining`：尚未注入的次数 |
| 4 | `u32` | `unlock_remaining_ms`：上锁时为 0 |
| 8 | `u32` | `injected`：最近一次任务已注入次数 |
| 12 | `u32` | `missed`：来不及在帧起始前准备好的次数 |
| 16 | `u32` | `last_ns`：最近一次总线实测显性宽度，0 = 无结果 |
| 20 | `u32` | `min_ns` |
| 24 | `u32` | `max_ns` |
| 28 | `u32` | 保留，0 |

实测宽度取自收发器接收输出，是脉冲开始后的第一段显性电平。帧内注入可能与相邻显性位相连，此时大于设定值。

## 错误行为

- 以下情况一律回复 USB `STALL`：
  - 接口号不是 `1`；
  - `wValue != 0`；
  - 传输方向错误（如对 `GET_INFO`/`GET_STATUS`/`GET_CAN_DIAG` 发 OUT，或对 `ENTER_BOOT` 发 IN）；
  - `ENTER_BOOT` 的 `wLength != 0`；
  - 保留请求（`0x24+`）或未知 `bRequest`。
- IN 请求的 `wLength` 处理遵循 USB 惯例：
  - `wLength < 载荷长度`：返回前 `wLength` 字节的截断前缀（`wLength == 0` 返回 0 字节）；
  - `wLength >= 载荷长度`：返回完整定长载荷（短包结束）。

## 兼容规则

- 同一主协议版本内，只允许在既有载荷**尾部追加新字段**，禁止修改、删除或重排已有字段的偏移与含义。
- 新增可选请求必须分配新的 `bRequest` 并在 `GET_INFO.capabilities` 中对应置位；未置位时设备返回 `STALL`。
- 主机应按实际返回字节数解析已知前缀，忽略尾部未知扩展字节；若发生不兼容变更须递增 `protocol_version`。
