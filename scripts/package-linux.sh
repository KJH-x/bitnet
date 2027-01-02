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
glibc_min=$(python3 "$profile_tool" "$profile" package-baseline "$arch" "${GLIBC_MIN:-}")
signing=${PACKAGE_SIGNING:-local}
case "$signing" in local|deferred) ;; *) echo 'PACKAGE_SIGNING must be local or deferred' >&2; exit 2;; esac
if [ "$profile" != full ] && [ "${EXTRA_FORMATS:-0}" = 1 ]; then
    echo 'AppImage and RPM are only available for the Full profile' >&2
    exit 2
fi
if [ "$profile" = legacy-system ] && [ "${DEVELOPMENT:-0}" != 1 ] && [ "$signing" != deferred ]; then
    echo 'The legacy system DEB requires development signing or an approved release pipeline' >&2
    exit 2
fi
if [ "$signing" = deferred ] && [ "$profile" != full ]; then
    python3 "$root/scripts/release_targets.py" production --platform linux --arch "$arch" --profile "$profile" >/dev/null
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
split_version=$(python3 "$profile_tool" "$profile" deb-split-version)
if [ "$profile" = full ] && dpkg --compare-versions "$version" lt "$split_version"; then
    echo "The new Full DEB layout requires version $split_version or later" >&2
    exit 2
fi
test -n "${BITNET_RELEASE_PUBLIC_KEY:-}" || { echo 'BITNET_RELEASE_PUBLIC_KEY is required' >&2; exit 2; }
if { [ "$signing" = deferred ] || [ "$profile" != full ]; } && [ ! -f "$bin/bitnet-linux-build.json" ]; then
    echo 'This packaging mode requires the Linux build record produced by build-linux.sh' >&2
    exit 2
fi
if [ "$signing" = local ]; then
    minisign=${MINISIGN:-minisign}
    if [ "${DEVELOPMENT:-0}" = 1 ]; then
        secret=$root/.local/release-keys/development.key
        public=$root/.local/release-keys/development.pub
    else
        secret=${BITNET_RELEASE_SECRET_KEY_FILE:?External signing key required, or explicit DEVELOPMENT=1}
        public=${BITNET_RELEASE_PUBLIC_KEY_FILE:?External public key required}
    fi
    test -f "$secret"; test -f "$public"
