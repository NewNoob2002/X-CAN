# X-CAN 固件架构

状态：D2-B、D3 已于 2026-12-25 由用户批准，按第 7 节里程碑实现。

Profile：App 为 `mcu-rtos`，Boot 为 `mcu-baremetal`，语言 C，规范 BARR-C:2018。

## 1. 需求

| 编号 | 需求 | 验收标准 |
| --- | --- | --- |
| R1 | CAN 收发 | 经典 CAN 125 k～1 Mbit/s 满载 10 分钟不丢帧；一旦丢帧必须计数并上报 |
| R2 | CAN FD | 数据段先验收 2 Mbit/s；更高速率待核实收发器与信号质量 |
| R3 | 总线诊断 | 上报 TEC/REC、错误类型、bus-off，支持只听模式与受控恢复 |
| R4 | 错误注入 | 单脉冲不超过 500 µs，默认关闭，须先解锁，超时自动上锁 |
| R5 | USB 升级 | 任意时刻断电或拔线后仍能通过 USB 重新升级 |
| R6 | 上位机 | 自有现代上位机；同时能被现有 CAN 工具使用 |
| R7 | 安全态 | 复位、故障、USB 断开、升级期间均不干扰总线 |

R1～R4 的具体数值是本稿提出的目标，可在批准时修改。

## 2. 硬件约束

| 项 | 值 | 性质 |
| --- | --- | --- |
| MCU | STM32G431RBT6，Flash 128 KiB 单 Bank（64 × 2 KiB），RAM 32 KiB | 事实（数据手册） |
| 晶振 | 实装 12 MHz，原理图误标 8 MHz | 事实（用户确认） |
| FDCAN | 每个 RX FIFO 仅 3 帧 | 事实（RM0440） |
| Flash 擦写 | 擦一页最长约 24.5 ms，期间 CPU 取指停顿 | 事实（数据手册/RM0440） |
| 终端电阻 | 只能人工拨动，PB2 只能读状态 | 事实（原理图） |
| 用户按键、VBUS 检测 | 无 | 事实（原理图） |
| Boot 区写保护 | 未启用，`WRP1AR`、`WRP1BR` 均为 `0xFFC0FFFF`（起始页大于结束页），`OPTR=0xFBEFF8AA` | 2026-12-25 SWD 只读确认 |

最短帧的时限：1 Mbit/s 标准帧无数据约 47 位，即 47 µs 一帧，FIFO 约 141 µs 填满。
因此收帧必须在中断里完成，且运行期间不得擦写 Flash。

## 3. 关键决策

### D1 运行环境：App 用 FreeRTOS，Boot 用裸机

| 维度 | 裸机主循环 | FreeRTOS（选用） |
| --- | --- | --- |
| 硬件效率 | Good：占用最小 | Trade-off：多占内核代码与任务栈 |
| 复杂度 | Trade-off：USB、诊断、注入需手写状态机 | Good：职责按任务分开 |
| 实时性 | 两者相同：收帧靠中断，注入靠定时器硬件 | 同左 |
| 健壮性 | Trade-off：一处阻塞影响全部 | Good：可按任务检查存活后再喂狗 |

Zephyr 已由用户排除。

### D2 升级与配置：单 App + USB Boot（已批准 B）

| 维度 | A 双槽交换 | B 单 App + USB Boot（选用） |
| --- | --- | --- |
| App 可用空间 | Problem：约 50 KiB | Good：76 KiB |
| 升级中断电 | Good：自动回到旧版 | Trade-off：停在 Boot，需重新下载 |
| App 损坏后的恢复 | Trade-off：升级依赖 App 的 USB | Good：不依赖 App |
| App 内擦写 Flash | Problem：下载时会停顿丢帧 | Good：下载只发生在 Boot |

选 B：设备本来就接在电脑上，重新下载代价很小，而 App 空间与恢复能力更重要。

