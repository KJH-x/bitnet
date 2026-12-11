#!/usr/bin/env python3
"""Resolve checked release targets and their exact per-stage asset names."""

import argparse
import json
import re
from dataclasses import asdict, dataclass

from package_profile import GLIBC_COMPATIBILITY, LITE_I386_CI_ABI, RUST_TARGETS, glibc_baseline, package_assets


APPROVED_LINUX_CANDIDATES = frozenset()


@dataclass(frozen=True)
class Target:
    platform: str
    arch: str
    rust_target: str
    runner: str
    profile: str = "full"
    check_abi: str = ""
    release_abi: str = ""

    @property
    def id(self):
        suffix = "" if self.profile == "full" else f"-{self.profile}"
        return f"{self.platform}-{self.arch}{suffix}"

    @property
    def production(self):
        return self.profile == "full" or self.id in APPROVED_LINUX_CANDIDATES

    @property
    def native(self):
        return self.platform in {"windows", "macos"}

    def assets(self, version, stage="final"):
        check_version(version, development=True)
        stem = f"BitNet-{version}-{self.id}"
        if self.platform == "windows":
            service = f"{stem}-Service.msi"
            clients = (f"{stem}-Client.msi", f"{stem}-ClientMachine.msi")
            if stage == "service":
                return (service,)
            if stage == "clients":
                return clients
            return (
                service, *clients, f"{stem}.zip",
                f"BitNetSetup-{version}-{self.id}.exe",
                f"BitNetPortable-{version}-{self.id}.exe",
            )
        if self.platform == "macos":
            service = f"{stem}-Service.pkg"
            if stage == "service":
                return (service,)
            return (service, f"{stem}-Client.pkg", f"{stem}.pkg", f"{stem}.dmg", f"{stem}.app.tar.gz")
        return package_assets(self.profile, self.arch, version, extras=True)


LINUX_RUNNERS = {"amd64": "ubuntu-24.04", "arm64": "ubuntu-24.04-arm", "i386": "ubuntu-24.04"}


def linux_targets():
    for profile, architectures in GLIBC_COMPATIBILITY.items():
        for arch in architectures:
            abi = glibc_baseline(profile, arch)
            check_abi = LITE_I386_CI_ABI if (profile, arch) == ("lite", "i386") else abi
            yield Target("linux", arch, RUST_TARGETS[arch], LINUX_RUNNERS[arch], profile, check_abi, abi)


TARGETS = (
    Target("windows", "x64", "x86_64-pc-windows-msvc", "windows-2022"),
    Target("windows", "x86", "i686-pc-windows-msvc", "windows-2022"),
    Target("windows", "arm64", "aarch64-pc-windows-msvc", "windows-2022"),
    Target("macos", "x86_64", "x86_64-apple-darwin", "macos-15-intel"),
    Target("macos", "arm64", "aarch64-apple-darwin", "macos-15"),
    *linux_targets(),
)
BY_ID = {target.id: target for target in TARGETS}


def check_version(version, *, development=False):
    pattern = r"[0-9]+\.[0-9]+\.[0-9]+"
    if development:
        pattern += r"(?:-[0-9A-Za-z][0-9A-Za-z.-]*)?"
    if not re.fullmatch(pattern, version):
        raise ValueError("Invalid workspace release version")


def production_targets(stage):
    if stage not in {"service", "clients", "final"}:
        raise ValueError("Unknown signing stage")
    return tuple(
        target for target in TARGETS if target.production and (
            stage == "final" or (stage == "service" and target.native)
            or (stage == "clients" and target.platform == "windows")
        )
    )


def matrix(mode, platform="all", arch="all", profile="all", canary=False, assembly=None):
    result = []
    for target in TARGETS:
        if assembly and (not target.native or (assembly == "clients" and target.platform != "windows")):
            continue
        if mode == "production" and not target.production:
            continue
        if mode == "check" and target.profile == "legacy-system":
            continue
        if any(value not in {"all", actual} for value, actual in (
            (platform, target.platform), (arch, target.arch), (profile, target.profile),
        )):
            continue
        entry = asdict(target)
        entry["id"] = target.id
        entry["abi"] = target.check_abi if mode == "check" else target.release_abi
        entry["windows_runtime"] = target.platform == "windows" and target.arch != "arm64"
        if canary and target.platform == "windows":
            entry["runner"] = "windows-2025"
        if canary and target.platform == "macos":
            entry["runner"] = "macos-26-intel" if target.arch == "x86_64" else "macos-26"
        if mode == "check" and target.check_abi != target.release_abi:
            result.append({**entry, "id": f"{target.id}-glibc-{target.check_abi}"})
            entry["id"] = f"{target.id}-glibc-{target.release_abi}"
            entry["abi"] = target.release_abi
        result.append(entry)
    if not result:
        raise ValueError("This OS/architecture/profile selection has no supported targets")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("check", "development", "production"))
    parser.add_argument("--platform", choices=("all", "windows", "linux", "macos"), default="all")
    parser.add_argument("--arch", choices=("all", "x64", "x86", "amd64", "arm64", "i386", "x86_64"), default="all")
    parser.add_argument("--profile", choices=("all", "full", "lite", "legacy-system"), default="all")
    parser.add_argument("--canary", action="store_true")
    parser.add_argument("--assembly", choices=("clients", "final"))
    args = parser.parse_args()
    try:
        rows = matrix(args.mode, args.platform, args.arch, args.profile, args.canary, args.assembly)
    except ValueError as error:
        parser.error(str(error))
    print(json.dumps({"include": rows}, separators=(",", ":")))


if __name__ == "__main__":
    main()
