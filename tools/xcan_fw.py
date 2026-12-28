# /// script
# requires-python = ">=3.10"
# dependencies = ["pyusb==1.3.1", "libusb-package==1.0.30.1", "imgtool==2.5.2"]
# ///
"""通过 USB 查询、升级和配置 X-CAN。"""

import argparse
from contextlib import contextmanager
import errno
from pathlib import Path
import re
import struct
import sys
from tempfile import TemporaryDirectory
import time
from typing import NamedTuple
import zlib


ROOT = Path(__file__).resolve().parents[1]
DEV_KEY = ROOT / "tools/keys/xcan-dev-p256.pem"
VID, APP_PID, BOOT_PID = 0x1209, 0x0001, 0x0002
GET_INFO, GET_STATUS = 0x01, 0x02
ENTER_BOOT = 0x10
FW_BEGIN, FW_DATA, FW_FINISH = 0x10, 0x11, 0x12
CFG_READ, CFG_WRITE, REBOOT = 0x20, 0x21, 0x30
RECEIVING, DONE = 1, 2
BLOCK_SIZE, HEADER_SIZE, CAPACITY = 128, 0x200, 0x13000
IMAGE_MAGIC = 0x96F3B83D
OUT_TIMEOUT_MS = 1000
IN_TIMEOUT_MS = 250
IDLE_TIMEOUT = 2.0
ERASE_TIMEOUT = 3.0  # 38 页 × 25 ms，余量留给 USB 调度。
FINISH_TIMEOUT = 5.0
ENUM_TIMEOUT = 10.0
POLL_INTERVAL = 0.02
RECOVERY = "设备仍在 Boot，可直接重新执行 flash。"
ERRORS = {
    1: "擦除失败", 2: "编程失败", 3: "长度不符", 4: "CRC 不符",
    5: "镜像或签名无效，请确认应用链接地址及签名密钥与 Boot 匹配",
    6: "配置写入失败", 7: "配置内容非法", 8: "已中止（USB 断开或总线复位）",
}


class ToolError(Exception):
    pass


class TransferTimeout(ToolError):
    pass


class Disconnected(ToolError):
    pass


class StallError(ToolError):
    pass


class DriverNotReady(ToolError):
    pass


@contextmanager
def usb_errors(operation):
    not_ready = (f"{operation}：USB 驱动未就绪，请稍后重试；"
                 "Windows 上请在设备管理器确认设备使用 WinUSB 驱动。")
    try:
        yield
    except NotImplementedError:
        # pyusb 把 libusb 的 NOT_SUPPORTED 转成此异常，Windows 上表示接口还没绑定 WinUSB。
        raise DriverNotReady(not_ready) from None
    except OSError as error:
        backend_code = getattr(error, "backend_error_code", None)
        if backend_code == -5:  # NOT_FOUND：设备已枚举，但接口的 WinUSB 还打不开。
            raise DriverNotReady(not_ready) from None
        if backend_code == -7 or error.errno == errno.ETIMEDOUT:
            raise TransferTimeout(f"{operation}：USB 传输超时，请检查连接后重试。") from None
        if backend_code == -4 or error.errno in (errno.ENODEV, getattr(errno, "ESHUTDOWN", errno.ENODEV)):
            raise Disconnected(f"{operation}：USB 设备已断开，请重新连接后重试。") from None
        if backend_code == -9 or error.errno == errno.EPIPE:
            raise StallError(f"{operation}：设备拒绝请求（STALL），请确认设备模式及固件协议版本。") from None
        if backend_code == -3 or error.errno in (errno.EACCES, errno.EPERM):
            hint = "请安装 tools/60-xcan.rules，重新加载 udev 规则并重新插入设备。"
            if sys.platform != "linux":
                hint = "请确认当前用户可访问 USB 设备，Windows 上请检查 WinUSB 驱动。"
            raise ToolError(f"{operation}：USB 权限不足。{hint}") from None
        raise ToolError(f"{operation}：USB I/O 错误（{error}），请检查连接后重试。") from None


class Status(NamedTuple):
    state: int
    busy: int
    error: int
    received: int
    size: int
    next_block: int


