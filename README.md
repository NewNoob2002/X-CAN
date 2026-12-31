# X-CAN 固件

需要 CMake ≥ 3.22、Ninja、Python 3、Arm GNU Toolchain（`arm-none-eabi-gcc`、binutils 和 newlib）。将工具加入 `PATH`。Ubuntu 对应软件包为 `cmake ninja-build python3 gcc-arm-none-eabi binutils-arm-none-eabi libnewlib-arm-none-eabi`，也可使用 STM32CubeCLT 提供的工具。

```sh
cmake --preset Debug
cmake --build --preset Debug
cmake --preset Release
cmake --build --preset Release
```

Debug、Release 都生成 Boot 和 App。App 须签名后由 Boot 启动，不能单独运行。Boot 默认内置公开的开发公钥，**不得出货**；发布构建加 `-DXCAN_RELEASE_KEY=ON`。各预设在 `build/<预设>` 下生成 ELF、map 和 `compile_commands.json`。构建自动检查目录分层和镜像大小预算。

将 SEGGER `JLinkExe` 加入 `PATH` 后，可通过 SWD 备份 128 KiB Flash 或烧录指定 ELF。

```sh
python3 tools/jlink.py backup flash-backup.bin
python3 tools/jlink.py flash build/Release/xcan_boot.elf --dry-run
python3 tools/jlink.py flash build/Release/xcan_boot.elf
```

多探针时用 `--serial` 指定探针序列号。备份要求新文件名。烧录前如需备份，单独执行 `backup`。脚本只允许写入 `0x08000000` 至 `0x0801EFFF`，不会改动配置区，逐字节比对读回结果后复位并运行。

App 调试日志从 PA9（USART1 TX，接串口适配器 RX，共地）输出，串口设置为 `115200 8N1`。每秒状态行的 `stack_free_words`、`can_stack_free_words` 是两个任务自启动以来的最小剩余栈字数，`usb_ready` 表示 USB 已配置且未挂起。`can_state` 使用控制接口的状态编号，`fdcan_irq_max_cycles`、`fdcan_error_events_lost`、`rx_dropped` 分别记录最近一次 CAN 启动以来的 IRQ 最大周期数、软件环丢弃的错误事件数和接收丢帧数。

## USB

设备 ID `1209:0001` 是 pid.codes 的测试 ID，**仅限内部测试，不得随产品发布**。

接口 0 兼容 gs_usb，接口 1 提供设备状态和 `GET_CAN_DIAG`。两个构建预设均使用 STM32G431 FDCAN。 [控制接口协议](docs/protocol/control.md)

Linux 需手动绑定驱动：

```sh
sudo modprobe gs_usb
echo 1209 0001 | sudo tee /sys/bus/usb/drivers/gs_usb/new_id
```

Windows 按 MS OS 2.0 描述符自动使用 WinUSB（已在 Windows 11 实测）。

## 升级固件

从 Debug 或 Release 构建的 App ELF 导出 BIN，再用 `uv` 运行升级工具。

```sh
arm-none-eabi-objcopy -O binary build/Release/xcan_app.elf xcan_app.bin
uv run tools/xcan_fw.py sign xcan_app.bin -o xcan_app.signed.bin
uv run tools/xcan_fw.py info
uv run tools/xcan_fw.py flash xcan_app.signed.bin
```

默认使用仓库内的开发密钥和 `app/fw/version.h` 中的版本，可用 `--version` 覆盖签名镜像头版本。开发密钥签出的镜像不得出货。发布私钥须保存在仓库外，签名时只能通过 `--key` 指定其路径，Boot 须内置配套公钥。

`flash` 会切换到 Boot、写入并校验镜像，再启动 App 并显示版本。用 `--no-reboot` 留在 Boot。多台设备同时连接时，用 `--serial-number` 指定工具列出的芯片 UID 序列号。Linux 权限不足时，可将 `tools/60-xcan.rules` 安装到 `/etc/udev/rules.d/`，重新加载规则后重新插入设备。

在 App 中先运行 `boot` 进入 Boot，再读取或写入配置。`config set` 保留未指定的字段，并回读确认写入结果。

