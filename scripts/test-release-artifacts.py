#!/usr/bin/env python3
"""Exercise release matrix and staged signing validation with inert fixtures."""

import base64
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import release_artifacts as release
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
                               revision="b" * 40, run_id="127")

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

    def test_staged_signatures_and_release_manifest(self):
        for stage in ("service", "clients"):
            signer = self.args(self.stage(stage), self.root / ("signed-" + stage), stage)
            release.sign(signer, SOURCE, self.public, None)
            for target in production_targets(stage):
                for name in target.assets(VERSION, stage):
                    release.verify_signature(signer.output / target.id / name, self.public,
                                             release.signing_comment(VERSION, target, name))

        signer = self.args(self.stage("final"), self.root / "signed")
        release.sign(signer, SOURCE, self.public, None)
        collector = self.args(signer.output, self.root / "release")
        release.collect(collector, SOURCE, self.public, None)
        verifier = self.args(collector.output, None)
        release.verify_release(verifier, self.public)
        self.assertEqual(
            {item.name for item in collector.output.iterdir() if ".minisig" in item.name},
            {"SHA256SUMS.minisig2"},
        )
        verifier.run_id = "128"
        with self.assertRaisesRegex(ValueError, "different commit or workflow run"):
            release.verify_release(verifier, self.public)
        verifier.run_id = "127"
        package = collector.output / BY_ID["windows-x64"].assets(VERSION)[0]
        package.write_text("changed", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "checksum file"):
            release.verify_release(verifier, self.public)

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
