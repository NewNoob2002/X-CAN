from contextlib import redirect_stdout
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools import jlink


SUCCESSFUL_FLASH_OUTPUT = """J-Link Commander will now exit on Error
J-Link Command File read successfully.
Processing script file...
J-Link>ExitOnError 1
J-Link Commander will now exit on Error
J-Link>connect
J-Link connection not established yet but required for command.
Connecting to J-Link ...O.K.
...
J-Link>LoadFile image.bin 0x08000000 noreset
'loadfile': Skipping reset & halt of MCU before download.
Downloading file [image.bin]...
Verifying flash   [100%] Done.
J-Link: Flash download: Bank 0 @ 0x08000000: 1 range affected (8192 bytes)
O.K.
J-Link>SaveBin readback.bin 0x08000000 0x19F0
Reading 6640 bytes from addr 0x08000000 into file...O.K.
Script processing completed.
"""


def elf_listing(address, size, segment_address=None, segment_size=None):
    if segment_address is None:
        segment_address = address
    if segment_size is None:
        segment_size = size
    return (
        "input.elf: file format elf32-littlearm\n"
        f"    LOAD off 0x00001000 vaddr 0x20000000 paddr 0x{segment_address:08x} align 2**12\n"
        f"         filesz 0x{segment_size:08x} memsz 0x{segment_size:08x} flags rw-\n"
        "    LOAD off 0x00002000 vaddr 0x20007c00 paddr 0x20007c00 align 2**12\n"
        "         filesz 0x00000000 memsz 0x00000400 flags rw-\n"
        f"  0 .data {size:08x} 20000000 {address:08x} 00001000 2**3 CONTENTS, ALLOC, LOAD, DATA\n"
        "  1 .stack 00000400 20007c00 20007c00 00002000 2**0 ALLOC\n"
    )


class ImageRangeTests(unittest.TestCase):
    def test_accepts_flash_lma_with_ram_vma_including_last_allowed_byte(self):
        self.assertEqual(jlink.image_range(elf_listing(0x08000000, 8)), (0x08000000, 8))
        self.assertEqual(jlink.image_range(elf_listing(0x0801F7F8, 8)), (0x0801F7F8, 8))

    def test_rejects_out_of_range_sections_and_segments(self):
        for args in ((0x07FFFFFC, 8), (0x0801F7F8, 9), (0x0801F800, 8), (0x1FFF7800, 8),
                     (0x0801F800, 8, 0x08000000, 8), (0x08000000, 8, 0x0801F800, 8)):
            with self.subTest(args=args), self.assertRaisesRegex(ValueError, "outside programmable Flash"):
                jlink.image_range(elf_listing(*args))

    def test_rejects_empty_segment_or_section(self):
        for kwargs in ({}, {"segment_size": 8}):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(ValueError, "no .*load"):
                jlink.image_range(elf_listing(0x08000000, 0, **kwargs))


class CommanderTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = Path(directory.name)
        self.trace = self.work / "commander.log"
        probe = self.work / "JLinkExe"
        probe.write_text(f"#!{sys.executable}\n" + f"""
import os
from pathlib import Path
import sys
import time

script = Path(sys.argv[sys.argv.index('-CommandFile') + 1]).read_text()
with open(os.environ['FAKE_JLINK_TRACE'], 'a') as trace:
    trace.write(script)
mode = os.environ['FAKE_JLINK_MODE']
if mode == 'zero_with_error':
    print('Failed to connect to target.')
    sys.exit(0)
if mode == 'nonzero':
    sys.exit(2)
if mode == 'timeout':
    time.sleep(10)
if 'SaveBin readback.bin' in script:
    print({SUCCESSFUL_FLASH_OUTPUT!r}, end='')
    data = Path('image.bin').read_bytes()
    if mode == 'mismatch':
        data = data[:-1] + bytes([data[-1] ^ 1])
    Path('readback.bin').write_bytes(data)
    if mode == 'banner_with_error':
        print('Error: Flash read failed.')
    if mode == 'banner_with_inline_error':
        print('J-Link Commander will now exit on Error: Flash read failed.')
if 'SaveBin backup.bin' in script:
    Path('backup.bin').write_bytes(b'\\xff' * (128 * 1024))
""", encoding="utf-8")
        probe.chmod(0o700)
        env = patch.dict(os.environ, {"PATH": f"{self.work}{os.pathsep}{os.environ.get('PATH', '')}",
                                      "FAKE_JLINK_TRACE": str(self.trace), "FAKE_JLINK_MODE": "ok"})
        env.start()
        self.addCleanup(env.stop)

    def prepare_image(self):
        image = b"X-CAN"
        (self.work / "image.bin").write_bytes(image)
        return patch.object(jlink, "convert_image", return_value=(0x0800C200, len(image)))

    def test_dry_run_prints_both_workflows_without_starting_probe(self):
        output = io.StringIO()
        path = self.work / "backup-output.bin"
        with redirect_stdout(output), self.prepare_image():
            jlink.backup(path, self.work, "12345", True)
            jlink.flash(Path("app.elf"), self.work, "12345", True)
        commands = output.getvalue()
        self.assertIn("-Device STM32G431RB -If SWD", commands)
        self.assertIn("-NoGui 1 -ExitOnError 1", commands)
        self.assertIn("-USB 12345", commands)
        self.assertIn("connect\nSaveBin backup.bin 0x08000000 0x20000\nexit", commands)
        self.assertIn("halt\nLoadFile image.bin 0x0800C200 noreset\nSaveBin readback.bin 0x0800C200 0x5\nexit", commands)
        self.assertIn("connect\nr\ng\nexit", commands)
        self.assertFalse(self.trace.exists())
        self.assertFalse(path.exists())

    def test_reports_zero_status_with_failure_output_and_nonzero_status(self):
        for mode, message in (("zero_with_error", "Failed to connect"), ("nonzero", r"exit 2")):
            with self.subTest(mode=mode), patch.dict(os.environ, {"FAKE_JLINK_MODE": mode}):
                with self.assertRaisesRegex(ValueError, message):
                    jlink.commander(self.work, ("halt",), None, False)

    def test_times_out_commander(self):
        with patch.dict(os.environ, {"FAKE_JLINK_MODE": "timeout"}), patch.object(jlink, "COMMANDER_TIMEOUT_S", 0.1):
            with self.assertRaises(subprocess.TimeoutExpired):
                jlink.commander(self.work, ("halt",), None, False)

    def test_readback_mismatch_prevents_reset_and_run(self):
        with self.prepare_image(), patch.dict(os.environ, {"FAKE_JLINK_MODE": "mismatch"}):
            with self.assertRaisesRegex(ValueError, "readback differs"):
                jlink.flash(Path("app.elf"), self.work, None, False)
        self.assertNotIn("\nr\ng\n", self.trace.read_text())

    def test_matching_readback_allows_reset_and_run_with_real_banner(self):
        with self.prepare_image(), redirect_stdout(io.StringIO()):
            jlink.flash(Path("app.elf"), self.work, None, False)
        calls = self.trace.read_text()
        self.assertIn("SaveBin readback.bin 0x0800C200 0x5\nexit\nExitOnError 1\nconnect\nr\ng\nexit", calls)

    def test_real_error_with_banner_prevents_reset_and_run(self):
        for mode in ("banner_with_error", "banner_with_inline_error"):
            with self.subTest(mode=mode), self.prepare_image(), patch.dict(os.environ, {"FAKE_JLINK_MODE": mode}):
                with self.assertRaisesRegex(ValueError, r"Flash read failed\."):
                    jlink.flash(Path("app.elf"), self.work, None, False)
        self.assertNotIn("\nr\ng\n", self.trace.read_text())

    def test_backup_preserves_existing_file(self):
        path = self.work / "out.bin"
        path.write_bytes(b"previous backup")
        with self.assertRaises(FileExistsError):
            jlink.backup(path, self.work, None, False)
        self.assertEqual(path.read_bytes(), b"previous backup")
        self.assertFalse(self.trace.exists())

    def test_backup_copies_all_flash_bytes(self):
        path = self.work / "out.bin"
        with redirect_stdout(io.StringIO()):
            jlink.backup(path, self.work, None, False)
        self.assertEqual(path.read_bytes(), b"\xff" * (128 * 1024))


if __name__ == "__main__":
    unittest.main()