def claim_control(raw):
    """返回控制接口号。Windows 上先声明该接口，否则 libusb 可能把请求发到其他接口。"""
    interface = 0 if raw.idProduct == BOOT_PID else 1
    # 其他系统的厂商请求无需声明，声明反而会与占用该接口的上位机冲突。
    if sys.platform == "win32":
        from usb import util

        util.claim_interface(raw, interface)
    return interface


class Device:
    def __init__(self, raw, serial, dispose):
        self.raw = raw
        self.pid = raw.idProduct
        self.serial = serial
        self.dispose = dispose

    @property
    def mode(self):
        return "Boot" if self.pid == BOOT_PID else "App"

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.dispose(self.raw)

    def transfer(self, request_type, request, value, payload, operation, timeout):
        # Vendor Interface 请求交由 libusb 路由。这里不重配设备、不解绑内核驱动。
        with usb_errors(operation):
            interface = claim_control(self.raw)
            return self.raw.ctrl_transfer(request_type, request, value, interface, payload, timeout=timeout)

    def read(self, request, length, operation, timeout=IN_TIMEOUT_MS):
        result = self.transfer(0xC1, request, 0, length, operation, timeout)
        if len(result) != length:
            raise ToolError(f"{operation}：应答长度为 {len(result)} B，预期 {length} B。")
        return bytes(result)

    def send(self, request, operation, payload=b"", value=0, timeout=OUT_TIMEOUT_MS):
        count = self.transfer(0x41, request, value, payload, operation, timeout)
        if count != len(payload):
            raise ToolError(f"{operation}：USB 短写，已发送 {count}/{len(payload)} B。")

    def wait_idle(self, deadline, operation, *, check_error=True):
        while time.monotonic() < deadline:
            timeout = remaining_ms(deadline, IN_TIMEOUT_MS)
            try:
                status = Status(*struct.unpack("<BBBxIII", self.read(GET_STATUS, 16, "GET_STATUS", timeout)))
            except TransferTimeout:
                pass  # GET_STATUS 只读，可在总时限内重试。
            else:
                if not status.busy:
                    if check_error and status.error:
                        detail = ERRORS.get(status.error, "未知错误")
                        raise ToolError(f"{operation}：Boot error={status.error}，{detail}。")
                    return status
            pause(deadline)
        raise TransferTimeout(f"{operation}：等待 Boot 空闲超时，请检查连接后重试。")

    def initial_idle(self):
        # 首次枚举可能触发 FW_ABORT，旧 error 不属于本次操作。
        self.wait_idle(time.monotonic() + IDLE_TIMEOUT, "等待设备就绪", check_error=False)

    def operate(self, request, operation, duration, payload=b""):
        deadline = time.monotonic() + duration
        self.send(request, operation, payload)
        return self.wait_idle(deadline, operation)


class UsbBus:
    def __init__(self):
        try:
            from usb import core, util
            from usb.backend import libusb1

            self.backend = libusb1.get_backend() if sys.platform == "linux" else None
            if self.backend is None:
                from libusb_package import get_libusb1_backend

                self.backend = get_libusb1_backend()
        except ImportError:
            raise ToolError("缺少 USB 依赖，请使用 uv run tools/xcan_fw.py 运行。") from None
        if self.backend is None:
            raise ToolError("无法加载 libusb 1.0，请检查系统或 uv 环境中的 libusb 安装。")
        self.find = core.find
        self.get_langids = util.get_langids
        self.get_string = util.get_string
        self.dispose = util.dispose_resources

    def scan(self, pids, deadline=None):
        devices = []
        with usb_errors("枚举 X-CAN"):
            for raw in self.find(find_all=True, idVendor=VID, backend=self.backend,
                                 custom_match=lambda device: device.idProduct in pids):
                if deadline is not None and time.monotonic() >= deadline:
                    break
                raw.default_timeout = IN_TIMEOUT_MS if deadline is None else remaining_ms(deadline, IN_TIMEOUT_MS)
                try:
                    with usb_errors(f"读取 USB 序列号（{VID:04x}:{raw.idProduct:04x}）"):
                        # Device.serial_number 会吞掉读取 LANGID 时的 USB 权限或超时错误。
                        langids = self.get_langids(raw)
                        if deadline is not None:
                            raw.default_timeout = remaining_ms(deadline, IN_TIMEOUT_MS)
                        serial = self.get_string(raw, raw.iSerialNumber, langids[0]) if langids else None
                        if deadline is not None:
                            claim_control(raw)  # 复合设备的各接口可能晚于设备本身就绪。
                    if not serial:
                        raise ToolError("X-CAN 缺少芯片 UID 序列号，请检查设备固件。")
                    devices.append(Device(raw, serial, self.dispose))
                except Disconnected:
                    continue  # 枚举与读取描述符之间设备可能已复位。
                except (TransferTimeout, DriverNotReady):
                    if deadline is None:
                        raise
                finally:
                    self.dispose(raw)
        return devices


