#!/usr/bin/env python3
"""Select applications, build inputs, and compatibility rules for Linux payloads."""

import argparse


LITE_APPLICATIONS = {
    "bitnet-engine": "bitnet-runtime",
    "bitnet-cli": "bitnet-cli",
    "bitnet-maint": "bitnet-runtime",
    "bitnet-tui": "bitnet-tui",
    "bitnet-web": "bitnet-web",
}
DESKTOP_APPLICATIONS = {
    "bitnet-gui": "bitnet-gui",
    "bitnet-tray": "bitnet-desktop",
}
FULL_APPLICATIONS = {
    **LITE_APPLICATIONS,
    **DESKTOP_APPLICATIONS,
}
SERVICE_HELPER = "bitnet-credential-helper"
OPENSSL_LIBRARIES = ("libssl.so", "libcrypto.so")
PROFILES = ("full", "lite", "legacy-system")
GLIBC_COMPATIBILITY = {
    "full": {"amd64": "2.35", "arm64": "2.35"},
    "lite": {"amd64": "2.27", "arm64": "2.27", "i386": "2.27"},
    "legacy-system": {"amd64": "2.27", "arm64": "2.27", "i386": "2.27"},
}
LITE_I386_CI_ABI = "2.36"
RUST_TARGETS = {
    "amd64": "x86_64-unknown-linux-gnu",
    "arm64": "aarch64-unknown-linux-gnu",
    "i386": "i686-unknown-linux-gnu",
}
OCI_PLATFORMS = {"amd64": "linux/amd64", "arm64": "linux/arm64", "i386": "linux/386"}
RPM_ARCHITECTURES = {"amd64": "x86_64", "arm64": "aarch64"}
ELF_INTERPRETERS = {
    "amd64": "/lib64/ld-linux-x86-64.so.2",
    "arm64": "/lib/ld-linux-aarch64.so.1",
    "i386": "/lib/ld-linux.so.2",
}
CPU_BASELINES = {"amd64": "x86-64", "arm64": "armv8-a", "i386": "pentium4+sse2"}
BUILD_IMAGES = {
    "2.27": "docker.io/library/ubuntu@sha256:152dc042452c496007f07ca9127571cb9c29697f42acbfad72324b2bb2e43c98",
    "2.35": "docker.io/library/ubuntu@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb",
    "2.36": "docker.io/i386/debian@sha256:d7b4cda12aec9a2cca14c6720f4825664673e75caf70d6637d8553d166854703",
}
BIONIC_I386_IMAGE = "docker.io/library/ubuntu@sha256:fc896f56642f382e99601461c683dee1534f0d4cb7e17bcb3494d5ed0f3a8a06"
VENDORED_TLS_FEATURE = "bitnet-runtime/vendored-openssl"
DEB_GUI_SPLIT_VERSION = "0.2.8"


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


def glibc_baseline(profile, arch, requested="", *, for_package=False):
    if arch not in RUST_TARGETS:
        raise ValueError(f"unsupported Linux architecture {arch}")
    expected = GLIBC_COMPATIBILITY[profile].get(arch)
    if expected is None:
        raise ValueError(f"unsupported architecture {arch} for the {profile} profile")
    if not for_package and (profile, arch, requested) == ("lite", "i386", LITE_I386_CI_ABI):
        return requested
    if requested and requested != expected:
        raise ValueError(f"{profile} {arch} requires the glibc {expected} packaging baseline")
    return expected


def deb_version(profile, version):
    return version + "~legacy1" if profile == "legacy-system" else version


def core_deb_filename(profile, arch, version):
    if not service_package(profile):
        raise ValueError(f"the {profile} profile has no core DEB")
    glibc_baseline(profile, arch, for_package=True)
    release_version = deb_version(profile, version).replace("~", "-")
    return f"bitnet-core_{release_version}_{arch}.deb"


def build_image(arch, baseline):
    if (arch, baseline) == ("i386", "2.27"):
        return BIONIC_I386_IMAGE
    return BUILD_IMAGES[baseline]


def package_assets(profile, arch, version, *, extras):
    glibc_baseline(profile, arch)
    if profile == "legacy-system":
        return (core_deb_filename(profile, arch, version),)
    if profile == "lite":
        return (f"bitnet-lite-{version}-linux-{arch}.tar.gz",)
    basic = (
        core_deb_filename(profile, arch, version),
        f"bitnet-gui_{version}_{arch}.deb",
        f"bitnet-user-{version}-linux-{arch}.tar.gz",
    )
    if extras:
        return (*basic, f"BitNet-{version}-linux-{arch}.AppImage", f"bitnet-{version}-1.{RPM_ARCHITECTURES[arch]}.rpm")
    return basic


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument(
        "query", choices=(
            "cargo-args", "applications", "programs", "core", "desktop", "glibc-baseline",
            "package-baseline", "target", "platform", "image", "cpu", "service-helper",
            "deb-version", "core-deb-filename", "deb-split-version", "assets",
        ),
    )
    parser.add_argument("arch", nargs="?")
    parser.add_argument("baseline", nargs="?", default="")
    args = parser.parse_args()
    if args.query in {"glibc-baseline", "package-baseline", "target", "platform", "image", "cpu", "assets"}:
        try:
            if args.query == "assets":
                if not args.baseline:
                    parser.error("assets requires a package version")
                result = " ".join(package_assets(args.profile, args.arch, args.baseline, extras=True))
            else:
                baseline = glibc_baseline(
                    args.profile, args.arch, args.baseline, for_package=args.query == "package-baseline",
                )
                result = {
                    "glibc-baseline": baseline, "package-baseline": baseline,
                    "target": RUST_TARGETS[args.arch], "platform": OCI_PLATFORMS[args.arch],
                    "image": build_image(args.arch, baseline), "cpu": CPU_BASELINES[args.arch],
                }[args.query]
        except ValueError as error:
            parser.error(str(error))
    elif args.query == "deb-version":
        if not args.arch or args.baseline:
            parser.error("deb-version requires a package version")
        result = deb_version(args.profile, args.arch)
    elif args.query == "core-deb-filename":
        if not args.baseline:
            parser.error("core-deb-filename requires an architecture and package version")
        try:
            result = core_deb_filename(args.profile, args.arch, args.baseline)
        except ValueError as error:
            parser.error(str(error))
    elif args.query == "deb-split-version":
        result = DEB_GUI_SPLIT_VERSION
    else:
        if args.arch is not None:
            parser.error("architecture and baseline are only used by glibc-baseline")
        values = {
            "cargo-args": cargo_args(args.profile),
            "applications": applications(args.profile),
            "programs": programs(args.profile),
            "core": LITE_APPLICATIONS,
            "desktop": DESKTOP_APPLICATIONS if args.profile == "full" else (),
            "service-helper": [SERVICE_HELPER] if service_package(args.profile) else [],
        }
        result = " ".join(values[args.query])
    print(result)


if __name__ == "__main__":
    main()
