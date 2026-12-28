# /// script
# requires-python = ">=3.10"
# dependencies = ["pyusb==1.3.1", "libusb-package==1.0.30.1"]
# ///
"""通过 USB 控制接口操作 X-CAN 错误注入（仅用于测试总线）。"""

import argparse
from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
import re
import struct
import sys
import time
from typing import NamedTuple

if __package__:
    from . import xcan_fw
else:
    import xcan_fw


CAP_INJECT = 1 << 1
INJECT_UNLOCK = 0x20
INJECT_START = 0x21
INJECT_LOCK = 0x22
INJECT_STATUS = 0x23
UNLOCK_MAGIC = 0x4B4C4E55  # "UNLK"

MODE_IMMEDIATE = 0
MODE_FRAME_SYNC = 1

STATE_LOCKED = 0
STATE_UNLOCKED = 1
STATE_RUNNING = 2

WIDTH_MIN_NS = 100
WIDTH_MAX_NS = 500_000
DELAY_MIN_NS = 0
DELAY_MAX_NS = 10_000_000
COUNT_MIN = 1
COUNT_MAX = 256
UNLOCK_MIN_S = 1
UNLOCK_MAX_S = 60
UNLOCK_DEFAULT_S = 10

STATES = {
    STATE_LOCKED: "上锁",
    STATE_UNLOCKED: "已解锁",
    STATE_RUNNING: "运行中",
}
LOCK_REASONS = {
    0: "上电",
    1: "主机上锁",
    2: "解锁超时",
    3: "CAN 停止或 USB 断开",
    4: "驱动拒绝启动",
}
BUS_WARNING = "警告：错误注入会破坏总线通信，只能用于测试总线。"
CAN_UP_HINT = "Linux 下 CAN 需先启动，例如：sudo ip link set can0 up。"
TIME_PATTERN = re.compile(r"^\s*([0-9]+(?:\.[0-9]+)?)\s*(ns|us|ms|bit)\s*$", re.IGNORECASE)
UNIT_SCALE_NS = {
    "ns": Decimal(1),
    "us": Decimal(1_000),
    "ms": Decimal(1_000_000),
}
NS_PER_SECOND = Decimal(1_000_000_000)


class InjectStatus(NamedTuple):
    state: int
    lock_reason: int
    remaining: int
    unlock_remaining_ms: int
    injected: int
    missed: int
    last_ns: int
    min_ns: int
    max_ns: int
    reserved: int


def parse_positive_int(text, label, low, high):
    if re.fullmatch(r"[0-9]+", text) is None:
        raise argparse.ArgumentTypeError(f"{label}须为 {low}～{high} 的整数。")
    value = int(text)
    if not low <= value <= high:
        raise argparse.ArgumentTypeError(f"{label}须为 {low}～{high} 的整数。")
    return value


def parse_bitrate(text):
    if re.fullmatch(r"[0-9]+", text) is None or int(text) <= 0:
        raise argparse.ArgumentTypeError("位速率须为正整数（单位 bit/s，例如 500000）。")
    return int(text)


def parse_duration_ns(text, label, low, high, bitrate=None):
    match = TIME_PATTERN.fullmatch(text)
    if match is None:
        raise xcan_fw.ToolError(f"{label}格式错误（{text!r}），支持如 500ns、2us、2.5us、0.1ms 或 3bit。")
    raw_value, unit = match.group(1), match.group(2).lower()
    try:
        amount = Decimal(raw_value)
    except InvalidOperation:
        raise xcan_fw.ToolError(f"{label}数值无效（{text!r}）。") from None

    if unit == "bit":
        if bitrate is None:
            raise xcan_fw.ToolError(f"{label}使用了 bit 单位，必须同时指定 --bitrate。")
        ns_decimal = (amount * NS_PER_SECOND / Decimal(bitrate)).to_integral_value(rounding=ROUND_HALF_UP)
        value_ns = int(ns_decimal)
    else:
        ns_decimal = amount * UNIT_SCALE_NS[unit]
        if ns_decimal != ns_decimal.to_integral_value():
            raise xcan_fw.ToolError(f"{label}换算结果必须为整数纳秒（{text!r}）。")
        value_ns = int(ns_decimal)

    if not low <= value_ns <= high:
        raise xcan_fw.ToolError(
            f"{label}换算为 {value_ns} ns，超出协议允许范围 {low}～{high} ns。"
        )
    return value_ns