| 区域 | 地址 | 大小 | page |
| --- | --- | --- | --- |
| Boot | 0x08000000 | 48 KiB | 0～23 |
| App（含镜像头与签名） | 0x0800C000 | 76 KiB | 24～61 |
| 配置（序列号、标签），仅 Boot 可写 | 0x0801F000 | 4 KiB | 62～63 |

- 升级、恢复和持久化配置全部由 Boot 提供，必须先进入 Boot 才能操作。
  配置区两页轮流写，断电不会丢失旧配置。App 不访问配置区，也不含任何 Flash 擦写代码。位时序等运行时参数仍经 gs_usb 设置，不落盘。
- 镜像使用 MCUboot 格式与 imgtool 签名（ECDSA-P256），Boot 流程自行编写，只复用其校验代码。
- 每次启动先验签再跳转。签名私钥不入库。
- 进入 Boot 的条件：App 请求、验签失败、连续 3 次启动未确认健康。
- Boot 启动独立看门狗后再跳转，App 卡死会复位并累计失败次数（存 TAMP 备份寄存器）。
- 残留风险：App 正常喂狗但 USB 功能有缺陷时无法自动进入 Boot，只能用 SWD。
  缓解：App 仅在 USB 初始化成功后确认健康；发布前必测“App → Boot”命令。

### D3 USB：gs_usb 兼容数据接口 + 自有控制接口（已批准）

| 维度 | 完全自定义协议 | gs_usb + 控制接口（选用） |
| --- | --- | --- |
| 现有工具 | Problem：全部不可用 | Good：可接 Linux SocketCAN、python-can 等 |
| 吞吐 | Good：可多帧合并 | Trade-off：每帧一次传输 |
| 复杂度 | Trade-off：驱动与抓包支持都要自己做 | Good：上位机完成前就能测试固件 |

- 接口 0：gs_usb，收发、位时序、错误状态、硬件时间戳。
- 接口 1：X-CAN 控制，错误注入、终端状态、设备信息、进入 Boot。只用控制传输，没有端点，因此不会被 gs_usb 驱动绑定。
- 控制请求在 USB 中断内校验并应答；启停 CAN 只登记最新请求，由 CAN 所有者任务执行。
- 以上为 App 的接口。Boot 使用独立的 USB 接口，提供升级、恢复和配置读写。
- Windows 通过 MS OS 2.0 描述符自动使用 WinUSB。
- 开发阶段使用 pid.codes 测试 ID `1209:0001`，Linux 需手动绑定 gs_usb 驱动。该 ID 不得随产品发布，公开发布前须取得正式 ID。
- 全速 USB 每毫秒约 19 个批量包，低于 1 Mbit/s 全空帧的约 21 帧/ms。
  该极端情况允许丢帧，但必须计数上报；带数据的经典帧满载已实测不丢帧。
- gs_usb 的 FD 帧每帧占两个批量包，实测接收上限约 7000～8000 帧/s。2 Mbit/s 下 64 字节满载不丢帧，
  不超过 12 字节的 BRS 帧连续满载会丢帧并计数。

### D4 底层代码：CMSIS + LL，不用 CubeMX 与 HAL

时钟、GPIO、FDCAN、TIM 均直接编写，便于控制安全态顺序和中断时延。
第三方只引入 CMSIS、STM32G4 LL、FreeRTOS、CherryUSB、MCUboot 校验代码，各自固定版本并保留许可证。

## 4. 目录与依赖

```text
app/fw/              App 组合根：启动顺序、任务创建、接口绑定
app/boot/            Boot 组合根
module/              can_stream  can_diag  inject  gs_usb  ctrl_proto
                     fw_update  boot_policy  health
interface/           can_if.h  pulse_if.h  usb_if.h  flash_if.h
                     time_if.h  led_if.h  osal_if.h
driver/bus/          fdcan  tim_pulse  usb_cherry  flash  crc  iwdg  uart_log
bsp/                 引脚、时钟树、安全态、LED、终端检测
osal/                FreeRTOS 包装
lib/                 环形缓冲、去抖、字节序
platform/stm32g431/  cmsis  ll  startup  linker  config
middleware/          freertos  cherryusb  mcuboot
tests/  tools/  docs/  host/
```

