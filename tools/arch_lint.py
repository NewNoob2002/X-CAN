#!/usr/bin/env python3
"""Architecture dependency linter for X-CAN firmware.

Checks #include directives across all own C/assembly source files against the
layering rules approved in docs/ARCHITECTURE.md section 4:
    app -> module -> interface <- driver/bus, bsp -> platform

Uses Python 3 standard library only.
Exit codes:
    0: clean (at least one own file checked, zero violations)
    1: violations found or zero own source files checked
    2: CLI usage error
"""

from __future__ import annotations

import argparse
import fnmatch
import os
import posixpath
import re
import sys
from dataclasses import dataclass
from pathlib import Path

SOURCE_EXTENSIONS = frozenset({".c", ".h", ".S"})

# Top-level directories excluded from both linting and include resolution.
EXCLUDED_TOP_DIRS = frozenset({"tests", "host", "tools", "build"})

# Hidden/tooling directories always ignored during traversal.
IGNORED_DIR_NAMES = frozenset({".git", "__pycache__", ".serena", ".deps"})

# Standard C11 headers allowed via <...> in all own layers.
STD_C_HEADERS = frozenset(
    {
        "assert.h",
        "complex.h",
        "ctype.h",
        "errno.h",
        "fenv.h",
        "float.h",
        "inttypes.h",
        "iso646.h",
        "limits.h",
        "locale.h",
        "math.h",
        "setjmp.h",
        "signal.h",
        "stdalign.h",
        "stdarg.h",
        "stdatomic.h",
        "stdbool.h",
        "stddef.h",
        "stdint.h",
        "stdio.h",
        "stdlib.h",
        "stdnoreturn.h",
        "string.h",
        "tgmath.h",
        "threads.h",
        "time.h",
        "uchar.h",
        "wchar.h",
        "wctype.h",
    }
)

# Vendor header basename patterns used both to forbid hardware/RTOS leakage in
# pure/composition layers and to classify known vendor angle includes.
CMSIS_HEADER_PATTERNS = (
    "core_cm*.h",
    "cmsis_*.h",
    "system_stm32*.h",
    "stm32g4xx.h",
    "stm32g431xx.h",
    "arm_math.h",
    "mpu_armv7.h",
    "mpu_armv8.h",
    "tz_context.h",
)

LL_HEADER_PATTERNS = (
    "stm32*_ll_*.h",
    "stm32*_hal*.h",
    "stm32*.h",
)

FREERTOS_HEADER_PATTERNS = (
    "FreeRTOS.h",
    "FreeRTOSConfig.h",
    "task.h",
    "queue.h",
    "semphr.h",
    "timers.h",
    "event_groups.h",
    "stream_buffer.h",
    "message_buffer.h",
    "portable.h",
    "portmacro.h",
    "projdefs.h",
    "list.h",
    "croutine.h",
    "mpu_wrappers.h",
    "mpu_prototypes.h",
    "deprecated_definitions.h",
    "stack_macros.h",
)

OTHER_VENDOR_HEADER_PATTERNS = (
    "usbd_*.h",
    "usbh_*.h",
    "usb_dc.h",
    "usb_def.h",
    "usb_osal.h",
    "usb_util.h",
    "usb_config.h",
    "usb_log.h",
    "usb_mem.h",
    "usb_list.h",
    "usb_errno.h",
    "chry_*.h",
)

OTHER_VENDOR_PATH_PREFIXES = (
    "bootutil/",
    "mcuboot_config/",
    "sysflash/",
)

