"""Isolated Windows tray/GUI regression. Requires pywin32, psutil and a desktop.

Uses a private desktop, a separate preview endpoint and a kill-on-close job.
Never connects to the normal desktop endpoint or an installed engine.
"""
import argparse
import ctypes
from ctypes import wintypes as wt
import hashlib
import os
from pathlib import Path
import time
import uuid

import psutil
import pywintypes
import win32api
import win32con
import win32file
import win32gui
import win32job
import win32pipe
import win32process
import win32security

from e2e import Harness, require, terminate_owned

clock = time.monotonic
user = ctypes.WinDLL("user32", use_last_error=True)
user.CreateDesktopW.argtypes = [wt.LPCWSTR, wt.LPCWSTR, wt.LPVOID, wt.DWORD, wt.DWORD, wt.LPVOID]
user.CreateDesktopW.restype = wt.HANDLE
user.CloseDesktop.argtypes = [wt.HANDLE]
enum_window = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
user.EnumDesktopWindows.argtypes = [wt.HANDLE, enum_window, wt.LPARAM]
user.SetThreadDpiAwarenessContext.argtypes = [wt.HANDLE]
user.SetThreadDpiAwarenessContext.restype = wt.HANDLE
kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.GetNamedPipeServerProcessId.argtypes = [wt.HANDLE, ctypes.POINTER(wt.DWORD)]


def wait_for(predicate, seconds, message):
    until = clock() + seconds
    while clock() < until:
        result = predicate()
        if result:
            return result
        time.sleep(.015)
    raise AssertionError(message)


def check_shadow_edge(hwnd):
    # Measure physical pixels even when the desktop uses fractional scaling.
    previous = user.SetThreadDpiAwarenessContext(-4)  # PER_MONITOR_AWARE_V2
    if not previous:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        left, top, right, bottom = win32gui.GetWindowRect(hwnd)
        x, y = win32gui.ClientToScreen(hwnd, (0, 0))
        client = win32gui.GetClientRect(hwnd)
        offset = (x - left, y - top)
        require(offset == (0, 1), f"Unexpected DWM client offset: {offset}")
        require(client == (0, 0, right - left, bottom - top),
                f"Shadow edge reduced the client area: {client}")
        print(f"Normal window client offset {offset}, size {client[2:]}", flush=True)
    finally:
        user.SetThreadDpiAwarenessContext(previous)


