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

主机测试需要原生 GCC、Ruby ≥ 3.0 和 Ceedling 1.2.3。请在仓库根目录运行以下命令。

```sh
gem install ceedling -v 1.2.3
python3 tools/arch_lint.py
python3 -m unittest discover -s tests/tools
ceedling test:all
```

目录分层见 [固件架构](docs/ARCHITECTURE.md#4-目录与依赖)。