fi
output=$root/dist/BitNet-$version-linux-$arch
if [ "$profile" != full ]; then output=$output-$profile; fi
test ! -e "$output" || { echo "Packages already exist at $output; increment the version before packaging again" >&2; exit 2; }
stage_root=${BUILD_DIR:-$root/build}
mkdir -p "$stage_root" "$root/build/licenses" "$root/dist"
stage=$(mktemp -d "$stage_root/linux-$arch-$profile.XXXXXXXX")
if [ -n "${PACKAGE_NOTICES_DIR:-}" ]; then
    licenses=$(realpath -m "$PACKAGE_NOTICES_DIR")
    case "$licenses" in "$root"/*) ;; *) echo 'PACKAGE_NOTICES_DIR must be in the source workspace' >&2; exit 2;; esac
else
    licenses=$(mktemp -d "$root/build/licenses/linux-$arch-$profile.XXXXXXXX")
fi
mkdir "$stage/verified"
native=$(python3 "$root/scripts/check-unix-payload.py" linux "$arch" "$glibc_min" "$bin" --profile "$profile" --snapshot "$stage/verified")
cp "$bin/bitnet-build-source.json" "$stage/verified/build-source.json"
for record in bitnet-linux-build.json OPENSSL-COPYRIGHT.txt; do
    if [ -f "$bin/$record" ]; then cp "$bin/$record" "$stage/verified/$record"; fi
done
bin=$stage/verified
# With no update feed, LLVM can remove the unreachable update verifier/key entirely.
if [ -n "${BITNET_UPDATE_FEED:-}" ]; then
    grep -aF "$BITNET_RELEASE_PUBLIC_KEY" "$bin/bitnet-maint" >/dev/null || { echo 'Rebuild bitnet-maint with this public key' >&2; exit 2; }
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
    for copyright in "$bin/OPENSSL-COPYRIGHT.txt" "$root/.local/tools/linux-openssl/OpenSSL-COPYRIGHT.txt" /usr/share/doc/libssl3/copyright /usr/share/doc/libssl3t64/copyright; do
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
    install -m 0755 "$bin/bitnet-maint" "$bin/$helper" "$core/usr/libexec/bitnet/"
    install -m 0644 "$root/installers/linux/bitnet.service" "$core/lib/systemd/system/bitnet.service"
    install -m 0644 "$root/installers/linux/bitnet.service" "$core/usr/lib/bitnet/templates/bitnet.service"
    for script in postinst prerm postrm; do install -m 0755 "$root/installers/linux/$script" "$core/DEBIAN/$script"; done
    install_notices "$core/usr/share/doc/bitnet-core"
    deb_version=$(python3 "$profile_tool" "$profile" deb-version "$version")
    deb_name=$(python3 "$profile_tool" "$profile" core-deb-filename "$arch" "$version")
    systemd_min=249
    if [ "$profile" = legacy-system ]; then
        systemd_min=237
    fi
    cat > "$core/DEBIAN/control" <<EOF
Package: bitnet-core
Version: $deb_version
Architecture: $arch
Maintainer: BitNet Contributors <maintainers@example.invalid>
Depends: libc6 (>= $glibc_min)$ssl_dep, systemd (>= $systemd_min)
Suggests: libsecret-tools, gnome-keyring | keepassxc
Section: net
Priority: optional
Description: BitNet Campus Network Engine, CLI, TUI, and Log Viewer
EOF
    if [ "$profile" = legacy-system ]; then
        printf 'Conflicts: bitnet-gui\n' >> "$core/DEBIAN/control"
    else
        printf 'Breaks: bitnet-gui (<< %s)\nReplaces: bitnet-gui (<< %s)\n' "$split_version" "$split_version" >> "$core/DEBIAN/control"
    fi
    asset=$out/$deb_name
    python3 "$root/scripts/build-deb.py" "$core" "$asset"
    dpkg-deb --info "$asset" >/dev/null
    set -- "$@" "$asset"
fi
if [ "$profile" = full ]; then
    gui=$stage/gui
    mkdir -p "$gui/DEBIAN" "$gui/usr/bin" "$gui/usr/share/applications" "$gui/usr/share/icons/hicolor/256x256/apps"
    desktop_programs=$(python3 "$profile_tool" "$profile" desktop)
    for name in $desktop_programs; do install -m 0755 "$bin/$name" "$gui/usr/bin/$name"; done
    install -m 0644 "$root/installers/linux/bitnet.desktop" "$gui/usr/share/applications/bitnet.desktop"
    install -m 0644 "$root/crates/bitnet-desktop/icons/bitnet.png" "$gui/usr/share/icons/hicolor/256x256/apps/bitnet.png"
    install_notices "$gui/usr/share/doc/bitnet-gui"
    install -m 0644 "$root/crates/bitnet-gui/assets/fonts/LICENSE.txt" "$gui/usr/share/doc/bitnet-gui/FONT-OFL.txt"
    cat > "$gui/DEBIAN/control" <<EOF
Package: bitnet-gui
Version: $version
Architecture: $arch
Maintainer: BitNet Contributors <maintainers@example.invalid>
Depends: bitnet-core (= $version), libx11-6, libxkbcommon0, libwayland-client0, libfontconfig1
Recommends: libsecret-tools, gnome-keyring | keepassxc, pkexec | policykit-1, iproute2, xdg-utils
Section: net
Priority: optional
Description: BitNet Graphical Desktop Client and Tray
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
extras=${EXTRA_FORMATS:-0}
if [ "$extras" = 1 ]; then
    sh "$root/scripts/package-linux-extras.sh" "$stage" "$out" "$version" "$arch" "$glibc_min"
    case "$arch" in amd64) rpmarch=x86_64;; arm64) rpmarch=aarch64;; esac
    set -- "$@" "$out/BitNet-$version-linux-$arch.AppImage" "$out/bitnet-$version-1.$rpmarch.rpm"
fi
for asset do (cd "$out" && sha256sum "${asset##*/}"); done > "$out/SHA256SUMS"
python3 "$root/scripts/fingerprint-source.py" --check "$bin/build-source.json" >/dev/null
cp "$bin/build-source.json" "$out/build-source.json"
PYTHONPATH="$root/scripts" python3 - "$out" "$version" "$arch" "$target" "$profile" "$licenses" "$native" "$stage" "$signing" "$extras" "$@" <<'PY'
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
from package_profile import CPU_BASELINES, build_image, package_assets, release_profile_metadata, uses_dynamic_openssl
out, version, arch, target, profile, licenses, native, stage, signing, extras, *assets = sys.argv[1:]
if tuple(Path(asset).name for asset in assets) != package_assets(profile, arch, version, extras=extras == "1"):
    raise SystemExit("Linux asset list does not match the package profile")