- 方向：`app → module → interface ← driver/bus、bsp → platform`。
- `module` 不得出现寄存器、LL 或 FreeRTOS 头文件，全部可在电脑上测试。
- `arch_lint` 检查 `#include`。`driver/bus` 与 `bsp` 不得互相包含，不同 `module` 功能目录之间不得互相包含，`app/fw` 与 `app/boot` 不得互相包含。
- 自有代码中只有 `osal` 可直接包含 FreeRTOS 头文件，`app` 不得包含 LL 或 CMSIS 头文件。
- `#include` 的目标必须是字符串字面量或尖括号路径，禁止使用宏指定头文件。
- `FreeRTOSConfig.h`、`usb_config.h` 放 `platform/stm32g431/config/`，因为 middleware 只能依赖 platform。
- 固件的 CRC-32 使用 G4 硬件 CRC 单元（M4 引入），不另写软件实现。
- 没有 `driver/device`：收发器只有一个待机引脚，由 bsp 处理。
- App 启动时 HSE 或 PLL 失败则维持 HSI16，点亮错误灯，禁止启用 CAN 和 USB。成功切换后启用 CSS，运行中的 HSE 故障通过 NMI 进入安全停机。
- App 和 Boot 的复位入口按 ES0431 §2.2.7 在使用栈或写 SRAM 前分别预读 SRAM1、SRAM2 和 CCM SRAM。本板关闭 SRAM 奇偶校验；复位入口检测到校验开启时直接进入无栈安全停机。

## 5. 运行时

| 中断（优先级从高到低） | 工作 |
| --- | --- |
| TIM2、TIM4（优先级 4） | 注入脉冲结束后的记录与重新准备。脉冲由硬件结束；不调用 RTOS |
| FDCAN（优先级 5） | 处理入口快照中的 RX/TX FIFO、附时间戳、发布事件并通知任务 |
| USB（优先级 6） | 端点处理、控制请求应答，通知任务 |
| TIM3（优先级 10） | 1 MHz 时间戳的溢出扩展，不调用 RTOS |
| USART1 | 发送调试日志，不调用 RTOS |
| SysTick / PendSV | RTOS |

| 任务（优先级从高到低） | 职责 |
| --- | --- |
| can | 处理 USB 双向数据、CAN 启停和会话诊断，独占 FDCAN 的任务侧接口 |
| system | 指示灯、终端去抖和运行日志 |

- 同一个 CAN 任务按顺序调用 `can_start`、`can_stop`、`can_send` 与 `can_receive`。若实测达不到延迟目标，再评估拆分 USB 发送任务及跨任务所有权。
- 任务先初始化 CAN 再初始化 USB。FDCAN 和 USB ISR 通知 CAN 任务。普通发送反压以 1 ms 重试，bus-off 恢复和 USB IN 忙等待通知，诊断最迟每 100 ms 刷新一次。
- USB 回调更新接收、发送缓冲的归属，任务以 OSAL 临界区交接。USB 暂停、复位、取消配置或拔线后，回调作废收发缓冲并登记停止，CAN 任务屏蔽中断、断开收发器、清空 FIFO 和事件环。拔线由 USB 总线空闲触发挂起，板上没有 VBUS 检测。Bus-off 时硬件保持 INIT，CAN 任务优先将收发器置待机，此路径独立于 USB IN 是否可写。
- FDCAN 内核时钟为 PLLQ 48 MHz、分频 1，TIM3 提供外部时间戳（RM0440 §44.3.4、§44.4.8 TSS=10）。TIM2 保留给注入。
- FDCAN ISR 向 128 项 SPSC 环发布 RX、发送结果和错误事件。普通事件最多占 118 项，另留 3 个在途发送结果及 7 个状态变化名额。会话启停先用生效的位时序切换诊断，再消费事件。每项事件先计入诊断再编码为 gs_usb 帧，USB 控制请求结合周期快照和实时控制器状态应答。
- USB 设备栈为 CherryUSB v1.6.1（vendor 文件未改）。其挂起/取消配置事件缺失和部分控制请求缺陷由 `driver/bus/usb_cherry.c` 处理，其中五个函数用链接器 `--wrap` 替换；升级版本时必须逐项复核，并确认替换仍生效。

