#!/usr/bin/env python3
"""The Windows launcher splash draws the club's look from
crates/gamenight-daemon/src/design-tokens.json, a copy of warp's
lobbies/game-room/tokens.json (the one source, see its DESIGN.md).
This fails when the copy differs from warp main; `--update` rewrites it.
The splash's own constants are checked against the copy by its unit test."""
import json, pathlib, sys, time, urllib.error, urllib.request

URL = "https://raw.githubusercontent.com/ontola/warp-game-engine/main/lobbies/game-room/tokens.json"
COPY = pathlib.Path(__file__).resolve().parent.parent / "crates/gamenight-daemon/src/design-tokens.json"

# GitHub's raw server answers 503 now and then; that says nothing about the copy.
for wait in (5, 15, 30, None):
    try:
        upstream = urllib.request.urlopen(URL, timeout=30).read().decode()
        break
    except urllib.error.URLError as error:
        if wait is None or getattr(error, "code", 500) < 500:
            raise
        time.sleep(wait)
if "--update" in sys.argv:
    COPY.write_text(upstream)
    print(f"updated {COPY}")
elif json.loads(upstream) != json.loads(COPY.read_text()):
    sys.exit(f"{COPY} differs from warp's tokens.json. Run python3 scripts/check-design-tokens.py --update, then fix the splash constants its test names.")
else:
    print("design tokens match warp main")