# Layer allow matrix derived from docs/ARCHITECTURE.md section 4.
# Target pseudo-layers:
#   platform          - own files under platform/stm32g431/ (excluding cmsis/ll)
#   platform_cmsis    - vendor CMSIS under platform/stm32g431/cmsis/
#   platform_ll       - vendor LL under platform/stm32g431/ll/
#   middleware_freertos - vendor FreeRTOS under middleware/freertos/
#   middleware_other  - other vendor middleware (e.g. cherryusb, mcuboot)
ALLOWED_TARGETS: dict[str, frozenset[str]] = {
    "app": frozenset(
        {
            "app",
            "module",
            "interface",
            "driver/bus",
            "bsp",
            "osal",
            "lib",
            "platform",
        }
    ),
    "module": frozenset({"module", "interface", "lib"}),
    "interface": frozenset({"interface", "lib"}),
    "lib": frozenset({"lib"}),
    "driver/bus": frozenset(
        {
            "driver/bus",
            "interface",
            "lib",
            "platform",
            "platform_cmsis",
            "platform_ll",
            "middleware_other",
        }
    ),
    "bsp": frozenset(
        {
            "bsp",
            "interface",
            "lib",
            "platform",
            "platform_cmsis",
            "platform_ll",
            "middleware_other",
        }
    ),
    "osal": frozenset(
        {
            "osal",
            "interface",
            "lib",
            "platform",
            "platform_cmsis",
            "platform_ll",
            "middleware_freertos",
        }
    ),
    "platform": frozenset({"platform", "platform_cmsis", "platform_ll"}),
}

# Layers that must never include LL/CMSIS/register or FreeRTOS headers.
NO_HW_OR_RTOS_LAYERS = frozenset({"app", "module", "interface", "lib"})

# Layers that must never include FreeRTOS headers directly (only osal wraps it).
NO_RTOS_LAYERS = frozenset({"app", "module", "interface", "lib", "driver/bus", "bsp"})

INCLUDE_DIRECTIVE_RE = re.compile(r'^\s*#\s*(include(?:_next)?)(?=$|[\s"<])(.*)$')
QUOTED_INCLUDE_RE = re.compile(r'^"([^"]+)"$')
ANGLE_INCLUDE_RE = re.compile(r"^<([^>]+)>$")


@dataclass(frozen=True)
class Violation:
    rel_path: str
    line: int
    message: str

    def format(self) -> str:
        return f"{self.rel_path}:{self.line}: {self.message}"


@dataclass(frozen=True)
class FileClassification:
    layer: str | None
    is_vendor: bool
    feature: str | None = None


def classify_rel_path(rel_posix: str) -> FileClassification:
    """Classify a repo-relative POSIX path into a layer or vendor target."""
    parts = rel_posix.split("/")
    if len(parts) < 2:
        return FileClassification(layer=None, is_vendor=False)

    top = parts[0]
    if top == "app":
        sub = parts[1] if len(parts) >= 3 else None
        return FileClassification(layer="app", is_vendor=False, feature=sub)

    if top == "module":
        # Feature name is the first subdirectory under module/ (e.g. can_stream).
        feature = parts[1] if len(parts) >= 3 else None
        return FileClassification(layer="module", is_vendor=False, feature=feature)

    if top == "interface":
        return FileClassification(layer="interface", is_vendor=False)

    if top == "driver":
        if len(parts) >= 3 and parts[1] == "bus":
            return FileClassification(layer="driver/bus", is_vendor=False)
        return FileClassification(layer=None, is_vendor=False)

    if top == "bsp":
        return FileClassification(layer="bsp", is_vendor=False)

    if top == "osal":
        return FileClassification(layer="osal", is_vendor=False)

    if top == "lib":
        return FileClassification(layer="lib", is_vendor=False)

    if top == "platform":
        if len(parts) >= 3 and parts[1] == "stm32g431":
            if len(parts) >= 4 and parts[2] == "cmsis":
                return FileClassification(layer="platform_cmsis", is_vendor=True)
            if len(parts) >= 4 and parts[2] == "ll":
                return FileClassification(layer="platform_ll", is_vendor=True)
            return FileClassification(layer="platform", is_vendor=False)
        return FileClassification(layer=None, is_vendor=False)

    if top == "middleware":
        if len(parts) >= 3 and parts[1] == "freertos":
            return FileClassification(layer="middleware_freertos", is_vendor=True)
        return FileClassification(layer="middleware_other", is_vendor=True)

    return FileClassification(layer=None, is_vendor=False)


