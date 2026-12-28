"""用协议级假设备检查升级和恢复，签名测试使用真实的 Boot 验签实现。"""

from contextlib import ExitStack, redirect_stderr, redirect_stdout
import errno
from importlib.util import find_spec
import io
from pathlib import Path
import platform
import shutil
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zlib

import test_image_verify
from tools import xcan_fw


UID = "89ABCDEF0123456700000001"
OTHER_UID = "89ABCDEF0123456700000002"


def signed_data(size=773):
    data = bytearray(b"\xf1" * size)
    struct.pack_into("<IIHHII", data, 0, 0x96F3B83D, 0, 0x200, 0, size - 0x200 - 4, 0)
    return bytes(data)


class Clock:
    def __init__(self):
        self.now = 0.0

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class FakeDevice:
    def __init__(self, bus, pid, serial):
        self.bus = bus
        self.idProduct = pid
        self.serial = serial
        self.online = True
        self.error = 8
        self.state = 0
        self.busy = 2 if pid == 2 else 0
        self.size = self.crc = self.next_block = 0
        self.received = bytearray()
        self.requests = []
        self.status_reads = []
        self.faults = {}
        self.status_errors = {}
        self.busy_counts = {}
        self.pending = None
        self.config = struct.pack("<B3x20s24s", 7, b"original", b"bench")
        self.app_valid = True
        self.version = (0, 2, 0)
        self.bad_readback = False

    def fail(self, request, value, *faults):
        self.faults[request, value] = list(faults)

    def info(self):
        uid = struct.pack("<III", *(int(self.serial[i:i + 8], 16) for i in range(0, 24, 8)))
        if self.idProduct == 1:
            return struct.pack("<HH4BI12s", 1, 0, *self.version, 7, 5, uid)
        flags = 5 | (2 if self.app_valid else 0)
        app = self.version if self.app_valid else (0, 0, 0)
        return struct.pack("<H4BHI2BHIB7x12s", 1, 1, 2, 3, flags, 128, 77824, *app, 0, 0, uid)

    def ctrl_transfer(self, bm, request, value, index, payload, *, timeout):
        if not self.online:
            raise OSError(errno.ENODEV, "device disconnected")
        assert index == (1 if self.idProduct == 1 else 0)
        assert 0 < timeout <= 1000
        self.requests.append((bm, request, value, payload))
        faults = self.faults.get((request, value), [])
        fault = faults.pop(0) if faults else None
        if fault == "stall":
            raise OSError(errno.EPIPE, "stalled")
        if fault == "timeout":
            raise OSError(errno.ETIMEDOUT, "nothing accepted")
        if fault == "disconnect":
            self.online = False
            raise OSError(errno.ENODEV, "device disconnected")
        if fault == "interrupt":
            raise KeyboardInterrupt
        if bm == 0xC1:
            assert value == 0
            if request == 1:
                data = self.info()
            elif self.idProduct == 2 and request == 2:
                if self.busy == 0 and self.pending is not None:
                    self.complete()
                    if not self.online:
                        raise OSError(errno.ENODEV, "device reset")
                data = struct.pack("<BBBxIII", self.state, bool(self.busy), self.error,
                                   len(self.received), self.size, self.next_block)
                self.status_reads.append((bool(self.busy), self.error))
                if self.busy:
                    self.busy -= 1
            elif self.idProduct == 2 and request == 0x20:
                data = self.config
            else:
                raise OSError(errno.EPIPE, "unsupported request")
            return data[:payload]

        assert bm == 0x41
        if self.idProduct == 1 and (request, value, payload) == (0x10, 0, b""):
            self.bus.reset(self, 2)
        elif self.idProduct == 2 and not self.busy and self.pending is None and self.valid(request, value, payload):
            self.pending = request, value, bytes(payload)
            self.busy = self.busy_counts.get(request, 2)
        else:
            raise OSError(errno.EPIPE, "invalid request or busy")
        if fault == "accepted_timeout":
            raise OSError(errno.ETIMEDOUT, "status stage timed out")
        return len(payload)

    def valid(self, request, value, data):
        if request == 0x10:
            return value == 0 and len(data) == 8 and 0 < struct.unpack("<II", data)[0] <= 77824
        if request == 0x11:
            return (self.state == 1 and value == self.next_block
                    and 0 < len(data) == min(128, self.size - len(self.received)))
        if request == 0x12:
            return self.state == 1 and value == 0 and not data
        if request in (0x13, 0x30):
            return value in ((0, 1) if request == 0x30 else (0,)) and not data
        return request == 0x21 and value == 0 and len(data) == 48

    def complete(self):
        request, value, payload = self.pending
        self.pending = None
        self.error = self.status_errors.get(request, 0)
        if self.error:
            if request in (0x10, 0x11, 0x12):
                self.state = 3
            return
        if request == 0x10:
            self.app_valid = False
            self.size, self.crc = struct.unpack("<II", payload)
            self.received.clear()
            self.next_block = 0
            self.state = 1
        elif request == 0x11:
            self.received.extend(payload)
            self.next_block += 1
        elif request == 0x12:
            if len(self.received) != self.size:
                self.error = 3
            elif zlib.crc32(self.received) != self.crc:
                self.error = 4
            self.app_valid = self.error == 0
            self.state = 2 if self.app_valid else 3
        elif request == 0x13:
            self.state, self.error, self.size, self.next_block = 0, 8, 0, 0
            self.received.clear()
        elif request == 0x21:
            fields = (payload[4:24].rstrip(b"\0"), payload[24:48].rstrip(b"\0"))
            if any(payload[1:4]) or any(not 0x20 <= byte <= 0x7e for field in fields for byte in field):
                self.error = 7
            elif not self.bad_readback:
                self.config = payload
        elif request == 0x30:
            self.bus.reset(self, 1 if value == 0 and self.app_valid else 2)

    def block_attempts(self, number):
        return sum(req[:3] == (0x41, 0x11, number) for req in self.requests)


