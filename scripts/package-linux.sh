#!/bin/sh
# Build-only: never executes maintainer scripts, starts services, or installs packages.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
source_version=$(python3 "$root/scripts/package-version.py" --for-package)
version=${VERSION:-$source_version}
arch=${ARCH:-$(dpkg --print-architecture)}
profile=${PACKAGE_PROFILE:-full}
profile_tool=$root/scripts/package_profile.py
target=$(python3 "$profile_tool" "$profile" target "$arch")
glibc_min=$(python3 "$profile_tool" "$profile" glibc-baseline "$arch" "${GLIBC_MIN:-}")
if [ -z "$glibc_min" ]; then glibc_min=$(getconf GNU_LIBC_VERSION | awk '{print $2}'); fi
if [ "$profile" != full ] && [ "${EXTRA_FORMATS:-0}" = 1 ]; then
    echo 'AppImage and RPM are only available for the Full profile' >&2
    exit 2
fi
if [ "$profile" = legacy-system ] && [ "${DEVELOPMENT:-0}" != 1 ]; then
    echo 'The legacy system DEB is only available for development builds' >&2
    exit 2
fi
bin=${BIN_DIR:-$root/target/release}
python3 "$root/scripts/fingerprint-source.py" --check "$bin/bitnet-build-source.json" >/dev/null
python3 - "$root/Cargo.toml" "$version" <<'PY'
import re, sys
from pathlib import Path
match = re.search(r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', Path(sys.argv[1]).read_text(encoding='utf-8'))
if not match or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", sys.argv[2]) or match[1] != sys.argv[2]:
    raise SystemExit('Package version must match workspace.package.version')
PY
minisign=${MINISIGN:-minisign}
if [ "${DEVELOPMENT:-0}" = 1 ]; then
    secret=$root/.local/release-keys/development.key; public=$root/.local/release-keys/development.pub
else
    secret=${BITNET_RELEASE_SECRET_KEY_FILE:?External signing key required, or explicit DEVELOPMENT=1}
    public=${BITNET_RELEASE_PUBLIC_KEY_FILE:?External public key required}
fi
test -n "${BITNET_RELEASE_PUBLIC_KEY:-}"; test -f "$secret"; test -f "$public"
output=$root/dist/BitNet-$version-linux-$arch
if [ "$profile" != full ]; then output=$output-$profile; fi
test ! -e "$output" || { echo "Packages already exist at $output; increment the version before packaging again" >&2; exit 2; }
stage_root=${BUILD_DIR:-$root/build}
mkdir -p "$stage_root" "$root/build/licenses" "$root/dist"
stage=$(mktemp -d "$stage_root/linux-$arch-$profile.XXXXXXXX")
licenses=$(mktemp -d "$root/build/licenses/linux-$arch-$profile.XXXXXXXX")
mkdir "$stage/verified"
native=$(python3 "$root/scripts/check-unix-payload.py" linux "$arch" "$glibc_min" "$bin" --profile "$profile" --snapshot "$stage/verified")
cp "$bin/bitnet-build-source.json" "$stage/verified/build-source.json"
bin=$stage/verified
# With no update feed, LLVM can remove the unreachable update verifier/key entirely.
if [ -n "${BITNET_UPDATE_FEED:-}" ]; then
    grep -aF "$BITNET_RELEASE_PUBLIC_KEY" "$bin/bitmaint" >/dev/null || { echo 'Rebuild bitmaint with this public key' >&2; exit 2; }
fi
out=$(mktemp -d "$root/dist/.linux-$arch-$profile.XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
trap 'exit 1' HUP INT TERM
set --
ssl_dep=
if [ "$profile" = full ]; then
    if printf '%s\n' "$native" | grep -Eq '"lib(ssl|crypto)\.so\.3"'; then
        ssl_dep=', libssl3'
    fi
    for copyright in "$root/.local/linux-openssl/OpenSSL-COPYRIGHT.txt" /usr/share/doc/libssl3/copyright /usr/share/doc/libssl3t64/copyright; do
        if [ -r "$copyright" ]; then set -- "$@" --extra-license "OpenSSL=$copyright"; break; fi
    done
    if [ -r /usr/share/common-licenses/Apache-2.0 ]; then
        set -- "$@" --extra-license "OpenSSL-Apache-2.0=/usr/share/common-licenses/Apache-2.0"
    fi
fi
python3 "$root/scripts/generate-notices.py" --profile "$profile" --target "$target" --output-dir "$licenses" --strict "$@"

install_notices() {
    docs=$1
    mkdir -p "$docs"
    install -m 0644 "$root/LICENSE" "$docs/LICENSE"
    install -m 0644 "$root/crates/bitnet-gateway/NOTICE" "$docs/GATEWAY-NOTICE.txt"
    install -m 0644 "$licenses/THIRD-PARTY-NOTICES.txt" "$docs/THIRD-PARTY-NOTICES.txt"
    install -m 0644 "$licenses/THIRD-PARTY-NOTICES.json" "$docs/THIRD-PARTY-NOTICES.json"
}

set --
if [ "$profile" != lite ]; then
    core=$stage/core
    mkdir -p "$core/DEBIAN" "$core/usr/bin" "$core/usr/libexec/bitnet" "$core/usr/lib/bitnet/templates" "$core/lib/systemd/system"
    core_programs=$(python3 "$profile_tool" "$profile" core)
    helper=$(python3 "$profile_tool" "$profile" service-helper)
    for name in $core_programs; do install -m 0755 "$bin/$name" "$core/usr/bin/$name"; done
    install -m 0755 "$bin/bitmaint" "$bin/$helper" "$core/usr/libexec/bitnet/"
    install -m 0644 "$root/installers/linux/bitnet.service" "$core/lib/systemd/system/bitnet.service"
    install -m 0644 "$root/installers/linux/bitnet.service" "$core/usr/lib/bitnet/templates/bitnet.service"
    for script in postinst prerm postrm; do install -m 0755 "$root/installers/linux/$script" "$core/DEBIAN/$script"; done
    install_notices "$core/usr/share/doc/bitnet-core"
    deb_version=$version
    systemd_min=249
    if [ "$profile" = legacy-system ]; then
        deb_version=$version~legacy1
        systemd_min=237
    fi
    cat > "$core/DEBIAN/control" <<EOF
Package: bitnet-core
Version: $deb_version
Architecture: $arch
Maintainer: BitNet contributors <maintainers@example.invalid>
Depends: libc6 (>= $glibc_min)$ssl_dep, systemd (>= $systemd_min)
Suggests: libsecret-tools, gnome-keyring | keepassxc
Section: net
Priority: optional
Description: BitNet unattended campus network engine and CLI
EOF
    if [ "$profile" = legacy-system ]; then
        # The Full GUI package owns the TUI and Web programs on its own.
        printf 'Conflicts: bitnet-gui\n' >> "$core/DEBIAN/control"
    fi
    asset=$out/bitnet-core_${deb_version}_${arch}.deb
    python3 "$root/scripts/build-deb.py" "$core" "$asset"
    dpkg-deb --info "$asset" >/dev/null
    set -- "$@" "$asset"
fi
if [ "$profile" = full ]; then
    gui=$stage/gui
    mkdir -p "$gui/DEBIAN" "$gui/usr/bin" "$gui/usr/share/applications" "$gui/usr/share/icons/hicolor/scalable/apps"
    desktop_programs=$(python3 "$profile_tool" "$profile" desktop)
    for name in $desktop_programs; do install -m 0755 "$bin/$name" "$gui/usr/bin/$name"; done
    install -m 0644 "$root/installers/linux/bitnet.desktop" "$gui/usr/share/applications/bitnet.desktop"
    install -m 0644 "$root/installers/linux/bitnet.svg" "$gui/usr/share/icons/hicolor/scalable/apps/bitnet.svg"
    install_notices "$gui/usr/share/doc/bitnet-gui"
    install -m 0644 "$root/crates/bitnet-gui/assets/fonts/LICENSE.txt" "$gui/usr/share/doc/bitnet-gui/FONT-OFL.txt"
    cat > "$gui/DEBIAN/control" <<EOF
Package: bitnet-gui
Version: $version
Architecture: $arch
Maintainer: BitNet contributors <maintainers@example.invalid>
Depends: bitnet-core (= $version), libx11-6, libxkbcommon0, libwayland-client0, libfontconfig1
Recommends: libsecret-tools, gnome-keyring | keepassxc, pkexec | policykit-1, iproute2, xdg-utils
Section: net
Priority: optional
Description: BitNet graphical and terminal clients with an on-demand log viewer
EOF
    asset=$out/bitnet-gui_${version}_${arch}.deb
    python3 "$root/scripts/build-deb.py" "$gui" "$asset"
    dpkg-deb --info "$asset" >/dev/null
    set -- "$@" "$asset"
fi
if [ "$profile" != legacy-system ]; then
    name_prefix=bitnet-user
    portable=$stage/portable/bitnet-$version
    if [ "$profile" = lite ]; then
        name_prefix=bitnet-lite
        portable=$stage/portable/bitnet-lite-$version
    fi
    mkdir -p "$portable"
    applications=$(python3 "$profile_tool" "$profile" applications)
    for name in $applications; do install -m 0755 "$bin/$name" "$portable/$name"; done
    install_notices "$portable/licenses"
    mv "$portable/licenses/LICENSE" "$portable/LICENSE"
    if [ "$profile" = full ]; then
        install -m 0644 "$root/crates/bitnet-gui/assets/fonts/LICENSE.txt" "$portable/licenses/FONT-OFL.txt"
    fi
    asset=$out/$name_prefix-$version-linux-$arch.tar.gz
    python3 "$root/scripts/build-user-tar.py" "$portable" "$asset"
    set -- "$@" "$asset"
fi
if [ "${EXTRA_FORMATS:-0}" = 1 ]; then
    sh "$root/scripts/package-linux-extras.sh" "$stage" "$out" "$version" "$arch" "$glibc_min"
    case "$arch" in amd64) rpmarch=x86_64;; arm64) rpmarch=aarch64;; esac
    set -- "$@" "$out/BitNet-$version-linux-$arch.AppImage" "$out/bitnet-$version-1.$rpmarch.rpm"