def format_ns(value_ns):
    if value_ns == 0:
        return "无"
    us = Decimal(value_ns) / Decimal(1_000)
    return f"{value_ns} ns ({us:.3f} us)"


def pack_unlock_payload():
    return struct.pack("<I", UNLOCK_MAGIC)


def pack_start_payload(mode, count, width_ns, delay_ns):
    if mode not in (MODE_IMMEDIATE, MODE_FRAME_SYNC):
        raise xcan_fw.ToolError(f"不支持的注入模式：{mode}。")
    if not COUNT_MIN <= count <= COUNT_MAX:
        raise xcan_fw.ToolError(f"注入次数须为 {COUNT_MIN}～{COUNT_MAX}。")
    if mode == MODE_IMMEDIATE and count != 1:
        raise xcan_fw.ToolError("立即注入模式的次数必须为 1。")
    if not WIDTH_MIN_NS <= width_ns <= WIDTH_MAX_NS:
        raise xcan_fw.ToolError(f"脉宽须为 {WIDTH_MIN_NS}～{WIDTH_MAX_NS} ns。")
    if not DELAY_MIN_NS <= delay_ns <= DELAY_MAX_NS:
        raise xcan_fw.ToolError(f"延迟须为 {DELAY_MIN_NS}～{DELAY_MAX_NS} ns。")
    if mode == MODE_IMMEDIATE and delay_ns != 0:
        raise xcan_fw.ToolError("立即注入模式的延迟必须为 0。")
    return struct.pack("<BBHIII", mode, 0, count, width_ns, delay_ns, 0)


def read_inject_status(device, timeout=xcan_fw.IN_TIMEOUT_MS):
    try:
        data = device.read(INJECT_STATUS, 32, "INJECT_STATUS", timeout)
    except xcan_fw.StallError:
        raise xcan_fw.ToolError("INJECT_STATUS 被设备拒绝（STALL），请确认设备处于支持错误注入的 App 模式。") from None
    return InjectStatus(*struct.unpack("<BBHIIIIIII", data))


def send_unlock(device, unlock_seconds):
    try:
        device.send(INJECT_UNLOCK, "INJECT_UNLOCK", pack_unlock_payload(), unlock_seconds)
    except xcan_fw.StallError:
        raise xcan_fw.ToolError(
            f"INJECT_UNLOCK 被设备拒绝（STALL），CAN 可能未启动。{CAN_UP_HINT}"
        ) from None


def send_start(device, payload):
    try:
        device.send(INJECT_START, "INJECT_START", payload)
    except xcan_fw.StallError:
        raise xcan_fw.ToolError(
            f"INJECT_START 被设备拒绝（STALL），请确认已解锁、CAN 已启动且没有运行中的任务。{CAN_UP_HINT}"
        ) from None


def send_lock(device):
    try:
        device.send(INJECT_LOCK, "INJECT_LOCK")
    except xcan_fw.StallError:
        raise xcan_fw.ToolError("INJECT_LOCK 被设备拒绝（STALL），请确认设备处于支持错误注入的 App 模式。") from None


def require_inject_capable(device):
    if device.pid == xcan_fw.BOOT_PID:
        raise xcan_fw.ToolError(
            "设备当前处于 Boot 模式，不支持错误注入。请先运行 uv run tools/xcan_fw.py reboot 切换到 App 模式。"
        )
    info = xcan_fw.get_info(device)
    capabilities, = struct.unpack_from("<I", info, 8)
    if not capabilities & CAP_INJECT:
        raise xcan_fw.ToolError(
            "设备固件不支持错误注入（capabilities.bit1 未置位），请升级支持错误注入的 App 固件。"
        )