```sh
uv run tools/xcan_fw.py boot
uv run tools/xcan_fw.py config show
uv run tools/xcan_fw.py config set --hw-revision 1 --serial XCAN-001 --label bench
uv run tools/xcan_fw.py reboot
```

若升级中断，重新连接 USB 后直接执行 `flash`，工具会从擦除 App 分区开始重新升级。若设备无法枚举为 App 或 Boot，可使用上文的 SWD 方法恢复 Boot，再通过 USB 升级。

## Rust 维护命令

在 `host/` 下运行 `cargo build -p xcan-tui`，以下示例使用 `target/debug/` 中的 `xcan-tui`（Windows 为 `xcan-tui.exe`）。`info` 列出设备及状态。连接多台 X-CAN 时，在命令上加 `--serial-number <USB UID>`。

```sh
xcan-tui info
xcan-tui boot
xcan-tui config show
xcan-tui config set --hw-revision 1 --serial XCAN-001 --label bench
xcan-tui reboot
xcan-tui flash xcan_app.signed.bin
xcan-tui inject --yes --start-can 500000 --sample-point 875 --width 2.5us
xcan-tui can-test --count 1000 --nominal-bitrate 500000 --data-bitrate 2000000 \
  --sample-point 875 --rate 500 --direction both --seed 1
```

签名仍使用上文的 Python 工具。`flash` 在访问 USB 前检查 MCUboot 镜像布局和 SHA-256 摘要，签名与设备公钥是否匹配由 Boot 在上传后确认。刷写可从 App 或 Boot 开始，`--no-reboot` 校验成功后留在 Boot。`config set` 保留未提供的字段，空字符串可清除产品序列号或标签。

`inject` 会扰乱总线通信，只在隔离测试总线上使用。`--start-can <BITRATE>` 以指定的标称比特率启动 CAN，任务结束后关闭通道。`--sample-point` 以千分比指定，默认 875；省略 `--start-can` 时使用已经运行的通道。按 Ctrl-C 取消任务时，工具尝试上锁、显示最终状态并返回非零退出码。

运行 `can-test` 时将 X-CAN 和 JCAN 直连，开启 X-CAN 的终端电阻，工具会开启 JCAN 的终端电阻。Linux 上 `can-test` 会在运行期间从 `gs_usb` 内核驱动接管接口 0。多台 JCAN 可用 `--jcan-serial-number` 选择。

省略 `--data-bitrate` 对测经典 CAN，设置后混合测试经典 CAN 和 CAN FD。`--sample-point` 以千分比指定，`--rate` 是每方向每秒帧数（`0` 为不限速），`--direction` 支持 `both`、`xcan-to-jcan` 或 `jcan-to-xcan`。丢帧和额外收到的帧分别计数。每个测试方向须收到匹配帧，JCAN 自报的发送丢帧最多容许该方向发送量的 1%（下限为 1 帧），其他丢帧、内容不符和错误会使对测失败。

### 交互式终端界面

不带子命令运行 `xcan-tui` 即可启动交互式终端界面（需在终端中运行，支持 Linux 和 Windows）。双平台测试结果与覆盖范围见 [M6b 实机验收记录](docs/validation/m6b-record.md)。

```sh
xcan-tui                  # 自动跟随系统语言（Linux 按 LC_ALL > LC_MESSAGES > LANG；Windows 跟随系统界面语言）
xcan-tui --lang zh        # 强制中文界面
xcan-tui --lang en        # 强制英文界面
```

