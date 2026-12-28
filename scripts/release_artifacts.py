#!/usr/bin/env python3
"""Validate, sign, and collect only the declared assets for the current release."""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from release_targets import BY_ID, check_version, production_targets


ROOT = Path(__file__).resolve().parent.parent
EVIDENCE = "release-evidence.json"
METADATA = {"build-info.json", "build-source.json"}
SBOM = "sbom.cdx.json"
RELEASE_KEY = ROOT / "docs/bitnet-release.minisign2.pub"
CHECKSUMS = "SHA256SUMS"
CHECKSUM_SIGNATURE = CHECKSUMS + ".minisig2"
AUDIT = "INTERNAL-SHA256SUMS"
AUDIT_METADATA = METADATA | {EVIDENCE, SBOM}


def read_json(path):
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(data, dict):
        raise ValueError(f"Invalid metadata in {path.name}")
    return data


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def sha(path):
    with path.open("rb") as stream:
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
        return digest.hexdigest()


def source_record():
    output = subprocess.check_output(
        [sys.executable, str(ROOT / "scripts/fingerprint-source.py")], cwd=ROOT,
    )
    return json.loads(output)


def trust_key(value):
    lines = [line.strip() for line in value.splitlines()
             if line.strip() and not line.startswith("untrusted comment:")]
    if len(lines) != 1 or not re.fullmatch(r"[A-Za-z0-9+/]{56}", lines[0]):
        raise ValueError("Invalid Minisign 2 public key")
    packet = base64.b64decode(lines[0], validate=True)
    if len(packet) != 42 or packet[:2] != b"SL":
        raise ValueError("The release key must use SLH-DSA-SHA2-128s")
    return lines[0]


def provisioned_key():
    expected = trust_key(RELEASE_KEY.read_text(encoding="ascii"))
    if trust_key(os.environ["BITNET_SIGNING_PUBLIC"]) != expected:
        raise ValueError("The GitHub release public key differs from the repository trust root")
    return expected


def files_at(directory):
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError("Artifact directory is not a regular directory")
    files = {}
    for path in directory.iterdir():
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Unsupported artifact entry {path.name}")
        files[path.name] = path
    return files


def retained_signatures(target, stage, version):
    if stage != "final" or not target.native:
        return set()
    names = set(target.assets(version, "service"))
    if target.platform == "windows":
        names.update(target.assets(version, "clients"))
    return {name + ".minisig" for name in names}


def checked_files(directory, target, stage, version, stamped=False):
    files = files_at(directory)
    assets = set(target.assets(version, stage))
    signatures = retained_signatures(target, stage, version)
    wanted = assets | signatures
    if stage == "final":
        wanted |= METADATA | {SBOM}
        # Native local packagers and the deferred Linux packager can report their own sums.
        if CHECKSUMS in files:
            wanted.add(CHECKSUMS)
    if stamped:
        wanted.add(EVIDENCE)
    if set(files) != wanted:
        raise ValueError(f"{target.id}/{stage}: missing {sorted(wanted - files.keys())}, "
                         f"unexpected {sorted(files.keys() - wanted)}")
    return files


def build_input_digest(configuration):
    digest = hashlib.sha256()
    for folder in (".github", "installers", "scripts"):
        for path in sorted((ROOT / folder).rglob("*")):
            if path.is_file() and "__pycache__" not in path.parts:
                digest.update(path.relative_to(ROOT).as_posix().encode() + b"\0")
                digest.update(bytes.fromhex(sha(path)))
    digest.update(json.dumps(configuration, sort_keys=True).encode())
    return digest.hexdigest()


def evidence_for(target, args, source, files):
    return {
        "schema_version": 1,
        "target_id": target.id,
        "version": args.version,
        "stage": args.stage,
        "revision": args.revision,
        "run_id": args.run_id,
        "public_key": trust_key(os.environ.get("BITNET_SIGNING_PUBLIC", "")),
        "source_sha256": source["source_sha256"],
        "files": {name: sha(file) for name, file in sorted(files.items()) if name != EVIDENCE},
    }


