#!/usr/bin/env bash
# Provision test tools, then run the built binaries with only loopback.
set -euo pipefail
if [[ $# -ne 4 ]]; then
    echo 'Usage: test-linux-runtime.sh PROFILE ARCH PINNED_IMAGE BIN_DIRECTORY' >&2
    exit 2
fi
profile=$1 arch=$2 base_image=$3 bin=$(realpath "$4")
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
policy=$root/scripts/package_profile.py
platform=$(python3 "$policy" "$profile" platform "$arch")
programs=$(python3 "$policy" "$profile" programs)
baseline=$(python3 "$policy" "$profile" glibc-baseline "$arch" "${GLIBC_MIN:-}")
expected_image=$(python3 "$policy" "$profile" image "$arch" "$baseline")
if [[ ! $base_image =~ ^[a-zA-Z0-9./:_-]+@sha256:[0-9a-f]{64}$ || ${base_image#*@} != "${expected_image#*@}" ]]; then
    echo 'The test image digest does not match the Linux build profile' >&2
    exit 2
fi
image=$(docker build --load --quiet --platform "$platform" --build-arg "BASE=$base_image" --build-arg "PROFILE=$profile" - <<'DOCKERFILE'
ARG BASE
FROM ${BASE}
ARG PROFILE
RUN apt-get -o Acquire::Retries=3 update -qq \
 && if [ "$PROFILE" = full ]; then \
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            python3 libx11-6 libxkbcommon0 libwayland-client0 libfontconfig1 libssl3; \
    else \
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            python3 dbus gnome-keyring libsecret-tools; \
        if command -v getcap >/dev/null && [ -n "$(getcap /usr/bin/gnome-keyring-daemon)" ]; then \
            setcap -r /usr/bin/gnome-keyring-daemon; \
        fi; \
    fi
DOCKERFILE
)
docker run --rm --platform "$platform" --network none --user 65534:65534 \
    --cap-drop ALL --security-opt no-new-privileges --read-only --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777 \
    --mount "type=bind,source=$root/tests,target=/test-files,readonly" \
    --mount "type=bind,source=$bin,target=/bin-fixture,readonly" \
    "$image" sh -ec '
        profile=$1 arch=$2 baseline=$3
        shift 3
        test "$(dpkg --print-architecture)" = "$arch"
        test "$(getconf GNU_LIBC_VERSION)" = "glibc $baseline"
        temp=$(mktemp -d /tmp/bitnet-runtime.XXXXXXXX)
        mkdir "$temp/tests" "$temp/home" "$temp/credentials"
        export HOME=$temp/home PYTHONDONTWRITEBYTECODE=1
        cp /test-files/e2e.py /test-files/lite_e2e.py /test-files/linux_credentials_e2e.py "$temp/tests/"
        for binary do
            ldd "/bin-fixture/$binary" > "$temp/ldd"
            if grep "not found" "$temp/ldd"; then exit 1; fi
        done
        python3 "$temp/tests/e2e.py" --bin-dir /bin-fixture
        if [ "$profile" != full ]; then
            python3 "$temp/tests/lite_e2e.py" --bin-dir /bin-fixture
            dbus-run-session -- python3 "$temp/tests/linux_credentials_e2e.py" --bin-dir /bin-fixture --fixture "$temp/credentials"
        fi
    ' sh "$profile" "$arch" "$baseline" $programs