def remaining_ms(deadline, cap):
    return max(1, min(cap, int((deadline - time.monotonic()) * 1000)))


def pause(deadline):
    time.sleep(max(0, min(POLL_INTERVAL, deadline - time.monotonic())))


def select_device(devices, serial):
    matching = devices if serial is None else [d for d in devices if d.serial.upper() == serial.upper()]
    if len(matching) == 1:
        return matching[0]
    if not devices:
        raise ToolError("未找到 X-CAN App 或 Boot，请检查 USB 连接。")
    available = "、".join(f"{d.serial} ({d.mode})" for d in devices)
    if not matching:
        raise ToolError(f"找不到序列号 {serial}。可用设备：{available}。")
    raise ToolError(f"无法唯一选择设备，请使用 --serial-number。可用设备：{available}。")


def switch_mode(bus, device, target):
    mode = "Boot" if target == BOOT_PID else "App"
    if device.pid == target:
        raise ToolError(f"设备已在 {mode} 模式。")
    if target == APP_PID:
        device.initial_idle()
    try:
        if target == BOOT_PID:
            device.send(ENTER_BOOT, "ENTER_BOOT")
        else:
            device.operate(REBOOT, "REBOOT(0)", IDLE_TIMEOUT)
    except (Disconnected, TransferTimeout):
        # 模式切换可能先于状态读取或控制传输完成。用同 UID 的新枚举确认结果。
        pass
    deadline = time.monotonic() + ENUM_TIMEOUT
    while time.monotonic() < deadline:
        try:
            matches = [d for d in bus.scan((target,), deadline) if d.serial.upper() == device.serial.upper()]
        except TransferTimeout:
            pass
        else:
            if matches:
                return select_device(matches, device.serial)
        pause(deadline)
    hint = "请检查 USB 连接及 App 是否支持 ENTER_BOOT。"
    if target == APP_PID:
        hint = "请检查 USB 连接。若设备仍在 Boot，可直接重新执行 flash。"
    raise TransferTimeout(f"等待序列号 {device.serial} 枚举为 {mode} 超时。{hint}")


def get_info(device):
    length = 40 if device.pid == BOOT_PID else 24
    data = device.read(GET_INFO, length, "GET_INFO")
    protocol, = struct.unpack_from("<H", data)
    if protocol != 1:
        raise ToolError(f"不支持 {device.mode} 协议版本 {protocol}。")
    return data


def app_version(data):
    return ".".join(map(str, data[4:7]))


def show_info(device):
    data = get_info(device)
    print(f"{device.mode}  |  USB 序列号 {device.serial}  |  协议 v1")
    if device.pid == APP_PID:
        capabilities, = struct.unpack_from("<I", data, 8)
        print(f"App 版本 {app_version(data)}，硬件修订 {data[7]}，能力位图 0x{capabilities:08X}")
    else:
        version = ".".join(map(str, data[2:5]))
        flags, block_size, capacity = struct.unpack_from("<BHI", data, 5)
        major, minor, revision, build = struct.unpack_from("<BBHI", data, 12)
        app = f"{major}.{minor}.{revision}+{build}" if flags & 2 else "镜像无效"
        print(f"Boot 版本 {version}，App {app}，启动原因 {data[20]}")
        print(f"块大小 {block_size} B，App 容量 {capacity} B，配置{'有效' if flags & 4 else '无效'}")
        print("开发公钥，不得出货" if flags & 1 else "发布公钥")


