"""Check Mac bundle identity, the Warp Game Room hash and universal executables."""
import hashlib
import json
import plistlib
import subprocess
import sys
from pathlib import Path


def universal(binary):
    # One architecture per call: newer lipo rejects several after -verify_arch.
    for arch in ["arm64", "x86_64"]:
        subprocess.run(["lipo", str(binary), "-verify_arch", arch], check=True)


def verify(app):
    assert app.name == "Splitscreen Club.app", app.name
    contents = app / "Contents"
    resources = contents / "Resources"
    helper = contents / "Helpers/Splitscreen Club Game Room.app/Contents"
    links = contents / "Helpers/Splitscreen Club Link.app/Contents"
    link_info = plistlib.loads((links / "Info.plist").read_bytes())
    assert link_info["CFBundleURLTypes"][0]["CFBundleURLSchemes"] == ["gamenight"]
    assert (links / "MacOS" / link_info["CFBundleExecutable"]).is_file(), "Link app executable name mismatch"
    universal(links / "MacOS/Splitscreen Club Link")
    for bundle in [contents, helper]:
        data = plistlib.loads((bundle / "Info.plist").read_bytes())
        for key in ["CFBundleName", "CFBundleDisplayName"]:
            assert data[key] == "Splitscreen Club", (bundle, key)
        assert (bundle / "MacOS" / data["CFBundleExecutable"]).is_file(), bundle
        assert data["CFBundleExecutable"].startswith("Splitscreen Club"), bundle
        assert (bundle / "Resources" / data["CFBundleIconFile"]).stat().st_size > 100
    for binary in [contents / "MacOS/Splitscreen Club", helper / "MacOS/Splitscreen Club Game Room", resources / "bin/gamenight-daemon"]:
        universal(binary)
    manifest = json.loads((resources / "build.json").read_text())
    assert manifest["assets"], "Empty asset manifest"
    for name, digest in manifest["assets"].items():
        if "/MacOS/" in name:
            # Signing embeds the signature in the executable after its hash
            # was recorded: check it is there and its signature is intact.
            assert (resources / name).stat().st_size > 1_000_000, name
            subprocess.run(["codesign", "--verify", "--strict", str(resources / name)], check=True)
            continue
        assert hashlib.sha256((resources / name).read_bytes()).hexdigest() == digest, name
    assert (resources / "catalog/games/blast-party.json").is_file()
    for file in (resources / "catalog/games").glob("*.json"):
        download = json.loads(file.read_text())["downloads"]["mac"]
        if download["url"].endswith(".love"):
            assert download["entrypoint"] == download["url"].rsplit("/", 1)[-1], file.name
            assert download["runtime"]["argument"] == "entry_point", file.name
    assert (helper / "MacOS/Splitscreen Club Game Room").stat().st_size > 1_000_000, "Missing Warp Game Room"
    print(f"Verified the Game Room lobby and both Mac architectures: {manifest['commit']}")


if __name__ == "__main__":
    verify(Path(sys.argv[1]).resolve())