def classify_vendor_header_name(inc_path: str) -> str | None:
    """Classify an unresolved or pattern-checked header name into a vendor kind."""
    norm = inc_path.replace("\\", "/")
    base = posixpath.basename(norm)

    if any(fnmatch.fnmatchcase(base, pat) for pat in FREERTOS_HEADER_PATTERNS):
        return "middleware_freertos"

    lower_base = base.lower()
    if any(fnmatch.fnmatchcase(lower_base, pat) for pat in CMSIS_HEADER_PATTERNS):
        return "platform_cmsis"

    if any(fnmatch.fnmatchcase(lower_base, pat) for pat in LL_HEADER_PATTERNS):
        return "platform_ll"

    if any(norm.startswith(prefix) for prefix in OTHER_VENDOR_PATH_PREFIXES):
        return "middleware_other"

    if any(fnmatch.fnmatchcase(lower_base, pat) for pat in OTHER_VENDOR_HEADER_PATTERNS):
        return "middleware_other"

    return None


def splice_line_continuations(text: str) -> list[tuple[str, int]]:
    """Apply C translation phase 2 (\\\n splicing) while preserving physical lines."""
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    out: list[tuple[str, int]] = []
    idx = 0
    length = len(normalized)
    phys_line = 1

    while idx < length:
        ch = normalized[idx]
        if ch == "\\" and idx + 1 < length and normalized[idx + 1] == "\n":
            idx += 2
            phys_line += 1
            continue
        out.append((ch, phys_line))
        if ch == "\n":
            phys_line += 1
        idx += 1

    return out


def strip_c_comments_stream(chars: list[tuple[str, int]]) -> list[tuple[str, int]]:
    """Apply C translation phase 3 comment removal, preserving physical line numbers."""
    out: list[tuple[str, int]] = []
    idx = 0
    length = len(chars)
    state = "normal"

    while idx < length:
        ch, line_no = chars[idx]
        nxt = chars[idx + 1][0] if idx + 1 < length else ""

        if state == "normal":
            if ch == "/" and nxt == "/":
                out.append((" ", line_no))
                idx += 2
                state = "line_comment"
            elif ch == "/" and nxt == "*":
                out.append((" ", line_no))
                idx += 2
                state = "block_comment"
            elif ch == '"':
                out.append((ch, line_no))
                idx += 1
                state = "string"
            elif ch == "'":
                out.append((ch, line_no))
                idx += 1
                state = "char"
            else:
                out.append((ch, line_no))
                idx += 1
        elif state == "line_comment":
            if ch == "\n":
                out.append(("\n", line_no))
                state = "normal"
            idx += 1
        elif state == "block_comment":
            if ch == "*" and nxt == "/":
                idx += 2
                state = "normal"
            else:
                idx += 1
        elif state == "string":
            if ch == "\\" and idx + 1 < length:
                out.append(chars[idx])
                out.append(chars[idx + 1])
                idx += 2
            elif ch == '"' or ch == "\n":
                out.append((ch, line_no))
                idx += 1
                state = "normal"
            else:
                out.append((ch, line_no))
                idx += 1
        elif state == "char":
            if ch == "\\" and idx + 1 < length:
                out.append(chars[idx])
                out.append(chars[idx + 1])
                idx += 2
            elif ch == "'" or ch == "\n":
                out.append((ch, line_no))
                idx += 1
                state = "normal"
            else:
                out.append((ch, line_no))
                idx += 1

    return out