- 语言选项：`--lang auto|zh|en`，默认 `auto`（中文 locale 显示中文，其余显示英文；`ID`、`DLC`、`CAN FD`、`BRS` 等术语保持英文，CLI 帮助和错误保持英文）。
- 通道配置：默认正常模式（应答总线帧），只听模式需显式切换并在顶部状态栏持续显示；X-CAN 数据段速率支持 1/2/4/8 Mbit/s；SocketCAN 使用系统接口配置。
- 常用快捷键：
  - 配置页：`↑`/`↓` 选择数据源或参数，`Tab` 切换列表/参数，`←`/`→` 或空格调整参数，`r` 刷新设备列表，`Enter` 打开通道，`q` 退出。
  - 实时监控：`Tab` 或 `1`/`2`/`3` 切换实时帧 / 按 ID / 发送任务视图；空格或 `p` 暂停显示（后台继续收帧、计数与录制）；`↑`/`↓`/`PgUp`/`PgDn` 滚动；`f`/`G` 跟随最新；`c` 清空显示；`/` 设置 ID/掩码显示过滤（不影响录制）；`w` 启停录制（CSV/JSONL/candump，覆盖前确认）；`t` 单次发送弹窗；发送页 `a`/`e`/`Enter`/`x`/`d` 管理周期任务；`R` 手动重启总线（Bus-Off 后不自动恢复）；`S` 返回配置页；`?` 帮助；`q` 或 `Ctrl-C` 安全退出。

### 采集与发送

```sh
xcan-tui sources
xcan-tui dump --listen-only --nominal-bitrate 500000 --duration 5s
xcan-tui dump --source socketcan:can0 --id 123 --mask 7FF --format candump --output capture.log
xcan-tui send '123#1122'
xcan-tui send --data-bitrate 2000000 --period 100ms --count 10 '123##1AABB'
```

只连接一个设备时可以省略 `--source`。有多个设备时，从 `sources` 的结果中选择 `xcan:<USB 序列号>`、`jcan:<USB 序列号>` 或 `socketcan:<接口>`。USB 默认以 500 kbit/s 正常模式启动，可以用 `--listen-only` 让 `dump` 仅监听，用 `--termination` 开启 JCAN 的终端电阻。SocketCAN 的比特率、FD、监听模式和终端电阻由系统配置。

`dump` 默认写标准输出，支持 `text`、`csv`、`jsonl` 和 `candump`，可用 `--count` 或 `--duration` 自动结束。按 Ctrl-C 会刷新输出并停止采集。输出文件默认要求不存在，使用 `--force` 才允许覆盖。文本和 candump 使用主机时间，CSV 和 JSONL 保留设备微秒时间戳，JCAN 和 SocketCAN 的该字段为空。

