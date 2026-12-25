"""Unit tests for tools/arch_lint.py using temporary directory trees."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
ARCH_LINT = REPO_ROOT / "tools" / "arch_lint.py"


def write_files(root: Path, files: dict[str, str]) -> None:
    for rel_path, content in files.items():
        full_path = root / rel_path
        full_path.parent.mkdir(parents=True, exist_ok=True)
        full_path.write_text(content, encoding="utf-8")


def run_lint(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(ARCH_LINT), "--root", str(root)],
        capture_output=True,
        text=True,
        check=False,
    )


def make_valid_tree(root: Path) -> None:
    """Create a complete minimal tree exercising every valid dependency edge."""
    write_files(
        root,
        {
            # Vendor resolution targets (not linted themselves)
            "platform/stm32g431/cmsis/Include/stm32g4xx.h": "/* cmsis */\n",
            "platform/stm32g431/ll/Inc/stm32g4xx_ll_fdcan.h": "/* ll */\n",
            "middleware/freertos/include/FreeRTOS.h": '#include "FreeRTOSConfig.h"\n',
            "middleware/freertos/include/task.h": '#include "FreeRTOS.h"\n',
            "middleware/cherryusb/core/usbd_core.h": '#include "usb_config.h"\n',
            # Platform own files
            "platform/stm32g431/config/FreeRTOSConfig.h": (
                "#include <stdint.h>\n"
                '#include "stm32g4xx.h"\n'
            ),
            "platform/stm32g431/config/usb_config.h": "#include <stdint.h>\n",
            "platform/stm32g431/startup/startup_stm32g431xx.S": "/* asm */\n",
            # Lib
            "lib/byte_order.h": "#include <stdint.h>\n",
            "lib/byte_order.c": '#include "byte_order.h"\n#include <stddef.h>\n',
            # Interface
            "interface/can_if.h": '#include <stdint.h>\n#include "lib/byte_order.h"\n',
            "interface/osal_if.h": "#include <stdint.h>\n",
            # Module (two features, each includes only itself + interface + lib)
            "module/can_stream/can_stream.h": '#include "interface/can_if.h"\n',
            "module/can_stream/can_stream.c": (
                '#include "can_stream.h"\n'
                '#include "lib/byte_order.h"\n'
                "#include <stddef.h>\n"
            ),
            "module/can_diag/can_diag.h": '#include "interface/can_if.h"\n',
            "module/can_diag/can_diag.c": '#include "can_diag.h"\n',
            # Driver/bus
            "driver/bus/fdcan.h": '#include "interface/can_if.h"\n',
            "driver/bus/fdcan.c": (
                '#include "fdcan.h"\n'
                '#include "stm32g4xx_ll_fdcan.h"\n'
                '#include "lib/byte_order.h"\n'
            ),
            "driver/bus/usb_cherry.c": (
                '#include "usbd_core.h"\n'
                '#include "usb_config.h"\n'
            ),
            # BSP
            "bsp/board.h": '#include "interface/can_if.h"\n',
            "bsp/board.c": (
                '#include "board.h"\n'
                '#include "stm32g4xx.h"\n'
            ),
            # OSAL
            "osal/osal_freertos.h": '#include "interface/osal_if.h"\n',
            "osal/osal_freertos.c": (
                '#include "osal_freertos.h"\n'
                '#include "FreeRTOS.h"\n'
                '#include "task.h"\n'
            ),
            # App (composition roots: fw and boot)
            "app/fw/main.c": (
                '#include "module/can_stream/can_stream.h"\n'
                '#include "driver/bus/fdcan.h"\n'
                '#include "bsp/board.h"\n'
                '#include "osal/osal_freertos.h"\n'
                '#include "lib/byte_order.h"\n'
            ),
            "app/boot/main.c": '#include "bsp/board.h"\n',
            # Excluded directories should not fail even with arbitrary includes
            "tests/unit/test_sample.c": '#include "unity.h"\n',
            "tools/helper.c": '#include <unistd.h>\n',
            "host/cli.c": '#include <unistd.h>\n',
            "build/generated.c": '#include "anything.h"\n',
        },
    )


class ArchLintTests(unittest.TestCase):
    def test_valid_tree_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            res = run_lint(root)
            self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)
            self.assertIn("checked 20 file(s), 0 violation(s)", res.stdout)

    def test_module_to_driver_relative_and_bare_fails(self) -> None:
        for inc in ('"../driver/bus/fdcan.h"', '"fdcan.h"'):
            with self.subTest(include=inc):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    make_valid_tree(root)
                    write_files(
                        root,
                        {
                            "module/can_stream/can_stream.c": (
                                '#include "can_stream.h"\n'
                                f"#include {inc}\n"
                            )
                        },
                    )
                    res = run_lint(root)
                    self.assertEqual(res.returncode, 1)
                    self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)
                    self.assertIn("driver/bus", res.stdout)

    def test_module_to_other_module_feature_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "module/can_stream/can_stream.c": (
                        '#include "can_stream.h"\n'
                        '#include "module/can_diag/can_diag.h"\n'
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)
            self.assertIn("can_diag", res.stdout)

    def test_module_to_ll_fails(self) -> None:
        for inc in ('"stm32g4xx_ll_fdcan.h"', "<stm32g4xx_ll_gpio.h>"):
            with self.subTest(include=inc):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    make_valid_tree(root)
                    write_files(
                        root,
                        {
                            "module/can_stream/can_stream.c": (
                                '#include "can_stream.h"\n'
                                f"#include {inc}\n"
                            )
                        },
                    )
                    res = run_lint(root)
                    self.assertEqual(res.returncode, 1)
                    self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)

    def test_module_to_freertos_fails(self) -> None:
        for inc in ('"FreeRTOS.h"', "<task.h>", '"semphr.h"'):
            with self.subTest(include=inc):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    make_valid_tree(root)
                    write_files(
                        root,
                        {
                            "module/can_stream/can_stream.c": (
                                '#include "can_stream.h"\n'
                                f"#include {inc}\n"
                            )
                        },
                    )
                    res = run_lint(root)
                    self.assertEqual(res.returncode, 1)
                    self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)

    def test_app_to_ll_and_freertos_fails(self) -> None:
        for inc in ('"stm32g4xx_ll_fdcan.h"', '"FreeRTOS.h"', '"FreeRTOSConfig.h"'):
            with self.subTest(include=inc):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    make_valid_tree(root)
                    write_files(root, {"app/fw/main.c": f"#include {inc}\n"})
                    res = run_lint(root)
                    self.assertEqual(res.returncode, 1)
                    self.assertIn("app/fw/main.c:1:", res.stdout)

    def test_interface_to_module_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {"interface/can_if.h": '#include "module/can_stream/can_stream.h"\n'},
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("interface/can_if.h:1:", res.stdout)

    def test_lib_to_module_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {"lib/byte_order.c": '#include "module/can_stream/can_stream.h"\n'},
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("lib/byte_order.c:1:", res.stdout)

    def test_driver_to_module_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {"driver/bus/fdcan.c": '#include "module/can_stream/can_stream.h"\n'},
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("driver/bus/fdcan.c:1:", res.stdout)

    def test_bsp_to_driver_bus_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "bsp/board.c": (
                        '#include "board.h"\n'
                        '#include "driver/bus/fdcan.h"\n'
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("bsp/board.c:2:", res.stdout)
            self.assertIn("driver/bus", res.stdout)

    def test_driver_bus_to_bsp_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "driver/bus/fdcan.c": (
                        '#include "fdcan.h"\n'
                        '#include "bsp/board.h"\n'
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("driver/bus/fdcan.c:2:", res.stdout)
            self.assertIn("bsp", res.stdout)

    def test_non_literal_include_macro_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "module/can_stream/can_stream.c": (
                        '#include "can_stream.h"\n'
                        "#include SOME_MACRO\n"
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)
            self.assertIn("non-literal", res.stdout)

    def test_line_continuation_include_fails_with_correct_lines(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "module/can_stream/can_stream.c": (
                        '#include "can_stream.h"\n'
                        "#include \\\n"
                        '"driver/bus/fdcan.h"\n'
                        '#include "FreeRTOS.h"\n'
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("module/can_stream/can_stream.c:2:", res.stdout)
            self.assertIn("driver/bus", res.stdout)
            self.assertIn("module/can_stream/can_stream.c:4:", res.stdout)
            self.assertIn("FreeRTOS", res.stdout)

    def test_platform_to_bsp_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {"platform/stm32g431/config/usb_config.h": '#include "bsp/board.h"\n'},
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("platform/stm32g431/config/usb_config.h:1:", res.stdout)

    def test_unresolved_quoted_and_unknown_angle_include_fail(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(root, {"lib/byte_order.c": '#include "does_not_exist.h"\n'})
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("lib/byte_order.c:1:", res.stdout)
            self.assertIn("unresolved", res.stdout)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(root, {"lib/byte_order.c": "#include <unistd.h>\n"})
            res = run_lint(root)
            self.assertEqual(res.returncode, 1)
            self.assertIn("lib/byte_order.c:1:", res.stdout)
            self.assertIn("unknown angle include", res.stdout)

    def test_include_inside_comments_is_ignored(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_valid_tree(root)
            write_files(
                root,
                {
                    "module/can_stream/can_stream.c": (
                        '// #include "driver/bus/fdcan.h"\n'
                        '/* #include "FreeRTOS.h" */\n'
                        "/*\n"
                        ' * #include "stm32g4xx_ll_fdcan.h"\n'
                        " */\n"
                        '#include "can_stream.h"\n'
                    )
                },
            )
            res = run_lint(root)
            self.assertEqual(res.returncode, 0, msg=res.stdout + res.stderr)

    def test_file_outside_known_layers_fails(self) -> None:
        for stray_path in ("stray.c", "driver/device/transceiver.c", "src/misc.c"):
            with self.subTest(path=stray_path):
                with tempfile.TemporaryDirectory() as tmp:
                    root = Path(tmp)
                    make_valid_tree(root)
                    write_files(root, {stray_path: "#include <stdint.h>\n"})
                    res = run_lint(root)
                    self.assertEqual(res.returncode, 1)
                    self.assertIn(f"{stray_path}:1:", res.stdout)
                    self.assertIn("outside any known", res.stdout)

    def test_empty_root_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            res = run_lint(Path(tmp))
            self.assertEqual(res.returncode, 1)
            self.assertIn("0 own source files", res.stderr)

    def test_missing_root_exits_with_usage_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            missing = Path(tmp) / "no_such_dir"
            res = run_lint(missing)
            self.assertEqual(res.returncode, 2)


if __name__ == "__main__":
    unittest.main()
