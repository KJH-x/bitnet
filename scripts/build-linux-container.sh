#!/bin/sh
# Runs inside the pinned builder; only dependency installation needs root.
set -eu
arch=$1 target=$2 baseline=$3 build_uid=$4 build_gid=$5
shift 5
if [ "$(dpkg --print-architecture)" != "$arch" ] || [ "$(getconf GNU_LIBC_VERSION)" != "glibc $baseline" ]; then
    echo 'Container architecture or glibc does not match the requested Linux build' >&2
    exit 2
fi
profile=${BITNET_LINUX_PACKAGE_PROFILE:?}
set_build_flags() {
    case "$arch" in
        amd64) RUSTFLAGS='-C target-cpu=x86-64'; CFLAGS='-march=x86-64' ;;
        arm64) RUSTFLAGS='-C target-cpu=generic'; CFLAGS='-march=armv8-a' ;;
        i386) RUSTFLAGS='-C target-cpu=pentium4'; CFLAGS='-march=pentium4' ;;
        *) exit 2 ;;
    esac
    export RUSTFLAGS CFLAGS
    export OPENSSL_STATIC=1
}
set_build_flags
apt-get -o Acquire::Retries=3 update -qq
if [ "$profile" = full ]; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates build-essential perl pkg-config libssl-dev libx11-dev libxkbcommon-dev libwayland-dev libfontconfig1-dev
    # Explicit paths make openssl-sys select the packaged archives before pkg-config discovery.
    OPENSSL_LIB_DIR="/usr/lib/$(dpkg-architecture -qDEB_HOST_MULTIARCH)"
    OPENSSL_INCLUDE_DIR=/usr/include
    export OPENSSL_LIB_DIR OPENSSL_INCLUDE_DIR
    if [ ! -r "$OPENSSL_LIB_DIR/libssl.a" ] || [ ! -r "$OPENSSL_LIB_DIR/libcrypto.a" ] ||
        [ ! -r "$OPENSSL_INCLUDE_DIR/openssl/ssl.h" ]; then
        echo 'Jammy libssl-dev static archives or headers are missing' >&2
        exit 2
    fi
    cp -L /usr/share/doc/libssl-dev/copyright /build/environment/OPENSSL-COPYRIGHT.txt
else
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates build-essential perl pkg-config
fi
dpkg-query -W -f='${Package}\t${Version}\n' > /build/environment/packages.txt
printf 'RUSTFLAGS=%s\nCFLAGS=%s\nOPENSSL_STATIC=%s\n' "$RUSTFLAGS" "$CFLAGS" "$OPENSSL_STATIC" > /build/environment/flags.txt
if [ "$profile" = full ]; then
    printf 'OPENSSL_LIB_DIR=%s\nOPENSSL_INCLUDE_DIR=%s\n' "$OPENSSL_LIB_DIR" "$OPENSSL_INCLUDE_DIR" >> /build/environment/flags.txt
fi
export PATH=/opt/rust/bin:$PATH HOME=/tmp
rustc -vV > /build/environment/rustc.txt
grep -Fx "host: $target" /build/environment/rustc.txt >/dev/null
exec chroot --userspec="$build_uid:$build_gid" / sh -ec '
    cd /work
    target=$1
    shift
    if [ "$BUILD_CHECKS" = 1 ]; then
        cargo fmt --all -- --check
        if [ "$BITNET_LINUX_PACKAGE_PROFILE" = full ]; then
            cargo clippy --locked --workspace --all-targets --target "$target" -- -D warnings
            cargo test --locked --workspace --target "$target"
            cargo test --locked -p iced_renderer --lib --target "$target"
        else
            cargo clippy --locked "$@" --all-targets --target "$target" -- -D warnings
            cargo test --locked "$@" --target "$target"
        fi
    fi
    cargo build --locked --release --bins --target "$target" "$@"
    if [ "$BITNET_LINUX_PACKAGE_PROFILE" != full ]; then
        cargo test --locked --release -p bitnet-runtime -F vendored-openssl --target "$target" --test vendored_tls
    fi
' sh "$target" "$@"
