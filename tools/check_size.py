import argparse
import os
from pathlib import Path
import subprocess
import sys


FLASH_START = 0x08000000
FLASH_END = 0x08020000
RAM_START = 0x20000000
RAM_END = 0x20008000


def image_size(objdump, elf):
    sections = subprocess.check_output(
        [objdump, "--section-headers", "--wide", elf],
        encoding="utf-8",
        env={**os.environ, "LC_ALL": "C"},
    )
    flash_ranges = []
    ram_bytes = 0
    for line in sections.splitlines():
        fields = line.split(maxsplit=7)
        if len(fields) != 8 or not fields[0].isdigit():
            continue
        flags = fields[7].split(", ")
        if "ALLOC" not in flags:
            continue
        size, vma, lma = (int(field, 16) for field in fields[2:5])
        if RAM_START <= vma < RAM_END:
            ram_bytes += size
        # .data 的运行地址在 RAM，初值仍占用 Flash 的加载区。
        if size and "LOAD" in flags and FLASH_START <= lma < FLASH_END:
            flash_ranges.append((lma, lma + size))

    if not flash_ranges:
        raise ValueError("no loadable Flash sections")
    # 镜像跨度包含对齐空隙，静态 RAM 则按段计入实际分配的空间。
    flash_bytes = max(end for _, end in flash_ranges) - min(start for start, _ in flash_ranges)
    return flash_bytes, ram_bytes


def main():
    parser = argparse.ArgumentParser(description="Check X-CAN firmware size budgets")
    parser.add_argument("objdump")
    parser.add_argument("elf", type=Path)
    parser.add_argument("--flash-kib", type=int, required=True)
    parser.add_argument("--ram-kib", type=int)
    parser.add_argument("--flash-reserved", type=int, default=0)
    args = parser.parse_args()

    try:
        flash_bytes, ram_bytes = image_size(args.objdump, args.elf)
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        parser.exit(1, f"{args.elf.name}: {error}\n")

    flash_bytes += args.flash_reserved
    budgets = [("Flash", flash_bytes, args.flash_kib), ("static RAM", ram_bytes, args.ram_kib)]
    failed = False
    for name, used, limit_kib in budgets:
        if limit_kib is None:
            print(f"{args.elf.name}: {name} {used} B")
            continue
        limit = limit_kib * 1024
        print(f"{args.elf.name}: {name} {used} / {limit} B", flush=True)
        if used > limit:
            print(f"{args.elf.name}: {name} budget exceeded by {used - limit} B", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
