#!/usr/bin/env python3
"""Start the app on the newest installed iPhone simulator; fail if it dies.

    python3 simulator_smoke.py Runner.app screenshot.png
"""

import json
import os
import re
import subprocess
import sys
import time

BUNDLE_ID = "io.ontola.gamenight"
SECONDS = 20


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


def main() -> None:
    app, screenshot = sys.argv[1:3]
    phone = newest_iphone()["udid"]
    simctl("bootstatus", phone, "-b")
    simctl("install", phone, app)
    # "<bundle id>: <pid>"; a simulator app is a process of this Mac.
    pid = int(simctl("launch", phone, BUNDLE_ID).rsplit(":", 1)[1])
    alive = True
    for _ in range(SECONDS):
        time.sleep(1)
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            alive = False
            break
    # The verdict first; the screenshot is only an extra for people.
    print(f"The app still runs {SECONDS} seconds after launch" if alive
          else "The app stopped right after launch", flush=True)
    subprocess.run(["xcrun", "simctl", "io", phone, "screenshot", screenshot])
    subprocess.run(["xcrun", "simctl", "shutdown", phone])
    if not alive:
        sys.exit(1)


if __name__ == "__main__":
    main()