def read_signed_image(path):
    with path.open("rb") as source:
        data = source.read(CAPACITY + 1)
    if not HEADER_SIZE < len(data) <= CAPACITY:
        raise ToolError(f"签名镜像总大小须大于 {HEADER_SIZE} B 且不超过 {CAPACITY} B。")
    magic, _, header_size, protected_size, image_size = struct.unpack_from("<IIHHI", data)
    if magic != IMAGE_MAGIC:
        raise ToolError("签名镜像头魔数错误，请使用 sign 生成镜像。")
    if header_size != HEADER_SIZE:
        raise ToolError(f"签名镜像头长度错误，须为 0x{HEADER_SIZE:X}。")
    if not image_size or header_size + image_size + protected_size + 4 > len(data):
        raise ToolError("签名镜像总大小与镜像头声明不符，文件可能被截断。")
    return data


def send_block(device, block, number, offset, total):
    operation = f"FW_DATA 块 {number}"
    deadline = time.monotonic() + ERASE_TIMEOUT
    for attempt in range(2):
        try:
            device.send(FW_DATA, operation, block, number, remaining_ms(deadline, OUT_TIMEOUT_MS))
        except TransferTimeout as error:
            status = device.wait_idle(deadline, operation)
            if status.state == RECEIVING and status.size == total:
                if (status.next_block, status.received) == (number + 1, offset + len(block)):
                    return
                if (status.next_block, status.received) == (number, offset) and attempt == 0:
                    continue
            raise ToolError(f"{error} 无法继续发送（设备期望块 {status.next_block}）。") from None
        status = device.wait_idle(deadline, operation)
        if (status.state, status.next_block, status.received, status.size) == (
            RECEIVING, number + 1, offset + len(block), total
        ):
            return
        raise ToolError(f"{operation}：Boot 报告的接收进度不符（期望块 {status.next_block}）。")


def upload(device, data):
    try:
        device.initial_idle()
        info = get_info(device)
        if struct.unpack_from("<HI", info, 6) != (BLOCK_SIZE, CAPACITY):
            raise ToolError("Boot 报告的块大小或 App 容量与协议 v1 不符。")
        print("正在擦除 App 分区…", flush=True)
        begin = struct.pack("<II", len(data), zlib.crc32(data))
        status = device.operate(FW_BEGIN, "FW_BEGIN", ERASE_TIMEOUT, begin)
        if (status.state, status.received, status.size, status.next_block) != (RECEIVING, 0, len(data), 0):
            raise ToolError("FW_BEGIN：Boot 未进入预期的接收状态。")
        for number, offset in enumerate(range(0, len(data), BLOCK_SIZE)):
            block = data[offset:offset + BLOCK_SIZE]
            send_block(device, block, number, offset, len(data))
            done = offset + len(block)
            print(f"\r已写入 {done}/{len(data)} B ({done * 100 // len(data)}%)", end="", flush=True)
        print("\n正在校验镜像…", flush=True)
        status = device.operate(FW_FINISH, "FW_FINISH", FINISH_TIMEOUT)
        if status.state != DONE:
            raise ToolError("FW_FINISH：Boot 未报告完成。")
        print("镜像校验成功。")
    except (ToolError, KeyboardInterrupt) as error:
        detail = "操作已取消。" if isinstance(error, KeyboardInterrupt) else str(error)
        raise ToolError(f"{detail}\n{RECOVERY}") from None


def encode_text(text, limit, label):
    if len(text) > limit or any(not " " <= char <= "~" for char in text):
        raise argparse.ArgumentTypeError(f"{label}须为最多 {limit} 字节的可打印 ASCII。")
    return text.encode("ascii").ljust(limit, b"\0")


def hardware_revision(text):
    if re.fullmatch(r"[0-9]{1,3}", text) is None or int(text) > 255:
        raise argparse.ArgumentTypeError("硬件修订号须为 0 至 255 的十进制整数。")
    return int(text)