def verify_build_info(files, target, version, source):
    info = read_json(files["build-info.json"])
    if (info.get("version"), info.get("arch"), info.get("target")) != (
        version, target.arch, target.rust_target,
    ):
        raise ValueError(f"{target.id}: wrong package build metadata")
    if info.get("source_sha256") != source["source_sha256"] or read_json(files["build-source.json"]) != source:
        raise ValueError(f"{target.id}: application source fingerprint mismatch")
    if "profile" in info and info["profile"] != target.profile:
        raise ValueError(f"{target.id}: package profile mismatch")
    if not isinstance(info.get("rustc"), str) or not info["rustc"]:
        raise ValueError(f"{target.id}: missing compiler metadata")
    return info


def make_sbom(notices, target, version, files, info):
    if notices.get("target") != target.rust_target or notices.get("issues"):
        raise ValueError("SBOM requires successful dependency evidence for the package target")
    packages = notices.get("packages")
    if not isinstance(packages, list) or not packages:
        raise ValueError("Missing resolved Cargo packages for the SBOM")
    components = []
    for entry in packages:
        identity = f"{entry['name']}@{entry['version']} {entry['source']}"
        components.append({
            "type": "library", "name": entry["name"], "version": entry["version"],
            "bom-ref": "cargo:" + hashlib.sha256(identity.encode()).hexdigest(),
            "licenses": [{"expression": entry["spdx"]}],
            "properties": [{"name": "bitnet:cargo-source", "value": entry["source"]}],
        })
    openssl = info.get("openssl") or info.get("bundled_openssl")
    if isinstance(openssl, dict) and openssl.get("version"):
        components.append({
            "type": "library", "name": "OpenSSL", "version": openssl["version"],
            "bom-ref": "native:openssl",
            "properties": [
                {"name": "bitnet:tls-linkage", "value": info.get("tls", "")},
                {"name": "bitnet:source", "value": openssl.get("source", "cargo-vendored")},
            ],
        })
    for name in target.assets(version):
        components.append({
            "type": "file", "name": name, "bom-ref": f"asset:{name}",
            "hashes": [{"alg": "SHA-256", "content": sha(files[name])}],
        })
    return {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {
            "component": {"type": "application", "name": "BitNet", "version": version,
                          "bom-ref": target.id},
            "properties": [{"name": "bitnet:dependency-scope", "value": notices["scope"]}],
        },
        "components": components,
        "compositions": [{"aggregate": "incomplete", "assemblies": [target.id]}],
    }


def stamp(args, source):
    target = BY_ID[args.target]
    if args.stage == "clients" and target.platform != "windows":
        raise ValueError("Client MSI stage is Windows-only")
    if args.stage == "service" and not target.native:
        raise ValueError("Embedded service stage is Windows/macOS-only")
    if args.stage == "final":
        if not args.notices:
            raise ValueError("Final assets require the package's dependency evidence")
        files = files_at(args.directory)
        info = verify_build_info(files, target, args.version, source)
        configuration = {
            "os": target.platform, "arch": target.arch, "profile": target.profile,
            "target": target.rust_target, "abi": target.release_abi or args.abi,
            "rustc": info["rustc"], "image": args.image,
            "public_key": trust_key(os.environ["BITNET_SIGNING_PUBLIC"]),
            "update_feed": os.environ.get("BITNET_UPDATE_FEED", ""),
        }
        if target.platform == "linux":
            environment = info["build_environment"]
            if (environment["build_image"] != args.image or info["abi"]["baseline"] != target.release_abi
                    or (info.get("update_feed") or "") != configuration["update_feed"]):
                raise ValueError(f"{target.id}: Linux package was compiled for different release settings")
            configuration["compiler_flags"] = environment["compiler_flags"]
            configuration["build_packages"] = environment["build_packages"]
        if target.native:
            configuration["native_payload_sha256"] = info["native_payload_sha256"]
        if "public_key" in info and info["public_key"] != configuration["public_key"]:
            raise ValueError(f"{target.id}: package was compiled with a different release public key")
        info.update({key: value for key, value in configuration.items() if key != "abi"})
        if target.native:
            info["abi"] = args.abi
        info["build_inputs_sha256"] = build_input_digest(configuration)
        write_json(args.directory / "build-info.json", info)
        write_json(args.directory / SBOM, make_sbom(read_json(args.notices), target, args.version, files, info))
    files = checked_files(args.directory, target, args.stage, args.version)
    write_json(args.directory / EVIDENCE, evidence_for(target, args, source, files))


