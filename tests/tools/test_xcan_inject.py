"""用协议级假设备测试错误注入命令行工具（不依赖 pyusb 或真实硬件）。"""

from contextlib import ExitStack, redirect_stderr, redirect_stdout
import errno
import io
import struct
import unittest
from unittest.mock import patch

from tools import xcan_fw, xcan_inject


UID = "89ABCDEF0123456700000001"
OTHER_UID = "89ABCDEF0123456700000002"


class Clock:
    def __init__(self):
        self.now = 0.0

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class FakeInjectDevice:
    def __init__(self, pid=1, serial=UID, capabilities=0x07):
        self.idProduct = pid
        self.serial = serial
        self.capabilities = capabilities
        self.online = True
        self.can_started = True
        self.state = xcan_inject.STATE_LOCKED
        self.lock_reason = 0
        self.remaining = 0
        self.unlock_remaining_ms = 0
        self.injected = 0
        self.missed = 0
        self.last_ns = 0
        self.min_ns = 0
        self.max_ns = 0
        self.requests = []
        self.faults = {}
        self.status_script = []

    def fail(self, request, *faults):
        self.faults[request] = list(faults)

    def info(self):
        uid = struct.pack("<III", *(int(self.serial[i:i + 8], 16) for i in range(0, 24, 8)))
        if self.idProduct == xcan_fw.APP_PID:
            return struct.pack("<HH4BI12s", 1, 0, 0, 3, 0, 1, self.capabilities, uid)
        return struct.pack("<H4BHI2BHIB7x12s", 1, 1, 0, 0, 7, 128, 77824, 0, 3, 0, 0, 0, uid)

    def status_bytes(self):
        if self.status_script:
            step = self.status_script.pop(0)
            if isinstance(step, str):
                self._raise_fault(step)
            (
                self.state,
                self.lock_reason,
                self.remaining,
                self.unlock_remaining_ms,
                self.injected,
                self.missed,
                self.last_ns,
                self.min_ns,
                self.max_ns,
            ) = step
        return struct.pack(
            "<BBHIIIIIII",
            self.state,
            self.lock_reason,
            self.remaining,
            self.unlock_remaining_ms,
            self.injected,
            self.missed,
            self.last_ns,
            self.min_ns,
            self.max_ns,
            0,
        )

    def _raise_fault(self, fault):
        if fault == "stall":
            raise OSError(errno.EPIPE, "stalled")
        if fault == "timeout":
            raise OSError(errno.ETIMEDOUT, "timed out")
        if fault == "disconnect":
            self.online = False
            raise OSError(errno.ENODEV, "disconnected")
        if fault == "interrupt":
            raise KeyboardInterrupt

    def ctrl_transfer(self, bm, request, value, index, payload, *, timeout):
        if not self.online:
            raise OSError(errno.ENODEV, "disconnected")
        assert index == (1 if self.idProduct == xcan_fw.APP_PID else 0)
        assert 0 < timeout <= 1000
        self.requests.append((bm, request, value, bytes(payload) if isinstance(payload, (bytes, bytearray)) else payload))
        faults = self.faults.get(request, [])
        if faults:
            self._raise_fault(faults.pop(0))

        if bm == 0xC1:
            assert value == 0
            if request == xcan_fw.GET_INFO:
                return self.info()[:payload]
            if request == xcan_inject.INJECT_STATUS and self.idProduct == xcan_fw.APP_PID:
                return self.status_bytes()[:payload]
            raise OSError(errno.EPIPE, "unsupported IN")

        assert bm == 0x41
        if self.idProduct != xcan_fw.APP_PID:
            raise OSError(errno.EPIPE, "boot mode")
        if request == xcan_inject.INJECT_UNLOCK:
            if not self.can_started or not (1 <= value <= 60) or payload != b"UNLK":
                raise OSError(errno.EPIPE, "unlock rejected")
            if self.state == xcan_inject.STATE_LOCKED:
                self.state = xcan_inject.STATE_UNLOCKED
            self.unlock_remaining_ms = value * 1000
            return len(payload)
        if request == xcan_inject.INJECT_START:
            if (
                not self.can_started
                or self.state != xcan_inject.STATE_UNLOCKED
                or value != 0
                or len(payload) != 16
            ):
                raise OSError(errno.EPIPE, "start rejected")
            mode, res0, count, width_ns, delay_ns, res1 = struct.unpack("<BBHIII", payload)
            if (
                res0 != 0
                or res1 != 0
                or mode not in (0, 1)
                or not (1 <= count <= 256)
                or not (100 <= width_ns <= 500_000)
                or delay_ns > 10_000_000
                or (mode == 0 and (count != 1 or delay_ns != 0))
            ):
                raise OSError(errno.EPIPE, "invalid start payload")
            self.state = xcan_inject.STATE_RUNNING
            self.remaining = count
            self.injected = 0
            self.missed = 0
            self.last_ns = self.min_ns = self.max_ns = 0
            if not self.status_script:
                measured = width_ns + 28
                self.status_script = [
                    (xcan_inject.STATE_RUNNING, 0, count, self.unlock_remaining_ms, 0, 0, 0, 0, 0),
                    (xcan_inject.STATE_UNLOCKED, 0, 0, max(0, self.unlock_remaining_ms - 50), count, 0, measured, measured, measured),
                ]
            return len(payload)
        if request == xcan_inject.INJECT_LOCK:
            if value != 0 or payload != b"":
                raise OSError(errno.EPIPE, "lock invalid")
            self.state = xcan_inject.STATE_LOCKED
            self.lock_reason = 1
            self.remaining = 0
            self.unlock_remaining_ms = 0
            return 0
        raise OSError(errno.EPIPE, "unknown OUT")


