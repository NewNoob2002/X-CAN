# M6b 实机验收记录

实测代码为 `3a828612c1b209566a958ef2a27e8a4a327cc414`，使用 Linux x86-64 和 Windows 11 x86-64 的 Release 构建。X-CAN 与 JCAN 直连于隔离总线，两端终端电阻已开启。Windows 使用 USB 直通。开场和还原台架后的 500 kbit/s / 2 Mbit/s 短测均为每向 20/20，无错误或丢帧。

## 双向 `can-test`

每轮使用 `--count 2000 --direction both --seed 1`。500 kbit/s / 2 Mbit/s 使用采样点 875，1 Mbit/s / 8 Mbit/s 使用采样点 667。所有轮次退出码均为 0，无内容不符或额外帧。全速允许每 2000 帧至多 2 帧由 JCAN 自报的发送丢帧。

| 平台 | 标称 / 数据速率 | 限速（每向帧/s） | X-CAN → JCAN | JCAN → X-CAN | JCAN 自报丢帧 |
| --- | --- | --- | --- | --- | --- |
| Linux | 500 kbit/s / 2 Mbit/s | 500 | 2000/2000 | 2000/2000 | 0 |
| Linux | 500 kbit/s / 2 Mbit/s | 0（全速） | 2000/2000 | 2000/2000 | 0 |
| Linux | 1 Mbit/s / 8 Mbit/s | 500 | 2000/2000 | 2000/2000 | 0 |
| Linux | 1 Mbit/s / 8 Mbit/s | 0（全速） | 2000/2000 | 2000/2000 | 0 |
| Windows | 500 kbit/s / 2 Mbit/s | 500 | 2000/2000 | 2000/2000 | 0 |
| Windows | 500 kbit/s / 2 Mbit/s | 0（全速） | 2000/2000 | 1999/2000 | 1 |
| Windows | 1 Mbit/s / 8 Mbit/s | 500 | 2000/2000 | 2000/2000 | 0 |
| Windows | 1 Mbit/s / 8 Mbit/s | 0（全速） | 2000/2000 | 2000/2000 | 0 |

矩阵覆盖标准和扩展 ID、经典数据帧和 RTR、FD 及 BRS。Linux 另逐种发送并独立录制，两个方向各收到 4/4 帧。正常活动状态下的 FD 样本均报告 ESI 为 0。

## `send` 和独立接收

使用 500 kbit/s / 2 Mbit/s。每轮等待另一进程的 `dump` 创建新文件，确认接收通道已启动后再发送。用接收端首末帧时间之差除以帧间隔数求均值。X-CAN 发送方向使用 JCAN 接收时的主机时间，JCAN 发送方向使用 X-CAN 的设备时间。

| 平台 | `--period 10ms`，X-CAN → JCAN | `--period 10ms`，JCAN → X-CAN | 无周期 FD+BRS 突发 |
| --- | --- | --- | --- |
| Linux | 400/400，9.996 ms | 400/400，10.120 ms | 两方向各 2000/2000 |
| Windows | 400/400，9.996 ms | 400/400，10.123 ms | X-CAN 两轮均 2000/2000，JCAN 2000/2000 |

Windows 首轮 JCAN 的接收端均值为 14.371 ms。WinUSB 带超时的接收等待受 Windows 默认定时粒度影响。修复后仅在有周期任务时申请 1 ms 定时精度，最后一个任务结束或工作线程退出时释放。复测见上表。

一次 Windows X-CAN 突发复测复用了已有输出文件，接收进程的就绪判据失效。该轮收到 1994/2000，发送端报告确认超时。改用每轮唯一的输出文件后，两轮均收到 2000/2000，确认成功。各平台的 CSV、JSONL 和 candump 实际输出均可解析，采集无溢出报告。

## 真实终端、故障与录制

| 场景 | Linux PTY 80×24 | Windows ConPTY 80×24 |
| --- | --- | --- |
| 打开、收发、录制和退出 | 中文 JCAN、英文 X-CAN。每次接收 1/1，独立对端收到单次 1/1 和周期 4/4，CSV 写入 6/6，退出恢复终端 | 系统语言自动选择中文（JCAN），另用 `--lang en` 验证 X-CAN。每次接收 1/1，独立对端收到单次 1/1 和周期 4/4，CSV 写入 6/6，正常退出 |
| Bus-Off 和手动恢复 | X-CAN 受限注入后 JCAN 显示 Bus-Off。手动重启，旧周期任务未恢复，重新收帧，录制包含故障前后的帧 | 同左。较短的试探脉冲只达到 Error Passive，随后限时复测达到 Bus-Off |
| USB 分离模拟 | libvirt 将运行中的 X-CAN 交给虚拟机，再交回宿主。旧会话显示 `Stopped`，返回设置刷盘后重开能接收，CSV 保留分离前 1/1 帧 | libvirt 在线分离 JCAN，界面显示 `Disconnected`，退出刷盘，CSV 保留分离前 1/1 帧。随后重新直通 |
| 录制失败 | `/dev/full` 返回 `ENOSPC`，`dump` 报错退出 | 目标目录不存在时 `dump` 报错退出 |

Bus-Off 后总线没有新帧触发注入，注入任务在限时后返回超时并执行上锁。结束时在 Linux 以只读查询确认注入 `Locked`、解锁剩余 0 ms、X-CAN 通道 `Stopped`。两只适配器均归还 Linux，Windows 虚拟机保持运行。未刷写固件或设备配置。

## 未验证项

- 两节点无法让只听端接收的同时由第三节点提供 ACK。只听实物接收未验。
- Linux 的物理 SocketCAN `can0` 为 `DOWN`，当前账号无 `CAP_NET_ADMIN`。物理发送未验。第一阶段用隔离 `vcan` / `vxcan` 验证过内核回显路径。
- 未手动拔线，未强制在实物上制造迟到回执。迟到回执的隔离由 worker 回归测试覆盖。
- 未验证可控的 ESI=1 实物接收。JCAN 的 USB 接收格式也不提供 ESI。
- 未制造 Windows 磁盘满导致的运行中写入错误。Windows 实测覆盖文件打开失败。

本地检查通过 `fmt --check`、原生及 Windows GNU Clippy `--all-targets -- -D warnings`、139 项 Rust 测试、Windows GNU Release 构建、Rust 1.89.0 原生及 Windows GNU `check --locked`。
