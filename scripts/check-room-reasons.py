#!/usr/bin/env python3
"""Check web/catalog-filters.json availability.room_reasons against the Warp
lobby's ROOM_REASONS (warp-game-engine lobbies/game-room/src/host.rs): the
store shows the host's reasons, so both must list the same words.

Usage: check-room-reasons.py WARP_CHECKOUT"""
import json, pathlib, re, sys

warp = pathlib.Path(sys.argv[1])
source = (warp / 'lobbies/game-room/src/host.rs').read_text()
match = re.search(r'pub const ROOM_REASONS: \[&str; \d+\] = \[(.*?)\];', source, re.S)
if not match:
    sys.exit('ROOM_REASONS not found in host.rs')
warp_reasons = re.findall(r'"((?:[^"\\]|\\.)*)"', match.group(1))
spec = json.loads((pathlib.Path(__file__).resolve().parents[1] / 'web/catalog-filters.json').read_text())
ours = spec['availability']['room_reasons']
if warp_reasons != ours:
    sys.exit(f'room_reasons differ.\nWarp host.rs: {warp_reasons}\ncatalog-filters.json: {ours}')
print(f'{len(ours)} room reasons match the Warp lobby.')
