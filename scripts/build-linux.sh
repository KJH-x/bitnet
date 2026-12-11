#!/usr/bin/env bash
# Compile against an explicit, digest-pinned Linux ABI.
set -euo pipefail
if [[ $# -ne 5 ]]; then
    echo 'Usage: build-linux.sh PROFILE ARCH RUST_TARGET IMAGE OUTPUT_DIRECTORY' >&2
    exit 2
fi
profile=$1 arch=$2 target=$3 image=$4 output=$5
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
policy=$root/scripts/package_profile.py
baseline=$(python3 "$policy" "$profile" glibc-baseline "$arch" "${GLIBC_MIN:-}")
expected_target=$(python3 "$policy" "$profile" target "$arch")
expected_image=$(python3 "$policy" "$profile" image "$arch" "$baseline")
platform=$(python3 "$policy" "$profile" platform "$arch")
cpu=$(python3 "$policy" "$profile" cpu "$arch")
if [[ $target != "$expected_target" || ! $image =~ ^[a-zA-Z0-9./:_-]+@sha256:[0-9a-f]{64}$ || ${image#*@} != "${expected_image#*@}" ]]; then
    echo 'Rust target or image digest does not match the Linux build profile' >&2
    exit 2
fi

toolchain=${BITNET_RUST_VERSION:-1.98.1}-$target
check=${BUILD_CHECKS:-0}
if [[ $check != 0 && $check != 1 ]]; then
    echo 'BUILD_CHECKS must be 0 or 1' >&2
    exit 2
fi
if ! rust_bin=$(rustup which --toolchain "$toolchain" rustc 2>/dev/null) ||
   [[ $check = 1 && ( ! -x ${rust_bin%/*}/cargo-clippy || ! -x ${rust_bin%/*}/rustfmt ) ]]; then
    components=()
    if [[ $check = 1 ]]; then components=(--component clippy --component rustfmt); fi
    rustup toolchain install "$toolchain" --profile minimal --force-non-host "${components[@]}"
    rust_bin=$(rustup which --toolchain "$toolchain" rustc)
fi
sysroot=${rust_bin%/bin/rustc}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
mkdir -p "$cargo_home/registry" "$cargo_home/git" "$output" "$root/.local/linux-build"
cargo_home=$(realpath "$cargo_home")
output=$(realpath "$output")
if [[ -n $(ls -A -- "$output") ]]; then
    echo "Linux build output must be empty: $output" >&2
    exit 2
fi
build=$(mktemp -d "$root/.local/linux-build/$profile-$arch-$baseline.XXXXXXXX")
mkdir -p "$build/environment" "$build/test-state" "$root/target" "$build/cargo-home/registry" "$build/cargo-home/git"
python3 "$root/scripts/fingerprint-source.py" --write "$build/source-before.json" >/dev/null
read -r -a cargo_args <<< "$(python3 "$policy" "$profile" cargo-args)"

docker run --rm --platform "$platform" \
    --mount "type=bind,source=$root,target=/work,readonly" \
    --mount "type=bind,source=$sysroot,target=/opt/rust,readonly" \
    --mount "type=bind,source=$build/cargo-home,target=/cargo" \
    --mount "type=bind,source=$cargo_home/registry,target=/cargo/registry" \
    --mount "type=bind,source=$cargo_home/git,target=/cargo/git" \
    --mount "type=bind,source=$build,target=/build" \
    --mount "type=bind,source=$build/test-state,target=/work/target" \
    --env BITNET_RELEASE_PUBLIC_KEY --env BITNET_UPDATE_FEED \
    --env CARGO_HOME=/cargo --env CARGO_TARGET_DIR=/build/target \
    --env "BITNET_LINUX_PACKAGE_PROFILE=$profile" --env "BUILD_CHECKS=$check" \
    --workdir /work "$image" \
    sh /work/scripts/build-linux-container.sh "$arch" "$target" "$baseline" "$(id -u)" "$(id -g)" "${cargo_args[@]}"

for name in $(python3 "$policy" "$profile" programs); do
    install -m 0755 "$build/target/$target/release/$name" "$output/$name"
done
python3 "$root/scripts/check-unix-payload.py" linux "$arch" "$baseline" "$output" \
    --profile "$profile" --require-static-tls >"$build/native.json"
python3 "$root/scripts/fingerprint-source.py" --check "$build/source-before.json" --write "$output/bitnet-build-source.json" >/dev/null
python3 - "$build/environment" "$build/native.json" "$output/bitnet-linux-build.json" "$profile" "$arch" "$target" "$image" "$baseline" "$cpu" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import sys

environment, native, record, profile, arch, target, image, abi, cpu = sys.argv[1:]
environment = Path(environment)
license_file = environment / "OPENSSL-COPYRIGHT.txt"
info = {
    "os": "linux", "profile": profile, "arch": arch, "target": target,
    "build_image": image, "glibc": abi, "cpu_baseline": cpu,
    "rustc": (environment / "rustc.txt").read_text().strip(),
    "compiler_flags": (environment / "flags.txt").read_text().splitlines(),
    "build_packages": (environment / "packages.txt").read_text().splitlines(),
    "openssl_source": "jammy-system" if profile == "full" else "cargo-vendored",
    "openssl_license_sha256": hashlib.sha256(license_file.read_bytes()).hexdigest() if license_file.is_file() else None,
    "public_key": os.getenv("BITNET_RELEASE_PUBLIC_KEY") or None,
    "update_feed": os.getenv("BITNET_UPDATE_FEED") or None,
    "native": json.loads(Path(native).read_text()),
}
Path(record).write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
PY
if [[ $profile == full ]]; then
    install -m 0644 "$build/environment/OPENSSL-COPYRIGHT.txt" "$output/OPENSSL-COPYRIGHT.txt"
fi
