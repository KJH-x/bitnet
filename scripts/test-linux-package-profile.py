#!/usr/bin/env python3
"""Validate Linux package selections and ABI checks without building release assets."""

import hashlib
import importlib.util
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import package_profile as profile


SCRIPTS = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("check_unix_payload", SCRIPTS / "check-unix-payload.py")
PAYLOAD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PAYLOAD)


class ProfileTests(unittest.TestCase):
    def setUp(self):
        local = SCRIPTS.parent / ".local"
        local.mkdir(exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(prefix="payload-tests-", dir=local)
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for program in profile.programs("lite"):
            self.write_header(self.bin / program, 2, 62)

    @staticmethod
    def write_header(path, elf_class, machine):
        identity = b"\x7fELF" + bytes((elf_class, 1, 1)) + b"\0" * 9
        path.write_bytes(identity + b"\x03\0" + machine.to_bytes(2, "little"))

    def inspect_lite(self, glibc="2.27", libraries=("libc.so.6",), arch="amd64", baseline="2.27", snapshot=None):
        dynamic = "\n".join(f" (NEEDED) Shared library: [{name}]" for name in libraries)
        with patch.object(PAYLOAD, "inspect", side_effect=[f"GLIBC_{glibc}", dynamic] * len(profile.LITE_APPLICATIONS)):
            return PAYLOAD.verify_payload("linux", arch, baseline, self.bin, "lite", snapshot)

    def test_lite_cargo_args_have_five_programs_and_no_desktop_roots(self):
        self.assertEqual(tuple(profile.LITE_APPLICATIONS), ("bitengine", "bitctl", "bitmaint", "bitnet-tui", "bitnet-web"))
        self.assertEqual(profile.cargo_packages("lite"), ["bitnet-runtime", "bitnet-cli", "bitnet-tui", "bitnet-web"])
        self.assertEqual(profile.cargo_features("lite"), ["-F", "bitnet-runtime/vendored-openssl"])
        self.assertIn("bitnet-platform", profile.cargo_packages("legacy-system"))
        self.assertNotIn(profile.SERVICE_HELPER, profile.programs("lite"))
        self.assertIn(profile.SERVICE_HELPER, profile.programs("full"))
        self.assertNotIn("bitnet-gui", profile.programs("legacy-system"))

    def test_lite_rejects_an_unexpected_desktop_binary_or_service_helper(self):
        for program in ("bitnet-gui", "bitnet-tray", profile.SERVICE_HELPER):
            with self.subTest(program=program):
                extra = self.bin / program
                extra.touch()
                with self.assertRaisesRegex(ValueError, "unexpected program"):
                    self.inspect_lite()
                extra.unlink()

    def test_lite_fails_if_tui_or_web_is_missing(self):
        for program in ("bitnet-tui", "bitnet-web"):
            with self.subTest(program=program):
                path = self.bin / program
                path.unlink()
                with self.assertRaisesRegex(ValueError, program):
                    self.inspect_lite()
                self.write_header(path, 2, 62)

    def test_lite_rejects_wrong_architecture_or_newer_glibc(self):
        with self.assertRaisesRegex(ValueError, "requires glibc 2.28"):
            self.inspect_lite(glibc="2.28")
        with self.assertRaisesRegex(ValueError, "requires the glibc 2.27 packaging baseline"):
            self.inspect_lite(baseline="2.28")
        with self.assertRaisesRegex(ValueError, "not an ELF executable for i386"):
            self.inspect_lite(arch="i386", baseline="2.36")
        for path in self.bin.iterdir():
            self.write_header(path, 1, 3)
        report = self.inspect_lite(arch="i386", baseline="2.36", glibc="2.36")
        self.assertEqual(report["baseline"], "2.36")

    def test_lite_rejects_dynamic_tls_even_if_it_has_the_full_soname(self):
        for library in ("libssl.so.3", "libcrypto.so.3", "libssl.so.1.1"):
            with self.subTest(library=library):
                with self.assertRaisesRegex(ValueError, "unexpected dynamic dependency"):
                    self.inspect_lite(libraries=("libc.so.6", library))

    def test_packaging_inspects_and_records_the_staged_copy(self):
        snapshot = self.root / "staged"
        snapshot.mkdir()
        evidence = self.inspect_lite(snapshot=snapshot)
        (self.bin / "bitengine").write_bytes(b"replaced build output")
        for program, record in evidence["programs"].items():
            sha256 = hashlib.sha256((snapshot / program).read_bytes()).hexdigest()
            self.assertEqual(record["unsigned_payload_sha256"], sha256)
        self.assertEqual({path.name for path in snapshot.iterdir()}, set(profile.LITE_APPLICATIONS))

    def test_release_metadata_uses_the_inspected_component_set(self):
        evidence = self.inspect_lite()
        openssl = {"version": "3.6.3", "source_crate_version": "300.6.1+3.6.3"}
        notices = {"profile": "lite", "bundled_openssl": openssl}
        result = profile.release_profile_metadata("lite", evidence, notices)
        self.assertEqual(result, {
            "profile": "lite", "components": list(profile.LITE_APPLICATIONS),
            "service_helper_included": False, "renderer": None, "mcp_bridge_included": False,
            "tls": "static-openssl", "bundled_openssl": openssl,
        })
        with self.assertRaisesRegex(ValueError, "notices do not match"):
            profile.release_profile_metadata("lite", evidence, {"profile": "full"})
        evidence["programs"]["bitengine"]["libraries"].append("libssl.so.3")
        with self.assertRaisesRegex(ValueError, "dynamic OpenSSL"):
            profile.release_profile_metadata("lite", evidence, notices)
        del evidence["programs"]["bitnet-web"]
        with self.assertRaisesRegex(ValueError, "evidence does not match"):
            profile.release_profile_metadata("lite", evidence, notices)

    def test_portable_archive_preserves_the_exact_lite_application_set(self):
        archive = self.root / "fixture.tar.gz"
        subprocess.run([sys.executable, SCRIPTS / "build-user-tar.py", self.bin, archive], check=True)
        with tarfile.open(archive) as tar:
            members = {Path(item.name).name: item for item in tar.getmembers() if item.isfile()}
        self.assertEqual(set(members), set(profile.LITE_APPLICATIONS))
        self.assertTrue(all(item.mode == 0o755 for item in members.values()))


if __name__ == "__main__":
    unittest.main()
