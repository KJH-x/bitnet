#!/bin/sh
# Build-only; pkgbuild/hdiutil never execute package postinstall scripts.
set -eu
test "$(uname -s)" = Darwin || { echo 'macOS packaging requires a macOS build host' >&2; exit 2; }
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
source_version=$(python3 "$root/scripts/package-version.py" --for-package)
version=${VERSION:-$source_version}; arch=${ARCH:-$(uname -m)}
minimum_macos=${MACOSX_DEPLOYMENT_TARGET:-11.0}
export MACOSX_DEPLOYMENT_TARGET="$minimum_macos"
case "$arch" in x86_64|aarch64|arm64) ;; *) exit 2;; esac
phase=${PACKAGE_PHASE:-all}
case "$phase" in all|service|final) ;; *) echo 'Unknown macOS package phase' >&2; exit 2;; esac
bin=${BIN_DIR:-$root/target/release}
stage=$root/build/macos-$arch
out=${OUTPUT_DIR:-$root/dist/BitNet-$version-macos-$arch}
test ! -f "$out/SHA256SUMS" || { echo "Packages already exist for $version; increment the version before packaging again" >&2; exit 2; }
if [ "$phase" != all ]; then
    if [ "${DEVELOPMENT:-0}" = 1 ] || [ -n "${BITNET_RELEASE_SECRET_KEY_FILE:-}" ] ||
       [ -n "${BITNET_SIGNING_SECRET:-}" ] || [ -n "${BITNET_RELEASE_SIGNING_KEY:-}" ]; then
        echo 'Detached macOS assembly must not receive signing secrets' >&2
        exit 2
    fi
    : "${OUTPUT_DIR:?Detached macOS assembly requires OUTPUT_DIR}"
    if [ "$phase" = final ]; then : "${SIGNED_INPUTS_DIR:?This macOS assembly phase requires SIGNED_INPUTS_DIR}"; fi
    python3 "$root/scripts/native-package-payload.py" init-output --output "$out"
    python3 "$root/scripts/native-package-payload.py" verify --platform macos --arch "$arch" --source "$bin"
fi
python3 "$root/scripts/fingerprint-source.py" --check "$bin/bitnet-build-source.json" >/dev/null
python3 - "$root/Cargo.toml" "$version" <<'PY'
import re, sys
from pathlib import Path
match = re.search(r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', Path(sys.argv[1]).read_text(encoding='utf-8'))
if not match or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", sys.argv[2]) or match[1] != sys.argv[2]:
    raise SystemExit('Package version must match workspace.package.version')
PY
minisign=${MINISIGN:-minisign}
if [ "$phase" != all ]; then
    public=${BITNET_RELEASE_PUBLIC_KEY_FILE:?External public key required}
    test -f "$public"
    BITNET_RELEASE_PUBLIC_KEY=$(python3 - "$public" <<'PY'
import re, sys
from pathlib import Path
lines = [line.strip() for line in Path(sys.argv[1]).read_text(encoding="ascii").splitlines()
         if line.strip() and not line.startswith("untrusted comment:")]
if len(lines) != 1 or not re.fullmatch(r"[A-Za-z0-9+/=]{56}", lines[0]):
    raise SystemExit("Expected a Minisign public-key file")
print(lines[0])
PY
    )
elif [ "${DEVELOPMENT:-0}" = 1 ]; then
    secret=$root/.local/release-keys/development.key; public=$root/.local/release-keys/development.pub
else
    secret=${BITNET_RELEASE_SECRET_KEY_FILE:?External signing key required, or explicit DEVELOPMENT=1}
    public=${BITNET_RELEASE_PUBLIC_KEY_FILE:?External public key required}
fi
test -n "${BITNET_RELEASE_PUBLIC_KEY:-}"; test -f "$public"
if [ "$phase" = all ]; then test -f "$secret"; fi
if [ "$phase" != all ] || [ -n "${BITNET_UPDATE_FEED:-}" ]; then
    grep -aF "$BITNET_RELEASE_PUBLIC_KEY" "$bin/bitnet-maint" >/dev/null || { echo 'Rebuild bitnet-maint with this public key' >&2; exit 2; }
fi
native=$(python3 "$root/scripts/check-unix-payload.py" macos "$arch" "$minimum_macos" "$bin")
if [ "$phase" = all ]; then
    test ! -e "$stage" || { echo "Stage already exists: $stage" >&2; exit 2; }
else
    mkdir -p "$root/build"
    stage=$(mktemp -d "$root/build/macos-$arch-$phase.XXXXXXXX")
fi
app=$stage/payload/Applications/BitNet.app
helpers=$stage/payload/Library/PrivilegedHelperTools
mkdir -p "$app/Contents/MacOS" "$helpers/BitNetTemplates" "$stage/payload/Library/LaunchDaemons" "$stage/scripts" "$stage/dmg" "$out"
case "$arch" in
    x86_64) target=x86_64-apple-darwin ;;
    aarch64|arm64) target=aarch64-apple-darwin ;;