`send` 只在收到发送确认后返回成功。未指定周期时默认发送一次，指定 `--period` 后可用 `--count` 限定次数。SocketCAN 的确认来自内核。物理接口须设置 `IFF_ECHO`，由接口驱动回显，确认弱于直连 USB。`vcan` 和 `vxcan` 也支持内核回显，适用于无物理总线的测试。禁止在不重发（one-shot）、控制器回环或只听模式下使用 SocketCAN 发送。参见 [Linux SocketCAN 文档](https://docs.kernel.org/networking/can.html#returned-message-flags)。

直连 USB 的已知限制：取消 bulk OUT 请求后，工作线程需要等待系统返回取消结果。若系统始终未完成取消，工作线程会继续等待。TUI 仍按时退出并恢复终端，超时退出时录制可能未完成刷盘。

### 桌面界面

在 `host/` 下使用 Rust 1.100 或更新版本构建。Linux Release 可执行文件位于 `target/release/xcan-gui`，Windows 原生构建对应 `xcan-gui.exe`。

```sh
cargo build --release -p xcan-gui
cargo run --release -p xcan-gui -- --lang auto
```

Ubuntu 原生构建需要 `pkg-config`、`libfontconfig1-dev`、`libfreetype-dev`、`libxcb1-dev`、`libxkbcommon-dev` 和 `libxkbcommon-x11-dev`。Windows 原生构建用 Windows SDK 的 `fxc.exe`。在 Linux 上使用 `--target x86_64-pc-windows-gnu` 交叉构建 Release 时，需将 `GPUI_SHADERS_DIR` 指向同版 `gpui_renderer_d3d11` 构建生成的 `.cso` 文件目录。

- 启动时自动扫描 X-CAN、JCAN 及 Linux SocketCAN。选择适配器和通道参数后点击「打开」。`--serial <USB 序列号>` 可预选指定 USB 适配器。
- 实时帧支持跟随、暂停和清空。按 ID 视图区分标准与扩展 ID，并标记变化的字节。暂停和显示过滤期间继续接收、计数和录制。
- 支持经典数据帧、RTR、CAN FD 和 FD+BRS 的单次及周期发送。启动周期任务前需确认。只听模式禁用发送，Bus-Off 后由用户手动重启。
- 支持 CSV、JSONL、candump 录制。覆盖已有文件前需确认。退出时界面最多等待 3 秒停止会话和刷盘。
- `--lang auto|zh|en` 默认跟随系统语言。左下角可即时切换中英文和浅色／深色主题，当前通道继续运行。

Linux 和 Windows 的实测覆盖与限制见 [M6c 实机验收记录](docs/validation/m6c-record.md)。

## CAN 使用

接口名以实际分配结果为准。以 500 kbit/s 启动经典 CAN，再切换到 500 kbit/s 仲裁、2 Mbit/s 数据段的 CAN FD：

```sh
sudo ip link set can0 down
sudo ip link set can0 type can bitrate 500000 fd off listen-only off one-shot off berr-reporting off restart-ms 0
sudo ip link set can0 up

sudo ip link set can0 down
sudo ip link set can0 type can bitrate 500000 dbitrate 2000000 fd on
sudo ip link set can0 up
ip -details -statistics link show can0
```

切换通道模式时先执行 `ip link set can0 down`，按需执行下列配置，再执行 `ip link set can0 up`。`listen-only on` 监听外部总线且不发 ACK，`loopback on` 启用与外部总线隔离的控制器内部回环，两者互斥。

```sh
sudo ip link set can0 type can listen-only on
sudo ip link set can0 type can listen-only off one-shot on berr-reporting on
```

标称速率范围为 20 kbit/s～1 Mbit/s。数据段支持 1、2、4、8 Mbit/s，48 MHz 时钟不能生成精确的 5 Mbit/s。用 `ip -details link show can0` 核对 Linux 最终选定的速率。

Bus-off 后等待主机执行 `ip link set can0 down` 再 `ip link set can0 up`。旧发送作废，重启后控制器等待 129 组连续 11 个隐性位，恢复期的新帧由任务暂存。单次发送失败以及可识别 `echo_id` 的非法主机帧仍会回送 echo 以释放 Linux 发送槽。单次发送模式每次只提交一帧，失败后等待 32 个位时间再发下一帧，保证每帧恰好尝试一次。真实单次失败数见 `GET_CAN_DIAG.tx_failed`，非法主机帧计数见 `GET_STATUS.usb_rx_rejected`。

RX、TX 活动灯分别在收到帧、成功发送帧后点亮至少 50 ms，持续流量会延长点亮时间。错误灯在 bus-off、error-passive、时钟或初始化故障时常亮。 [上板验证计划](docs/validation/m3-plan.md)

## 错误注入

用于通过硬件定时器向总线注入可控宽度的显性脉冲，验证对端节点的错误检测、bus-off 与恢复行为。**注入会破坏总线通信，只能用于测试总线。** [控制接口协议](docs/protocol/control.md#错误注入0x200x23)

使用前需先启动 CAN 通道（如 `sudo ip link set can0 up`）：

```sh
uv run tools/xcan_inject.py status
uv run tools/xcan_inject.py pulse --width 2.5us
uv run tools/xcan_inject.py frame --width 1us --delay 10.2bit --bitrate 1000000 --count 5
uv run tools/xcan_inject.py lock
```

工具在退出或中断时会发送上锁命令；解锁超时、CAN 停止或 USB 断开时设备也会自动上锁。结果中的实测宽度取自收发器接收输出，在脉冲开始后测量第一段显性电平（驱动已补偿硬件路径固有展宽，静默总线上误差约 ±14 ns）；帧内注入若与相邻显性位或错误标志相连，实测宽度会大于设定脉宽。

## 主机测试

主机测试需要原生 GCC、Ruby ≥ 3.0 和 Ceedling 1.2.3。请在仓库根目录运行以下命令。

```sh
gem install ceedling -v 1.2.3
python3 tools/arch_lint.py
python3 -m unittest discover -s tests/tools
ceedling test:all
```

目录分层见 [固件架构](docs/ARCHITECTURE.md#4-目录与依赖)。
