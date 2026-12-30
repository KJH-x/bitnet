"""Run the NSIS launcher against inert executables in an isolated cache."""

import os
from pathlib import Path
import stat
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
NSIS = os.environ.get("BITNET_MAKENSIS") or ROOT / ".local/tools/nsis-3.13/makensis.exe"
PROGRAMS = ("bitnet-tray", "bitnet-tui", "bitnet-web", "bitnet-engine", "bitnet-cli", "bitnet-maint")


def check_marker_junction(work, marker, launch):
    # A directory junction needs no symlink privilege. Both ends stay in this fixture.
    import _winapi

    target = work / "marker-target"
    target.mkdir()
    guard = target / "guard"
    guard.write_bytes(b"fixture")
    _winapi.CreateJunction(str(target), str(marker))
    try:
        if marker.lstat().st_reparse_tag != stat.IO_REPARSE_TAG_MOUNT_POINT or not marker.samefile(target):
            raise ValueError("Expected a junction to the private marker target")
        launch("--show", success=False)
        if not marker.samefile(target) or list(target.iterdir()) != [guard] or guard.read_bytes() != b"fixture":
            raise ValueError("Portable launcher modified the marker junction or its target")
    finally:
        # Remove the junction itself, never recurse through it.
        marker.rmdir()
    if guard.read_bytes() != b"fixture":
        raise ValueError("Junction cleanup affected the private target")
    print("Portable marker junction rejected, no GUI launch, private target preserved")


def check(work):
    stage = work / "input"
    (stage / "licenses").mkdir(parents=True)
    (stage / "licenses/LICENSE").write_bytes(b"fixture")
    (stage / "packages").mkdir()
    (stage / "packages/Service.msi").write_bytes(b"fixture")
    (stage / "packages/Service.msi.minisig").write_bytes(b"fixture")
    for program in PROGRAMS:
        (stage / f"{program}.exe").write_bytes(b"fixture")

    def compile_launcher(script, output, name):
        path = work / name
        path.write_text(script, encoding="utf-8")
        subprocess.run([NSIS, "/V2", "/INPUTCHARSET", "UTF8", f"/DSTAGE={stage}", f"/DOUTPUT={output}",
                        "/DPAYLOAD_ID=fixture", path], cwd=work, check=True, timeout=60)

    # The GUI fixture observes the marker at process startup, before writing its arguments.
    compile_launcher(r'''
Unicode true
RequestExecutionLevel user
SilentInstall silent
OutFile "${OUTPUT}"
!include "FileFunc.nsh"
Section
  IfFileExists "$EXEDIR\bitnet.portable" +2
    Quit
  ${GetParameters} $0
  FileOpen $1 "$EXEDIR\launch.txt" w
  FileWrite $1 "$0"
  FileClose $1
SectionEnd
''', stage / "bitnet-gui.exe", "fixture.nsi")
    script = (ROOT / "installers/windows/Portable.nsi").read_text(encoding="utf-8")
    # Keep every runtime path under the fixture root. Wait for the observer to exit.
    if script.count("$LOCALAPPDATA") != 1 or script.count("  Exec ") != 1:
        raise ValueError("Review Portable launcher isolation before running the fixture")
    script = script.replace("$LOCALAPPDATA", "$EXEDIR").replace("  Exec ", "  ExecWait ")
    wrapper = work / "fixture.exe"
    compile_launcher(script, wrapper, "portable-fixture.nsi")
    payload = work / "BitNet.Portable/fixture"
    marker = payload / "bitnet.portable"
    trace = payload / "launch.txt"

    def launch(option, success=True):
        trace.unlink(missing_ok=True)
        proc = subprocess.run([wrapper, "/S", option], timeout=30, cwd=work,
                              env={**os.environ, "TEMP": str(work), "TMP": str(work)})
        if proc.returncode != (0 if success else 1) or trace.exists() != success:
            raise ValueError(f"Unexpected exit {proc.returncode}, launch={trace.exists()} for {option}")
        if success:
            if marker.read_bytes() or trace.read_text(encoding="ascii") != option:
                raise ValueError(f"Wrong marker or arguments for {option}")
            if (payload / "packages").exists() or (stage / marker.name).exists():
                raise ValueError("Portable cache and full ZIP input are mixed")

    launch("--show")
    if {p.stem for p in payload.glob("*.exe")} != {*PROGRAMS, "bitnet-gui"}:
        raise ValueError("Portable cache has an unexpected executable set")
    # A second launch must reuse the complete cache, including after marker deletion.
    sentinel = payload / "cached"
    sentinel.touch()
    launch("--silent")
    marker.unlink()
    launch("--autostart")
    if not sentinel.exists():
        raise ValueError("Unexpected cache replacement")
    marker.write_bytes(b"bad")
    launch("--hidden", success=False)
    if marker.read_bytes() != b"bad":
        raise ValueError("Invalid marker was overwritten")
    marker.unlink()
    marker.mkdir()
    launch("--show", success=False)
    marker.rmdir()
    check_marker_junction(work, marker, launch)
    launch("--hidden")
    for name in ("bitnet-engine", "bitnet-maint", "bitnet-cli"):
        current = payload / f"{name}.exe"
        saved = current.rename(current.with_suffix(".bak"))
        launch("--show", success=False)
        saved.rename(current)
        launch("--show")
    print("Portable launch, reuse, recovery, marker checks and ZIP isolation passed")


if __name__ == "__main__":
    parent = ROOT / "target"
    parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="portable-test-", dir=parent) as directory:
        check(Path(directory))
