#!/usr/bin/env python3
"""Validate hand-written BitNet notes, then publish only the verified download set."""

import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import release_artifacts as release
from release_targets import check_version, production_targets


LABELS = {
    "windows-x64": "Windows x64", "windows-x86": "Windows x86", "windows-arm64": "Windows ARM64",
    "macos-arm64": "macOS Apple Silicon", "macos-x86_64": "macOS Intel",
    "linux-amd64": "Linux amd64", "linux-arm64": "Linux arm64",
}
CJK = re.compile(r"[\u4e00-\u9fff]")
LINK = re.compile(r"\[[^\]\n]+\]\(([^()\s]+)\)")
PRERELEASES = frozenset({"0.2.8", "0.2.9", "0.3.7"})


def release_tag(version):
    check_version(version)
    return version if version == "0.2.8" else f"v{version}"


def table(section, first_column):
    """Accept a single GFM pipe table per section."""
    rows = [line.strip("|").split("|") for line in section.splitlines() if line.startswith("|")]
    rows = [[cell.strip() for cell in row] for row in rows]
    if (len(rows) < 3 or rows[0][0] != first_column or len(rows[0]) < 3
            or any(len(row) != len(rows[0]) or not all(row) for row in rows)
            or not all(re.fullmatch(r":?-{3,}:?", cell) for cell in rows[1])):
        raise ValueError(f"Missing or invalid {first_column} table")
    return rows[0], rows[2:]


def check_downloads(section, version, prefix):
    header, rows = table(section, "系统与架构")
    targets = {LABELS[t.id]: t for t in production_targets("final")}
    if (header != ["系统与架构", "推荐下载", "其他格式"]
            or len(rows) != len(targets) or {r[0] for r in rows} != set(targets)):
        raise ValueError("Download matrix must cover each approved architecture once")
    for label, preferred, other in rows:
        assets = targets[label].assets(version)
        wanted = {prefix + name for name in assets if not name.endswith(
            (".msi", "-Client.pkg", "-Service.pkg"))}
        recommended = {url for url in wanted if url.endswith((".deb", ".dmg")) or "/BitNetSetup-" in url}
        first = LINK.findall(preferred)
        alternatives = LINK.findall(other)
        if (not recommended or set(first) != recommended or set(first + alternatives) != wanted
                or len(first + alternatives) != len(wanted)):
            raise ValueError(f"Missing, duplicate, or incorrect download links for {label}")


def render_notes(args, *, if_present=False):
    if args.tag != release_tag(args.version) or not re.fullmatch(r"[0-9a-f]{40}", args.revision):
        raise ValueError("Release tag, commit or version mismatch")
    if args.prerelease is not None and args.prerelease != (args.version in PRERELEASES):
        raise ValueError("Release channel does not match the approved version")
    repo = "https://github.com/" + args.repository
    path = release.ROOT / ".github/releases" / f"{args.tag}.md"
    if if_present and not path.exists():
        return None
    text = path.read_text(encoding="utf-8").replace("{{REPO}}", repo).replace("{{REVISION}}", args.revision)
    validate_notes(text, args, repo)
    return text