class FakeBus:
    def __init__(self):
        self.devices = []

    def add(self, pid, serial=UID):
        device = FakeDevice(self, pid, serial)
        self.devices.append(device)
        return device

    def reset(self, old, pid):
        old.online = False
        new = self.add(pid, old.serial)
        new.config = old.config
        new.app_valid = old.app_valid
        if old.idProduct == 2 and old.state == 2:
            new.version = (3, 5, 9)
        return new

    def scan(self, pids, deadline=None):
        return [xcan_fw.Device(d, d.serial, lambda _: None)
                for d in self.devices if d.online and d.idProduct in pids]


class UsbTests(unittest.TestCase):
    def setUp(self):
        self.bus = FakeBus()
        self.clock = Clock()
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(xcan_fw, "UsbBus", return_value=self.bus))
        stack.enter_context(patch.object(xcan_fw, "time", self.clock))
        self.work = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        self.image = self.work / "app.signed.bin"
        self.data = signed_data()
        self.image.write_bytes(self.data)

    def invoke(self, *args, code=0):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            try:
                result = xcan_fw.main([str(arg) for arg in args])
            except SystemExit as error:
                result = error.code
        self.assertEqual(result, code, err.getvalue())
        return out.getvalue(), err.getvalue()

    def test_app_to_boot_full_flash_and_back_uses_uid(self):
        decoy = self.bus.add(2, OTHER_UID)
        app = self.bus.add(1)
        out, _ = self.invoke("flash", self.image, "--serial-number", UID.lower())
        self.assertEqual(app.requests, [(0x41, 0x10, 0, b"")])
        self.assertEqual(decoy.requests, [])
        boot = self.bus.devices[2]
        self.assertEqual(boot.received, self.data)
        self.assertEqual(boot.requests[-1][:2], (0xC1, 2))
        self.assertIn((0x41, 0x30, 0, b""), boot.requests)
        self.assertEqual(boot.status_reads[:3], [(True, 8), (True, 8), (False, 8)])
        self.assertIn((0x41, 0x11, 6, self.data[-5:]), boot.requests)
        self.assertIn("100%", out)
        self.assertIn("版本 3.5.9", out)

    def test_data_timeout_checks_next_block_and_only_retries_unaccepted_data(self):
        boot = self.bus.add(2)
        boot.fail(0x11, 0, "accepted_timeout")
        boot.fail(0x11, 1, "timeout", "accepted_timeout")
        out, _ = self.invoke("flash", self.image, "--no-reboot")
        self.assertTrue(boot.online)
        self.assertEqual(boot.received, self.data)
        self.assertEqual(boot.block_attempts(0), 1)
        self.assertEqual(boot.block_attempts(1), 2)
        self.assertIn("留在 Boot", out)

    def test_interrupted_upload_can_restart_from_boot_after_reconnect(self):
        boot = self.bus.add(2)
        boot.fail(0x11, 2, "disconnect")
        _, err = self.invoke("flash", self.image, code=1)
        self.assertIn("设备已断开", err)
        self.assertIn("可直接重新执行 flash", err)
        self.assertEqual(boot.received, self.data[:256])
        reconnected = self.bus.reset(boot, 2)
        self.invoke("flash", self.image, "--no-reboot")
        self.assertEqual(reconnected.received, self.data)

    def test_ctrl_c_keeps_boot_recoverable(self):
        boot = self.bus.add(2)
        boot.fail(0x11, 0, "interrupt")
        _, err = self.invoke("flash", self.image, code=1)
        self.assertIn("操作已取消", err)
        self.assertIn("可直接重新执行 flash", err)
        self.assertNotIn("Traceback", err)
        self.invoke("flash", self.image, "--no-reboot")
        self.assertEqual(boot.received, self.data)

    def test_stall_and_repeated_timeout_do_not_continue(self):
        for fault, expected, attempts in (("stall", "STALL", 1), ("timeout", "传输超时", 2)):
            with self.subTest(fault=fault):
                boot = self.bus.add(2)
                boot.fail(0x11, 0, fault, fault)
                _, err = self.invoke("flash", self.image, code=1)
                self.assertIn(expected, err)
                self.assertEqual(boot.block_attempts(0), attempts)
                self.assertEqual(boot.block_attempts(1), 0)
                boot.online = False

    def test_result_errors_reported_after_busy_clears(self):
        cases = ((1, 0x10, "擦除失败"), (2, 0x11, "编程失败"), (3, 0x12, "长度不符"),
                 (4, 0x12, "CRC 不符"), (5, 0x12, "签名无效"), (6, 0x21, "配置写入失败"),
                 (7, 0x21, "配置内容非法"), (8, 0x11, "已中止"))
        for error, request, text in cases:
            with self.subTest(error=error):
                boot = self.bus.add(2)
                boot.status_errors[request] = error
                args = ("config", "set", "--label", "new") if request == 0x21 else ("flash", self.image)
                _, err = self.invoke(*args, code=1)
                self.assertIn(f"error={error}", err)
                self.assertIn(text, err)
                self.assertEqual(boot.status_reads[-1], (False, error))
                self.assertNotIn((0x41, 0x30, 0, b""), boot.requests)
                boot.online = False

    def test_initial_busy_is_bounded(self):
        boot = self.bus.add(2)
        boot.busy = 9000
        _, err = self.invoke("flash", self.image, code=1)
        self.assertIn("等待 Boot 空闲超时", err)
        self.assertTrue(all(request[0] == 0xC1 for request in boot.requests))
        self.assertAlmostEqual(self.clock.now, 2.0)

    def test_erase_and_finish_have_operation_specific_deadlines(self):
        boot = self.bus.add(2)
        boot.busy_counts[0x10] = 55  # 1.1 s，超过 38 页的标称最坏擦除时间。
        boot.busy_counts[0x12] = 240  # 4.8 s，验签允许 5 s。
        boot.fail(0x02, 0, "timeout")  # 只读状态请求可重试。
        self.invoke("flash", self.image, "--no-reboot")
        boot.busy_counts[0x12] = 260
        _, err = self.invoke("flash", self.image, code=1)
        self.assertIn("FW_FINISH：等待 Boot 空闲超时", err)
        self.assertNotIn((0x41, 0x30, 0, b""), boot.requests)

    def test_switch_commands_and_app_info(self):
        self.bus.add(1)
        self.assertIn("App 版本 0.2.0", self.invoke("info")[0])
        self.assertIn("已进入 Boot", self.invoke("boot")[0])
        self.assertIn("Boot 版本 1.2.3", self.invoke("info")[0])
        self.assertIn("已进入 App", self.invoke("reboot")[0])

    def test_reenumeration_rejects_other_uid_and_times_out(self):
        app = self.bus.add(1)
        self.bus.add(2, OTHER_UID)
        app.fail(0x10, 0, "timeout")
        _, err = self.invoke("boot", "--serial-number", UID, code=1)
        self.assertIn("枚举为 Boot 超时", err)
        self.assertAlmostEqual(self.clock.now, 10.0)

    def test_device_selection_errors_list_available_serials(self):
        self.assertIn("未找到", self.invoke("info", code=1)[1])
        self.bus.add(1)
        self.bus.add(2, OTHER_UID)
        for args in (("info",), ("--serial-number", "missing", "info")):
            _, err = self.invoke(*args, code=1)
            self.assertIn(f"{UID} (App)", err)
            self.assertIn(f"{OTHER_UID} (Boot)", err)
        self.assertIn("Boot", self.invoke("--serial-number", OTHER_UID, "info")[0])
        self.assertIn("App", self.invoke("info", "--serial-number", UID)[0])

    def test_config_retains_fields_and_verifies_readback(self):
        boot = self.bus.add(2)
        self.assertIn("'original'", self.invoke("config", "show")[0])
        self.invoke("config", "set", "--serial-number", UID, "--hw-revision", "255", "--label", "~" * 24)
        self.assertEqual(boot.config, struct.pack("<B3x20s24s", 255, b"original", b"~" * 24))
        self.invoke("config", "set", "--serial", "X" * 20, "--label", "")
        self.assertEqual(boot.config, struct.pack("<B3x20s24s", 255, b"X" * 20, b""))
        boot.bad_readback = True
        self.assertIn("回读与请求不符", self.invoke("config", "set", "--hw-revision", "0", code=1)[1])

    def test_config_invalid_values_are_rejected_before_usb(self):
        boot = self.bus.add(2)
        cases = ((), ("--hw-revision", "-1"), ("--hw-revision", "256"), ("--serial", "x" * 21),
                 ("--label", "y" * 25), ("--label", "中文"), ("--serial", "a\0b"), ("--label", "a\x7f"))
        for args in cases:
            with self.subTest(args=args):
                self.invoke("config", "set", *args, code=2)
        self.assertEqual(boot.requests, [])
        for data in (b"\0" * 4 + b"a\0b" + b"\0" * 41, b"\0\1" + b"\0" * 46):
            with self.assertRaisesRegex(xcan_fw.ToolError, "非法配置"):
                xcan_fw.decode_config(data)
        self.assertEqual(xcan_fw.decode_config(bytes(48)), (0, "", ""))

    def test_image_preflight_and_max_slot_encoding(self):
        boot = self.bus.add(2)
        checks = ((b"", "总大小"), (self.data[:-1], "截断"), (bytes(773), "魔数"),
                  (self.data[:8] + b"\x01\x02" + self.data[10:], "头长度"),
                  (signed_data(77825), "总大小"))
        for data, text in checks:
            self.image.write_bytes(data)
            self.assertIn(text, self.invoke("flash", self.image, code=1)[1])
        self.assertEqual(boot.requests, [])
        data = signed_data(77824)
        self.image.write_bytes(data)
        self.invoke("flash", self.image, "--no-reboot")
        self.assertIn((0x41, 0x10, 0, struct.pack("<II", 77824, zlib.crc32(data))), boot.requests)
        self.assertIn((0x41, 0x11, 607, data[-128:]), boot.requests)
        self.assertEqual(boot.received, data)


