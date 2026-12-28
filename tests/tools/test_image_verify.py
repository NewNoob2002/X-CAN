"""用真实的 Boot 验签代码检查合法、篡改和截断的镜像。

fixtures 由 imgtool 2.5.2 生成：
imgtool sign -k tools/keys/xcan-dev-p256.pem --align 8 --header-size 0x200 --pad-header \
    --slot-size 0x13000 -v 1.2.3+4 <bin> <out>
image_wrong_key 使用已丢弃的另一把密钥；image_wrong_entry / image_wrong_stack 签名正确但向量无效。
"""

from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).resolve().parent / "fixtures"
MCUBOOT = ROOT / "middleware/mcuboot"
HEADER = 0x200
APP_CAPACITY = 0x13000


@unittest.skipUnless(shutil.which("gcc") and platform.machine() == "x86_64", "needs gcc on x86-64")
class ImageVerifyTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.directory.cleanup)
        cls.programs = {key: cls.build(key) for key in ("dev", "release")}
        cls.image = (FIXTURES / "image_ok.bin").read_bytes()

    @classmethod
    def build(cls, key):
        program = Path(cls.directory.name) / key
        sources = [
            ROOT / "tests/tools/image_verify_host.c",
            ROOT / "driver/bus/image_verify.c",
            ROOT / f"driver/bus/image_key_{key}.c",
            *sorted(MCUBOOT.rglob("*.c")),
        ]
        includes = [
            ROOT / "interface",
            ROOT / "platform/stm32g431/config/mcuboot",
            MCUBOOT / "boot/bootutil/include",
            MCUBOOT / "boot/bootutil/src",
            MCUBOOT / "ext/mbedtls-asn1/include",
            MCUBOOT / "ext/tinycrypt/lib/include",
        ]
        subprocess.run(
            ["gcc", "-std=c11", "-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"]
            # fault_injection_hardening.c 的死循环用 Arm 的 b 指令，在 x86 上映射为 jmp。
            + ["-include", str(ROOT / "tests/tools/arm_branch_shim.h"), "-fno-toplevel-reorder"]
            + ["-ffunction-sections", "-Wl,--gc-sections"]
            + [f"-I{path}" for path in includes]
            + [str(path) for path in sources]
            + ["-o", str(program)],
            check=True,
        )
        return program

    def verify(self, data, key="dev", ecc_offset=None):
        path = Path(self.directory.name) / "image.bin"
        path.write_bytes(data)
        command = [str(self.programs[key]), str(path)]
        if ecc_offset is not None:
            command.append(str(ecc_offset))
        return subprocess.run(command, check=True, capture_output=True, text=True, timeout=20).stdout.strip()

    def test_accepts_signed_image(self):
        self.assertEqual(self.verify(self.image), "accepted 1.2.3+4 dev")
        protected = (FIXTURES / "image_prot_tlv.bin").read_bytes()
        self.assertEqual(self.verify(protected), "accepted 1.2.3+4 dev")

    def test_release_boot_rejects_development_signature(self):
        self.assertEqual(self.verify(self.image, key="release"), "rejected")

    def test_rejects_invalid_fixtures(self):
        for name in ("image_wrong_key", "image_wrong_entry", "image_wrong_stack"):
            with self.subTest(name=name):
                self.assertEqual(self.verify((FIXTURES / f"{name}.bin").read_bytes()), "rejected")

    def test_rejects_erased_and_garbage(self):
        for data in (b"", bytes(APP_CAPACITY), b"\xa5" * APP_CAPACITY):
            self.assertEqual(self.verify(data), "rejected")

    def test_rejects_any_changed_byte(self):
        # 镜像头有效部分和 TLV 逐字节，其余抽样。
        tlv_start = HEADER + 118 * 4 + 256
        offsets = {*range(32), *range(32, tlv_start, 37), *range(tlv_start, len(self.image))}
        for offset in sorted(offsets):
            changed = bytearray(self.image)
            changed[offset] ^= 0x01
            with self.subTest(offset=offset):
                self.assertEqual(self.verify(changed), "rejected")

    def test_rejects_truncation(self):
        for length in {*range(0, len(self.image), 61), len(self.image) - 1}:
            with self.subTest(length=length):
                self.assertEqual(self.verify(self.image[:length]), "rejected")

    def test_rejects_extreme_header_sizes(self):
        for offset in (8, 10, 12, 16):
            for value in (0, 0xFF, 0x7FFFFFFF, 0xFFFFFFFF):
                width = 2 if offset in (8, 10) else 4
                changed = bytearray(self.image)
                changed[offset : offset + width] = (value & (2 ** (8 * width) - 1)).to_bytes(width, "little")
                if changed == self.image:
                    continue
                with self.subTest(offset=offset, value=value):
                    self.assertEqual(self.verify(changed), "rejected")

    def test_flash_read_error_rejects(self):
        for offset in (0, HEADER, HEADER + 300, len(self.image) - 1):
            with self.subTest(offset=offset):
                self.assertEqual(self.verify(self.image, ecc_offset=offset), "rejected")


if __name__ == "__main__":
    unittest.main()