def validate_notes(text, args, repo):
    if re.search(r"(?i)\{\{|\}\}|TODO|TBD|待填写|自动生成|what's changed|new contributors|"
                 r"build-(info|source)\.json|release-evidence|sbom\.cdx|/actions/runs/", text):
        raise ValueError("Unfinished notes, internal records, or generated changelog")
    parts = re.split(r"^## (.+)$", text, flags=re.MULTILINE)
    if (len(parts) != 9 or parts[0].strip() or parts[1] != "下载"
            or not re.fullmatch(r"从 \d+\.\d+\.(?:x|\d+) 到 " + re.escape(args.version), parts[3])
            or parts[5] != "升级与已知限制" or parts[7] != "文件校验"):
        raise ValueError("Expected Chinese download, comparison, upgrade and verification sections")
    downloads, changes, upgrade, checks = parts[2::2]
    channels = [name for name in ("预发布版", "正式版") if f"BitNet {args.version} {name}" in downloads]
    if (len(channels) != 1 or not CJK.search(upgrade)
            or (args.version in PRERELEASES) != (channels[0] == "预发布版")):
        raise ValueError("Check the release channel, version, and upgrade guidance")
    prefix = f"{repo}/releases/download/{args.tag}/"
    check_downloads(downloads, args.version, prefix)
    header, rows = table(changes, "功能")
    previous = parts[3].split()[1]
    previous_parts = tuple(map(int, previous.replace(".x", ".0").split(".")))
    if previous_parts <= (0, 3, 7) < tuple(map(int, args.version.split("."))):
        notice = downloads.rsplit("|", 1)[-1]
        if not all(word in notice for word in ("兼容", "数据", "备份")):
            raise ValueError("Describe compatibility and backups below the download table")
        for old, current in (("bitctl", "bitnet-cli"), ("bitengine", "bitnet-engine"), ("bitmaint", "bitnet-maint")):
            if old not in upgrade or current not in upgrade:
                raise ValueError(f"Document the command change from {old} to {current}")
    if (previous_parts >= tuple(map(int, args.version.split(".")))
            or previous not in header[1] or args.version not in header[2]
            or not all(CJK.search(cell) for row in rows for cell in row)):
        raise ValueError("Describe each change in Chinese and compare both versions")
    expected = {prefix + release.CHECKSUMS, prefix + release.CHECKSUM_SIGNATURE,
                f"{repo}/blob/{args.revision}/docs/bitnet-release.minisign2.pub"}
    if (set(LINK.findall(checks)) != expected or
            "minisign -Vm SHA256SUMS -x SHA256SUMS.minisig2 -p bitnet-release.minisign2.pub" not in checks):
        raise ValueError("Missing or incorrect verification instructions")
    allowed = {prefix + name for name in release.published_names(args.version)
               | {release.CHECKSUMS, release.CHECKSUM_SIGNATURE}}
    for url in LINK.findall(text):
        if "/releases/download/" in url and url not in allowed:
            raise ValueError("Download URL outside this release")


def gh(*args):
    return subprocess.check_output(["gh", *map(str, args)], timeout=900)


def check_remote_tag(args):
    # Resolve the exact tag ref (a branch can have the same name) and peel annotated tags.
    git = f"repos/{args.repository}/git"
    obj = json.loads(gh("api", f"{git}/ref/tags/{args.tag}"))["object"]
    while obj["type"] == "tag":
        obj = json.loads(gh("api", f"{git}/tags/{obj['sha']}"))["object"]
    if obj["type"] != "commit" or obj["sha"] != args.revision:
        raise ValueError("Remote tag no longer points at the verified commit")


def existing_release(args):
    # List with the publisher's token so drafts are included. A failed lookup
    # must abort, not be mistaken for permission to create another release.
    query = f".[] | select(.tag_name == {json.dumps(args.tag)}) | .id"
    ids = gh("api", "--paginate", f"repos/{args.repository}/releases?per_page=100",
             "--jq", query).split()
    if len(ids) > 1:
        raise ValueError("Multiple releases or drafts use the same tag")
    return int(ids[0]) if ids else None