esac
licenses=$root/build/licenses/macos-$arch
python3 "$root/scripts/generate-notices.py" --target "$target" --output-dir "$licenses" --strict \
    --extra-license "SPDX MIT reference=$root/docs/licenses/SPDX-MIT-3.27.0.txt"
for docs in "$app/Contents/Resources/licenses" "$helpers/BitNetLicenses"; do
    mkdir -p "$docs"
    install -m 0644 "$root/LICENSE" "$docs/LICENSE"
    install -m 0644 "$root/crates/bitnet-gateway/NOTICE" "$docs/GATEWAY-NOTICE.txt"
    install -m 0644 "$licenses/THIRD-PARTY-NOTICES.txt" "$docs/THIRD-PARTY-NOTICES.txt"
    install -m 0644 "$licenses/THIRD-PARTY-NOTICES.json" "$docs/THIRD-PARTY-NOTICES.json"
done
install -m 0644 "$root/crates/bitnet-gui/assets/fonts/LICENSE.txt" "$app/Contents/Resources/licenses/FONT-OFL.txt"
for name in bitnet-gui bitnet-tray bitnet-engine bitnet-cli bitnet-maint bitnet-tui bitnet-web; do
    install -m 0755 "$bin/$name" "$app/Contents/MacOS/$name"
done
install -m 0755 "$bin/bitnet-engine" "$helpers/top.nsapi.bitnet.engine"
install -m 0755 "$bin/bitnet-maint" "$helpers/top.nsapi.bitnet.maint"
install -m 0755 "$bin/bitnet-keychain" "$helpers/top.nsapi.bitnet.keychain"
for label in top.nsapi.bitnet top.nsapi.bitnet.keychain; do
    plutil -lint "$root/installers/macos/$label.plist"
    install -m 0644 "$root/installers/macos/$label.plist" "$helpers/BitNetTemplates/$label.plist"
    install -m 0644 "$root/installers/macos/$label.plist" "$stage/payload/Library/LaunchDaemons/$label.plist"