def print_status(status):
    state_text = STATES.get(status.state, f"未知({status.state})")
    reason_text = LOCK_REASONS.get(status.lock_reason, f"未知({status.lock_reason})")
    print(f"状态：{state_text}  |  剩余解锁时间：{status.unlock_remaining_ms} ms  |  最近上锁原因：{reason_text}")
    print(f"次数：已注入 {status.injected}，剩余 {status.remaining}，错过 {status.missed}")
    print(
        f"实测宽度：最近 {format_ns(status.last_ns)}，"
        f"最小 {format_ns(status.min_ns)}，最大 {format_ns(status.max_ns)}"
    )


def wait_for_completion(device, deadline):
    last_status = None
    while time.monotonic() < deadline:
        timeout = xcan_fw.remaining_ms(deadline, xcan_fw.IN_TIMEOUT_MS)
        try:
            status = read_inject_status(device, timeout)
        except xcan_fw.TransferTimeout:
            pass  # INJECT_STATUS 只读，可在解锁时限内重试。
        else:
            last_status = status
            if status.state != STATE_RUNNING:
                return status, False
        xcan_fw.pause(deadline)
    return last_status, True


def run_injection(device, mode, count, width_ns, delay_ns, unlock_seconds):
    payload = pack_start_payload(mode, count, width_ns, delay_ns)
    print(BUS_WARNING, file=sys.stderr)
    send_unlock(device, unlock_seconds)
    deadline = time.monotonic() + unlock_seconds
    failure = None
    status = None
    timed_out = False
    try:
        send_start(device, payload)
        status, timed_out = wait_for_completion(device, deadline)
    except BaseException as exc:
        failure = exc
    finally:
        lock_error = None
        try:
            send_lock(device)
        except (xcan_fw.ToolError, OSError, KeyboardInterrupt) as err:
            lock_error = err
            print(
                f"警告：发送 INJECT_LOCK 失败（{err}）。设备将在解锁超时（最多 {unlock_seconds} 秒）后自动上锁。",
                file=sys.stderr,
            )

    if failure is not None:
        raise failure

    if status is not None:
        print_status(status)

    if timed_out:
        injected = status.injected if status is not None else 0
        remaining = status.remaining if status is not None else count
        raise xcan_fw.ToolError(
            f"等待注入完成超时（已达到解锁时限 {unlock_seconds} 秒），已注入 {injected} 次，剩余 {remaining} 次。"
        )

    if status.state == STATE_LOCKED:
        if status.lock_reason == 4:
            raise xcan_fw.ToolError(
                f"驱动拒绝启动注入任务（lock_reason=4）：已注入 {status.injected} 次，剩余 {status.remaining} 次。"
            )
        if status.remaining > 0:
            reason = LOCK_REASONS.get(status.lock_reason, f"未知({status.lock_reason})")
            raise xcan_fw.ToolError(
                f"设备因{reason}自动上锁，任务未完成：已注入 {status.injected} 次，剩余 {status.remaining} 次，错过 {status.missed} 次。"
            )

    if status.remaining > 0:
        raise xcan_fw.ToolError(
            f"注入未完成：已注入 {status.injected} 次，剩余 {status.remaining} 次，错过 {status.missed} 次。"
        )

    if lock_error is not None:
        raise xcan_fw.ToolError("注入已完成，但上锁请求失败，请检查设备状态。")