def check_github(args, notes, directory, *, release_id, draft=None):
    endpoint = f"repos/{args.repository}/releases/{release_id}"
    state = json.loads(gh("api", endpoint))
    if (state["tag_name"] != args.tag or state["id"] != release_id
            or not isinstance(state["draft"], bool) or (draft is not None and state["draft"] is not draft)
            or state["prerelease"] is not args.prerelease
            or (state["body"] or "").replace("\r\n", "\n").strip() != notes.strip()):
        raise ValueError("Remote tag, channel, draft status or release notes differ")
    inventory = directory / "uploaded.tsv"
    inventory.write_bytes(gh("api", "--paginate", f"{endpoint}/assets",
                             "--jq", ".[] | [.name, .digest, .state] | @tsv"))
    release.verify_uploaded(args.directory, inventory)
    check_remote_tag(args)
    if not state["draft"]:
        pages = json.loads(gh("release", "list", "--repo", args.repository, "--limit", "100",
                              "--json", "tagName,isLatest"))
        if not any(r["tagName"] == args.tag and r["isLatest"] is (not args.prerelease) for r in pages):
            raise ValueError("Check the Latest flag of the published release")
        gh("release", "download", args.tag, "--repo", args.repository, "--dir", directory,
           "--pattern", release.CHECKSUMS, "--pattern", release.CHECKSUM_SIGNATURE)
        release.verify_signature(directory / release.CHECKSUMS, release.RELEASE_KEY,
                                 release.checksum_comment(args), ".minisig2")
        for name in (release.CHECKSUMS, release.CHECKSUM_SIGNATURE):
            if (directory / name).read_bytes() != (args.directory / name).read_bytes():
                raise ValueError(f"Published {name} differs from the signed copy")
    return state["draft"]


def publish(args, notes):
    release.provisioned_key()
    release.verify_release(args, release.RELEASE_KEY)
    names = release.published_names(args.version) | {release.CHECKSUMS, release.CHECKSUM_SIGNATURE}
    flags = ["--prerelease"] if args.prerelease else []
    scratch_root = release.ROOT / ".local"
    scratch_root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch_root) as scratch:
        directory = Path(scratch)
        release_id = existing_release(args)
        creating = release_id is None
        if creating:
            check_remote_tag(args)
            body = directory / "release-notes.md"
            body.write_text(notes, encoding="utf-8", newline="\n")
            gh("release", "create", args.tag, "--repo", args.repository, "--draft", "--verify-tag",
               "--notes-file", body, *flags, *(args.directory / name for name in sorted(names)))
            release_id = existing_release(args)
            if release_id is None:
                raise ValueError("Created draft not found on GitHub")
        is_draft = check_github(args, notes, directory, release_id=release_id, draft=True if creating else None)
        if is_draft:
            # Publish exactly the draft whose contents we checked, even on a retry.
            gh("api", "--method", "PATCH", f"repos/{args.repository}/releases/{release_id}",
               "-F", "draft=false", "-f", f"make_latest={str(not args.prerelease).lower()}")
            check_github(args, notes, directory, release_id=release_id, draft=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["check", "publish"])
    parser.add_argument("--version", required=True)
    parser.add_argument("--tag")
    parser.add_argument("--if-present", action="store_true", help="Branch CI only: check an existing version draft")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--prerelease", choices=["true", "false"])
    parser.add_argument("--directory", type=Path)
    parser.add_argument("--audit", type=Path)
    args = parser.parse_args()
    args.repository = os.environ.get("GITHUB_REPOSITORY", "KJH-x/bitnet")
    if args.prerelease is not None:
        args.prerelease = args.prerelease == "true"
    try:
        if args.if_present:
            if args.action != "check" or args.tag is not None:
                raise ValueError("--if-present is restricted to branch checks without a release tag")
            args.tag = release_tag(args.version)
        notes = render_notes(args, if_present=args.if_present)
        if args.action == "check" and notes is not None:
            print(f"prerelease={str(args.version in PRERELEASES).lower()}")
        if args.action == "publish":
            args.run_id = os.environ["GITHUB_RUN_ID"]
            if not args.directory or not args.audit or not args.run_id.isdecimal() or args.prerelease is None:
                raise ValueError("Missing release directory, audit directory, workflow run or channel")
            if (os.environ["GITHUB_REF"] != f"refs/tags/{args.tag}"
                    or subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() != args.revision):
                raise ValueError("Publishing requires the verified tag and checkout")
            publish(args, notes)
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