fi
for asset do
    "$minisign" -S -s "$secret" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
    "$minisign" -V -p "$public" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
done
for asset do (cd "$out" && sha256sum "${asset##*/}"); done > "$out/SHA256SUMS"
python3 "$root/scripts/fingerprint-source.py" --check "$bin/build-source.json" >/dev/null
cp "$bin/build-source.json" "$out/build-source.json"
PYTHONPATH="$root/scripts" python3 - "$out" "$version" "$arch" "$target" "$profile" "$licenses" "$native" <<'PY'
import json, sys
import subprocess
from pathlib import Path
from package_profile import release_profile_metadata
out, version, arch, target, profile, licenses, native = sys.argv[1:]
source_sha256 = json.loads(Path(out, 'build-source.json').read_text(encoding='utf-8'))['source_sha256']
notices = json.loads(Path(licenses, 'THIRD-PARTY-NOTICES.json').read_text(encoding='utf-8'))
native = json.loads(native)
info = dict(version=version, arch=arch, target=target, source_sha256=source_sha256,
            rustc=subprocess.check_output(['rustc', '--version', '--verbose'], text=True).strip(),
            native=native, **release_profile_metadata(profile, native, notices))
Path(out, 'build-info.json').write_text(json.dumps(info, indent=2) + '\n', encoding='utf-8')
PY
mv -T "$out" "$output"
trap - EXIT HUP INT TERM
printf 'Built packages in %s; nothing was installed.\n' "$output"