class UsbBackendTests(unittest.TestCase):
    def test_linux_device_permission_error_includes_udev_hint(self):
        bus = object.__new__(xcan_fw.UsbBus)
        bus.backend = None
        raw = SimpleNamespace(idProduct=1)
        bus.find = lambda **_: iter((raw,))
        bus.dispose = lambda _: None

        def denied(_raw):
            raise OSError(errno.EACCES, "denied")

        bus.get_langids = denied
        with patch.object(xcan_fw.sys, "platform", "linux"):
            with self.assertRaisesRegex(xcan_fw.ToolError, "权限不足.*tools/60-xcan.rules"):
                bus.scan((1, 2))

    def windows(self, claim):
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(xcan_fw.sys, "platform", "win32"))
        util = SimpleNamespace(claim_interface=claim)
        stack.enter_context(patch.dict(sys.modules, {"usb": SimpleNamespace(util=util)}))

    def test_windows_claims_control_interface_before_request(self):
        for pid, interface in ((1, 1), (2, 0)):
            with self.subTest(pid=pid):
                calls = []
                self.windows(lambda _raw, number: calls.append(("claim", number)))
                raw = SimpleNamespace(idProduct=pid, ctrl_transfer=lambda *args, **_: calls.append(
                    ("request", args[3])) or len(args[4]))
                xcan_fw.Device(raw, UID, lambda _: None).send(0x10, "test")
                self.assertEqual(calls, [("claim", interface), ("request", interface)])

    def test_other_systems_do_not_claim(self):
        self.windows(lambda *_: self.fail("claimed"))
        with patch.object(xcan_fw.sys, "platform", "linux"):
            self.assertEqual(xcan_fw.claim_control(SimpleNamespace(idProduct=1)), 1)

    def make_bus(self, get_langids):
        bus = object.__new__(xcan_fw.UsbBus)
        bus.backend = None
        bus.find = lambda **_: iter((SimpleNamespace(idProduct=1, iSerialNumber=3),))
        bus.get_langids = get_langids
        bus.get_string = lambda *_: UID
        bus.dispose = lambda _: None
        return bus

    def test_driver_not_ready_is_clear_error_without_deadline(self):
        def unsupported(_raw):
            raise NotImplementedError("Operation not supported")

        with self.assertRaisesRegex(xcan_fw.DriverNotReady, "驱动未就绪.*WinUSB"):
            self.make_bus(unsupported).scan((1, 2))

    def test_mode_switch_waits_for_driver_of_device_and_control_interface(self):
        opens, claims = [], []

        def get_langids(_raw):
            opens.append(1)
            if len(opens) == 1:
                raise NotImplementedError
            return (0x409,)

        def claim(_raw, number):
            claims.append(number)
            if len(claims) == 1:
                raise NotImplementedError
            if len(claims) == 2:
                error = OSError(errno.ENOENT, "Entity not found")
                error.backend_error_code = -5
                raise error

        self.windows(claim)
        boot = SimpleNamespace(pid=2, serial=UID, initial_idle=lambda: None, operate=lambda *_: None)
        with patch.object(xcan_fw, "time", Clock()):
            app = xcan_fw.switch_mode(self.make_bus(get_langids), boot, 1)
        self.assertEqual((app.pid, app.serial), (1, UID))
        self.assertEqual((len(opens), claims), (4, [1, 1, 1]))


