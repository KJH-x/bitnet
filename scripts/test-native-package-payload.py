#!/usr/bin/env python3
"""Exercise detached native handoffs using synthetic bytes and a mocked verifier."""
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
import zipfile
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("native-package-payload.py")
SPEC = importlib.util.spec_from_file_location("native_package_payload", SCRIPT)
PAYLOAD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PAYLOAD)
TEST_ROOT = SCRIPT.resolve().parents[1] / "target"


class TestNativeHandoff(unittest.TestCase):
    def setUp(self):
        TEST_ROOT.mkdir(exist_ok=True)
        directory = tempfile.TemporaryDirectory(prefix="native-handoff-test-", dir=TEST_ROOT)
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.input = self.root / "input"
        self.output = self.root / "output"
        self.input.mkdir()
        self.version = "0.2.7"

    def create_payload(self, platform):
        for name in (*PAYLOAD.binary_names(platform), PAYLOAD.SOURCE_RECORD):
            (self.input / name).write_bytes(f"fixture {name}".encode())
        (self.input / "unrelated").write_bytes(b"unrelated")

    def write_assets(self, platform, arch, phase):
        names = PAYLOAD.signed_inputs(platform, arch, self.version, phase)
        for name in names:
            (self.input / name).write_bytes(f"fixture {name}".encode())
            comment = f"BitNet {self.version} {platform} {arch} {name}"
            (self.input / f"{name}.minisig").write_text(
                "untrusted comment: fixture\nsignature\n"
                f"trusted comment: {comment}\n",
                encoding="utf-8",
            )
        return names

    def import_assets(self, platform, arch, phase):
        PAYLOAD.import_signed(
            platform, arch, self.version, phase, self.input, self.output,
            "minisign", self.root / "fixture.pub",
        )

    def test_stages_only_fixed_payload_and_checks_all_bytes(self):
        for platform, arch in (("windows", "x64"), ("macos", "x86_64")):
            with self.subTest(platform=platform):
                self.input = self.root / f"{platform}-input"
                self.output = self.root / f"{platform}-output"
                self.input.mkdir()
                self.create_payload(platform)
                old = "bitengine.exe" if platform == "windows" else "bitkeychain"
                (self.input / old).write_bytes(b"stale build")
                PAYLOAD.stage_payload(platform, arch, self.input, self.output)
                self.assertFalse((self.output / "unrelated").exists())
                self.assertFalse((self.output / old).exists())
                PAYLOAD.verify_payload(platform, arch, self.output)
                (self.output / old).write_bytes(b"unexpected")
                with self.assertRaisesRegex(ValueError, "Unexpected files"):
                    PAYLOAD.verify_payload(platform, arch, self.output)
                (self.output / old).unlink()
                first = self.output / PAYLOAD.binary_names(platform)[0]
                first.write_bytes(first.read_bytes().replace(b"fixture", b"changed"))
                with self.assertRaisesRegex(ValueError, "do not match"):
                    PAYLOAD.verify_payload(platform, arch, self.output)

    def test_signed_dependencies_differ_by_platform_and_phase(self):
        for platform, arch, phase, count in (
            ("windows", "x64", "clients", 1),
            ("windows", "arm64", "final", 3),
            ("macos", "arm64", "final", 1),
        ):
            with self.subTest(platform=platform, phase=phase):
                self.input = self.root / f"{platform}-{phase}-input"
                self.output = self.root / f"{platform}-{phase}-output"
                self.input.mkdir()
                names = self.write_assets(platform, arch, phase)
                with patch.object(PAYLOAD.subprocess, "run") as verify:
                    self.import_assets(platform, arch, phase)
                self.assertEqual(len(names), count)
                self.assertEqual(verify.call_count, count)
                self.assertEqual(
                    {file.name for file in self.output.iterdir()},
                    {filename for name in names for filename in (name, f"{name}.minisig")},
                )
                for call in verify.call_args_list:
                    self.assertEqual(call.args[0][:2], ["minisign", "-Vq"])
                    self.assertTrue(call.kwargs["check"])

    def test_rejects_wrong_signed_identity_without_leaving_assembly_inputs(self):
        first = self.write_assets("windows", "x86", "final")[0]
        signature = (self.input / f"{first}.minisig")
        signature.write_text(signature.read_text().replace("windows x86 ", "windows x64 "), encoding="utf-8")
        with patch.object(PAYLOAD.subprocess, "run"):
            with self.assertRaisesRegex(ValueError, "another release identity"):
                self.import_assets("windows", "x86", "final")
        self.assertEqual(list(self.output.iterdir()), [])

    def test_windows_zip_preserves_service_pair_and_excludes_portable_marker(self):
        service = self.input / "BitNet-0.2.7-windows-x64-Service.msi"
        service.write_bytes(b"trusted msi")
        service.with_suffix(".msi.minisig").write_bytes(b"signature")
        archive = self.root / "fixture.zip"
        files = {"packages/Service.msi": b"trusted msi", "packages/Service.msi.minisig": b"signature"}
        files.update({name: b"exe" for name in PAYLOAD.binary_names("windows")})
        for extra, missing, reject in [
            ({}, None, None),
            ({"bitctl.exe": b"old"}, "bitnet-cli.exe", "executable set"),
            ({"bitmaint.exe": b"old"}, None, "executable set"),
            ({}, "bitnet-engine.exe", "executable set"),
            ({"BitNet.Portable": b""}, None, "Unexpected"),
            ({"packages/Service.msi": b"altered msi"}, None, "Changed"),
            ({"packages/Service.msi.minisig": b"incorrect"}, None, "Changed"),
            ({}, "packages/Service.msi", "Missing"),
            ({}, "packages/Service.msi.minisig", "Missing"),
        ]:
            with self.subTest(extra=extra, missing=missing):
                with zipfile.ZipFile(archive, "w") as z:
                    for name, value in (files | extra).items():
                        if name != missing:
                            z.writestr(name, value)
                if reject:
                    with self.assertRaisesRegex(ValueError, reject):
                        PAYLOAD.verify_windows_zip(archive, service)
                else:
                    PAYLOAD.verify_windows_zip(archive, service)

    def test_rejects_invalid_signature_and_oversized_file(self):
        first = self.write_assets("macos", "arm64", "final")[0]
        with patch.object(PAYLOAD.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "minisign")):
            with self.assertRaises(subprocess.CalledProcessError):
                self.import_assets("macos", "arm64", "final")
        self.assertEqual(list(self.output.iterdir()), [])
        (self.input / f"{first}.minisig").write_bytes(b"x" * (PAYLOAD.SIGNATURE_LIMIT + 1))
        with patch.object(PAYLOAD.subprocess, "run") as verify:
            with self.assertRaisesRegex(ValueError, "oversized"):
                self.import_assets("macos", "arm64", "final")
        verify.assert_not_called()
        self.assertEqual(list(self.output.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