def extract_includes(text: str) -> list[tuple[int, str | None, str]]:
    """Return list of (1-based line_no, delimiter_or_None, target_or_raw) outside comments.

    Handles C backslash-newline line continuations and reports non-literal or
    malformed #include directives with delimiter=None.
    """
    cleaned = strip_c_comments_stream(splice_line_continuations(text))
    results: list[tuple[int, str | None, str]] = []

    line_chars: list[tuple[str, int]] = []

    def process_logical_line(entries: list[tuple[str, int]]) -> None:
        if not entries:
            return
        line_str = "".join(ch for ch, _ in entries)
        match = INCLUDE_DIRECTIVE_RE.match(line_str)
        if match is None:
            return
        hash_pos = line_str.find("#")
        line_no = entries[hash_pos][1] if hash_pos >= 0 else entries[0][1]
        directive = match.group(1)
        rest = match.group(2).strip()
        if directive == "include":
            quoted = QUOTED_INCLUDE_RE.match(rest)
            if quoted is not None:
                results.append((line_no, '"', quoted.group(1).strip()))
                return
            angled = ANGLE_INCLUDE_RE.match(rest)
            if angled is not None:
                results.append((line_no, "<", angled.group(1).strip()))
                return
        results.append((line_no, None, line_str.strip()))

    for ch, line_no in cleaned:
        if ch == "\n":
            process_logical_line(line_chars)
            line_chars = []
        else:
            line_chars.append((ch, line_no))
    process_logical_line(line_chars)

    return results


def collect_repo_files(root: Path) -> tuple[list[str], list[str], dict[str, list[str]]]:
    """Walk root and return (own_files, outside_layer_files, resolution_index).

    resolution_index maps every POSIX path suffix (from full rel_path down to
    basename) of all non-excluded repo files to sorted lists of repo-relative
    POSIX paths.
    """
    own_files: list[str] = []
    outside_files: list[str] = []
    all_target_files: list[str] = []

    for dirpath, dirnames, filenames in os.walk(root):
        rel_dir = Path(dirpath).relative_to(root)
        rel_parts = rel_dir.parts

        # Prune ignored and excluded directories in-place.
        pruned: list[str] = []
        for dname in sorted(dirnames):
            if dname in IGNORED_DIR_NAMES:
                continue
            if not rel_parts and dname in EXCLUDED_TOP_DIRS:
                continue
            pruned.append(dname)
        dirnames[:] = pruned

        for fname in sorted(filenames):
            rel_posix = (rel_dir / fname).as_posix() if rel_parts else fname
            all_target_files.append(rel_posix)

            ext = Path(fname).suffix
            if ext not in SOURCE_EXTENSIONS:
                continue

            cls = classify_rel_path(rel_posix)
            if cls.is_vendor:
                continue
            if cls.layer is None:
                outside_files.append(rel_posix)
            else:
                own_files.append(rel_posix)

    own_files.sort()
    outside_files.sort()

    # Build suffix index for fast exact-suffix and basename resolution.
    suffix_index: dict[str, list[str]] = {}
    for rel_posix in sorted(all_target_files):
        parts = rel_posix.split("/")
        for start in range(len(parts)):
            suffix = "/".join(parts[start:])
            suffix_index.setdefault(suffix, []).append(rel_posix)

    return own_files, outside_files, suffix_index


def resolve_include(
    includer_rel: str,
    inc_path: str,
    all_files_set: frozenset[str],
    suffix_index: dict[str, list[str]],
) -> list[str]:
    """Resolve an #include target to repo-relative POSIX path(s).

    Resolution order:
    1. Relative to the includer's directory.
    2. Relative to repository root.
    3. Path suffix / basename match against all non-excluded repository files.
    """
    inc_posix = inc_path.replace("\\", "/")

    # 1. Relative to includer directory.
    includer_dir = posixpath.dirname(includer_rel)
    joined = posixpath.join(includer_dir, inc_posix) if includer_dir else inc_posix
    rel_candidate = posixpath.normpath(joined)
    if not rel_candidate.startswith("..") and rel_candidate in all_files_set:
        return [rel_candidate]

    # 2. Relative to repository root.
    root_candidate = posixpath.normpath(inc_posix.lstrip("/"))
    if not root_candidate.startswith("..") and root_candidate in all_files_set:
        return [root_candidate]

    # 3. Path suffix / basename match (only when path has no leading '..').
    if not root_candidate.startswith(".."):
        matches = suffix_index.get(root_candidate)
        if matches:
            return matches

    return []