def run_minisign(*arguments):
    result = subprocess.run([os.environ.get("MINISIGN", "minisign"), *map(str, arguments)],
                            stdin=subprocess.DEVNULL, capture_output=True, check=False, timeout=600)
    if result.returncode:
        raise ValueError("Minisign signing or verification failed")


def verify_signature(asset, public_path, comment, suffix=".minisig"):
    signature = asset.with_name(asset.name + suffix)
    lines = signature.read_text(encoding="utf-8").splitlines()
    if len(lines) != 3 or lines[2] != "trusted comment: " + comment:
        raise ValueError(f"Wrong Minisign 2 trusted comment for {asset.name}")
    packet = base64.b64decode(lines[1], validate=True)
    if len(packet) != 7866 or packet[:2] != b"SL":
        raise ValueError(f"Wrong signature algorithm for {asset.name}")
    run_minisign("-Vm", asset, "-p", public_path, "-x", signature)


def signing_comment(version, target, name):
    return f"BitNet {version} {target.platform} {target.arch} {name}"


def sign(args, source, public_path, secret_path):
    targets = production_targets(args.stage)
    wanted = {f"{args.stage}-{target.id}" for target in targets}
    if {entry.name for entry in args.directory.iterdir()} != wanted:
        raise ValueError(f"{args.stage}: incomplete or unexpected production target matrix")
    validated = []
    for target in targets:
        directory = args.directory / f"{args.stage}-{target.id}"
        files = checked_files(directory, target, args.stage, args.version, stamped=True)
        if args.stage == "final":
            info = verify_build_info(files, target, args.version, source)
            if (info.get("os") != target.platform
                    or not re.fullmatch(r"[0-9a-f]{64}", info.get("build_inputs_sha256", ""))):
                raise ValueError(f"{target.id}: incomplete build evidence")
        if read_json(files[EVIDENCE]) != evidence_for(target, args, source, files):
            raise ValueError(f"{target.id}/{args.stage}: artifact evidence mismatch")
        for name in retained_signatures(target, args.stage, args.version):
            name = name.removesuffix(".minisig")
            verify_signature(files[name], public_path, signing_comment(args.version, target, name))
        validated.append((target, files))

    args.output.mkdir(parents=True)
    for target, files in validated:
        out = args.output / target.id
        out.mkdir()
        for name, file in files.items():
            if name not in {EVIDENCE, CHECKSUMS}:
                shutil.copyfile(file, out / name)
        if args.stage == "final":
            release_files = checked_files(out, target, args.stage, args.version)
            write_json(out / EVIDENCE, evidence_for(target, args, source, release_files))
            continue
        for name in target.assets(args.version, args.stage):
            asset = out / name
            signature = out / (name + ".minisig")
            comment = signing_comment(args.version, target, name)
            if not signature.exists():
                run_minisign("-Sm", asset, "-s", secret_path, "-x", signature, "-t", comment)
            verify_signature(asset, public_path, comment)


def published_names(version):
    return {name for target in production_targets("final") for name in target.assets(version)}


def checksums(files):
    return "".join(f"{sha(path)}  {name}\n" for name, path in sorted(files.items()))


