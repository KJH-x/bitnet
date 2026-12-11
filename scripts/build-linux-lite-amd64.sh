#!/usr/bin/env bash
# Compatibility entry point for the existing Bionic amd64 development command.
set -euo pipefail
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
request=${1:-lite}
case "$request" in
    lite) profiles=(lite) ;;
    legacy-system) profiles=(lite legacy-system) ;;
    *) echo 'Expected lite or legacy-system' >&2; exit 2 ;;
esac
for profile in "${profiles[@]}"; do
    target=$(python3 "$root/scripts/package_profile.py" "$profile" target amd64)
    image=$(python3 "$root/scripts/package_profile.py" "$profile" image amd64)
    bash "$root/scripts/build-linux.sh" "$profile" amd64 "$target" "$image" "$root/.local/ci-linux-lite/$profile"
done
