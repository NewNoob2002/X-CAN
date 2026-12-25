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

Debug、Release 生成 Boot 和 App。DevApp 仅生成用于独立开发的 App，向量表位于 `0x08000000`，会占用 Boot 区。各预设在 `build/<预设>` 下生成 ELF、map 和 `compile_commands.json`。构建自动检查目录分层和镜像大小预算。

将 SEGGER `JLinkExe` 加入 `PATH` 后，可通过 SWD 备份 128 KiB Flash 或烧录指定 ELF。

```sh
python3 tools/jlink.py backup flash-backup.bin
python3 tools/jlink.py flash build/DevApp/xcan_app.elf --dry-run
python3 tools/jlink.py flash build/DevApp/xcan_app.elf
```

多探针时用 `--serial` 指定探针序列号。备份要求新文件名。烧录前如需备份，单独执行 `backup`。脚本只允许写入 `0x08000000` 至 `0x0801F7FF`，逐字节比对读回结果后复位并运行。

App 调试日志从 PA9（USART1 TX，接串口适配器 RX，共地）输出，串口设置为 `115200 8N1`。每秒状态行的 `stack_free_words`、`can_stack_free_words` 是两个任务自启动以来的最小剩余栈字数，`usb_ready` 表示 USB 已配置且未挂起。

## USB

设备 ID `1209:0001` 是 pid.codes 的测试 ID，**仅限内部测试，不得随产品发布**。

接口 0 兼容 gs_usb，接口 1 是 [控制接口](docs/protocol/control.md)。当前只有 DevApp 能启动通道，且只是软件回环（不经过 CAN 总线）；Debug、Release 可枚举，但拒绝启动通道。

Linux 需手动绑定驱动：

```sh
sudo modprobe gs_usb
echo 1209 0001 | sudo tee /sys/bus/usb/drivers/gs_usb/new_id
sudo ip link set can0 up type can bitrate 500000 loopback on
```

回环固件必须带 `loopback on`。不带时 `ip link` 可能仍报成功，但设备并未启动，发出的帧会被丢弃。接口名以实际为准。

Windows 按 MS OS 2.0 描述符自动使用 WinUSB（未实测）。

## 主机测试

主机测试需要原生 GCC、Ruby ≥ 3.0 和 Ceedling 1.2.3。请在仓库根目录运行以下命令。

```sh
gem install ceedling -v 1.2.3
python3 tools/arch_lint.py
python3 -m unittest discover -s tests/tools
ceedling test:all
```

目录分层见 [固件架构](docs/ARCHITECTURE.md#4-目录与依赖)。
