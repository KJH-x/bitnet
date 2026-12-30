#!/usr/bin/env python3
"""Check the target and native dependencies of the binaries about to be packaged."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess

from package_profile import (
    ELF_INTERPRETERS, FULL_APPLICATIONS, OPENSSL_LIBRARIES, PROFILES, SERVICE_HELPER,
    glibc_baseline, programs, static_tls,
)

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


def elf(file, arch, baseline, require_static_tls=False, *, static_runtime=False):
    with file.open("rb") as binary:
        header = binary.read(20)
    if (len(header) != 20 or header[:4] != b"\x7fELF" or header[5] != 1
            or (header[4], int.from_bytes(header[18:20], "little")) != ELF_TARGETS[arch]
            or int.from_bytes(header[16:18], "little") not in (2, 3)):
        raise ValueError(f"not an ELF executable for {arch}")
    headers = inspect("readelf", "--program-headers", "--wide", file)
    interpreters = re.findall(r"\[Requesting program interpreter: ([^\]]+)\]", headers)
    expected = [] if static_runtime else [ELF_INTERPRETERS[arch]]
    if interpreters != expected:
        raise ValueError(f"unexpected ELF interpreter: {', '.join(interpreters) or 'none'}")
    symbols = inspect("readelf", "--version-info", "--wide", file)
    if re.search(r"\bGLIBC_PRIVATE\b", symbols):
        raise ValueError("requires GLIBC_PRIVATE")
    required = max(
        (version(match) for match in re.findall(r"\bGLIBC_(\d+\.\d+(?:\.\d+)?)\b", symbols)),
        default=None,
    )
    if required is not None and required > baseline:
        raise ValueError(f"requires glibc {display(required)} (packaging baseline {display(baseline)})")
    dynamic = inspect("readelf", "--dynamic", "--wide", file)
    libraries = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", dynamic)
    if static_runtime and libraries:
        raise ValueError("the AppImage runtime must have no shared-library dependencies")
    for name in libraries:
        if "/" in name:
            raise ValueError(f"unexpected dynamic dependency {name}")
        if name.startswith(OPENSSL_LIBRARIES) and (
            require_static_tls or name not in {"libssl.so.3", "libcrypto.so.3"}
        ):
            raise ValueError(f"unexpected dynamic dependency {name}")
    if re.search(r"\((?:RPATH|RUNPATH)\)", dynamic):
        raise ValueError("unexpected dynamic library search path")
    return {
        "minimum_glibc": display(required) if required else None,
        "interpreter": interpreters[0] if interpreters else None,
        "libraries": libraries,
    }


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


def verify_payload(platform, arch, baseline, directory, profile, snapshot=None, *, portable=False,
                   require_static_tls=False):
    if platform == "linux":
        baseline = glibc_baseline(profile, arch, baseline)
        require_static_tls = require_static_tls or static_tls(profile)
        selected = tuple(FULL_APPLICATIONS) if portable else programs(profile)
        forbidden = set((*FULL_APPLICATIONS, SERVICE_HELPER)) - set(selected)
        for program in sorted(forbidden):
            candidate = directory / program
            if candidate.exists() or candidate.is_symlink():
                raise ValueError(f"{candidate}: unexpected program for the {profile} profile")
    else:
        if profile != "full":
            raise ValueError(f"the {profile} profile is only supported on Linux")
        selected = (*FULL_APPLICATIONS, "bitnet-keychain")
    limit = version(baseline)
    evidence = {}
    for program in selected:
        file = directory / program
        try:
            if file.is_symlink() or not file.is_file():
                raise ValueError("expected a regular executable file")
            if snapshot:
                file = Path(shutil.copyfile(file, snapshot / program))
            if platform == "linux":
                evidence[program] = elf(file, arch, limit, require_static_tls)
            else:
                evidence[program] = mach(file, arch, limit)
            evidence[program]["unsigned_payload_sha256"] = digest(file)
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            raise ValueError(f"{file}: {error}") from error
    return {"baseline": baseline, "programs": evidence}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("linux", "macos"))
    parser.add_argument("arch")
    parser.add_argument("baseline")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--profile", choices=PROFILES, default="full")
    parser.add_argument("--snapshot", type=Path, help="Inspect and record copies in this empty staging directory")
    parser.add_argument("--portable", action="store_true", help="Check only the seven applications in a Full Linux archive")
    parser.add_argument("--require-static-tls", action="store_true", help="Reject dynamically linked OpenSSL in Linux binaries")
    parser.add_argument("--appimage-runtime", type=Path, help="Also check the outer static AppImage runtime")
    args = parser.parse_args()
    targets = ELF_TARGETS if args.platform == "linux" else MACH_TARGETS
    if args.arch not in targets:
        parser.error(f"unsupported {args.platform} architecture {args.arch}")
    if (args.portable or args.appimage_runtime) and (args.platform != "linux" or args.profile != "full"):
        parser.error("portable and AppImage checks require the Full Linux profile")
    if args.require_static_tls and args.platform != "linux":
        parser.error("the static OpenSSL check requires Linux")
    try:
        if args.snapshot and (not args.snapshot.is_dir() or any(args.snapshot.iterdir())):
            raise ValueError("Snapshot must be an existing empty directory")
        evidence = verify_payload(
            args.platform, args.arch, args.baseline, args.directory, args.profile,
            args.snapshot, portable=args.portable, require_static_tls=args.require_static_tls,
        )
        if args.appimage_runtime:
            runtime = args.appimage_runtime
            evidence["appimage_runtime"] = {
                **elf(runtime, args.arch, version(evidence["baseline"]), static_runtime=True),
                "unsigned_payload_sha256": digest(runtime),
            }
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print(json.dumps(evidence, sort_keys=True))


if __name__ == "__main__":
    main()
