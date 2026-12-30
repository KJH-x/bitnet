#!/usr/bin/env python3
"""Exercise release matrix and staged signing validation with inert fixtures."""

import base64
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import release_artifacts as release
import release_page as page
from release_targets import BY_ID, TARGETS, matrix, production_targets


KEY = base64.b64encode(b"SL" + b"0" * 40).decode()
VERSION = "0.2.8"
SOURCE = {"source_sha256": "a" * 64, "files": 1, "algorithm": "sha256"}


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        scratch = release.ROOT / ".local"
        scratch.mkdir(exist_ok=True)
        temporary = tempfile.TemporaryDirectory(dir=scratch)
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        environment = patch.dict(os.environ, {"BITNET_SIGNING_PUBLIC": KEY})
        self.addCleanup(environment.stop)
        environment.start()
        minisign = patch.object(release, "run_minisign", self.fake_minisign)
        self.addCleanup(minisign.stop)
        minisign.start()
        self.public = self.root / "actual.pub"
        self.public.write_text(f"{KEY}\n", encoding="ascii")

    def args(self, directory, output, stage="final"):
        return SimpleNamespace(directory=directory, output=output, stage=stage, version=VERSION,
                               revision="b" * 40, run_id="127", audit=self.root / "audit")

    def fake_minisign(self, command, asset, *arguments):
        values = dict(zip(arguments[::2], arguments[1::2]))
        signature = Path(values.get("-x", str(asset) + ".minisig"))
        if command == "-Sm":
            comment = values.get("-t", "fixture")
            packet = b"SL" + b"0" * 8 + bytes.fromhex(release.sha(asset)) + b"\0" * (7856 - 32)
            signature.write_text(f"untrusted comment: fixture\n{base64.b64encode(packet).decode()}\n"
                                 f"trusted comment: {comment}\n", encoding="ascii")
        elif base64.b64decode(signature.read_text(encoding="ascii").splitlines()[1])[10:42].hex() != release.sha(asset):
            raise ValueError("Fixture signature does not match")

    def stage(self, stage):
        root = self.root / ("input-" + stage)
        root.mkdir()
        for target in production_targets(stage):
            directory = root / f"{stage}-{target.id}"
            directory.mkdir()
            for name in target.assets(VERSION, stage):
                (directory / name).write_text(name, encoding="ascii")
            if stage == "final":
                release.write_json(directory / "build-source.json", SOURCE)
                release.write_json(directory / "build-info.json", {
                    "version": VERSION, "os": target.platform, "arch": target.arch, "profile": target.profile,
                    "target": target.rust_target, "rustc": "fixture", "source_sha256": SOURCE["source_sha256"],
                    "build_inputs_sha256": "c" * 64,
                })
                release.write_json(directory / release.SBOM, {"bomFormat": "CycloneDX"})
                for sig in release.retained_signatures(target, stage, VERSION):
                    name = sig.removesuffix(".minisig")
                    self.fake_minisign("-Sm", directory / name, "-t", release.signing_comment(VERSION, target, name))
            files = release.files_at(directory)
            evidence = release.evidence_for(target, self.args(root, None, stage), SOURCE, files)
            release.write_json(directory / release.EVIDENCE, evidence)
        return root

    def test_targets_gate_production_and_keep_current_names(self):
        self.assertEqual(len(TARGETS), 13)
        self.assertEqual(len(production_targets("final")), 7)
        self.assertEqual(sum(len(target.assets(VERSION)) for target in TARGETS), 44)
        self.assertEqual(len(production_targets("service")), 5)
        self.assertEqual(len(production_targets("clients")), 3)
        self.assertEqual(BY_ID["linux-amd64"].assets(VERSION)[0], "bitnet-core_0.2.8_amd64.deb")
        i386_checks = matrix("check", "linux", "i386", "lite")
        self.assertEqual({row["abi"] for row in i386_checks}, {"2.27", "2.36"})
        self.assertEqual(len({row["id"] for row in i386_checks}), 2)
        self.assertEqual(matrix("development", "linux", "i386", "lite")[0]["abi"], "2.27")
        self.assertEqual(matrix("development", "macos", "x86_64", canary=True)[0]["runner"], "macos-26-intel")
        with self.assertRaises(ValueError):
            matrix("production", "linux", profile="legacy-system")

    def test_reviewed_notes_and_channel(self):
        args = SimpleNamespace(repository="KJH-x/bitnet", tag="v0.3.7", version="0.3.7",
                               revision="a" * 40, prerelease=True)
        notes = page.render_notes(args)
        repo = f"https://github.com/{args.repository}"
        self.assertEqual(notes.count("/releases/download/v0.3.7/"), 27)
        self.assertIn(f"/blob/{args.revision}/docs/bitnet-release.minisign2.pub", notes)
        args.prerelease = False
        with self.assertRaisesRegex(ValueError, "channel"):
            page.render_notes(args)
        with self.assertRaisesRegex(ValueError, "channel"):
            page.validate_notes(notes.replace("预发布版", "正式版"), args, repo)
        args.prerelease = True
        for old, bad in (
            ("## 下载", "## What's Changed"),
            ("| 功能 |", "| 主题 |"),
            ("| Windows x64 |", "| Windows x86 |"),
            ("BitNetSetup-0.3.7-windows-x64.exe", "BitNetSetup-0.3.7-windows-x86.exe"),
            ("v0.3.7/bitnet-core", "v0.2.9/bitnet-core"),
            ("Linux amd64", "Linux arm64"),
            ("从 0.2.x 到", "从 0.3.7 到"),
            ("升级与已知限制", "升级"),
            ("SHA256SUMS.minisig2", "SHA256SUMS.minisig"),
            ("minisign -Vm", "TODO"),
            ("项目公钥", "release-evidence.json"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                page.validate_notes(notes.replace(old, bad), args, repo)
        args.version = "0.3.8"
        with self.assertRaisesRegex(ValueError, "tag"):
            page.render_notes(args)
        args.tag = "v0.3.8"
        args.prerelease = False
        with patch.object(release, "ROOT", self.root), self.assertRaises(FileNotFoundError):
            page.render_notes(args)

    def test_branch_and_tag_use_the_same_channel_and_version(self):
        self.assertEqual(page.release_tag("0.2.8"), "0.2.8")
        self.assertEqual(page.release_tag("0.2.9"), "v0.2.9")
        self.assertEqual(page.release_tag("0.3.7"), "v0.3.7")
        source = (release.ROOT / ".github/releases/v0.3.7.md").read_text(encoding="utf-8")
        draft = self.root / ".github/releases/v1.2.3.md"
        draft.parent.mkdir(parents=True)

        def invoke(*flags, mode="check"):
            argv = ["release_page.py", mode, "--version", "1.2.3", "--revision", "c" * 40, *flags]
            with patch.object(release, "ROOT", self.root), patch.object(sys, "argv", argv), \
                    patch.object(sys, "stdout", io.StringIO()) as output, patch.object(sys, "stderr", io.StringIO()):
                page.main()
                return output.getvalue()

        self.assertEqual(invoke("--if-present"), "")
        for flags in ((), ("--tag", "v1.2.3"), ("--tag", "v1.2.3", "--if-present")):
            with self.assertRaises(SystemExit):
                invoke(*flags)
        with self.assertRaises(SystemExit):
            invoke("--if-present", mode="publish")
        source = source.replace("0.3.7", "1.2.3")
        draft.write_text(source, encoding="utf-8")
        for flags in (("--if-present",), ("--tag", "v1.2.3")):
            with self.assertRaises(SystemExit):
                invoke(*flags)
        source = source.replace("预发布版", "正式版")
        draft.write_text(source, encoding="utf-8")
        with self.assertRaises(SystemExit):
            invoke("--if-present")
        source = source.replace("## 从", "请留意兼容性，提前备份数据。\n\n## 从")
        draft.write_text(source, encoding="utf-8")
        with self.assertRaises(SystemExit):
            invoke("--if-present")
        source = source.replace("## 升级与已知限制", "## 升级与已知限制\n\n"
                                "bitctl → bitnet-cli、bitengine → bitnet-engine、bitmaint → bitnet-maint。")
        draft.write_text(source, encoding="utf-8")
        self.assertEqual(invoke("--if-present"), "prerelease=false\n")
        self.assertEqual(invoke("--tag", "v1.2.3"), "prerelease=false\n")
        with self.assertRaises(SystemExit):
            invoke("--tag", "v1.2.3", "--prerelease", "true")

    def test_publisher_resumes_only_the_verified_draft_and_rechecks_live_page(self):
        args = self.collected()
        args.repository, args.tag, args.prerelease = "KJH-x/bitnet", page.release_tag(VERSION), True
        notes = "## 下载\n\n验证中文正文与原稿一致。\n"
        files = release.files_at(args.directory)
        inventory = "".join(f"{name}\tsha256:{release.sha(file)}\tuploaded\n"
                            for name, file in files.items())
        actions = []
        remote = SimpleNamespace(draft=None, body="Unexpected generated notes", latest=False,
                                 revision=args.revision, release_id=123)

        def mock_gh(*command):
            api = f"repos/{args.repository}"
            if command[0] == "api":
                if command[1] == "--method":
                    self.assertEqual(command[2:], ("PATCH", f"{api}/releases/123", "-F", "draft=false",
                                                   "-f", "make_latest=false"))
                    self.assertTrue(remote.draft)
                    remote.draft = False
                    actions.append("edit")
                    return b""
                if command[1] == f"{api}/git/ref/tags/{args.tag}":
                    return json.dumps({"object": {"type": "tag", "sha": "a" * 40}})
                if command[1] == f"{api}/git/tags/{'a' * 40}":
                    return json.dumps({"object": {"type": "commit", "sha": remote.revision}})
                if command[1] == f"{api}/releases/123":
                    actions.append("view")
                    return json.dumps({"tag_name": args.tag, "draft": remote.draft, "prerelease": True,
                                       "id": remote.release_id, "body": remote.body})
                self.assertEqual(command[1], "--paginate")
                if command[2] == f"{api}/releases?per_page=100":
                    self.assertIn(f'.tag_name == "{args.tag}"', command[-1])
                    return b"" if remote.draft is None else b"123\n"
                self.assertEqual(command[2], f"{api}/releases/123/assets")
                return inventory.encode()
            action = command[1]
            actions.append(action)
            if action == "create":
                self.assertIsNone(remote.draft)
                remote.draft = True
                self.assertIn("--draft", command)
                self.assertIn("--verify-tag", command)
                self.assertIn("--prerelease", command)
                self.assertNotIn("--generate-notes", command)
                self.assertEqual(command[command.index("--notes-file") + 1].read_text("utf-8"), notes)
                self.assertEqual(set(command[-40:]), set(files.values()))
            elif action == "list":
                return json.dumps([{"tagName": args.tag, "isLatest": remote.latest}])
            elif action == "download":
                destination = command[command.index("--dir") + 1]
                for name in (release.CHECKSUMS, release.CHECKSUM_SIGNATURE):
                    (destination / name).write_bytes(files[name].read_bytes())
            else:
                self.fail(f"Unknown command {action}")

        with patch.object(release, "RELEASE_KEY", self.public), patch.object(page, "gh", mock_gh):
            remote.revision = "d" * 40
            with self.assertRaisesRegex(ValueError, "Remote tag"):
                page.publish(args, notes)
            self.assertEqual(actions, [])
            remote.revision = args.revision
            with self.assertRaisesRegex(ValueError, "notes differ"):
                page.publish(args, notes)
            self.assertEqual(actions, ["create", "view"])
            actions.clear()
            remote.body = notes
            remote.revision = "d" * 40
            with self.assertRaisesRegex(ValueError, "Remote tag"):
                page.publish(args, notes)
            self.assertEqual(actions, ["view"])
            remote.revision = args.revision
            remote.release_id = 456
            with self.assertRaisesRegex(ValueError, "notes differ"):
                page.publish(args, notes)
            self.assertTrue(remote.draft)
            remote.release_id = 123
            actions.clear()
            page.publish(args, notes)
            self.assertEqual(actions, ["view", "edit", "view", "list", "download"])
            actions.clear()
            remote.latest = True
            with self.assertRaisesRegex(ValueError, "Latest"):
                page.publish(args, notes)
            self.assertEqual(actions, ["view", "list"])
            actions.clear()
            remote.latest = False
            page.publish(args, notes)
            self.assertEqual(actions, ["view", "list", "download"])
            actions.clear()
            remote.draft = None
            page.publish(args, notes)
            self.assertEqual(actions, ["create", "view", "edit", "view", "list", "download"])
            actions.clear()
            inventory += "release-evidence.json\tsha256:unrelated\tuploaded\n"
            with self.assertRaisesRegex(ValueError, "asset names"):
                page.publish(args, notes)
            self.assertNotIn("edit", actions)
            actions.clear()
            (args.directory / "release-evidence.json").write_bytes(b"internal")
            with self.assertRaisesRegex(ValueError, "Wrong files"):
                page.publish(args, notes)
            self.assertEqual(actions, [])

    def test_publisher_rejects_duplicate_pages_and_wrong_lightweight_tag(self):
        args = SimpleNamespace(repository="KJH-x/bitnet", tag="v0.3.7", revision="c" * 40)
        with patch.object(page, "gh", return_value=b"123\n456\n"), self.assertRaisesRegex(ValueError, "Multiple"):
            page.existing_release(args)
        with patch.object(page, "gh", side_effect=OSError("unavailable")), self.assertRaises(OSError):
            page.existing_release(args)
        for revision in (args.revision, "d" * 40):
            info = json.dumps({"object": {"type": "commit", "sha": revision}})
            with patch.object(page, "gh", return_value=info):
                if revision == args.revision:
                    page.check_remote_tag(args)
                else:
                    with self.assertRaisesRegex(ValueError, "Remote tag"):
                        page.check_remote_tag(args)

    def test_rejects_normalized_missing_or_changed_remote_assets(self):
        directory = self.root / "release"
        directory.mkdir()
        asset = directory / "BitNet-fixture.deb"
        asset.write_bytes(b"verified release bytes")
        inventory = self.root / "remote.tsv"
        digest = release.sha(asset)
        inventory.write_text(f"{asset.name}\tsha256:{digest}\tuploaded\n", encoding="ascii")
        release.verify_uploaded(directory, inventory)
        inventory.write_text(f"{asset.name}\tsha256:{'0' * 64}\tuploaded\n", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "asset digest"):
            release.verify_uploaded(directory, inventory)
        inventory.write_text(f"renamed.deb\tsha256:{digest}\tuploaded\n", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "asset names"):
            release.verify_uploaded(directory, inventory)

    def test_staged_signatures(self):
        for stage in ("service", "clients"):
            signer = self.args(self.stage(stage), self.root / ("signed-" + stage), stage)
            release.sign(signer, SOURCE, self.public, None)
            for target in production_targets(stage):
                for name in target.assets(VERSION, stage):
                    release.verify_signature(signer.output / target.id / name, self.public,
                                             release.signing_comment(VERSION, target, name))

    def collected(self):
        signer = self.args(self.stage("final"), self.root / "signed")
        release.sign(signer, SOURCE, self.public, None)
        collector = self.args(signer.output, self.root / "release")
        release.collect(collector, SOURCE, self.public, None)
        verifier = self.args(collector.output, None)
        release.verify_release(verifier, self.public)
        return verifier

    def test_public_manifest_and_internal_evidence_are_disjoint(self):
        verifier = self.collected()
        assets = {name for target in production_targets("final") for name in target.assets(VERSION)}
        self.assertEqual(len(assets), 38)
        self.assertEqual(set(release.files_at(verifier.directory)), assets | {"SHA256SUMS", "SHA256SUMS.minisig2"})
        rows = (verifier.directory / "SHA256SUMS").read_text("ascii").splitlines()
        self.assertEqual(len(rows), 38)
        self.assertEqual({line[66:] for line in rows}, assets)
        self.assertEqual(len(list(verifier.audit.glob("*.json"))), 28)
        self.assertTrue((verifier.audit / "windows-x86-sbom.cdx.json").is_file())
        for file in ("release-evidence.json", "build-info.json", "sbom.cdx.json", "release.log"):
            junk = verifier.directory / file
            junk.write_bytes(b"internal only")
            with self.assertRaisesRegex(ValueError, "Wrong files"):
                release.verify_release(verifier, self.public)
            junk.unlink()

    def test_rejects_wrong_run_or_changed_packages(self):
        verifier = self.collected()
        verifier.run_id = "128"
        with self.assertRaisesRegex(ValueError, "trusted comment"):
            release.verify_release(verifier, self.public)
        verifier.run_id = "127"
        package = verifier.directory / BY_ID["windows-x64"].assets(VERSION)[0]
        package.write_text("changed", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "checksum file"):
            release.verify_release(verifier, self.public)

    def test_internal_evidence_is_signed_and_bound_to_public_pair(self):
        verifier = self.collected()
        report = verifier.audit / "windows-x64-release-evidence.json"
        original = report.read_bytes()
        report.write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "Internal evidence"):
            release.verify_release(verifier, self.public)
        report.write_bytes(original)
        # Replace a public package and sign its new manifest without updating the audit.
        files = {name: verifier.directory / name for name in release.published_names(VERSION)}
        next(iter(files.values())).write_bytes(b"replacement")
        release.sign_manifest(verifier.directory / release.CHECKSUMS, files,
                              release.checksum_comment(verifier), self.public, None)
        with self.assertRaisesRegex(ValueError, "Internal evidence"):
            release.verify_release(verifier, self.public)
        report.unlink()
        with self.assertRaisesRegex(ValueError, "Wrong files"):
            release.verify_release(verifier, self.public)

    def test_injected_input_fails_collection(self):
        signer = self.args(self.stage("final"), self.root / "signed")
        release.sign(signer, SOURCE, self.public, None)
        (signer.output / "windows-x64" / "unexpected.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "unexpected"):
            release.collect(self.args(signer.output, self.root / "release"), SOURCE, self.public, None)
        self.assertFalse((self.root / "release" / release.CHECKSUMS).exists())

    def test_rejects_injection_and_wrong_run_before_signing(self):
        root = self.stage("service")
        target = BY_ID["windows-x64"]
        location = root / f"service-{target.id}"
        extra = location / "execute.ps1"
        extra.write_text("fixture", encoding="ascii")
        args = self.args(root, self.root / "unused", "service")
        with self.assertRaisesRegex(ValueError, "unexpected"):
            release.sign(args, SOURCE, self.public, None)
        extra.unlink()
        args.run_id = "128"
        with self.assertRaisesRegex(ValueError, "evidence mismatch"):
            release.sign(args, SOURCE, self.public, None)
        self.assertFalse(args.output.exists())

    def test_development_outputs_require_every_declared_file(self):
        target = BY_ID["linux-i386-lite"]
        version = "0.2.8-alpha"
        name, = target.assets(version)
        directory = self.root / "developer"
        directory.mkdir()
        asset = directory / name
        asset.write_bytes(b"fixture")
        release.write_json(directory / "build-source.json", SOURCE)
        release.write_json(directory / "build-info.json", {
            "version": version, "arch": target.arch, "target": target.rust_target,
            "profile": target.profile, "rustc": "fixture", "source_sha256": SOURCE["source_sha256"],
        })
        (directory / "SHA256SUMS").write_text(f"{release.sha(asset)}  {name}\n", encoding="ascii")
        args = SimpleNamespace(directory=directory, version=version, target=target.id)
        with self.assertRaisesRegex(ValueError, "missing"):
            release.verify_development(args, SOURCE)
        asset.with_name(name + ".minisig").write_text("fixture", encoding="ascii")
        release.verify_development(args, SOURCE)
        asset.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "checksums"):
            release.verify_development(args, SOURCE)

    def test_sbom_declares_the_dependency_and_exact_archives(self):
        target = BY_ID["linux-i386-lite"]
        name = target.assets(VERSION)[0]
        package = self.root / name
        package.write_bytes(b"archive fixture")
        report = release.make_sbom({
            "target": target.rust_target, "scope": "build and runtime",
            "packages": [{"name": "fixture", "version": "1", "source": "registry", "spdx": "MIT"}],
        }, target, VERSION, {name: package}, {"openssl": {"version": "3.6.3", "source": "cargo-vendored"}})
        self.assertEqual(report["bomFormat"], "CycloneDX")
        self.assertEqual([entry["name"] for entry in report["components"]], ["fixture", "OpenSSL", name])
        self.assertEqual(report["components"][-1]["hashes"][0]["content"], release.sha(package))


if __name__ == "__main__":
    unittest.main()
