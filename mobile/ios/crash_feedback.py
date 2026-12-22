#!/usr/bin/env python3
"""Read-only: the crash reports testers shared from TestFlight.

    python3 crash_feedback.py [COUNT]   # newest first, 5 by default

Same APP_STORE_CONNECT_* environment as testflight.py. This repository's CI
logs are public, so a report shows only the device model, iOS version, build
and stack: never the tester, their comment or the report's device identifiers.
"""

import re
import sys

from testflight import BUNDLE_ID, call

KEEP = ("Hardware Model", "Version", "Date/Time", "Launch Time", "OS Version",
        "Exception", "Termination", "Triggered by Thread", "Crashed Thread",
        "Application Specific Information", "Last Exception Backtrace", "abort()",
        "*** Terminating")


def public_part(log: str) -> str:
    """The exception, its backtrace, the crashed thread and our own binaries."""
    lines, keep_block = [], False
    for line in log.splitlines():
        if re.match(r"Thread \d+.*Crashed|Last Exception Backtrace|"
                    r"Application Specific Information", line):
            keep_block = True
        elif not line.strip():
            keep_block = False
        ours = re.match(r"\s*0x[0-9a-f]+ - .*/Runner\.app/", line)
        if keep_block or line.startswith(KEEP) or ours:
            lines.append(re.sub(r"/\S*/(?=Runner\.app/)", "", line))
    return "\n".join(lines)


def main() -> None:
    count = int(sys.argv[1]) if len(sys.argv) > 1 else 5
    app = call("GET", f"/apps?filter[bundleId]={BUNDLE_ID}")["data"][0]["id"]
    reports = call("GET", f"/apps/{app}/betaFeedbackCrashSubmissions"
                   f"?sort=-createdDate&limit={count}&include=build")
    builds = {b["id"]: b["attributes"].get("version")
              for b in reports.get("included", []) if b["type"] == "builds"}
    if not reports["data"]:
        print("No crash reports from testers.")
    for report in reports["data"]:
        about = report["attributes"]
        build = (report.get("relationships", {}).get("build", {}).get("data") or {}).get("id")
        print(f"\n=== {about.get('createdDate')} build {builds.get(build)} "
              f"{about.get('deviceModel')} iOS {about.get('osVersion')} "
              f"uptime {about.get('appUptimeInMilliseconds')} ms"
              f"{', with a comment (App Store Connect)' if about.get('comment') else ''}")
        log = call("GET", f"/betaFeedbackCrashSubmissions/{report['id']}/crashLog")
        print(public_part(log["data"]["attributes"].get("logText") or "") or "No readable crash log")


if __name__ == "__main__":
    main()
