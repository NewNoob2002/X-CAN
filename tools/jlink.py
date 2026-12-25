import argparse
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile


FLASH_START = 0x08000000
FLASH_SIZE = 128 * 1024
# 页 63 保存产品数据，烧录范围在该页之前结束。
PROGRAM_END = 0x0801F800
COMMANDER_TIMEOUT_S = 120
LOAD_SEGMENT = re.compile(r"^\s*LOAD\b[^\n]*\bpaddr\s+(0x[\da-f]+)[^\n]*\n"
                          r"[ \t]+filesz\s+(0x[\da-f]+)\b", re.MULTILINE | re.IGNORECASE)
COMMANDER_FAILURE = re.compile(
    r"\b(?:error|failed|failure|fatal|cannot|can't|could not|unable to|timed out|"
    r"unknown command|invalid command|not connected|"
    r"no (?:j-links?|(?:j-link )?(?:emulators?|probes?)) (?:found|connected|available))\b", re.IGNORECASE
)


def check_range(address, size):
    if not (FLASH_START <= address < address + size <= PROGRAM_END):
        raise ValueError(f"load range 0x{address:08X} + 0x{size:X} is outside programmable Flash")


def image_range(listing):
    if not any(line.endswith("file format elf32-littlearm") for line in listing.splitlines()):
        raise ValueError("expected a little-endian ARM ELF image")

    segments = [(int(address, 16), int(size, 16)) for address, size in LOAD_SEGMENT.findall(listing)]
    if not any(size for _, size in segments):
        raise ValueError("ELF has no file-backed load segments")
    for address, size in segments:
        if size:
            check_range(address, size)

    # objcopy 的原始二进制从最低加载段地址开始，.data 用 LMA 而非 VMA。
    ranges = []
    for line in listing.splitlines():
        fields = line.split(maxsplit=7)
        if len(fields) != 8 or not fields[0].isdigit():
            continue
        size, _, address = (int(field, 16) for field in fields[2:5])
        if size and "LOAD" in fields[7].split(", "):
            check_range(address, size)
            ranges.append((address, address + size))
    if not ranges:
        raise ValueError("ELF has no nonempty load sections")
    start = min(address for address, _ in ranges)
    return start, max(end for _, end in ranges) - start


def convert_image(image, work):
    source = work / "input.elf"
    binary = work / "image.bin"
    # 先复制一份，地址检查和转换针对同一文件。
    shutil.copyfile(image, source)
    listing = subprocess.check_output(
        ["arm-none-eabi-objdump", "--private-headers", "--section-headers", "--wide", source],
        encoding="utf-8", env={**os.environ, "LC_ALL": "C"},
    )
    address, size = image_range(listing)
    subprocess.run(["arm-none-eabi-objcopy", "-O", "binary", "--gap-fill", "0xff", source, binary], check=True)
    if binary.stat().st_size != size:
        raise ValueError("objcopy output size does not match the checked load range")
    return address, size


def commander(work, commands, serial, dry_run):
    script_name = "commands.jlink"
    script = "\n".join(("ExitOnError 1", "connect", *commands, "exit", ""))
    args = ["JLinkExe", "-Device", "STM32G431RB", "-If", "SWD", "-Speed", "1000",
            "-NoGui", "1", "-ExitOnError", "1", "-CommandFile", script_name]
    if serial is not None:
        args.extend(("-USB", serial))
    if dry_run:
        print(shlex.join(args))
        print(script, end="")
        return

    (work / script_name).write_text(script, encoding="ascii")
    result = subprocess.run(args, cwd=work, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
                            timeout=COMMANDER_TIMEOUT_S)
    diagnostic_lines = (line for line in result.stdout.splitlines()
                        if line != "J-Link Commander will now exit on Error")
    if result.returncode != 0 or any(COMMANDER_FAILURE.search(line) for line in diagnostic_lines):
        raise ValueError(f"JLinkExe failed (exit {result.returncode}):\n{result.stdout.rstrip()}")


def backup(output, work, serial, dry_run):
    if os.path.lexists(output):
        raise FileExistsError(f"backup file already exists: {output}")
    commander(work, (f"SaveBin backup.bin 0x{FLASH_START:08X} 0x{FLASH_SIZE:X}",), serial, dry_run)
    if not dry_run:
        data = (work / "backup.bin").read_bytes()
        if len(data) != FLASH_SIZE:
            raise ValueError(f"backup read {len(data)} bytes instead of {FLASH_SIZE}")
        with output.open("xb") as file:
            file.write(data)
        print(f"Saved {FLASH_SIZE} bytes to {output}")


def flash(image, work, serial, dry_run):
    address, size = convert_image(image, work)
    commander(work, ("halt", f"LoadFile image.bin 0x{address:08X} noreset",
                     f"SaveBin readback.bin 0x{address:08X} 0x{size:X}"), serial, dry_run)
    if not dry_run and (work / "readback.bin").read_bytes() != (work / "image.bin").read_bytes():
        raise ValueError("Flash readback differs from the programmed image")
    # 单独启动 Commander，确保复位和运行只发生在比对成功之后。
    commander(work, ("r", "g"), serial, dry_run)
    if not dry_run:
        print(f"Verified and started {size} bytes at 0x{address:08X}")


def main():
    common = argparse.ArgumentParser(add_help=False, argument_default=argparse.SUPPRESS)
    common.add_argument("--serial", help="USB probe serial number (J-Link V7.92d or newer)")
    common.add_argument("--dry-run", action="store_true", help="print commands without starting JLinkExe")
    parser = argparse.ArgumentParser(description="Back up or program X-CAN over SWD", parents=[common])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("backup", parents=[common]).add_argument("output", type=Path)
    commands.add_parser("flash", parents=[common]).add_argument("image", type=Path)
    args = parser.parse_args()
    serial = getattr(args, "serial", None)
    if serial is not None and re.fullmatch(r"[0-9]+", serial) is None:
        parser.error("--serial must be a decimal probe serial number")
    dry_run = getattr(args, "dry_run", False)

    try:
        with tempfile.TemporaryDirectory(prefix="xcan-jlink-") as directory:
            work = Path(directory)
            if args.command == "backup":
                backup(args.output, work, serial, dry_run)
            else:
                flash(args.image, work, serial, dry_run)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
