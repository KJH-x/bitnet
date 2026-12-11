#!/bin/sh
# Stage an AppImage and a desktop-only RPM from an attested Linux payload.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
test "$#" -eq 5 || { echo 'Usage: package-linux-extras.sh STAGE OUT VERSION ARCH GLIBC_MIN' >&2; exit 2; }
stage=$1 out=$2 version=$3 arch=$4 glibc_min=$5
case "$arch" in amd64) native=x86_64;; arm64) native=aarch64;; *) echo 'AppImage and RPM support amd64 and arm64' >&2; exit 2;; esac
test "$(uname -m)" = "$native" || { echo 'AppImage and RPM require a native build host' >&2; exit 2; }
case "$version:$glibc_min" in *[!0-9.:]*) echo 'Invalid package version' >&2; exit 2;; esac
runtime=${APPIMAGE_RUNTIME:?Path to a trusted AppImage runtime is required}
test -s "$runtime"
test "$(od -An -tx1 -j8 -N3 "$runtime" | tr -d ' \n')" = 414902
command -v mksquashfs >/dev/null
command -v unsquashfs >/dev/null
command -v rpmbuild >/dev/null
command -v rpm2cpio >/dev/null
command -v cpio >/dev/null

mkdir -p "$root/build"
work=$(mktemp -d "$root/build/linux-extra-$arch.XXXXXXXX")
app=$work/BitNet.AppDir
payload=$stage/portable/bitnet-$version
applications=$(python3 "$root/scripts/package_profile.py" full applications)
mkdir -p "$app/usr/lib/bitnet/licenses"
install -m 0755 "$root/installers/linux/portable-launch.sh" "$app/AppRun"
install -m 0644 "$root/installers/linux/bitnet.desktop" "$app/bitnet.desktop"
install -m 0644 "$root/installers/linux/bitnet.svg" "$app/bitnet.svg"
install -m 0644 "$payload/LICENSE" "$app/usr/lib/bitnet/licenses/LICENSE"
install -m 0644 "$payload"/licenses/* "$app/usr/lib/bitnet/licenses/"
install -m 0644 "$root/installers/linux/appimage-runtime.LICENSE" \
    "$app/usr/lib/bitnet/licenses/APPIMAGE-RUNTIME.txt"
for program in $applications; do
    install -m 0755 "$payload/$program" "$app/usr/lib/bitnet/$program"
done
(cd "$app/usr/lib/bitnet" && sha256sum $applications > SHA256SUMS)
# A type-2 image consists of the runtime ELF followed by the SquashFS.
mksquashfs "$app" "$work/payload.squashfs" -noappend -all-root -no-xattrs -comp zstd -processors 2
cat "$runtime" "$work/payload.squashfs" > "$work/BitNet.AppImage"
chmod 0755 "$work/BitNet.AppImage"
offset=$("$work/BitNet.AppImage" --appimage-offset)
test "$offset" = "$(wc -c < "$runtime" | tr -d ' ')"
unsquashfs -no-progress -processors 2 -o "$offset" -d "$work/appimage" "$work/BitNet.AppImage" >/dev/null
python3 "$root/scripts/check-unix-payload.py" linux "$arch" "$glibc_min" "$work/appimage/usr/lib/bitnet" \
    --portable --appimage-runtime "$runtime" > "$work/appimage.json"
for program in $applications; do
    cmp "$payload/$program" "$work/appimage/usr/lib/bitnet/$program"
done
install -m 0755 "$work/BitNet.AppImage" "$out/BitNet-$version-linux-$arch.AppImage"

rpm=$work/rpm
mkdir -p "$rpm/SOURCES" "$work/tmp" "$work/rpmdb"
tarball=bitnet-user-$version-linux-$arch.tar.gz
install -m 0644 "$out/$tarball" "$rpm/SOURCES/$tarball"
install -m 0644 "$root/installers/linux/bitnet.desktop" "$rpm/SOURCES/bitnet.desktop"
install -m 0644 "$root/installers/linux/bitnet.svg" "$rpm/SOURCES/bitnet.svg"
rpmbuild -bb --define "_topdir $rpm" --define "_tmppath $work/tmp" --define "_dbpath $work/rpmdb" --define 'dist %{nil}' \
    --define "bitnet_source $tarball" --define "bitnet_version $version" \
    --define "bitnet_glibc $glibc_min" "$root/installers/linux/bitnet.spec"
rpm_file=$rpm/RPMS/$native/bitnet-$version-1.$native.rpm
mkdir "$work/rpm-extracted"
rpm --dbpath "$work/rpmdb" -qp --queryformat '%{NAME} %{ARCH} %{VERSION} %{RELEASE}\n' "$rpm_file" |
    grep -Fx "bitnet $native $version 1" >/dev/null
rpm --dbpath "$work/rpmdb" -qp --requires "$rpm_file" | grep -Fx "glibc >= $glibc_min" >/dev/null
rpm --dbpath "$work/rpmdb" -qp --queryformat '[%{FILEUSERNAME}:%{FILEGROUPNAME}\n]' "$rpm_file" > "$work/rpm-owners"
test -s "$work/rpm-owners"
if grep -vx root:root "$work/rpm-owners"; then
    echo 'RPM contains files with unexpected ownership' >&2
    exit 2
fi
rpm2cpio "$rpm_file" > "$work/rpm.cpio"
(cd "$work/rpm-extracted" && cpio --quiet --extract --make-directories --no-absolute-filenames < "$work/rpm.cpio")
python3 "$root/scripts/check-unix-payload.py" linux "$arch" "$glibc_min" "$work/rpm-extracted/usr/bin" \
    --portable > "$work/rpm.json"
for program in $applications; do
    cmp "$payload/$program" "$work/rpm-extracted/usr/bin/$program"
done
python3 - "$stage/extra-native.json" "$work/appimage.json" "$work/rpm.json" <<'PY'
import json
from pathlib import Path
import sys

output, appimage, rpm = map(Path, sys.argv[1:])
records = {"appimage": json.loads(appimage.read_text()), "rpm": json.loads(rpm.read_text())}
output.write_text(json.dumps(records, indent=2) + "\n", encoding="utf-8")
PY
install -m 0644 "$rpm_file" "$out/"