def check_target_allowed(
    src_rel: str,
    src_cls: FileClassification,
    target_rel: str,
    target_cls: FileClassification,
    inc_path: str,
) -> str | None:
    """Return a violation message if src_cls may not include target_cls, else None."""
    assert src_cls.layer is not None

    if target_cls.layer is None:
        return f"include '{inc_path}' resolves to '{target_rel}' outside any known layer"

    # Guard against forbidden LL/CMSIS/FreeRTOS headers even if placed in a
    # normally allowed directory (e.g., lib/ or platform/stm32g431/config/).
    vendor_kind = classify_vendor_header_name(target_rel)
    if vendor_kind in ("platform_cmsis", "platform_ll") and src_cls.layer in NO_HW_OR_RTOS_LAYERS:
        return (
            f"layer '{src_cls.layer}' must not include LL/CMSIS/register header "
            f"'{inc_path}' ({target_rel})"
        )
    if vendor_kind == "middleware_freertos" and src_cls.layer in NO_RTOS_LAYERS:
        # Allow a module's own feature header if it happens to share a name
        # like list.h/queue.h inside module/<same_feature>/.
        same_module_feature = (
            src_cls.layer == "module"
            and target_cls.layer == "module"
            and src_cls.feature is not None
            and src_cls.feature == target_cls.feature
        )
        if not same_module_feature:
            return (
                f"layer '{src_cls.layer}' must not include FreeRTOS header "
                f"'{inc_path}' ({target_rel})"
            )

    allowed = ALLOWED_TARGETS[src_cls.layer]
    if target_cls.layer not in allowed:
        return (
            f"layer '{src_cls.layer}' must not include layer "
            f"'{target_cls.layer}' ({target_rel})"
        )

    # Module feature isolation: module/<feat> may only include its own feature.
    if src_cls.layer == "module" and target_cls.layer == "module":
        if src_cls.feature is None or target_cls.feature is None:
            if Path(src_rel).stem != Path(target_rel).stem:
                return (
                    f"layer 'module' file without feature directory must not "
                    f"include '{target_rel}'"
                )
        elif src_cls.feature != target_cls.feature:
            return (
                f"module feature '{src_cls.feature}' must not include other "
                f"module feature '{target_cls.feature}' ({target_rel})"
            )

    # Separate composition roots: app/fw and app/boot must not cross-include.
    if src_cls.layer == "app" and target_cls.layer == "app":
        if (
            src_cls.feature is not None
            and target_cls.feature is not None
            and src_cls.feature != target_cls.feature
        ):
            return (
                f"app root 'app/{src_cls.feature}' must not include "
                f"'app/{target_cls.feature}' ({target_rel})"
            )

    return None