def checksum_comment(args):
    return f"BitNet {args.version} {args.revision} {CHECKSUMS}"


def audit_comment(args):
    return f"BitNet {args.version} {args.revision} run {args.run_id} {AUDIT}"


def sign_manifest(path, files, comment, public_path, secret_path):
    path.write_bytes(checksums(files).encode("ascii"))
    run_minisign("-Sm", path, "-s", secret_path, "-x", path.with_name(path.name + ".minisig2"),
                 "-t", comment)
    verify_signature(path, public_path, comment, ".minisig2")


def collect(args, source, public_path, secret_path):
    targets = production_targets("final")
    if {entry.name for entry in args.directory.iterdir()} != {target.id for target in targets}:
        raise ValueError("Incomplete signed target matrix")
    args.output.mkdir(parents=True)
    args.audit.mkdir(parents=True)
    for target in targets:
        files = checked_files(args.directory / target.id, target, "final", args.version, stamped=True)
        if read_json(files[EVIDENCE]) != evidence_for(target, args, source, files):
            raise ValueError(f"{target.id}: signed artifact evidence mismatch")
        for name in target.assets(args.version):
            dest = args.output / name
            if dest.exists():
                raise ValueError(f"Release asset name collision: {name}")
            shutil.copyfile(files[name], dest)
        for name in AUDIT_METADATA:
            shutil.copyfile(files[name], args.audit / f"{target.id}-{name}")
    files = files_at(args.output)
    if set(files) != published_names(args.version):
        raise ValueError("Wrong files in release directory")
    sign_manifest(args.output / CHECKSUMS, files, checksum_comment(args), public_path, secret_path)
    # The internal signature binds all provenance to the exact public manifest and run.
    records = files_at(args.audit)
    records.update({name: args.output / name for name in (CHECKSUMS, CHECKSUM_SIGNATURE)})
    sign_manifest(args.audit / AUDIT, records, audit_comment(args), public_path, secret_path)


def verify_release(args, public_path):
    files = files_at(args.directory)
    if set(files) != published_names(args.version) | {CHECKSUMS, CHECKSUM_SIGNATURE}:
        raise ValueError("Wrong files in signed release")
    verify_signature(files.pop(CHECKSUMS), public_path, checksum_comment(args), ".minisig2")
    files.pop(CHECKSUM_SIGNATURE)
    if (args.directory / CHECKSUMS).read_bytes() != checksums(files).encode("ascii"):
        raise ValueError("Release checksum file does not match the assets")
    records = files_at(args.audit)
    targets = production_targets("final")
    required = {f"{target.id}-{name}" for target in targets for name in AUDIT_METADATA}
    if set(records) != required | {AUDIT, AUDIT + ".minisig2"}:
        raise ValueError("Wrong files in internal release evidence")
    manifest = records.pop(AUDIT)
    records.pop(AUDIT + ".minisig2")
    verify_signature(manifest, public_path, audit_comment(args), ".minisig2")
    records.update({name: args.directory / name for name in (CHECKSUMS, CHECKSUM_SIGNATURE)})
    if manifest.read_bytes() != checksums(records).encode("ascii"):
        raise ValueError("Internal evidence does not match the signed release")
    for target in targets:
        item = read_json(records[f"{target.id}-{EVIDENCE}"])
        if any(item.get(name) != value for name, value in {
            "version": args.version, "target_id": target.id, "revision": args.revision,
            "run_id": args.run_id, "stage": "final",
        }.items()):
            raise ValueError("Signed release evidence belongs to a different commit or workflow run")


def verify_uploaded(directory, inventory):
    uploaded = {}
    for line in inventory.read_text(encoding="utf-8").splitlines():
        name, digest, state = line.split("\t")
        if name in uploaded or state != "uploaded":
            raise ValueError(f"Invalid remote release asset: {name}")
        uploaded[name] = digest
    files = files_at(directory)
    if uploaded.keys() != files.keys():
        raise ValueError("GitHub asset names differ from the verified release")
    for name, file in files.items():
        if uploaded[name] != "sha256:" + sha(file):
            raise ValueError(f"GitHub asset digest differs: {name}")


