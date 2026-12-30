#!/usr/bin/env python3
"""Move fixed Windows/macOS payloads between build, signing and assembly jobs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile
import zipfile


DESKTOP_PROGRAMS = (
    "bitnet-engine", "bitnet-cli", "bitnet-maint", "bitnet-gui", "bitnet-tray", "bitnet-tui", "bitnet-web",
)
ARCHITECTURES = {"windows": ("x64", "x86", "arm64"), "macos": ("x86_64", "arm64", "aarch64")}
SOURCE_RECORD = "bitnet-build-source.json"
PAYLOAD_RECORD = "native-payload.json"
FILE_LIMIT = 512 * 1024 * 1024
SIGNATURE_LIMIT = 16 * 1024
RECORD_LIMIT = 16384
BUFFER = 1024 * 1024


def is_link(info):
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0)
    )


def confined(path):
    path = Path(os.path.abspath(path))
    for component in reversed((path, *path.parents)):
        try:
            info = component.lstat()
        except FileNotFoundError:
            continue
        if is_link(info):
            raise ValueError(f"Linked native handoff path: {component}")
    return path


def measure(path, limit, destination=None):
    info = path.lstat()
    if is_link(info) or not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
        raise ValueError(f"Missing, unsafe or oversized native handoff file: {path.name}")
    digest = hashlib.sha256()
    with path.open("rb") as source:
        if destination is None:
            size = consume(source, digest, limit)
        else:
            with destination.open("xb") as target:
                size = consume(source, digest, limit, target)
    if size != info.st_size:
        raise ValueError(f"Native handoff file changed: {path.name}")
    return {"bytes": size, "sha256": digest.hexdigest()}


def consume(source, digest, limit, target=None):
    size = 0
    while block := source.read(BUFFER):
        size += len(block)
        if size > limit:
            raise ValueError("Native handoff file was larger than its limit")
        digest.update(block)
        if target is not None:
            target.write(block)
    return size


def binary_names(platform):
    if platform == "windows":
        return tuple(f"{program}.exe" for program in DESKTOP_PROGRAMS)
    return (*DESKTOP_PROGRAMS, "bitnet-keychain")


def native_platform(platform, arch):
    if arch not in ARCHITECTURES[platform]:
        raise ValueError(f"Unsupported native handoff target: {platform}/{arch}")


def init_output(output):
    output = confined(output)
    output.mkdir(parents=True, exist_ok=True)
    if any(output.iterdir()):
        raise ValueError("Native handoff output must be an empty directory")
    return output


def stage_payload(platform, arch, source, output):
    source = confined(source)
    native_platform(platform, arch)
    files = (*binary_names(platform), SOURCE_RECORD)
    output = init_output(output)
    entries = {
        name: measure(
            source / name, RECORD_LIMIT if name == SOURCE_RECORD else FILE_LIMIT, output / name
        )
        for name in files
    }
    record = {"platform": platform, "arch": arch, "files": entries}
    with (output / PAYLOAD_RECORD).open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(json.dumps(record, indent=2) + "\n")


def verify_payload(platform, arch, source):
    source = confined(source)
    native_platform(platform, arch)
    names = (*binary_names(platform), SOURCE_RECORD)
    record = source / PAYLOAD_RECORD
    if {path.name for path in source.iterdir()} != {*names, PAYLOAD_RECORD}:
        raise ValueError("Unexpected files in native payload")
    info = record.lstat()
    if is_link(info) or not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= RECORD_LIMIT:
        raise ValueError("Unsafe native payload record")
    with record.open("rb") as reader:
        document = reader.read(RECORD_LIMIT + 1)
    if len(document) > RECORD_LIMIT:
        raise ValueError("Oversized native payload record")
    manifest = json.loads(document)
    expected = {
        "platform": platform,
        "arch": arch,
        "files": {
            name: measure(source / name, RECORD_LIMIT if name == SOURCE_RECORD else FILE_LIMIT)
            for name in names
        },
    }
    if manifest != expected:
        raise ValueError("Native payload bytes or target do not match the recorded handoff")


def signed_inputs(platform, arch, version, phase):
    native_platform(platform, arch)
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version):
        raise ValueError("Detached packaging requires a stable release version")
    stem = f"BitNet-{version}-{platform}-{arch}"
    if platform == "windows":
        service = f"{stem}-Service.msi"
        if phase == "clients":
            return (service,)
        if phase == "final":
            return (service, f"{stem}-Client.msi", f"{stem}-ClientMachine.msi")
    elif phase == "final":
        return (f"{stem}-Service.pkg",)
    raise ValueError("No signed inputs are defined for this assembly phase")


def import_signed(platform, arch, version, phase, source, output, minisign, public_key):
    names = signed_inputs(platform, arch, version, phase)
    source = confined(source)
    output = confined(output)
    if source == output:
        raise ValueError("Signed inputs and assembly output must be separate directories")
    output.mkdir(parents=True, exist_ok=True)
    files = [filename for name in names for filename in (name, f"{name}.minisig")]
    if any((output / name).exists() or (output / name).is_symlink() for name in files):
        raise ValueError("Signed inputs would replace existing assembly files")
    with tempfile.TemporaryDirectory(prefix=".verified-input-", dir=output) as temporary:
        verified = Path(temporary)
        for name in names:
            payload = verified / name
            signature = verified / f"{name}.minisig"
            measure(source / name, FILE_LIMIT, payload)
            measure(source / f"{name}.minisig", SIGNATURE_LIMIT, signature)
            subprocess.run(
                [minisign, "-Vq", "-m", str(payload), "-x", str(signature), "-p", str(public_key)],
                check=True,
            )
            expected = f"trusted comment: BitNet {version} {platform} {arch} {name}"
            lines = signature.read_text(encoding="utf-8").splitlines()
            if len(lines) != 3 or lines[2] != expected:
                raise ValueError(f"Signature is for another release identity: {name}")
        for name in files:
            (verified / name).rename(output / name)


def verify_windows_zip(archive, service):
    """Only the EXE launcher creates a mode marker. ZIP keeps both signed inputs."""
    required = {"packages/Service.msi": service,
                "packages/Service.msi.minisig": service.with_suffix(".msi.minisig")}
    with zipfile.ZipFile(archive) as z:
        names = {}
        for entry in z.infolist():
            path = entry.filename.replace("\\", "/").casefold()
            if path == "bitnet.portable" or path in names:
                raise ValueError(f"Unexpected Windows ZIP entry: {path}")
            names[path] = entry
        programs = {name for name in names if name.endswith(".exe")}
        if programs != set(binary_names("windows")):
            raise ValueError("Unexpected Windows ZIP executable set")
        for name, path in required.items():
            entry = names.get(name.casefold())
            if entry is None:
                raise ValueError(f"Missing Windows ZIP input: {name}")
            expected = measure(path, FILE_LIMIT)
            digest = hashlib.sha256()
            with z.open(entry) as stream:
                size = consume(stream, digest, expected["bytes"])
            if size != expected["bytes"] or digest.hexdigest() != expected["sha256"]:
                raise ValueError(f"Changed Windows ZIP input: {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="operation", required=True)
    init = modes.add_parser("init-output")
    init.add_argument("--output", type=Path, required=True)
    archive = modes.add_parser("verify-windows-zip")
    archive.add_argument("--archive", type=Path, required=True)
    archive.add_argument("--service", type=Path, required=True)
    for name in ("stage", "verify", "import-signed"):
        mode = modes.add_parser(name)
        mode.add_argument("--platform", choices=ARCHITECTURES, required=True)
        mode.add_argument("--arch", required=True)
        mode.add_argument("--source", type=Path, required=True)
        if name != "verify":
            mode.add_argument("--output", type=Path, required=True)
        if name == "import-signed":
            mode.add_argument("--version", required=True)
            mode.add_argument("--phase", choices=("clients", "final"), required=True)
            mode.add_argument("--minisign", default="minisign")
            mode.add_argument("--public-key", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.operation == "init-output":
            init_output(args.output)
        elif args.operation == "verify-windows-zip":
            verify_windows_zip(args.archive, args.service)
        elif args.operation == "stage":
            stage_payload(args.platform, args.arch, args.source, args.output)
        elif args.operation == "verify":
            verify_payload(args.platform, args.arch, args.source)
        else:
            import_signed(
                args.platform, args.arch, args.version, args.phase, args.source,
                args.output, args.minisign, args.public_key,
            )
    except (OSError, ValueError, subprocess.CalledProcessError, zipfile.BadZipFile) as error:
        parser.exit(2, f"{error}\n")


if __name__ == "__main__":
    main()
