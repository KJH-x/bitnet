#!/usr/bin/env python3
"""Fetch the pinned Minisign 2.0.0 release verifier for the current host."""

import argparse
import hashlib
import io
import os
import platform
import subprocess
import tarfile
import urllib.request
import zipfile
from pathlib import Path


VERSION = "2.0.0"
RELEASE = f"https://github.com/jedisct1/minisign/releases/download/{VERSION}"
ARCHIVES = {
    "Windows": ("win64.zip", "36853768a2b621f8b8366837563e16cdab8425ee94dafd921acb9f364774442a"),
    "Darwin": ("macos.zip", "011dbff0f96b630907b0e2b21f82219eeeff535c0798073384f61e1541922c86"),
    "Linux": ("linux.tar.gz", "4bd0249e44dd9859f90da0b01eff8b837b34f3986bc77db35310ad370790e14f"),
}


def executable(system, data):
    arch = {"amd64": "x86_64", "x86_64": "x86_64",
            "arm64": "aarch64", "aarch64": "aarch64"}.get(platform.machine().lower())
    if arch is None:
        raise SystemExit("Unsupported Minisign host architecture")
    if system == "Linux":
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
            member = archive.getmember(f"minisign-linux/{arch}/minisign")
            if not member.isfile():
                raise SystemExit("Minisign executable is not a regular file")
            return archive.extractfile(member).read()
    name = f"minisign-win64/{arch}/minisign.exe" if system == "Windows" else "minisign"
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        return archive.read(name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--output", type=Path, default=Path(".local/tools/minisign2"))
    args = parser.parse_args()
    system = platform.system()
    suffix, expected = ARCHIVES[system]
    if args.archive:
        data = args.archive.read_bytes()
    else:
        with urllib.request.urlopen(f"{RELEASE}/minisign-{VERSION}-{suffix}", timeout=60) as response:
            data = response.read(2 * 1024 * 1024)
    if hashlib.sha256(data).hexdigest() != expected:
        raise SystemExit("Minisign 2.0.0 archive digest mismatch")
    args.output.mkdir(parents=True, exist_ok=True)
    target = args.output.resolve() / ("minisign.exe" if system == "Windows" else "minisign")
    target.write_bytes(executable(system, data))
    target.chmod(0o755)
    version = subprocess.check_output([target, "-v"], text=True).strip()
    if version != f"minisign {VERSION}":
        raise SystemExit("Unexpected Minisign version")
    if "GITHUB_ENV" in os.environ:
        with Path(os.environ["GITHUB_ENV"]).open("a", encoding="utf-8") as output:
            output.write(f"MINISIGN={target}\nBITNET_MINISIGN={target}\n")
    print(target)


if __name__ == "__main__":
    main()
