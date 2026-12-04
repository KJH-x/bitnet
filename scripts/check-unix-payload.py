#!/usr/bin/env python3
"""Check the target and native dependencies of the binaries about to be packaged."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess

PROGRAMS = ("bitengine", "bitctl", "bitmaint", "bitnet-gui", "bitnet-tray", "bitnet-tui", "bitnet-web")
ELF_TARGETS = {"amd64": (2, 62), "arm64": (2, 183), "i386": (1, 3)}
MACH_TARGETS = {"x86_64": 0x01000007, "arm64": 0x0100000C, "aarch64": 0x0100000C}


def inspect(tool, *args):
    return subprocess.check_output(
        [tool, *args], text=True, env={**os.environ, "LC_ALL": "C"}
    )


def version(value):
    components = tuple(int(part) for part in value.split("."))
    if len(components) not in (2, 3):
        raise ValueError(f"invalid system version {value!r}")
    return components + (0,) * (3 - len(components))


def display(value):
    return ".".join(map(str, value[:2] if value[2] == 0 else value))


def elf(file, arch, baseline):
    with file.open("rb") as binary:
        header = binary.read(20)
    if (len(header) != 20 or header[:4] != b"\x7fELF" or header[5] != 1
            or (header[4], int.from_bytes(header[18:20], "little")) != ELF_TARGETS[arch]
            or int.from_bytes(header[16:18], "little") not in (2, 3)):
        raise ValueError(f"not an ELF executable for {arch}")
    symbols = inspect("readelf", "--version-info", "--wide", file)
    required = max(
        (version(match) for match in re.findall(r"\bGLIBC_(\d+\.\d+(?:\.\d+)?)\b", symbols)),
        default=None,
    )
    if required is not None and required > baseline:
        raise ValueError(f"requires glibc {display(required)} (packaging baseline {display(baseline)})")
    dynamic = inspect("readelf", "--dynamic", "--wide", file)
    libraries = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", dynamic)
    for name in libraries:
        if ("/" in name or (
            name.startswith(("libssl.so", "libcrypto.so"))
            and name not in {"libssl.so.3", "libcrypto.so.3"}
        )):
            raise ValueError(f"unexpected dynamic dependency {name}")
    return {"minimum_glibc": display(required) if required else None, "libraries": libraries}


def mach_minimum(file, arch):
    with file.open("rb") as binary:
        header = binary.read(32)
        if len(header) != 32:
            raise ValueError("incomplete Mach-O header")
        magic, cpu, _, kind, count, size, _, _ = struct.unpack("<8I", header)
        if magic != 0xFEEDFACF or cpu != MACH_TARGETS[arch] or kind != 2:
            raise ValueError(f"not a Mach-O executable for {arch}")
        if count > 65536 or size > 16 * 1024 * 1024:
            raise ValueError("invalid Mach-O load command table")
        commands = binary.read(size)
        if len(commands) != size:
            raise ValueError("incomplete Mach-O load command table")

    offset = 0
    minimums = set()
    for _ in range(count):
        if offset + 8 > size:
            raise ValueError("incomplete Mach-O load command")
        command, length = struct.unpack_from("<2I", commands, offset)
        if length < 8 or length % 8 or offset + length > size:
            raise ValueError("invalid Mach-O load command size")
        if command == 0x32:
            if length < 24:
                raise ValueError("incomplete LC_BUILD_VERSION")
            platform, minimum = struct.unpack_from("<2I", commands, offset + 8)
            if platform != 1:
                raise ValueError("Mach-O deployment platform is not macOS")
            minimums.add(minimum)
        elif command == 0x24:
            if length < 16:
                raise ValueError("incomplete LC_VERSION_MIN_MACOSX")
            minimums.add(struct.unpack_from("<I", commands, offset + 8)[0])
        offset += length
    if offset != size or len(minimums) != 1:
        raise ValueError("missing or inconsistent macOS deployment version")
    minimum = minimums.pop()
    return minimum >> 16, (minimum >> 8) & 255, minimum & 255


def mach(file, arch, baseline):
    required = mach_minimum(file, arch)
    if required > baseline:
        raise ValueError(f"requires macOS {display(required)} (bundle minimum {display(baseline)})")
    libraries = [
        line.strip().rsplit(" (compatibility version", 1)[0]
        for line in inspect("otool", "-L", file).splitlines()[1:] if line.strip()
    ]
    for name in libraries:
        if not name.startswith(("/usr/lib/", "/System/Library/")):
            raise ValueError(f"dynamic dependency is outside the bundled runtime: {name}")
    return {"minimum_macos": display(required), "libraries": libraries}


def digest(file):
    sha = hashlib.sha256()
    with file.open("rb") as binary:
        for block in iter(lambda: binary.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("linux", "macos"))
    parser.add_argument("arch")
    parser.add_argument("baseline")
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    targets = ELF_TARGETS if args.platform == "linux" else MACH_TARGETS
    checker = elf if args.platform == "linux" else mach
    if args.arch not in targets:
        parser.error(f"unsupported {args.platform} architecture {args.arch}")
    programs = PROGRAMS if args.platform == "linux" else (*PROGRAMS, "bitkeychain")
    evidence = {}
    for program in programs:
        file = args.directory / program
        try:
            evidence[program] = checker(file, args.arch, version(args.baseline))
            evidence[program]["unsigned_payload_sha256"] = digest(file)
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            parser.error(f"{file}: {error}")
    print(json.dumps({"baseline": args.baseline, "programs": evidence}, sort_keys=True))


if __name__ == "__main__":
    main()
