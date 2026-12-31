# M6c 实机验收记录

实测基于 `xcan-gui` 的 Linux x86-64 和 Windows 11 x86-64 Release 构建。X-CAN（App 0.2.0）与 JCAN 直连于隔离测试总线，两端终端电阻均已开启；Windows 11 虚拟机通过 USB 直通挂载适配器。全程未刷写固件或修改设备配置；开场与归还台架后的 500 kbit/s / 2 Mbit/s 双向短测均为每向 20/20，无错误或丢帧。

## 复审与修复要点

独立代码复审及实窗验证期间修复并补充回归测试的问题如下：

- 录制弹窗切换格式时改用当前输入框文本同步扩展名，避免把刚输入的路径回退为旧值。
- 实时帧环（16,384 帧）写满后，自动跟随改按显示版本（`DisplayState::revision()`）推进，同时暂停显示期间不再递增版本。
- 重新扫描替换已拔出适配器时规范化适配器专有配置（例如从 JCAN 切回 X-CAN 时清除终端电阻设置与不支持的 5 Mbit/s 数据段速率）。
- 补齐最小窗口（920×620）下的弹性宽度约束与周期任务错误标签换行，并为模态遮罩层启用 `.occlude()`。

## Linux 实窗验收

在本地 X11 桌面启动 Release 版 `xcan-gui`，覆盖 `--lang auto` / `zh` / `en`、浅色与深色 MD3 主题以及 1280×800（1380×930）与最小尺寸 920×620。

| 场景 | 实测结果 |
| --- | --- |
| 启动扫描、预选与实时切换 | 启动自动枚举 X-CAN 与 JCAN，`--serial` 准确预选目标适配器；运行中实时切换中英文及浅色／深色主题，通道持续运行不中断 |
| 高频接收、暂停、过滤与满环跟随 | 500 kbit/s / 2 Mbit/s 实测：暂停期间后台继续收帧并录制；设置 ID 过滤（`0x321`）后界面显示 `1 / 1227` 帧，CSV 完整保留全部 `1,227` 帧；超过 16,384 帧容量后 Follow 继续追踪至最新序号 `16,434` |
| 按 ID 统计与变化字节高亮 | 同值标准 ID（`0x331`）与扩展 ID（`0x00000331`）分行展示，变化字节同时以语义背景、边框和粗体标注 |
| 单次发送与周期发送 | 对端 JCAN 独立采集确认单次发送与 4 帧周期发送；周期确认弹窗确认前总线上收到 `0` 帧；无限周期任务手动停止于第 `8` 帧 |
| 多格式录制与覆盖确认 | 实测生成并解析 CSV（1,227 帧）、JSONL（2 帧：FD+BRS 与扩展 RTR）和 candump（2 帧）；目标文件已存在时弹出强制覆盖确认框，切换格式保留手输路径 |
| Bus-Off 与手动恢复 | JCAN 以 500 kbit/s 周期发送期间由 X-CAN 执行限时 `frame-sync` 错误注入（20 µs、20 bit 延时，注入 17 帧后总线静默并自动上锁），GUI 显示 `Bus-Off`（`TEC:253`）且等待 1.5 s 未自动重启；点击「Restart bus」后恢复 `Running` / `Error active`，旧周期任务保持停止，随后成功接收 X-CAN 发送的 `0x556#CAFE` |
| USB 分离模拟与有界关闭 | 通过 libvirt 将运行中 X-CAN 直通至虚拟机，Linux GUI 显示 `Stopped`；关闭窗口耗时 `0.414 s`、退出码 `0`，candump 中 2 帧全部刷盘 |

结束注入测试后以只读状态确认 X-CAN 注入处于 `Locked`（剩余解锁时间 `0 ms`）、CAN 通道 `Stopped`。

## Windows 11 虚拟机实窗验收

使用 `x86_64-pc-windows-gnu` 交叉编译 Release 版 `xcan-gui.exe`（通过 `GPUI_SHADERS_DIR` 传入在 Windows 11 来宾中编译的 16 个 DXBC 着色器），在 Windows 11（D3D11 11.1）运行实窗验证。