- 所有任务、队列、缓冲静态分配，不使用堆。
- 接收缓冲满时丢弃新帧、计数加一并上报，不静默丢失。
- 看门狗启用后应在各任务都报告进展时喂狗。复位入口与 HardFault、栈溢出、断言失败路径调用 `bsp_safe_state`，保持 ARM=0、INJECT=0、STB=1、TXD=1。USB 断开时由 CAN 任务使收发器待机。

## 6. 资源预算

| 项 | 目标 | 测量方法 |
| --- | --- | --- |
| Boot Flash | ≤ 40 KiB / 48 KiB | map 文件，构建时检查 |
| App Flash | ≤ 62 KiB / 76 KiB | 同上 |
| App 静态 RAM | ≤ 26 KiB / 32 KiB | 同上 |
| FDCAN 事件环 | 128 × 84 B + 2 × 4 B 索引，合计 10,760 B | 编译期断言、`nm` 和 map 文件 |
| 任务栈余量 | ≥ 25 % | 高水位实测 |
| FDCAN 中断最坏时延 | ≤ 70 µs（141 µs 的一半） | DWT CYCCNT 与示波器 |

## 7. 实现顺序与验证

每步单独提交，完成后停下汇报。

| 步骤 | 内容 | 电脑端证据 | 实板证据（需授权） |
| --- | --- | --- | --- |
| M0 | 骨架、构建、分层检查、CI | 构建通过，`arch_lint` 覆盖所有自有文件 | 无 |
| M1 | 时钟、安全态、LED、日志 | 构建 | 时钟频率、上电引脚波形 |
| M2 | USB 枚举、gs_usb、控制接口 | 协议单元测试 | Linux/Windows 枚举、反复插拔 |
| M3 | FDCAN 收发与诊断 | 环形缓冲、位时序、状态机测试 | 双节点满载、bus-off 恢复 |
| M4 | Boot：升级、恢复、配置 | 状态机、镜像拒绝、配置校验测试 | 坏签名、逐阶段断电、写保护 |
| M5 | 错误注入 | 上限与解锁逻辑测试 | 示波器测脉宽 |
| M6 | 上位机 | 单元测试 | 端到端 |

M1～M3 期间 App 就链接在 0x0800C000，但没有 Boot 时无法独立启动。
当时使用的 0x08000000 开发链接配置（DevApp）已在 M4 移除。

## 8. M3 决定（2026-12-26 用户批准）

- FDCAN 内核时钟固定 48 MHz（PLLQ）。标称速率范围 20 kbit/s～1 Mbit/s，数据段支持 1、2、4、8 Mbit/s，不支持 5 Mbit/s。验收目标为 2 Mbit/s。
- bus-off 不自动恢复，由主机重新启动通道。Linux 下为 `ip link set can0 down` 后再 `up`。
- 接收、发送完成与错误统一为 `can_if.h` 的事件流，由 can 任务单独消费。
- 上板步骤及通过标准见 [M3 验证计划](validation/m3-plan.md)。

## 9. M4 决定（2026-12-28 用户批准）

- 签名使用两把密钥。开发私钥 `tools/keys/xcan-dev-p256.pem` 公开入库，供 CI 和日常测试；发布私钥由用户在仓库外保管。
  Boot 默认内置开发公钥，并在 `GET_INFO` 中标明，这样的 Boot 不得出货；发布构建改用发布公钥。