def verify_development(args, source):
    target = BY_ID[args.target]
    assets = set(target.assets(args.version))
    files = files_at(args.directory)
    expected = assets | {name + ".minisig" for name in assets} | METADATA | {"SHA256SUMS"}
    if set(files) != expected:
        raise ValueError(f"{target.id}: missing {sorted(expected - files.keys())}, "
                         f"unexpected {sorted(files.keys() - expected)}")
    sums = files["SHA256SUMS"].read_text(encoding="ascii").splitlines()
    if sorted(sums) != sorted(f"{sha(files[name])}  {name}" for name in assets):
        raise ValueError(f"{target.id}: development archive checksums do not match")
    verify_build_info(files, target, args.version, source)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("public", "stamp", "sign", "collect", "verify", "verify-development"))
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--audit", type=Path, help="Separate internal evidence directory for collect/verify")
    parser.add_argument("--version")
    parser.add_argument("--stage", choices=("service", "clients", "final"), default="final")
    parser.add_argument("--target", choices=BY_ID)
    parser.add_argument("--revision", default=os.environ.get("GITHUB_SHA", ""))
    parser.add_argument("--run-id", default=os.environ.get("GITHUB_RUN_ID", ""))
    parser.add_argument("--image", default="")
    parser.add_argument("--abi", default="")
    parser.add_argument("--notices", type=Path)
    parser.add_argument("--inventory", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "public":
            args.directory.mkdir(parents=True, exist_ok=True)
            key = provisioned_key()
            public = args.directory.resolve() / "release.pub"
            public.write_text("untrusted comment: BitNet release public key\n" + key + "\n", encoding="ascii")
            with Path(os.environ["GITHUB_ENV"]).open("a", encoding="utf-8") as env:
                env.write(f"BITNET_RELEASE_PUBLIC_KEY_FILE={public}\nBITNET_RELEASE_PUBLIC_KEY={key}\n")
            return
        if not args.version:
            raise ValueError("A workspace version is required")
        check_version(args.version, development=args.action == "verify-development")
        if args.action == "verify-development":
            if not args.target:
                raise ValueError("Development verification needs an explicit target")
            verify_development(args, source_record())
            return
        if not re.fullmatch(r"[0-9a-f]{40}", args.revision) or not re.fullmatch(r"[0-9]+", args.run_id):
            raise ValueError("Missing or invalid release commit or workflow run")
        if args.action == "stamp":
            if not args.target:
                raise ValueError("Evidence needs an explicit target")
            stamp(args, source_record())
            return
        if args.action != "verify" and not args.output:
            raise ValueError("Signing requires a new output directory")
        if args.action in {"verify", "collect"} and not args.audit:
            raise ValueError("Supply the separate --audit directory")
        with tempfile.TemporaryDirectory() as temporary:
            public_path = Path(temporary) / "release.pub"
            secret_path = Path(temporary) / "release.key"
            public_path.write_text("untrusted comment: BitNet release public key\n"
                                   + provisioned_key() + "\n", encoding="ascii")
            if args.action == "verify":
                verify_release(args, public_path)
                if args.inventory:
                    verify_uploaded(args.directory, args.inventory)
                return
            secret = os.environ.pop("BITNET_RELEASE_SIGNING_KEY", "")
            if not secret:
                raise ValueError("Missing protected release signing key")
            with os.fdopen(os.open(secret_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600),
                           "w", encoding="ascii") as stream:
                stream.write(secret.rstrip() + "\n")
            if args.action == "sign":
                sign(args, source_record(), public_path, secret_path)
            else:
                if args.stage != "final":
                    raise ValueError("Only the final stage can be collected")
                collect(args, source_record(), public_path, secret_path)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