def parse_args(argv):
    common = argparse.ArgumentParser(add_help=False, argument_default=argparse.SUPPRESS)
    common.add_argument("--serial-number", help="USB 芯片 UID 序列号（见 xcan_fw.py info）")
    common.add_argument(
        "--unlock",
        type=lambda text: parse_positive_int(text, "解锁秒数", UNLOCK_MIN_S, UNLOCK_MAX_S),
        help=f"解锁时间（秒，{UNLOCK_MIN_S}～{UNLOCK_MAX_S}，默认 {UNLOCK_DEFAULT_S}）",
    )

    parser = argparse.ArgumentParser(
        description=f"{__doc__} 注入会破坏总线通信，只能用于测试总线。",
        parents=[common],
    )
    commands = parser.add_subparsers(dest="command", required=True)

    commands.add_parser("status", parents=[common], help="查询错误注入状态与最近实测宽度")
    commands.add_parser("lock", parents=[common], help="停止正在运行的注入任务并上锁")

    pulse = commands.add_parser("pulse", parents=[common], help="立即注入单个显性脉冲")
    pulse.add_argument(
        "--width",
        required=True,
        help="脉冲宽度，支持 ns/us/ms/bit（如 500ns、2us、2.5us、0.1ms、1bit），范围 100 ns～500 us",
    )
    pulse.add_argument("--bitrate", type=parse_bitrate, help="标称位速率（bit/s），使用 bit 单位时必填")

    frame = commands.add_parser("frame", parents=[common], help="从帧起始沿延迟后注入显性脉冲")
    frame.add_argument(
        "--width",
        required=True,
        help="脉冲宽度，支持 ns/us/ms/bit（如 500ns、2us、2.5us、0.1ms、1bit），范围 100 ns～500 us",
    )
    frame.add_argument(
        "--delay",
        required=True,
        help=(
            "从帧起始沿算起的延迟，支持 ns/us/ms/bit，范围 0～10 ms；"
            "第 n 位（SOF 为第 0 位）的起点是 n bit，建议略微后移以落在位内（如 10.2bit）"
        ),
    )
    frame.add_argument(
        "--count",
        type=lambda text: parse_positive_int(text, "注入次数", COUNT_MIN, COUNT_MAX),
        default=1,
        help=f"注入帧数（{COUNT_MIN}～{COUNT_MAX}，默认 1）",
    )
    frame.add_argument("--bitrate", type=parse_bitrate, help="标称位速率（bit/s），使用 bit 单位时必填")

    return parser.parse_args(argv)


def prepare_command(args):
    if args.command == "pulse":
        width_ns = parse_duration_ns(args.width, "脉宽", WIDTH_MIN_NS, WIDTH_MAX_NS, args.bitrate)
        return MODE_IMMEDIATE, 1, width_ns, 0
    if args.command == "frame":
        width_ns = parse_duration_ns(args.width, "脉宽", WIDTH_MIN_NS, WIDTH_MAX_NS, args.bitrate)
        delay_ns = parse_duration_ns(args.delay, "延迟", DELAY_MIN_NS, DELAY_MAX_NS, args.bitrate)
        return MODE_FRAME_SYNC, args.count, width_ns, delay_ns
    return None


def run_usb(args, prepared):
    unlock_seconds = getattr(args, "unlock", UNLOCK_DEFAULT_S)
    bus = xcan_fw.UsbBus()
    with xcan_fw.select_device(
        bus.scan((xcan_fw.APP_PID, xcan_fw.BOOT_PID)), getattr(args, "serial_number", None)
    ) as device:
        require_inject_capable(device)
        if args.command == "status":
            print_status(read_inject_status(device))
        elif args.command == "lock":
            send_lock(device)
            print("已停止注入任务并上锁。")
        else:
            mode, count, width_ns, delay_ns = prepared
            run_injection(device, mode, count, width_ns, delay_ns, unlock_seconds)


def main(argv=None):
    args = parse_args(argv)
    try:
        prepared = prepare_command(args)
        run_usb(args, prepared)
    except KeyboardInterrupt:
        print("操作已取消。", file=sys.stderr)
        return 1
    except (xcan_fw.ToolError, OSError, argparse.ArgumentTypeError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