- 允许安装较低版本，但仍须通过签名校验。因此不能阻止重新安装有已知缺陷的旧版本。
- Boot 区写保护暂不启用，需另行批准修改选项字节。
- Boot 使用独立的测试 ID `1209:0002`，协议见 [Boot 协议](protocol/boot.md)。
- 启动失败计数存于备份寄存器。上电（BOR）复位从 0 计数；其他复位后每次跳转 App 前加一，达到 3 次停在 Boot。
  App 在 USB 初始化成功且各任务持续正常 10 秒后清零。
- App 登记请求并系统复位后进入 Boot。Boot 跳转前恢复外设和时钟的复位状态，再启动看门狗（标称 4 s）。
- 擦写中断电会使 Flash 产生双位 ECC 错误，读取时触发 NMI（RM0440 §5.3.2）。Boot 须接住并当作无效数据处理，不得停机。

## 10. M5 决定（2026-12-28 用户批准）

- 单脉冲不超过 500 µs，一次任务不超过 256 帧，解锁默认 10 秒、最长 60 秒。协议见 [控制接口](protocol/control.md)。
- 支持立即注入和帧同步注入，不按 ID 注入：FDCAN 收完整帧才给出 ID。
- 帧间隔过短时允许错过，必须计数。
- PA0 为模拟输入，经 COMP3（阈值 VREFINT）同时送往 TIM2 的 ETR 和 TIM4 的 TI1。
  TIM2 由下降沿启动单脉冲，CH1 与 CH2 的组合 PWM 形成注入窗口；窗口结束后计数继续，期间忽略新的触发。
  TIM4 在每个边沿清零，测量显性宽度，并以连续隐性不少于 7 个位时间识别帧间空闲（帧内填充规则限制为最多 5 位）。
- 驱动已按实测扣除 14 ns 硬件路径偏置（PA1 高速输出），并在末次脉冲预留 14 个位时间保持期以覆盖 6+6 位主动错误标志回声。上板验证结果见 [M5 验证记录](validation/m5-plan.md)。

## 11. M6 决定（2026-12-28 用户批准）

- 上位机使用 Rust，以 Cargo workspace 置于 `host/`，按 `xcan-core` → `xcan-tui` → `xcan-gui` 分层并分三阶段（M6a / M6b / M6c）交付与验收。
- UI 技术栈：TUI 使用 `ratatui`，GUI 使用 `gpui` + `gpui-component`；两者只依赖 `xcan-core`，不直接接触 USB 或 SocketCAN。
- 传输层：控制接口（接口 1）与 Boot（接口 0）全平台统一使用纯 Rust `nusb`；CAN 数据通道默认提供 `nusb` 用户态 `gs_usb` 实现（跨 Windows/Linux 开箱即用），并在 Linux 上保留 SocketCAN 可选后端以便与 `candump`/`can0` 共存。
- M6a 先支持刷入已签名镜像（`flash`/`boot`/`reboot`/`config`），开发阶段签名暂保留 `tools/xcan_fw.py sign`，待 Rust 上位机全部实机验收后再评估旧 Python 研发脚本的去留。
- `xcan-core` 另支持 JCAN（JTool-CAN）适配器，实现同一个 `CanBus` 接口，便于用两台设备对测。协议由抓包得出，见 [JCAN USB 协议](protocol/jcan.md)。
- M6b 已完成 Linux 和 Windows 的双适配器实测，范围及结果见 [M6b 实机验收记录](validation/m6b-record.md)。
- M6c 的 `xcan-gui` 在同一会话层上提供虚拟化实时帧和按 ID 视图、单次及周期发送、录制和手动 Bus-Off 恢复。桌面语言、主题与显示过滤在 UI 层处理。实测覆盖和限制见 [M6c 实机验收记录](validation/m6c-record.md)。