def lint_tree(root: Path) -> tuple[int, list[Violation]]:
    """Lint all own source files under root. Returns (checked_count, violations)."""
    own_files, outside_files, suffix_index = collect_repo_files(root)
    all_files_set = frozenset(
        rel for paths in suffix_index.values() for rel in paths
    )
    violations: list[Violation] = []

    for rel_posix in outside_files:
        violations.append(
            Violation(
                rel_path=rel_posix,
                line=1,
                message="own source file is outside any known architecture layer",
            )
        )

    for rel_posix in own_files:
        src_cls = classify_rel_path(rel_posix)
        assert src_cls.layer is not None
        full_path = root / rel_posix
        try:
            text = full_path.read_text(encoding="utf-8", errors="replace")
        except OSError as exc:
            violations.append(
                Violation(
                    rel_path=rel_posix,
                    line=1,
                    message=f"failed to read file: {exc}",
                )
            )
            continue

        for line_no, delim, inc_path in extract_includes(text):
            if delim is None:
                violations.append(
                    Violation(
                        rel_posix,
                        line_no,
                        f"non-literal or malformed #include directive: {inc_path}",
                    )
                )
                continue

            if delim == "<":
                if inc_path in STD_C_HEADERS:
                    continue

                resolved = resolve_include(rel_posix, inc_path, all_files_set, suffix_index)
                if resolved:
                    for target_rel in resolved:
                        msg = check_target_allowed(
                            rel_posix,
                            src_cls,
                            target_rel,
                            classify_rel_path(target_rel),
                            inc_path,
                        )
                        if msg is not None:
                            violations.append(Violation(rel_posix, line_no, msg))
                            break
                    continue

                vendor_kind = classify_vendor_header_name(inc_path)
                if vendor_kind is None:
                    violations.append(
                        Violation(
                            rel_posix,
                            line_no,
                            f"unknown angle include <{inc_path}> "
                            "(neither standard C nor known vendor header)",
                        )
                    )
                    continue

                if vendor_kind not in ALLOWED_TARGETS[src_cls.layer]:
                    violations.append(
                        Violation(
                            rel_posix,
                            line_no,
                            f"layer '{src_cls.layer}' must not include "
                            f"vendor/RTOS header <{inc_path}> ({vendor_kind})",
                        )
                    )
                continue

            # Quoted include "..."
            resolved = resolve_include(rel_posix, inc_path, all_files_set, suffix_index)
            if resolved:
                for target_rel in resolved:
                    msg = check_target_allowed(
                        rel_posix,
                        src_cls,
                        target_rel,
                        classify_rel_path(target_rel),
                        inc_path,
                    )
                    if msg is not None:
                        violations.append(Violation(rel_posix, line_no, msg))
                        break
                continue

            # Unresolved quoted include: still report forbidden LL/CMSIS/FreeRTOS
            # headers explicitly if matched, otherwise report unresolved error.
            vendor_kind = classify_vendor_header_name(inc_path)
            if vendor_kind in ("platform_cmsis", "platform_ll") and (
                src_cls.layer in NO_HW_OR_RTOS_LAYERS
            ):
                violations.append(
                    Violation(
                        rel_posix,
                        line_no,
                        f"layer '{src_cls.layer}' must not include LL/CMSIS/register "
                        f"header \"{inc_path}\" (and file is unresolved)",
                    )
                )
            elif vendor_kind == "middleware_freertos" and (
                src_cls.layer in NO_RTOS_LAYERS
            ):
                violations.append(
                    Violation(
                        rel_posix,
                        line_no,
                        f"layer '{src_cls.layer}' must not include FreeRTOS "
                        f"header \"{inc_path}\" (and file is unresolved)",
                    )
                )
            else:
                violations.append(
                    Violation(
                        rel_posix,
                        line_no,
                        f'unresolved quoted include "{inc_path}"',
                    )
                )

    return len(own_files), violations


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Check X-CAN firmware #include dependencies against architecture layers."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path.cwd(),
        help="Repository root directory to lint (default: current working directory).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    root = args.root.resolve()
    if not root.exists() or not root.is_dir():
        print(f"arch_lint: error: --root is not an existing directory: {args.root}", file=sys.stderr)
        return 2

    checked_count, violations = lint_tree(root)

    for violation in violations:
        print(violation.format())

    if checked_count == 0 and not violations:
        print(f"arch_lint: error: 0 own source files checked under {root}", file=sys.stderr)
        return 1

    print(f"arch_lint: checked {checked_count} file(s), {len(violations)} violation(s)")

    if checked_count == 0 or violations:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
