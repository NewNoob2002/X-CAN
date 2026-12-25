# X-CAN 控制接口协议（v1）

接口 1（`wIndex = 1`）专用于 X-CAN 控制与诊断，仅使用 EP0 厂商控制传输（`bmRequestType` 类型为 Vendor、收件人为 Interface），无数据端点。所有多字节字段均为小端序（Little-Endian）、定长载荷。

## 请求表

| bRequest | 名称 | 方向 | wValue | 载荷长度 | v1 状态 |
| --- | --- | --- | --- | --- | --- |
| `0x01` | `GET_INFO` | IN (D2H) | `0` | 24 B | 支持 |
| `0x02` | `GET_STATUS` | IN (D2H) | `0` | 20 B | 支持 |
| `0x10` | `ENTER_BOOT` | OUT (H2D) | `0` | 保留 | 保留，STALL |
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
| `8` | 4 | `u32` | `capabilities` | 能力位图：`bit0` = `ENTER_BOOT`，`bit1` = `INJECT`；v1 恒为 `0` |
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

## 错误行为

- 以下情况一律回复 USB `STALL`：
  - 接口号不是 `1`；
  - `wValue != 0`；
  - 传输方向错误（如对 `GET_INFO`/`GET_STATUS` 发 OUT）；
  - 保留请求（`0x10`、`0x20+`）或未知 `bRequest`。
- IN 请求的 `wLength` 处理遵循 USB 惯例：
  - `wLength < 载荷长度`：返回前 `wLength` 字节的截断前缀（`wLength == 0` 返回 0 字节）；
  - `wLength >= 载荷长度`：返回完整定长载荷（短包结束）。

## 兼容规则

- 同一主协议版本内，只允许在既有载荷**尾部追加新字段**，禁止修改、删除或重排已有字段的偏移与含义。
- 新增可选请求必须分配新的 `bRequest` 并在 `GET_INFO.capabilities` 中对应置位；未置位时设备返回 `STALL`。
- 主机应按实际返回字节数解析已知前缀，忽略尾部未知扩展字节；若发生不兼容变更须递增 `protocol_version`。
