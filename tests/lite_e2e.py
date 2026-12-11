#!/usr/bin/env python3
"""Exercise the Linux Lite terminal and Web frontends against a private engine."""

import argparse
import fcntl
import http.client
import json
import os
import pty
import re
import select
import struct
import subprocess
import termios
import time
from contextlib import closing
from pathlib import Path
from urllib.parse import urlsplit

from e2e import Harness, PROJECT, require, terminate_owned


def read_terminal(master: int, expected: str, test: Harness) -> None:
    marker = expected.encode()
    deadline = time.monotonic() + test.timeout(8)
    frame = bytearray()
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
            break
        frame.extend(os.read(master, 32768))
        if marker in re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", frame):
            return
    raise AssertionError(f"Terminal did not render {expected}")


def terminal(test: Harness) -> None:
    executable = test.binaries / "bitnet-tui"
    master, slave = pty.openpty()
    child = None
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 105, 0, 0))
        original = termios.tcgetattr(slave)

        def attach():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        child = subprocess.Popen(
            [str(executable), "--scope", "user"],
            stdin=slave, stdout=slave, stderr=slave,
            cwd=PROJECT, env={**test.env, "TERM": "xterm-256color"}, preexec_fn=attach,
        )
        read_terminal(master, "模拟模式", test)
        require(termios.tcgetattr(slave) != original, "TUI did not enter raw mode")
        os.write(master, b"h")
        read_terminal(master, "筛选", test)
        os.write(master, b"q")
        require(child.wait(timeout=test.timeout(5)) == 0, "TUI did not exit cleanly")
        require(termios.tcgetattr(slave) == original, "TUI did not restore the terminal")
    finally:
        if child is not None and child.poll() is None:
            terminate_owned(child, executable)
        os.close(master)
        os.close(slave)


def web(test: Harness) -> None:
    executable = test.binaries / "bitnet-web"
    args = ["--scope", "user", "--exact-scope"]
    try:
        start = test.run(executable, [*args, "--no-open"])
        require(start.returncode == 0, "Web viewer failed to start")
        url = urlsplit(start.stdout.decode().strip())
        require(url.scheme == "http" and url.hostname == "127.0.0.1" and bool(url.fragment),
                "Web viewer did not provide a private loopback URL")
        with closing(http.client.HTTPConnection(url.hostname, url.port, timeout=test.timeout(6))) as client:
            client.request("GET", "/api/history")
            response = client.getresponse()
            require(response.status == 401, "Web history accepted a request without a token")
            response.read()
            client.request("GET", "/api/history", headers={"Authorization": f"Bearer {url.fragment}"})
            response = client.getresponse()
            require(response.status == 200, "Web history could not read the private engine")
            require(isinstance(json.load(response), list), "Web history did not return an event list")
    finally:
        stop = test.run(executable, [*args, "--stop"])
        require(stop.returncode == 0, "Web viewer did not stop")


def main() -> None:
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--bin-dir", type=Path, required=True)
    test = Harness(args.parse_args().bin_dir, 60)
    try:
        test.start()
        terminal(test)
        web(test)
        test.stop()
    finally:
        test.close()
    print("PASS Lite TUI navigation and terminal restoration, and Web history authentication and shutdown")


if __name__ == "__main__":
    main()