def decode_config(data):
    revision, reserved, serial, label = struct.unpack("<B3s20s24s", data)
    strings = [field.rstrip(b"\0") for field in (serial, label)]
    if any(reserved) or any(not 0x20 <= byte <= 0x7E for field in strings for byte in field):
        raise ToolError("CFG_READ：设备返回非法配置，请检查 Boot 固件。")
    return revision, *(field.decode("ascii") for field in strings)


def configure(device, args):
    if device.pid != BOOT_PID:
        raise ToolError("配置命令需要 Boot 模式，请先运行 boot。")
    if args.config_command == "set":
        device.initial_idle()
    data = device.read(CFG_READ, 48, "CFG_READ")
    revision, serial, label = decode_config(data)
    if args.config_command == "set":
        expected = struct.pack("<B3x20s24s", data[0] if args.hw_revision is None else args.hw_revision,
                               data[4:24] if args.serial is None else args.serial,
                               data[24:48] if args.label is None else args.label)
        device.operate(CFG_WRITE, "CFG_WRITE", IDLE_TIMEOUT, expected)
        actual = device.read(CFG_READ, 48, "CFG_READ 回读")
        if actual != expected:
            raise ToolError("配置写入后的回读与请求不符，请运行 config show 检查。")
        revision, serial, label = decode_config(actual)
    print(f"硬件修订 {revision}\n产品序列号 {serial!r}\n标签 {label!r}")


def image_version(text):
    match = re.fullmatch(r"([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,5})(?:\+([0-9]{1,10}))?", text)
    if match and all(int(value or 0) <= limit for value, limit in zip(match.groups(), (255, 255, 65535, 0xFFFFFFFF))):
        return text
    raise argparse.ArgumentTypeError("版本须为 major.minor.revision[+build]，各字段上限为 255、255、65535、4294967295。")


def default_version():
    header = (ROOT / "app/fw/version.h").read_text(encoding="utf-8")
    fields = re.findall(r"^#define\s+XCAN_FW_VERSION_(MAJOR|MINOR|PATCH)\s+([0-9]+)[uU]?\s*$", header, re.M)
    definitions = dict(fields)
    if len(fields) != 3 or definitions.keys() != {"MAJOR", "MINOR", "PATCH"}:
        raise ToolError("无法从 app/fw/version.h 读取默认固件版本，请指定 --version。")
    return image_version(".".join(definitions[part] for part in ("MAJOR", "MINOR", "PATCH")))


def sign_image(args):
    try:
        from click import ClickException
        from imgtool.image import Image
        from imgtool.keys.ecdsa import ECDSA256P1
        from imgtool.main import load_key
        from imgtool.version import decode_version
    except ImportError:
        raise ToolError("缺少 imgtool，请使用 uv run tools/xcan_fw.py sign 运行。") from None

    key_path = (args.key or DEV_KEY).resolve()
    if args.output.resolve() in (key_path, args.image.resolve()):
        raise ToolError("签名输出路径必须与输入镜像和密钥路径不同。")
    if key_path == DEV_KEY.resolve():
        print("警告：开发密钥，不得出货。", file=sys.stderr)
    if args.image.stat().st_size > CAPACITY - HEADER_SIZE:
        raise ToolError("原始 BIN 超出 App 分区可容纳的大小。")
    with args.image.open("rb") as source:
        prefix = source.read(4)
    if not prefix or prefix == b"\x7fELF" or args.image.suffix.lower() == ".hex":
        raise ToolError("请输入非空的原始 BIN。ELF 请先用 arm-none-eabi-objcopy -O binary 转换。")
    version = args.version or default_version()
    try:
        key = load_key(str(key_path))
    except Exception:
        # imgtool 也会用基类 Exception 报告不支持的密钥。避免回显密钥解析详情。
        raise ToolError("无法读取签名密钥，请检查文件、口令和 ECDSA P-256 私钥格式。") from None
    if not isinstance(key, ECDSA256P1):
        raise ToolError("X-CAN 签名需要 ECDSA P-256 私钥。")
    try:
        image = Image(version=decode_version(version), align=8, header_size=HEADER_SIZE,
                      pad_header=True, slot_size=CAPACITY)
        image.load(str(args.image))
        image.create(key, "hash", None)
        with TemporaryDirectory(prefix=".xcan-sign-", dir=args.output.parent) as directory:
            output = Path(directory) / "image.bin"
            image.save(str(output))
            output.replace(args.output)
    except ClickException as error:
        raise ToolError(f"imgtool 签名失败：{error.format_message()}") from None
    print(f"已签名 {args.output}，版本 {version}。")