class FakeBus:
    def __init__(self):
        self.devices = []

    def add(self, pid=1, serial=UID, capabilities=0x07):
        device = FakeInjectDevice(pid, serial, capabilities)
        self.devices.append(device)
        return device

    def scan(self, pids, deadline=None):
        return [
            xcan_fw.Device(d, d.serial, lambda _: None)
            for d in self.devices
            if d.online and d.idProduct in pids
        ]


class DurationParsingTests(unittest.TestCase):
    def test_units_and_decimal_conversion(self):
        self.assertEqual(xcan_inject.parse_duration_ns("100ns", "脉宽", 100, 500_000), 100)
        self.assertEqual(xcan_inject.parse_duration_ns("500ns", "脉宽", 100, 500_000), 500)
        self.assertEqual(xcan_inject.parse_duration_ns("2us", "脉宽", 100, 500_000), 2_000)
        self.assertEqual(xcan_inject.parse_duration_ns("2.5us", "脉宽", 100, 500_000), 2_500)
        self.assertEqual(xcan_inject.parse_duration_ns("0.1ms", "脉宽", 100, 500_000), 100_000)
        self.assertEqual(xcan_inject.parse_duration_ns("0.5ms", "脉宽", 100, 500_000), 500_000)
        self.assertEqual(xcan_inject.parse_duration_ns("0ns", "延迟", 0, 10_000_000), 0)
        self.assertEqual(xcan_inject.parse_duration_ns("10ms", "延迟", 0, 10_000_000), 10_000_000)
        self.assertEqual(xcan_inject.parse_duration_ns("3bit", "延迟", 0, 10_000_000, bitrate=500_000), 6_000)
        self.assertEqual(xcan_inject.parse_duration_ns("10.2bit", "延迟", 0, 10_000_000, bitrate=1_000_000), 10_200)
        # 1 bit at 300_000 bit/s = 3333.333... ns -> rounds to 3333 ns
        self.assertEqual(xcan_inject.parse_duration_ns("1bit", "脉宽", 100, 500_000, bitrate=300_000), 3_333)

    def test_invalid_durations_and_ranges_rejected(self):
        cases = (
            ("99ns", 100, 500_000, None, "超出协议允许范围"),
            ("500001ns", 100, 500_000, None, "超出协议允许范围"),
            ("10.001ms", 0, 10_000_000, None, "超出协议允许范围"),
            ("3bit", 0, 10_000_000, None, "--bitrate"),
            ("0.5ns", 0, 10_000_000, None, "整数纳秒"),
            ("100", 100, 500_000, None, "格式错误"),
            ("-5us", 100, 500_000, None, "格式错误"),
        )
        for text, low, high, bitrate, expected in cases:
            with self.subTest(text=text):
                with self.assertRaisesRegex(xcan_fw.ToolError, expected):
                    xcan_inject.parse_duration_ns(text, "参数", low, high, bitrate=bitrate)