done
install -m 0755 "$root/installers/macos/postinstall" "$stage/scripts/postinstall"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>top.nsapi.bitnet.gui</string><key>CFBundleName</key><string>BitNet</string>
<key>CFBundleExecutable</key><string>bitnet-gui</string><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string><key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>$minimum_macos</string><key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
    for binary in "$app"/Contents/MacOS/* "$helpers"/top.nsapi.bitnet.*; do codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$binary"; done
fi
service=$out/BitNet-$version-macos-$arch-Service.pkg
if [ "$phase" = final ]; then
    python3 "$root/scripts/native-package-payload.py" import-signed --platform macos --arch "$arch" \
        --version "$version" --phase final --source "$SIGNED_INPUTS_DIR" --output "$out" \
        --minisign "$minisign" --public-key "$public"
else
    mkdir -p "$stage/service-payload"
    cp -R "$stage/payload/Library" "$stage/service-payload/Library"
    pkgbuild --root "$stage/service-payload" --scripts "$stage/scripts" --identifier top.nsapi.bitnet.service --version "$version" --install-location / --ownership recommended "$service"
    if [ -n "${INSTALLER_SIGN_IDENTITY:-}" ]; then productsign --sign "$INSTALLER_SIGN_IDENTITY" "$service" "$out/Service-signed.pkg"; mv "$out/Service-signed.pkg" "$service"; fi
    if [ "$phase" = service ]; then
        printf 'Staged macOS Service package for detached signing: %s\n' "$service"
        exit 0
    fi
    "$minisign" -S -s "$secret" -m "$service" -x "$service.minisig" >/dev/null 2>&1
    "$minisign" -V -p "$public" -m "$service" -x "$service.minisig" >/dev/null 2>&1
fi
mkdir -p "$app/Contents/Resources/packages"
cp "$service" "$app/Contents/Resources/packages/Service.pkg"
cp "$service.minisig" "$app/Contents/Resources/packages/Service.pkg.minisig"
if [ -n "${CODESIGN_IDENTITY:-}" ]; then codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$app"; fi
pkg=$out/BitNet-$version-macos-$arch.pkg
mkdir -p "$stage/client-payload"
cp -R "$stage/payload/Applications" "$stage/client-payload/Applications"
client=$out/BitNet-$version-macos-$arch-Client.pkg
pkgbuild --root "$stage/client-payload" --identifier top.nsapi.bitnet.client --version "$version" --install-location / --ownership recommended "$client"
if [ -n "${INSTALLER_SIGN_IDENTITY:-}" ]; then productsign --sign "$INSTALLER_SIGN_IDENTITY" "$client" "$out/Client-signed.pkg"; mv "$out/Client-signed.pkg" "$client"; fi
# Explicit full installation is a product containing the same disjoint component receipts.
productbuild --package "$client" --package "$service" "$pkg"
if [ -n "${INSTALLER_SIGN_IDENTITY:-}" ]; then productsign --sign "$INSTALLER_SIGN_IDENTITY" "$pkg" "$out/BitNet-$version-signed.pkg"; mv "$out/BitNet-$version-signed.pkg" "$pkg"; fi
cp -R "$app" "$stage/dmg/BitNet.app"
cp "$service" "$stage/dmg/Install Background Service.pkg"
cp "$service.minisig" "$stage/dmg/Install Background Service.pkg.minisig"
ln -s /Applications "$stage/dmg/Applications"
hdiutil create -quiet -volname BitNet -srcfolder "$stage/dmg" -format UDZO "$out/BitNet-$version-macos-$arch.dmg"
app_archive=$out/BitNet-$version-macos-$arch.app.tar.gz
tar -czf "$app_archive" -C "$stage/payload/Applications" BitNet.app
if [ "$phase" = all ]; then
    for asset in "$client" "$pkg" "$out/BitNet-$version-macos-$arch.dmg" "$app_archive"; do
        "$minisign" -S -s "$secret" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
        "$minisign" -V -p "$public" -m "$asset" -x "$asset.minisig" >/dev/null 2>&1
    done
fi
(cd "$out" && shasum -a 256 BitNet-*.pkg BitNet-*.dmg BitNet-*.app.tar.gz > SHA256SUMS)
if [ -f "$bin/bitnet-build-source.json" ]; then cp "$bin/bitnet-build-source.json" "$out/build-source.json"; fi
python3 - "$out" "$version" "$arch" "$target" "$bin/bitnet-build-source.json" "$native" "$phase" "${DEVELOPMENT:-0}" <<'PY'
import hashlib
import json, sys
import subprocess
from pathlib import Path
out, version, arch, target, record, native, phase, development = sys.argv[1:]
record = Path(record)
source_sha256 = json.loads(record.read_text(encoding='utf-8'))['source_sha256']
info = dict(version=version, os='macos', arch=arch, profile='full', target=target,
            renderer='vello-cpu', mcp_bridge_included=True, source_sha256=source_sha256,
            development=development == '1', installation_tested=False,
            rustc=subprocess.check_output(['rustc', '--version', '--verbose'], text=True).strip(),
            native=json.loads(native))
if phase != 'all':
    info['native_payload_sha256'] = hashlib.sha256(record.with_name('native-payload.json').read_bytes()).hexdigest()
Path(out, 'build-info.json').write_text(json.dumps(info, indent=2) + '\n', encoding='utf-8')
PY
if [ "$phase" = final ]; then
    printf 'Assembled macOS packages for detached final signing: %s\n' "$out"
else
    printf 'Built and project-signature-checked %s. Apple Gatekeeper may require manual approval.\n' "$out"
fi