def parse_args(argv):
    common = argparse.ArgumentParser(add_help=False, argument_default=argparse.SUPPRESS)
    common.add_argument("--serial-number", help="USB 芯片 UID 序列号（见 info 或设备列表）")
    parser = argparse.ArgumentParser(description=__doc__, parents=[common])
    commands = parser.add_subparsers(dest="command", required=True)
    sign = commands.add_parser("sign", help="签名 App BIN")
    sign.add_argument("image", type=Path)
    sign.add_argument("-o", "--output", type=Path, required=True)
    sign.add_argument("--key", type=Path, help="ECDSA P-256 私钥，缺省使用开发密钥")
    sign.add_argument("--version", type=image_version, help="覆盖 app/fw/version.h 中的版本")
    flash = commands.add_parser("flash", parents=[common], help="升级签名后的 App 镜像")
    flash.add_argument("image", type=Path)
    flash.add_argument("--no-reboot", action="store_true", help="升级后停在 Boot")
    commands.add_parser("info", parents=[common], help="显示 App 或 Boot 信息")
    commands.add_parser("boot", parents=[common], help="从 App 进入 Boot")
    commands.add_parser("reboot", parents=[common], help="从 Boot 启动 App")
    config = commands.add_parser("config", parents=[common], help="在 Boot 中读取或写入产品配置")
    configs = config.add_subparsers(dest="config_command", required=True)
    configs.add_parser("show", parents=[common], help="读取配置")
    update = configs.add_parser("set", parents=[common], help="更新指定字段并回读确认")
    update.add_argument("--hw-revision", type=hardware_revision)
    update.add_argument("--serial", type=lambda text: encode_text(text, 20, "产品序列号"))
    update.add_argument("--label", type=lambda text: encode_text(text, 24, "标签"))
    args = parser.parse_args(argv)
    if args.command == "config" and args.config_command == "set":
        if args.hw_revision is None and args.serial is None and args.label is None:
            update.error("请至少指定 --hw-revision、--serial 或 --label 中的一项。")
    return args


def run_usb(args):
    data = read_signed_image(args.image) if args.command == "flash" else None
    bus = UsbBus()
    with select_device(bus.scan((APP_PID, BOOT_PID)), getattr(args, "serial_number", None)) as device:
        if args.command == "info":
            show_info(device)
        elif args.command == "config":
            configure(device, args)
        elif args.command == "boot":
            with switch_mode(bus, device, BOOT_PID) as boot:
                print(f"{boot.serial} 已进入 Boot。")
        elif args.command == "reboot":
            reboot_app(bus, device)
        elif device.pid == BOOT_PID:
            flash_boot(bus, device, data, args.no_reboot)
        else:
            with switch_mode(bus, device, BOOT_PID) as boot:
                flash_boot(bus, boot, data, args.no_reboot)


def reboot_app(bus, device):
    if device.pid == BOOT_PID and not get_info(device)[5] & 2:
        raise ToolError("App 镜像无效，无法启动，请先执行 flash。")
    with switch_mode(bus, device, APP_PID) as app:
        print(f"{app.serial} 已进入 App，版本 {app_version(get_info(app))}。")


def flash_boot(bus, device, data, no_reboot):
    upload(device, data)
    if no_reboot:
        print("设备已留在 Boot。")
    else:
        reboot_app(bus, device)


def main(argv=None):
    args = parse_args(argv)
    try:
        if args.command == "sign":
            sign_image(args)
        else:
            run_usb(args)
    except KeyboardInterrupt:
        print("操作已取消。", file=sys.stderr)
        if args.command == "flash":
            print("若设备仍在 Boot，可直接重新执行 flash。", file=sys.stderr)
        return 1
    except (ToolError, OSError, argparse.ArgumentTypeError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
