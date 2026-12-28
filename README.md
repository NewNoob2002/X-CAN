# X-CAN 固件

需要 CMake ≥ 3.22、Ninja、Python 3、Arm GNU Toolchain（`arm-none-eabi-gcc`、binutils 和 newlib）。将工具加入 `PATH`。Ubuntu 对应软件包为 `cmake ninja-build python3 gcc-arm-none-eabi binutils-arm-none-eabi libnewlib-arm-none-eabi`，也可使用 STM32CubeCLT 提供的工具。

```sh
cmake --preset Debug
cmake --build --preset Debug
cmake --preset Release
cmake --build --preset Release
cmake --preset DevApp
cmake --build --preset DevApp
```

Debug、Release 生成 Boot 和 App。DevApp 使用与 Debug 相同的 App 功能和调试配置，仅生成向量表位于 `0x08000000` 的独立 App，会占用 Boot 区。各预设在 `build/<预设>` 下生成 ELF、map 和 `compile_commands.json`。构建自动检查目录分层和镜像大小预算。

将 SEGGER `JLinkExe` 加入 `PATH` 后，可通过 SWD 备份 128 KiB Flash 或烧录指定 ELF。

```sh
python3 tools/jlink.py backup flash-backup.bin
python3 tools/jlink.py flash build/DevApp/xcan_app.elf --dry-run
python3 tools/jlink.py flash build/DevApp/xcan_app.elf
```

多探针时用 `--serial` 指定探针序列号。备份要求新文件名。烧录前如需备份，单独执行 `backup`。脚本只允许写入 `0x08000000` 至 `0x0801F7FF`，逐字节比对读回结果后复位并运行。

App 调试日志从 PA9（USART1 TX，接串口适配器 RX，共地）输出，串口设置为 `115200 8N1`。每秒状态行的 `stack_free_words`、`can_stack_free_words` 是两个任务自启动以来的最小剩余栈字数，`usb_ready` 表示 USB 已配置且未挂起。`can_state` 使用控制接口的状态编号，`fdcan_irq_max_cycles`、`fdcan_error_events_lost`、`rx_dropped` 分别记录最近一次 CAN 启动以来的 IRQ 最大周期数、软件环丢弃的错误事件数和接收丢帧数。

## USB

设备 ID `1209:0001` 是 pid.codes 的测试 ID，**仅限内部测试，不得随产品发布**。

接口 0 兼容 gs_usb，接口 1 提供设备状态和 `GET_CAN_DIAG`。三个构建预设均使用 STM32G431 FDCAN。 [控制接口协议](docs/protocol/control.md)

Linux 需手动绑定驱动：

```sh
sudo modprobe gs_usb
echo 1209 0001 | sudo tee /sys/bus/usb/drivers/gs_usb/new_id
```

Windows 按 MS OS 2.0 描述符自动使用 WinUSB（未实测）。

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

## 主机测试

主机测试需要原生 GCC、Ruby ≥ 3.0 和 Ceedling 1.2.3。请在仓库根目录运行以下命令。

```sh
gem install ceedling -v 1.2.3
python3 tools/arch_lint.py
python3 -m unittest discover -s tests/tools
ceedling test:all
```

目录分层见 [固件架构](docs/ARCHITECTURE.md#4-目录与依赖)。
