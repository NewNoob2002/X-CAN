# X-CAN Boot 协议（v1）

Boot 只有接口 0（`wIndex = 0`），设备 ID 为测试用的 `1209:0002`，**不得随产品发布**。没有批量端点，全部使用 EP0 厂商控制传输（Vendor、Interface）。Windows 通过 MS OS 2.0 描述符自动使用 WinUSB。多字节字段均为小端序。

## 请求表

| bRequest | 名称 | 方向 | wValue | 载荷 |
| --- | --- | --- | --- | --- |
| `0x01` | `GET_INFO` | IN | `0` | 40 B |
| `0x02` | `GET_STATUS` | IN | `0` | 16 B |
| `0x10` | `FW_BEGIN` | OUT | `0` | 8 B |
| `0x11` | `FW_DATA` | OUT | 块序号，从 0 起 | 1～128 B |
| `0x12` | `FW_FINISH` | OUT | `0` | 0 B |
| `0x13` | `FW_ABORT` | OUT | `0` | 0 B |
| `0x20` | `CFG_READ` | IN | `0` | 48 B |
| `0x21` | `CFG_WRITE` | OUT | `0` | 48 B |
| `0x30` | `REBOOT` | OUT | `0` = 正常启动，`1` = 留在 Boot | 0 B |

- `FW_*`、`CFG_WRITE` 和 `REBOOT` 只登记操作，由 Boot 主循环执行。被接受后 `busy` 立即为 1，主机轮询 `GET_STATUS`，直到 `busy = 0` 再读 `error`。
- `busy = 1` 时，除 `GET_INFO`、`GET_STATUS`、`CFG_READ` 外一律 STALL，且不改变状态。
- 载荷长度或 wValue 不符、当前状态不允许、未知请求：一律 STALL，且不改变状态。IN 请求的 wLength 小于载荷时返回截断前缀。

## 升级流程

`FW_BEGIN` → 若干 `FW_DATA` → `FW_FINISH` → `REBOOT(0)`。

- `FW_BEGIN`：`u32 size`、`u32 crc32`，指签名后的完整镜像文件。`size` 须在 1 至 77824（App 分区）之间。先擦除 App 分区第一页，使旧镜像立即失效，再擦除其余全部页。
- `FW_DATA`：除最后一块外必须恰为 128 B；序号必须等于下一个期望值。最后一块按 8 B 补 `0xFF` 编程。
- `FW_FINISH`：先核对收齐的长度，再对 Flash 内容计算 CRC-32，最后验签。
- `FW_ABORT`：回到 `IDLE`。App 分区保持当前内容，未完成的镜像无法通过验签。
- `IDLE`、`DONE`、`FAILED` 状态均可再次 `FW_BEGIN`。`RECEIVING` 中再次 `FW_BEGIN` 视为重新开始。
- 任一步出错进入 `FAILED`，只接受 `FW_BEGIN`、`FW_ABORT`、`CFG_*`、`REBOOT`。
- USB 断开或总线复位等同 `FW_ABORT`；已在执行的操作先做完。

## 载荷

### `GET_INFO`（40 B）

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u16` | `protocol_version` = 1 |
| 2 | `u8[3]` | Boot 版本 major、minor、patch |
| 5 | `u8` | `flags`：bit0 = 使用开发公钥；bit1 = App 镜像有效；bit2 = 配置有效 |
| 6 | `u16` | `block_size` = 128 |
| 8 | `u32` | `app_capacity` = 77824 |
| 12 | `u8, u8, u16, u32` | App 版本 major、minor、revision、build；镜像无效时全 0 |
| 20 | `u8` | `boot_reason` |
| 21 | `u8[7]` | 保留，0 |
| 28 | `u8[12]` | 芯片 96 位唯一 ID（原样字节序） |

`boot_reason`：0 = App 请求，1 = 镜像无效，2 = 连续启动失败，3 = `REBOOT(1)`。App 请求与 `REBOOT(1)` 用同一登记实现，统一报告 0；3 保留。

### `GET_STATUS`（16 B）

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u8` | `state`：0 = `IDLE`，1 = `RECEIVING`，2 = `DONE`，3 = `FAILED` |
| 1 | `u8` | `busy` |
| 2 | `u8` | `error`：最近一次操作的结果 |
| 3 | `u8` | 保留，0 |
| 4 | `u32` | `received`：已写入 Flash 的镜像字节数 |
| 8 | `u32` | `size`：`FW_BEGIN` 给出的大小 |
| 12 | `u32` | `next_block`：下一个期望的块序号 |

`error`：0 = 成功，1 = 擦除失败，2 = 编程失败，3 = 长度不符，4 = CRC 不符，5 = 镜像或签名无效，6 = 配置写入失败，7 = 配置内容非法，8 = 已中止。
`CFG_WRITE` 的结果只更新 `error`，不改变 `state`。

### 配置（48 B）

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u8` | `hw_revision` |
| 1 | `u8[3]` | 保留，写入时必须为 0 |
| 4 | `char[20]` | `serial`：产品序列号 |
| 24 | `char[24]` | `label`：用户标签 |

字符串为可打印 ASCII（`0x20`～`0x7E`），不足部分以 0 填充，且 0 之后不得再有非 0 字节；允许填满而无结尾 0。没有有效配置时 `CFG_READ` 返回全 0。

## 配置存储

两页轮流写，每页只存一条记录：

| 偏移 | 类型 | 字段 |
| --- | --- | --- |
| 0 | `u32` | `magic` = `0x47464358`（`"XCFG"`） |
| 4 | `u32` | `sequence` |
| 8 | `u8[48]` | 上节的配置 |
| 56 | `u32` | 保留，0 |
| 60 | `u32` | 偏移 0～59 的 CRC-32 |

读取时取有效记录中较新者（序号按 `int32` 差值比较，可回绕）。写入时擦除另一页并写入新记录，回读有效才算成功；旧记录始终保留到下一次写入。任意时刻断电最多丢失本次写入。
