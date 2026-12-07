#!/usr/bin/env python3
"""Select applications, build inputs, and compatibility rules for Linux payloads."""

import argparse


CORE_APPLICATIONS = {
    "bitengine": "bitnet-runtime",
    "bitctl": "bitnet-cli",
    "bitmaint": "bitnet-runtime",
}
LITE_APPLICATIONS = {
    **CORE_APPLICATIONS,
    "bitnet-tui": "bitnet-tui",
    "bitnet-web": "bitnet-web",
}
FULL_APPLICATIONS = {
    **LITE_APPLICATIONS,
    "bitnet-gui": "bitnet-gui",
    "bitnet-tray": "bitnet-desktop",
}
SERVICE_HELPER = "bitnet-credential-helper"
OPENSSL_LIBRARIES = ("libssl.so", "libcrypto.so")
PROFILES = ("full", "lite", "legacy-system")
GLIBC_COMPATIBILITY = {
    "lite": {"amd64": "2.27", "i386": "2.36"},
    "legacy-system": {"amd64": "2.27"},
}
RUST_TARGETS = {
    "amd64": "x86_64-unknown-linux-gnu",
    "arm64": "aarch64-unknown-linux-gnu",
    "i386": "i686-unknown-linux-gnu",
}
VENDORED_TLS_FEATURE = "bitnet-runtime/vendored-openssl"


def service_package(profile):
    return profile != "lite"


def static_tls(profile):
    return profile != "full"


def applications(profile):
    return FULL_APPLICATIONS if profile == "full" else LITE_APPLICATIONS


def programs(profile):
    return (*applications(profile), SERVICE_HELPER) if service_package(profile) else tuple(applications(profile))


def cargo_packages(profile):
    packages = list(dict.fromkeys(applications(profile).values()))
    if service_package(profile):
        packages.append("bitnet-platform")
    return packages


def cargo_features(profile):
    return ["-F", VENDORED_TLS_FEATURE] if static_tls(profile) else []


def cargo_args(profile):
    packages = [part for package in cargo_packages(profile) for part in ("-p", package)]
    return [*packages, *cargo_features(profile)]


def uses_dynamic_openssl(evidence):
    return any(
        name.startswith(OPENSSL_LIBRARIES)
        for item in evidence["programs"].values() for name in item["libraries"]
    )


def release_profile_metadata(profile, evidence, notices):
    if set(evidence["programs"]) != set(programs(profile)):
        raise ValueError("Native payload evidence does not match the package profile")
    if notices.get("profile") != profile:
        raise ValueError("Distribution notices do not match the package profile")
    result = {
        "profile": profile,
        "components": list(applications(profile)),
        "service_helper_included": service_package(profile),
        "renderer": "vello-cpu" if profile == "full" else None,
        "mcp_bridge_included": profile == "full",
        "tls": "dynamic-openssl" if uses_dynamic_openssl(evidence) else "static-openssl",
    }
    if static_tls(profile):
        if result["tls"] != "static-openssl":
            raise ValueError("Static TLS profile has dynamic OpenSSL dependencies")
        result["bundled_openssl"] = notices["bundled_openssl"]
    return result


def glibc_baseline(profile, arch, requested):
    if arch not in RUST_TARGETS:
        raise ValueError(f"unsupported Linux architecture {arch}")
    if profile == "full":
        return requested
    expected = GLIBC_COMPATIBILITY[profile].get(arch)
    if expected is None:
        raise ValueError(f"unsupported architecture {arch} for the {profile} profile")
    if requested and requested != expected:
        raise ValueError(f"{profile} {arch} requires the glibc {expected} packaging baseline")
    return expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument(
        "query", choices=("cargo-args", "applications", "core", "desktop", "glibc-baseline", "target", "service-helper"),
    )
    parser.add_argument("arch", nargs="?")
    parser.add_argument("baseline", nargs="?", default="")
    args = parser.parse_args()
    if args.query == "glibc-baseline":
        try:
            result = glibc_baseline(args.profile, args.arch, args.baseline)
        except ValueError as error:
            parser.error(str(error))
    elif args.query == "target":
        if args.arch not in RUST_TARGETS:
            parser.error(f"unsupported Linux architecture {args.arch}")
        result = RUST_TARGETS[args.arch]
    else:
        if args.arch is not None:
            parser.error("architecture and baseline are only used by glibc-baseline")
        selected = applications(args.profile)
        values = {
            "cargo-args": cargo_args(args.profile),
            "applications": selected,
            "core": CORE_APPLICATIONS if args.profile == "full" else selected,
            "desktop": [name for name in selected if name not in CORE_APPLICATIONS],
            "service-helper": [SERVICE_HELPER] if service_package(args.profile) else [],
        }
        result = " ".join(values[args.query])
    print(result)


if __name__ == "__main__":
    main()
