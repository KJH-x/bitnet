#!/bin/sh
# Jammy lacks a Minisign package. Build the same pinned source on both architectures.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=0.12
digest=796dce1376f9bcb1a19ece729c075c47054364355fe0c0c1ebe5104d508c7db0
destination=$root/.local/tools/minisign-$version
mkdir -p "$destination"
archive=$destination/source.tar.gz
if [ ! -f "$archive" ]; then
    download=$(mktemp "$destination/.download.XXXXXXXX")
    trap 'rm -f -- "$download"' EXIT
    trap 'exit 1' HUP INT TERM
    curl --proto '=https' --proto-redir '=https' --retry 2 --max-time 120 -fsSL \
        "https://codeload.github.com/jedisct1/minisign/tar.gz/refs/tags/$version" -o "$download"
    printf '%s  %s\n' "$digest" "$download" | sha256sum --check --status
    mv -- "$download" "$archive"
    trap - EXIT HUP INT TERM
fi
printf '%s  %s\n' "$digest" "$archive" | sha256sum --check --status
tar -xzf "$archive" -C "$destination"
cmake -S "$destination/minisign-$version" -B "$destination/build" -DCMAKE_BUILD_TYPE=Release >&2
cmake --build "$destination/build" --parallel >&2
"$destination/build/minisign" -v >&2
printf 'MINISIGN=%s\n' "$destination/build/minisign"