class InjectCliTests(unittest.TestCase):
    def setUp(self):
        self.bus = FakeBus()
        self.clock = Clock()
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(xcan_fw, "UsbBus", return_value=self.bus))
        stack.enter_context(patch.object(xcan_fw, "time", self.clock))
        stack.enter_context(patch.object(xcan_inject, "time", self.clock))

    def invoke(self, *args, code=0):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            try:
                result = xcan_inject.main([str(arg) for arg in args])
            except SystemExit as error:
                result = error.code
        self.assertEqual(result, code, err.getvalue())
        return out.getvalue(), err.getvalue()

    def test_status_and_lock_commands(self):
        dev = self.bus.add()
        dev.state = xcan_inject.STATE_UNLOCKED
        dev.lock_reason = 1
        dev.unlock_remaining_ms = 4200
        dev.injected = 5
        dev.remaining = 0
        dev.missed = 1
        dev.last_ns = 2028
        dev.min_ns = 2010
        dev.max_ns = 2050
        out, _ = self.invoke("status")
        self.assertIn("已解锁", out)
        self.assertIn("4200 ms", out)
        self.assertIn("已注入 5", out)
        self.assertIn("错过 1", out)
        self.assertIn("2028 ns", out)
        self.assertIn("2010 ns", out)
        self.assertIn("2050 ns", out)

        out, _ = self.invoke("lock")
        self.assertIn("已停止注入任务并上锁", out)
        self.assertIn((0x41, xcan_inject.INJECT_LOCK, 0, b""), dev.requests)

    def test_pulse_payload_warning_and_lock(self):
        decoy = self.bus.add(serial=OTHER_UID)
        dev = self.bus.add(serial=UID)
        out, err = self.invoke("--serial-number", UID.lower(), "pulse", "--width", "2.5us", "--unlock", "15")
        self.assertEqual(decoy.requests, [])
        self.assertIn("只能用于测试总线", err)
        self.assertIn("2528 ns", out)
        self.assertIn((0x41, xcan_inject.INJECT_UNLOCK, 15, b"UNLK"), dev.requests)
        expected_start = struct.pack("<BBHIII", 0, 0, 1, 2500, 0, 0)
        self.assertIn((0x41, xcan_inject.INJECT_START, 0, expected_start), dev.requests)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_frame_payload_with_bits_and_max_count(self):
        dev = self.bus.add()
        out, err = self.invoke(
            "frame", "--width", "0.5ms", "--delay", "10.2bit", "--bitrate", "1000000", "--count", "256"
        )
        self.assertIn("只能用于测试总线", err)
        self.assertIn("已注入 256", out)
        expected_start = struct.pack("<BBHIII", 1, 0, 256, 500_000, 10_200, 0)
        self.assertIn((0x41, xcan_inject.INJECT_START, 0, expected_start), dev.requests)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_preflight_validation_does_not_touch_usb(self):
        dev = self.bus.add()
        for args, code in (
            (("pulse", "--width", "99ns"), 1),
            (("pulse", "--width", "501us"), 1),
            (("frame", "--width", "1us", "--delay", "11ms"), 1),
            (("frame", "--width", "1us", "--delay", "2bit"), 1),
            (("frame", "--width", "1us", "--delay", "0ns", "--count", "0"), 2),
            (("frame", "--width", "1us", "--delay", "0ns", "--count", "257"), 2),
            (("pulse", "--width", "1us", "--unlock", "0"), 2),
            (("pulse", "--width", "1us", "--unlock", "61"), 2),
        ):
            with self.subTest(args=args):
                self.invoke(*args, code=code)
        self.assertEqual(dev.requests, [])

    def test_boot_mode_and_unsupported_capability_hints(self):
        boot = self.bus.add(pid=xcan_fw.BOOT_PID)
        _, err = self.invoke("status", code=1)
        self.assertIn("Boot 模式", err)
        self.assertIn("xcan_fw.py reboot", err)
        boot.online = False

        self.bus.add(pid=xcan_fw.APP_PID, capabilities=0x05)
        _, err = self.invoke("status", code=1)
        self.assertIn("capabilities.bit1", err)

    def test_stall_hints_when_can_not_started(self):
        dev = self.bus.add()
        dev.can_started = False
        _, err = self.invoke("pulse", "--width", "1us", code=1)
        self.assertIn("STALL", err)
        self.assertIn("ip link set can0 up", err)
        # Unlock failed -> should not have sent INJECT_START or INJECT_LOCK
        self.assertNotIn(xcan_inject.INJECT_START, [r[1] for r in dev.requests])

    def test_start_stall_still_sends_lock(self):
        dev = self.bus.add()
        dev.fail(xcan_inject.INJECT_START, "stall")
        _, err = self.invoke("pulse", "--width", "1us", code=1)
        self.assertIn("INJECT_START", err)
        self.assertIn("ip link set can0 up", err)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_ctrl_c_still_sends_lock(self):
        dev = self.bus.add()
        dev.status_script = ["interrupt"]
        _, err = self.invoke("pulse", "--width", "1us", code=1)
        self.assertIn("操作已取消", err)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_lock_failure_explicitly_warns_about_auto_lock(self):
        dev = self.bus.add()
        dev.fail(xcan_inject.INJECT_LOCK, "disconnect")
        _, err = self.invoke("pulse", "--width", "1us", "--unlock", "12", code=1)
        self.assertIn("发送 INJECT_LOCK 失败", err)
        self.assertIn("解锁超时（最多 12 秒）后自动上锁", err)

    def test_device_timeout_lock_with_remaining_returns_nonzero(self):
        dev = self.bus.add()
        dev.status_script = [
            (xcan_inject.STATE_RUNNING, 0, 5, 500, 3, 1, 2028, 2020, 2035),
            (xcan_inject.STATE_LOCKED, 2, 5, 0, 3, 1, 2028, 2020, 2035),
        ]
        out, err = self.invoke("frame", "--width", "2us", "--delay", "10us", "--count", "8", code=1)
        self.assertIn("已注入 3", out)
        self.assertIn("解锁超时自动上锁", err)
        self.assertIn("已注入 3 次", err)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_wait_never_exceeds_unlock_time(self):
        dev = self.bus.add()
        # Device stays RUNNING forever
        dev.status_script = [
            (xcan_inject.STATE_RUNNING, 0, 4, 1000, 2, 0, 2028, 2028, 2028)
            for _ in range(300)
        ]
        _, err = self.invoke("frame", "--width", "2us", "--delay", "10us", "--count", "6", "--unlock", "3", code=1)
        self.assertAlmostEqual(self.clock.now, 3.0)
        self.assertIn("等待注入完成超时", err)
        self.assertIn("已注入 2 次", err)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_readonly_status_timeout_retries_within_deadline(self):
        dev = self.bus.add()
        dev.status_script = [
            "timeout",
            (xcan_inject.STATE_UNLOCKED, 0, 0, 9000, 1, 0, 1028, 1028, 1028),
        ]
        out, _ = self.invoke("--unlock", "12", "pulse", "--width", "1us")
        self.assertIn("1028 ns", out)
        self.assertIn((0x41, xcan_inject.INJECT_UNLOCK, 12, b"UNLK"), dev.requests)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))

    def test_driver_reject_start_returns_nonzero_and_locks(self):
        dev = self.bus.add()
        dev.status_script = [
            (xcan_inject.STATE_LOCKED, 4, 0, 0, 0, 0, 0, 0, 0),
        ]
        _, err = self.invoke("pulse", "--width", "1us", code=1)
        self.assertIn("驱动拒绝启动", err)
        self.assertEqual(dev.requests[-1], (0x41, xcan_inject.INJECT_LOCK, 0, b""))


if __name__ == "__main__":
    unittest.main()
