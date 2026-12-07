#!/usr/bin/env bash
# Build against the Bionic ABI using the release toolchain installed by the caller.
set -euo pipefail
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
build=$root/.local/ci-linux-lite
cargo_home=$(realpath "${CARGO_HOME:-$HOME/.cargo}")
toolchain=$(rustc --print sysroot)
mkdir -p "$build/target" "$build/lite"
profile=${1:-lite}
case "$profile" in
    lite|legacy-system) ;;
    *) echo 'Expected lite or legacy-system' >&2; exit 2 ;;
esac
read -r -a cargo_args <<< "$(python3 scripts/package_profile.py "$profile" cargo-args)"

docker run --rm --platform linux/amd64 \
    --mount "type=bind,source=$root,target=/work,readonly" \
    --mount "type=bind,source=$toolchain,target=/opt/rust,readonly" \
    --mount "type=bind,source=$cargo_home,target=/cargo" \
    --mount "type=bind,source=$build/target,target=/build" \
    --env BITNET_RELEASE_PUBLIC_KEY --env CARGO_HOME=/cargo --env CARGO_TARGET_DIR=/build \
    --workdir /work docker.io/library/ubuntu@sha256:152dc042452c496007f07ca9127571cb9c29697f42acbfad72324b2bb2e43c98 \
    sh -ec '
        apt-get -o Acquire::Retries=3 update -qq
        apt-get install -y --no-install-recommends ca-certificates build-essential perl pkg-config
        uid=$1 gid=$2
        shift 2
        export PATH=/opt/rust/bin:$PATH HOME=/tmp
        rustc --version
        exec chroot --userspec="$uid:$gid" / sh -ec '\''
            cd /work
            cargo build --locked --release --bins "$@"
            cargo test --locked --release -p bitnet-runtime -F vendored-openssl --test vendored_tls
        '\'' sh "$@"
    ' sh "$(id -u)" "$(id -g)" "${cargo_args[@]}"

for name in $(python3 scripts/package_profile.py lite applications); do
    install -m 0755 "$build/target/release/$name" "$build/lite/$name"
done
if [ "$profile" = legacy-system ]; then
    mkdir -p "$build/legacy-system"
    for name in $(python3 scripts/package_profile.py legacy-system applications) \
        $(python3 scripts/package_profile.py legacy-system service-helper); do
        install -m 0755 "$build/target/release/$name" "$build/legacy-system/$name"
    done
fi
