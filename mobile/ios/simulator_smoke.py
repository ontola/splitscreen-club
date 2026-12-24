#!/usr/bin/env python3
"""Start the app on the newest installed iPhone simulator; fail if it dies or
never draws its first screen.

    python3 simulator_smoke.py Runner.app screenshot.png
"""

import json
import os
import re
import subprocess
import sys
import time

# A debug build has its own ID, so it never replaces the TestFlight app.
BUNDLE_ID = "io.ontola.gamenight.debug"
SECONDS = 20
# A debug build on a busy CI Mac needs minutes for its first frame.
FIRST_FRAME_SECONDS = 300


def simctl(*args: str) -> str:
    return subprocess.run(["xcrun", "simctl", *args], check=True, text=True,
                          stdout=subprocess.PIPE).stdout


def newest_iphone() -> dict:
    # The version comes from the runtime itself: identifiers are not always
    # "iOS-27-1", Xcode 27 also has ones for a single model ("iOS-iPhone19...").
    runtimes = [r for r in json.loads(simctl("list", "runtimes", "-j"))["runtimes"]
                if r.get("isAvailable") and ".iOS-" in r["identifier"]]
    devices = json.loads(simctl("list", "devices", "available", "-j"))["devices"]
    for runtime in sorted(runtimes, reverse=True,
                          key=lambda r: [int(n) for n in re.findall(r"\d+", r["version"])]):
        for device in devices.get(runtime["identifier"], []):
            # Not the foldable iPhone Duo: two displays, minutes slower to boot.
            if re.match(r"iPhone \d", device["name"]):
                print(f"{device['name']}, iOS {runtime['version']}", flush=True)
                return device
    sys.exit(f"No iPhone simulator is installed: {[r['identifier'] for r in runtimes]}")


def running(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def draws(phone: str, screenshot: str) -> bool:
    """Whether the screen shows more than the plain white launch screen."""
    bitmap = screenshot + ".bmp"
    for command in (["xcrun", "simctl", "io", phone, "screenshot", screenshot],
                    ["sips", "-s", "format", "bmp", screenshot, "--out", bitmap]):
        if subprocess.run(command, capture_output=True).returncode:
            return False
    with open(bitmap, "rb") as file:
        pixels = file.read()[200:]
    os.remove(bitmap)
    pixels = pixels[:len(pixels) // 4 * 4]
    # The launch screen has a handful of colors (white, the home bar).
    return len(set(memoryview(pixels).cast("I"))) > 40


def main() -> None:
    app, screenshot = sys.argv[1:3]
    phone = newest_iphone()["udid"]
    simctl("bootstatus", phone, "-b")
    simctl("install", phone, app)
    # "<bundle id>: <pid>"; a simulator app is a process of this Mac.
    pid = int(simctl("launch", phone, BUNDLE_ID).rsplit(":", 1)[1])
    started = time.monotonic()
    drawn = False
    while time.monotonic() - started < (SECONDS if drawn else FIRST_FRAME_SECONDS):
        time.sleep(2)
        if not running(pid):
            break
        drawn = drawn or draws(phone, screenshot)
    alive = running(pid)
    print(f"{time.monotonic() - started:.0f} s after launch: "
          f"{'running' if alive else 'stopped'}, "
          f"{'drew its first screen' if drawn else 'only the blank launch screen'}", flush=True)
    if not (alive and drawn):
        subprocess.run(["xcrun", "simctl", "spawn", phone, "log", "show", "--last", "10m",
                        "--style", "compact", "--predicate",
                        'process == "Runner" AND (subsystem == "" OR messageType >= 16)'])
    subprocess.run(["xcrun", "simctl", "shutdown", phone])
    if not (alive and drawn):
        sys.exit(1)


if __name__ == "__main__":
    main()
