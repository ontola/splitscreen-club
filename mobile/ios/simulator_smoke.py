#!/usr/bin/env python3
"""Start the app on the newest installed iPhone simulator; fail if it dies.

    python3 simulator_smoke.py Runner.app screenshot.png
"""

import json
import os
import subprocess
import sys
import time

BUNDLE_ID = "io.ontola.gamenight"
SECONDS = 20


def simctl(*args: str) -> str:
    return subprocess.run(["xcrun", "simctl", *args], check=True, text=True,
                          stdout=subprocess.PIPE).stdout


def newest_iphone() -> dict:
    def version(runtime: str) -> list[int]:
        return [int(n) for n in runtime.rsplit("iOS-", 1)[1].split("-")]

    devices = json.loads(simctl("list", "devices", "available", "-j"))["devices"]
    for runtime in sorted((r for r in devices if ".iOS-" in r), key=version, reverse=True):
        for device in devices[runtime]:
            if device["name"].startswith("iPhone"):
                print(f"{device['name']}, {runtime.rsplit('.', 1)[1]}")
                return device
    sys.exit("No iPhone simulator is installed")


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
    simctl("io", phone, "screenshot", screenshot)
    simctl("shutdown", phone)
    if not alive:
        sys.exit("The app stopped right after launch")
    print(f"The app still runs {SECONDS} seconds after launch")


if __name__ == "__main__":
    main()