class Preview:
    def __init__(self, harness):
        self.harness = harness
        token = win32security.OpenProcessToken(win32api.GetCurrentProcess(), win32con.TOKEN_QUERY)
        sid, _ = win32security.GetTokenInformation(token, win32security.TokenUser)
        session = win32security.GetTokenInformation(token, win32security.TokenSessionId)
        tag = hashlib.sha256(str(harness.data_dir).encode("utf-16le")).hexdigest()[:16]
        self.tag = f"{session}-{win32security.ConvertSidToStringSid(sid)}-{tag}-preview"
        self.name = "BitNetTest-" + uuid.uuid4().hex
        self.job = win32job.CreateJobObject(None, self.name)
        kind = win32job.JobObjectExtendedLimitInformation
        info = win32job.QueryInformationJobObject(self.job, kind)
        info["BasicLimitInformation"]["LimitFlags"] |= win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        win32job.SetInformationJobObject(self.job, kind, info)
        self.desktop = user.CreateDesktopW(self.name, None, None, 0, 0x000F01FF, None)
        if not self.desktop:
            raise ctypes.WinError(ctypes.get_last_error())

    def start(self):
        startup = win32process.STARTUPINFO()
        startup.lpDesktop = self.name
        exe = self.harness.binaries / "bitnet-tray.exe"
        process, thread, pid, _ = win32process.CreateProcess(
            str(exe), f'"{exe}"', None, None, False, win32process.CREATE_SUSPENDED,
            self.harness.env, str(exe.parent), startup)
        try:
            win32job.AssignProcessToJobObject(self.job, process)
            self.tray = psutil.Process(pid)
            win32process.ResumeThread(thread)
        except BaseException:
            win32api.TerminateProcess(process, 1)
            raise
        wait_for(lambda: self.send("PING") in (b"PONG", b"BUSY"), 5, "Tray did not respond")

    def children(self):
        children = []
        for proc in self.tray.children():
            try:
                if Path(proc.exe()) == self.harness.binaries / "bitnet-gui.exe":
                    children.append(proc)
            except psutil.NoSuchProcess:
                continue
        require(len(children) <= 1, "Two GUI children were alive together")
        return children

    def send(self, command, gui=None):
        role = "Gui" if gui else "Tray"
        name = rf"\\.\pipe\BitNet{role}-v1-{self.tag}"
        try:
            # A suspended server may still have a probe occupying its listener
            # immediately after resume. Retry only *opening* a busy instance.
            # A write or a lost reply must never lead to a duplicate toggle.
            deadline = clock() + .3
            while True:
                try:
                    pipe = win32file.CreateFile(name, win32con.GENERIC_READ | win32con.GENERIC_WRITE,
                                                0, None, win32con.OPEN_EXISTING, 0, None)
                    break
                except pywintypes.error as error:
                    if error.winerror != 231 or clock() >= deadline:
                        raise
                    time.sleep(.025)
            try:
                pid = wt.DWORD()
                require(kernel.GetNamedPipeServerProcessId(int(pipe), ctypes.byref(pid))
                        and pid.value == (gui or self.tray).pid, "Unexpected preview pipe owner")
                win32file.WriteFile(pipe, (command + "\n").encode("ascii"))
                wait_for(lambda: win32pipe.PeekNamedPipe(pipe, 0)[1], 2, "Activation reply timed out")
                return win32file.ReadFile(pipe, 64)[1].strip()
            finally:
                pipe.Close()
        except pywintypes.error as error:
            # ERROR_NO_DATA (232) also occurs when the outgoing GUI closes
            # its pipe after the probe connected. Only read-only probes retry.
            if command not in ("PING", "STATE") or error.winerror not in (2, 109, 231, 232, 233):
                raise
            return None

    def command(self, command, gui=None):
        response = self.send(command, gui)
        require(response == f"ACK {(gui or self.tray).pid}".encode(),
                f"Unexpected {command} acknowledgement: {response!r}")

    def ready(self):
        def check():
            rows = self.children()
            if rows and self.send("PING", rows[0]) == b"PONG":
                return rows[0]
        return wait_for(check, 4, "Expected a ready GUI")

    def window(self, gui):
        matches = []

        @enum_window
        def visit(hwnd, _):
            if (win32process.GetWindowThreadProcessId(hwnd)[1] == gui.pid
                    and win32gui.IsWindowVisible(hwnd)):
                left, top, right, bottom = win32gui.GetWindowRect(hwnd)
                if right - left >= 300 and bottom - top >= 240:
                    matches.append(hwnd)
            return True

        if not user.EnumDesktopWindows(self.desktop, visit, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        require(len(matches) <= 1, "Multiple visible GUI windows")
        return matches[0] if matches else None

    def stall_startup(self):
        # Catch both new children before the tray obtains a ready response.
        self.command("SHOW")
        attempts = []
        for _ in range(2):
            gui = wait_for(self.children, 2, "Missing startup attempt")[0]
            require(gui not in attempts, "Previous startup attempt still alive")
            attempts.append(gui)
            gui.suspend()
            try:
                start = clock()
                require(not self.window(gui), "Stall must precede the first visible window")
                gui.wait(4)
                elapsed = clock() - start
            finally:
                if gui.is_running():
                    gui.resume()
            print(f"Stalled startup {len(attempts)} recovered in {elapsed:.3f}s", flush=True)
            require(elapsed <= 3, "Startup recovery was late")
        time.sleep(.5)
        require(not self.children(), "Unexpected extra retry or orphan GUI")
        # The private desktop has no Explorer notification area. BUSY is a
        # valid liveness reply there. The next SHOW must still open a GUI.
        response = self.send("PING")
        require(response in (b"PONG", b"BUSY"), f"Unexpected tray reply: {response!r}")
        print(f"Tray after exhausted retries: {response.decode()}", flush=True)

    def exercise(self, rounds):
        self.command("SHOW")
        gui = self.ready()
        hwnd = wait_for(lambda: self.window(gui), 2, "Missing first window")
        check_shadow_edge(hwnd)
        left, top, right, bottom = win32gui.GetWindowRect(hwnd)
        win32gui.SetWindowPos(hwnd, 0, 32, 40, right - left + 32, bottom - top + 32,
                              win32con.SWP_NOZORDER | win32con.SWP_NOACTIVATE)
        time.sleep(.2)
        bounds = win32gui.GetWindowRect(hwnd)
        require(bounds != (left, top, right, bottom), "Window bounds did not change")
        started = clock()
        self.command("HIDE")
        gui.wait(3)
        elapsed = clock() - started
        print(f"Normal hide {elapsed:.3f}s", flush=True)
        require(elapsed <= .7, "Slow normal hide")
        self.harness.status()
        self.command("SHOW")
        gui = self.ready()
        hwnd = wait_for(lambda: self.window(gui), 2, "Missing reopened window")
        check_shadow_edge(hwnd)
        restored = win32gui.GetWindowRect(hwnd)
        require(all(abs(a - b) <= 2 for a, b in zip(restored, bounds)),
                f"Window bounds changed from {bounds} to {restored}")
        print("Window position and size restored", flush=True)
        win32gui.ShowWindow(hwnd, win32con.SW_MINIMIZE)
        wait_for(lambda: win32gui.IsIconic(hwnd), 2, "Window did not minimize")
        self.command("TOGGLE")
        wait_for(lambda: not win32gui.IsIconic(hwnd), 2, "Toggle did not restore window")
        require(self.ready() == gui and self.window(gui) == hwnd, "Restore replaced the GUI")
        print("Minimized window restored in place", flush=True)
        # Alternate between requests during startup, during shutdown and at rest.
        for i in range(rounds):
            for command in (("TOGGLE", "TOGGLE") if i % 2 else ("TOGGLE", "SHOW")):
                start = clock()
                self.command(command)
                self.children()
                time.sleep(max(0, (.1 if i % 3 else .2) - (clock() - start)))
            gui = self.ready()
        print(f"{rounds} rapid pairs passed", flush=True)
        self.command("SHOW")
        time.sleep(.1)
        self.command("HIDE")
        gui.wait(4)
        require(not self.children(), "Final hide left a GUI running")
        self.command("SHOW")
        gui = self.ready()
        # Suspend only the private process this test created, never a global PID.
        self.tray.suspend()
        try:
            time.sleep(2.05)
            start = clock()
            self.command("HIDE", gui)
            gui.wait(2)
            blocked = clock() - start
        finally:
            self.tray.resume()
        print(f"Hide with blocked tray {blocked:.3f}s", flush=True)
        require(blocked <= 1, "Tray probe held GUI shutdown")
        wait_for(lambda: self.send("PING") in (b"PONG", b"BUSY"), 1,
                 "Tray listener did not resume")
        self.command("SHOW")
        gui = self.ready()
        time.sleep(.5)
        require(self.send("STATE", gui) == b"PONG", "Test GUI has protected state")
        gui.suspend()
        try:
            start = clock()
            self.command("HIDE")
            gui.wait(3)
            frozen = clock() - start
        finally:
            if gui.is_running():
                gui.resume()
        print(f"Frozen GUI recovery {frozen:.3f}s", flush=True)
        require(frozen <= 2, "Frozen GUI recovery was late")
        self.stall_startup()
        self.command("SHOW")
        fresh = self.ready()
        require(fresh != gui, "GUI was not recreated")
        self.command("QUIT")
        self.tray.wait(5)
        fresh.wait(2)
        self.harness.status()

    def close(self):
        self.job.Close()
        user.CloseDesktop(self.desktop)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", required=True, type=Path)
    parser.add_argument("--rounds", type=int, default=100)
    args = parser.parse_args()
    harness = Harness(args.bin_dir, 300)
    preview = Preview(harness)
    print(f"Simulation evidence: {harness.data_dir}", flush=True)
    try:
        harness.start()
        preview.start()
        preview.exercise(args.rounds)
        require(not (harness.data_dir / "desktop" / "browser-counts.json").exists(),
                "Simulation must never persist a browser check from the live desktop")
        harness.stop()
    finally:
        preview.close()
        if harness.process is not None:
            terminate_owned(harness.process, harness.engine_exe)
    print("Tray lifecycle passed, isolated engine survived window and tray exits")


if __name__ == "__main__":
    main()