source_sha256 = json.loads(Path(out, 'build-source.json').read_text(encoding='utf-8'))['source_sha256']
notices = json.loads(Path(licenses, 'THIRD-PARTY-NOTICES.json').read_text(encoding='utf-8'))
native = json.loads(native)
build_record = Path(stage, "verified", "bitnet-linux-build.json")
build = json.loads(build_record.read_text(encoding="utf-8")) if build_record.is_file() else None
public_key = os.environ["BITNET_RELEASE_PUBLIC_KEY"]
update_feed = os.getenv("BITNET_UPDATE_FEED") or None
if build is not None:
    expected = dict(os="linux", profile=profile, arch=arch, target=target, glibc=native["baseline"],
                    cpu_baseline=CPU_BASELINES[arch], native=native, public_key=public_key, update_feed=update_feed,
                    openssl_source="jammy-system" if profile == "full" else "cargo-vendored")
    expected_digest = build_image(arch, native["baseline"]).split("@")[1]
    if any(build.get(key) != value for key, value in expected.items()) or build.get("build_image", "").split("@")[-1] != expected_digest:
        raise SystemExit("Linux build record does not match the inspected payload or package configuration")
    if profile == "full":
        license_file = Path(stage, "verified", "OPENSSL-COPYRIGHT.txt")
        if not license_file.is_file() or hashlib.sha256(license_file.read_bytes()).hexdigest() != build.get("openssl_license_sha256"):
            raise SystemExit("Missing or changed OpenSSL license from the Full build environment")
        if uses_dynamic_openssl(native):
            raise SystemExit("Pinned Full build has unexpected dynamic OpenSSL dependencies")
build_packages = dict(line.split("\t", 1) for line in build["build_packages"]) if build else {}
if profile == "full" and build and not build_packages.get("libssl-dev"):
    raise SystemExit("Full build record is missing the Jammy OpenSSL package version")
openssl = ({"source": "cargo-vendored", **notices["bundled_openssl"]} if profile != "full" else
           {"source": "jammy-system" if build else "system", "version": build_packages.get("libssl-dev")})
rustc = build["rustc"] if build else subprocess.check_output(["rustc", "-vV"], text=True).strip()
info = dict(
    os="linux", version=version, arch=arch, target=target, source_sha256=source_sha256,
    abi={"family": "glibc", "baseline": native["baseline"], "cpu": CPU_BASELINES[arch]},
    rustc=rustc, openssl=openssl, build_environment=build, public_key=public_key,
    update_feed=update_feed, package_signing=signing, installation_tested=False,
    native=native, **release_profile_metadata(profile, native, notices),
)
extra_record = Path(stage, "extra-native.json")
if extra_record.is_file():
    info["extra_native"] = json.loads(extra_record.read_text(encoding="utf-8"))
Path(out, 'build-info.json').write_text(json.dumps(info, indent=2) + '\n', encoding='utf-8')
PY
if [ "$signing" = local ]; then
    for asset do
        "$minisign" -S -s "$secret" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
        "$minisign" -V -p "$public" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
    done
fi
mv -T "$out" "$output"
trap - EXIT HUP INT TERM
printf 'Built packages in %s; nothing was installed.\n' "$output"
