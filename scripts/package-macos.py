"""Create a relocatable macOS app from universal native binaries and the Game Room lobby."""
import argparse
import hashlib
import json
import plistlib
import shutil
import subprocess
from pathlib import Path


def plist(name, identifier, version, background=False, executable="Splitscreen Club"):
    return dict(CFBundleName=name, CFBundleDisplayName=name, CFBundleExecutable=executable,
                CFBundleIdentifier=identifier, CFBundlePackageType="APPL",
                CFBundleShortVersionString=version, CFBundleVersion=version,
                CFBundleIconFile="SplitscreenClub.icns", NSHighResolutionCapable=True,
                LSMinimumSystemVersion="12.0", LSUIElement=background,
                NSBluetoothAlwaysUsageDescription="Connect controllers to Splitscreen Club.")


def package(repo, binaries, game_room, output, version, binary_revision=None):
    # The bundle the player sees is Splitscreen Club; executables, helper
    # bundle ids and the data folder keep their technical GameNight names;
    # process, helper and icon names are what macOS shows (Activity Monitor,
    # Force Quit, permission prompts), so they say Splitscreen Club.
    app = output / "Splitscreen Club.app"
    contents = app / "Contents"
    resources = contents / "Resources"
    helper = contents / "Helpers/Splitscreen Club Game Room.app/Contents"
    for folder in [contents / "MacOS", resources / "bin", helper / "MacOS", helper / "Resources"]:
        folder.mkdir(parents=True, exist_ok=False)
    # The lobby helper is the Warp Game Room (universal game-room binary,
    # assets built in); the launcher runs it as the default lobby.
    for source, target in [(binaries / "gamenight-launcher", contents / "MacOS/Splitscreen Club"),
                           (binaries / "gamenight-daemon", resources / "bin/gamenight-daemon"),
                           (game_room, helper / "MacOS/Splitscreen Club Game Room")]:
        shutil.copy2(source, target)
        target.chmod(0o755)
    for target, ident, background, executable in [
            (contents, "io.ontola.gamenight", True, "Splitscreen Club"),
            (helper, "io.ontola.gamenight.lobby", False, "Splitscreen Club Game Room")]:
        (target / "Info.plist").write_bytes(plistlib.dumps(plist("Splitscreen Club", ident, version, background, executable)))
    notices = resources / "notices/game-room"
    notices.mkdir(parents=True)
    for notice in (repo / "lobbies/game-room/assets/fonts").glob("*LICENSE*.txt"):
        shutil.copy2(notice, notices / notice.name)
    for file in ["LICENSE", "THIRD_PARTY.md"]:
        shutil.copy2(repo / file, resources / file)
    catalog = resources / "catalog/games"
    catalog.mkdir(parents=True)
    for file in (repo / "catalog/games").glob("*.json"):
        if "mac" in json.loads(file.read_text(encoding="utf-8")).get("downloads", {}):
            shutil.copy2(file, catalog / file.name)
    shutil.copy2(repo / "catalog/schema.json", catalog.parent / "schema.json")
    # Record the lobby executable as built (before signing changes it),
    # relative to Resources; the bundle check verifies its signature.
    digest = hashlib.sha256(game_room.read_bytes()).hexdigest()
    hashes = {"../Helpers/Splitscreen Club Game Room.app/Contents/MacOS/Splitscreen Club Game Room": digest}
    revision = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()
    (resources / "build.json").write_text(json.dumps({"commit": revision, "version": version,
                                                    "binary_commit": binary_revision or revision, "assets": hashes}, indent=2) + "\n", encoding="utf-8")
    return app


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--game-room", type=Path, required=True,
                        help="Universal Warp Game Room executable (game-room from ontola/warp-game-engine)")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--binary-revision")
    parser.add_argument("--sign-identity", default="-",
                        help="Developer ID Application identity; '-' signs ad hoc")
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    app = package(repo, args.binaries, args.game_room, args.output, args.version, args.binary_revision)
    iconset = args.output / "SplitscreenClub.iconset"
    iconset.mkdir()
    for size in [16, 32, 128, 256, 512]:
        for scale in [1, 2]:
            name = f"icon_{size}x{size}" + ("@2x" if scale == 2 else "") + ".png"
            subprocess.run(["sips", "-z", str(size * scale), str(size * scale), str(repo / "site/icon.png"),
                            "--out", str(iconset / name)], check=True, stdout=subprocess.DEVNULL)
    icon = app / "Contents/Resources/SplitscreenClub.icns"
    subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(icon)], check=True)
    shutil.copy2(icon, app / "Contents/Helpers/Splitscreen Club Game Room.app/Contents/Resources/SplitscreenClub.icns")
    links = app / "Contents/Helpers/Splitscreen Club Link.app/Contents"
    (links / "MacOS").mkdir(parents=True)
    (links / "Resources").mkdir()
    # The executable is "Splitscreen Club Link"; a CFBundleExecutable that names
    # another file leaves it unsigned and Developer ID signing fails.
    link_plist = plist("Splitscreen Club Link", "io.ontola.gamenight.link", args.version, True, "Splitscreen Club Link")
    link_plist["CFBundleURLTypes"] = [{"CFBundleURLName": "Splitscreen Club games", "CFBundleURLSchemes": ["gamenight"]}]
    (links / "Info.plist").write_bytes(plistlib.dumps(link_plist))
    shutil.copy2(icon, links / "Resources/SplitscreenClub.icns")
    architectures = []
    for arch in ["arm64", "x86_64"]:
        binary = args.output / ("GameNightLink-" + arch)
        subprocess.run(["swiftc", "-target", arch + "-apple-macosx12.0", str(repo / "scripts/macos-link.swift"), "-o", str(binary)], check=True)
        architectures.append(str(binary))
    subprocess.run(["lipo", "-create", *architectures, "-output", str(links / "MacOS/Splitscreen Club Link")], check=True)
    # Sign inside out. Ad-hoc signing only permits Apple Silicon execution; a
    # Developer ID signature with hardened runtime and timestamp is what
    # notarization (and so Gatekeeper on other Macs) requires.
    sign = ["codesign", "--force", "--sign", args.sign_identity]
    if args.sign_identity != "-":
        sign += ["--options", "runtime", "--timestamp"]
    for path in [app / "Contents/Resources/bin/gamenight-daemon", app / "Contents/Helpers/Splitscreen Club Game Room.app", links.parent, app]:
        subprocess.run([*sign, str(path)], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
    print(app)


if __name__ == "__main__":
    main()