class VersionTests(unittest.TestCase):
    def test_version_encoding_limits(self):
        self.assertEqual(xcan_fw.image_version("255.255.65535+4294967295"), "255.255.65535+4294967295")
        for version in ("256.0.0", "0.256.0", "0.0.65536", "0.0.0+4294967296", "0.1", "1.2.3+4junk"):
            with self.subTest(version=version), self.assertRaises(xcan_fw.argparse.ArgumentTypeError):
                xcan_fw.image_version(version)


@unittest.skipUnless(find_spec("imgtool"), "needs imgtool")
@unittest.skipUnless(shutil.which("gcc") and platform.machine() == "x86_64", "needs gcc on x86-64")
class SigningTests(unittest.TestCase):
    def test_cli_signed_images_pass_real_boot_verifier(self):
        directory = tempfile.TemporaryDirectory()
        with directory as work_name:
            work = Path(work_name)
            verifier = test_image_verify.ImageVerifyTest.build.__func__(SimpleNamespace(directory=directory), "dev")
            unsigned = work / "app.bin"
            output = work / "app.signed.bin"
            fixture = (test_image_verify.FIXTURES / "image_ok.bin").read_bytes()
            size, = struct.unpack_from("<I", fixture, 12)
            unsigned.write_bytes(fixture[0x200:0x200 + size])
            custom_key = work / "key.pem"
            shutil.copyfile(xcan_fw.DEV_KEY, custom_key)
            for options, version in (([], xcan_fw.default_version() + "+0"),
                                      (["--key", str(custom_key), "--version", "255.255.65535+4294967295"],
                                       "255.255.65535+4294967295")):
                with self.subTest(version=version):
                    signed = subprocess.run(
                        [sys.executable, str(xcan_fw.ROOT / "tools/xcan_fw.py"), "sign", str(unsigned),
                         "-o", str(output), *options], capture_output=True, text=True, timeout=10,
                    )
                    self.assertEqual(signed.returncode, 0, signed.stderr)
                    self.assertEqual("开发密钥，不得出货" in signed.stderr, not options)
                    xcan_fw.read_signed_image(output)
                    checked = subprocess.run([str(verifier), str(output)], check=True, capture_output=True,
                                             text=True, timeout=10)
                    self.assertEqual(checked.stdout.strip(), f"accepted {version} dev")


if __name__ == "__main__":
    unittest.main()
