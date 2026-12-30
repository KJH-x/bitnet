#!/usr/bin/env python3
"""Exercise the personal credential store with a private GNOME Keyring session."""

import argparse
import base64
from contextlib import contextmanager
import json
import os
from pathlib import Path
import stat
import subprocess
import time
import uuid

from e2e import require, terminate_owned, verify_child


def command(arguments, environment, secret=None):
    return subprocess.run(
        [str(arg) for arg in arguments], env=environment, input=secret,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20,
    )


def cli(bin_dir, environment, *arguments, secret=None):
    return command([bin_dir / "bitnet-cli", "--scope", "user", "--json", "--non-interactive",
                    *arguments], environment, secret)


def response(result):
    return json.loads(result.stdout or result.stderr)


def data(result):
    envelope = response(result)
    require(result.returncode == 0 and envelope["ok"], "Credential fixture CLI failed")
    return envelope["data"]["data"]


def reject(result):
    envelope = response(result)
    require(result.returncode != 0 and not envelope["ok"] and
            envelope["error"]["code"] == "credentials_unavailable", "Unexpected credential operation result")


@contextmanager
def engine(bin_dir, environment):
    executable = bin_dir / "bitnet-engine"
    process = subprocess.Popen([str(executable), "--user"], env=environment,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            verify_child(process, executable)
            if cli(bin_dir, environment, "status").returncode == 0:
                break
            time.sleep(0.1)
        else:
            raise AssertionError("Credential fixture engine did not open IPC")
        yield
    finally:
        terminate_owned(process, executable)


def run_fixture(bin_dir, fixture):
    for name in ("home", "runtime", "config", "data"):
        (fixture / name).mkdir(mode=0o700)
    account_db = fixture / "data" / "accounts.enc"
    env = {**os.environ, "HOME": str(fixture / "home"), "BITNET_DATA_DIR": str(account_db.parent),
           "XDG_RUNTIME_DIR": str(fixture / "runtime"), "XDG_CONFIG_HOME": str(fixture / "config"),
           "XDG_DATA_HOME": str(fixture / "data")}
    env.pop("BITNET_SIMULATE_ONLY", None)
    env.pop("DISPLAY", None)
    env.pop("WAYLAND_DISPLAY", None)
    secret = ("offline-fixture-" + uuid.uuid4().hex).encode()
    keyring_password = uuid.uuid4().hex.encode()
    unlocked = command(["gnome-keyring-daemon", "--unlock", "--components=secrets"], env, keyring_password)
    require(unlocked.returncode == 0, "Could not unlock isolated GNOME Keyring")
    for line in unlocked.stdout.decode().splitlines():
        if line.startswith("GNOME_KEYRING_CONTROL="):
            env["GNOME_KEYRING_CONTROL"] = line.split("=", 1)[1]
    add = ["account", "add", "--id", "sample", "--username", "local-fixture", "--password-stdin"]
    attributes = ["application", "bitnet", "storage", str(account_db.parent)]
    secret_tool = "/usr/bin/secret-tool"
    store = [secret_tool, "store", "--label=BitNet local test", *attributes]

    with engine(bin_dir, env):
        diagnostics = data(cli(bin_dir, env, "diagnose"))
        require(diagnostics["credential_store_available"] and not diagnostics["simulation"],
                "A real personal credential store is required")
        require(not data(cli(bin_dir, env, "status"))["settings"]["automatic"],
                "Credential fixture requires automatic login to be disabled")
        saved = cli(bin_dir, env, *add, secret=secret)
        require(saved.returncode == 0 and response(saved)["ok"], "Could not save the fixture credential")
        ciphertext = account_db.read_bytes()
        require(ciphertext.startswith(b"BITNET-AES-GCM-1\0") and secret not in ciphertext and
                stat.S_IMODE(account_db.stat().st_mode) == 0o600, "Credential storage was not protected")
        lookup = command([secret_tool, "lookup", *attributes], env)
        require(lookup.returncode == 0 and len(base64.b64decode(lookup.stdout.strip(), validate=True)) == 32,
                "Expected a 32-byte key in the private keyring")
        right_key = lookup.stdout.strip()
    with engine(bin_dir, env):
        require([item["id"] for item in data(cli(bin_dir, env, "status"))["accounts"]] == ["sample"],
                "Original credential did not load after restart")

    def check_unavailable(environment):
        with engine(bin_dir, environment):
            require(not data(cli(bin_dir, environment, "diagnose"))["credential_store_available"],
                    "Unavailable credential store was accepted")
            reject(cli(bin_dir, environment, *add, secret=secret))
            require(account_db.read_bytes() == ciphertext, "Encrypted data changed")

    check_unavailable({**env, "DBUS_SESSION_BUS_ADDRESS": "unix:path=/tmp/bitnet-missing-fixture-bus"})
    require(command([secret_tool, "clear", *attributes], env).returncode == 0, "Could not clear isolated key")
    check_unavailable(env)
    wrong_key = base64.b64encode(os.urandom(32))
    require(command(store, env, wrong_key).returncode == 0, "Could not install wrong fixture key")
    with engine(bin_dir, env):
        reject(cli(bin_dir, env, *add, secret=secret))
        require(account_db.read_bytes() == ciphertext, "Wrong key changed encrypted data")
        require(command(store, env, right_key).returncode == 0, "Could not restore original fixture key")
        reject(cli(bin_dir, env, *add, secret=secret))
        require(account_db.read_bytes() == ciphertext, "Restoring a key replaced accounts before restart")
    with engine(bin_dir, env):
        require([item["id"] for item in data(cli(bin_dir, env, "status"))["accounts"]] == ["sample"],
                "Original credentials did not recover")
    print("PASS personal keyring save, restart, offline/missing/wrong key and ciphertext preservation", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    args = parser.parse_args()
    require({p.name for p in Path("/sys/class/net").iterdir()} == {"lo"} and os.geteuid() != 0,
            "The credential fixture requires a network-isolated container and unprivileged user")
    require("DBUS_SESSION_BUS_ADDRESS" in os.environ, "Run within a private dbus-run-session")
    run_fixture(args.bin_dir.resolve(), args.fixture.resolve())


if __name__ == "__main__":
    main()