| 场景 | 实测结果 |
| --- | --- |
| 自动语言检测、扫描与最小尺寸 | 默认启动自动跟随中文系统界面，枚举直通的 X-CAN 与 JCAN；即时切换英文并缩放至 920×620 显示完整 |
| 实机收发与 CSV 录制 | 打开 X-CAN（500 kbit/s / 2 Mbit/s FD），接收对端 JCAN 发出的 Classic（`0x411`）、FD（`0x412`）与 FD+BRS（`0x413`），并从 GUI 单次发送 `0x123#01020304` 获对端确认；窗口正常关闭（约 `0.41 s`），CSV 完整刷盘 4 条记录（3 条 `rx` + 1 条 `tx_echo`） |
| 录制覆盖确认弹窗 | 目标文件已存在时弹出「Overwrite existing file?」确认框；点击 Cancel 后原文件哨兵内容保持不变；重新确认 Overwrite 后成功覆写并刷盘收到与发送的 5 条记录（含对端发来的 `0x431##1DEADBEEF`） |
| 周期发送确认弹窗与实发 | 添加 4 帧 50 ms 周期任务（`0x200#AA55`），点击 Start job 后弹出「Confirm periodic transmission」确认框；点击 Confirm 前对端 JCAN 独立采集为 `0` 帧（仅 CSV 表头），确认后完整收到 `4/4` 帧，退出码 `0`（`0.655 s`） |
| Bus-Off 注入与手动恢复 | JCAN 以 500 kbit/s 周期发送期间由 X-CAN 执行限时 `frame-sync` 注入（20 µs、20 bit 延时，注入 17 帧后总线静默并自动上锁），GUI 显示 `Bus-Off`（`TEC:253`）且 1.5 s 内不自动重启；点击「Restart bus」恢复 `Running` / `Error active`，随后成功接收 X-CAN 发送的 `0x557#BEEF` 并正常退出（退出码 `0`） |
| 在线分离、重连与干净退出 | 运行中通过 libvirt 在线分离 X-CAN，分离前收到的 `0x421#C0FFEE` 写入 CSV 且关闭退出码 `0`；重新直通后打开通道收到 `0x422#010203`，关闭耗时 `0.408 s`、退出码 `0` 且 CSV 刷盘完整 |

验证结束后确认 X-CAN 注入已 `Locked`（剩余解锁时间 `0 ms`）、CAN 通道 `Stopped`，两只适配器均已归还 Linux 宿主，复测 20 帧双向 `can-test` 全部匹配。

## CI 流程优化验证

- `.github/workflows/ci.yml` 增加顶层 `concurrency`（同仓库同分支的 `push` 与 `pull_request` 共享并发组并取消非 `main` 的陈旧运行，`main` 每次运行独立且不取消）、`workflow_dispatch` 手动全量入口、`changes` 路径分类作业、`rust-gui` 门禁、`Swatinem/rust-cache@v2` 缓存及 `ci-gate` 汇总作业。
- 本地已通过 `actionlint` 检查，并在临时 Git 仓库中验证了 29 组提交范围的路径判定（含纯文档跳过、仅固件、仅工具/测试、仅 `xcan-tui`、仅 `xcan-gui`、修改 `xcan-core` 或 workspace 清单联动等场景）以及 `ci-gate` 的成功／跳过／失败／取消判定。

## 未验证项

- Linux 物理 SocketCAN `can0` 当前处于 `DOWN` 且无 `CAP_NET_ADMIN` 权限，未验证 GUI 通过物理 SocketCAN 收发。
- 两节点台架无法在只听端接收时由第三节点提供 ACK，只听实物接收未验。
- 未在 Windows 本机安装 MSVC + Windows SDK `fxc.exe` 直接编译（`win11` 虚拟机未安装 Rust/MSVC 工具链），Windows Release 二进制通过 Linux `x86_64-pc-windows-gnu` + `GPUI_SHADERS_DIR` 交叉构建并在 Windows 11 实机运行。
- 未手动物理拔线，断开路径由 libvirt 在线分离／挂载模拟。
