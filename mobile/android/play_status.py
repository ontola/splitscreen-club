#!/usr/bin/env python3
"""Read-only report of the Play Console state of io.ontola.gamenight.

Prints tracks, releases, testers, country availability and store listing so a
tester's "can't download" can be diagnosed without Play Console access. Opens
an edit only to read and always deletes it; never commits anything.
"""
import json
import os

from google.oauth2 import service_account
from googleapiclient.discovery import build
from googleapiclient.errors import HttpError

PACKAGE = "io.ontola.gamenight"


def show(label, call):
    try:
        print(f"## {label}\n{json.dumps(call(), indent=2)}\n")
    except HttpError as error:
        print(f"## {label}\nHTTP {error.resp.status}: {error.reason}\n")


def main():
    credentials = service_account.Credentials.from_service_account_info(
        json.loads(os.environ["GOOGLE_PLAY_SERVICE_ACCOUNT_JSON"]),
        scopes=["https://www.googleapis.com/auth/androidpublisher"],
    )
    service = build("androidpublisher", "v3", credentials=credentials,
                    cache_discovery=False)
    edits = service.edits()
    edit = edits.insert(packageName=PACKAGE, body={}).execute()["id"]
    args = {"packageName": PACKAGE, "editId": edit}
    try:
        show("details", lambda: edits.details().get(**args).execute())
        show("listings", lambda: edits.listings().list(**args).execute())
        tracks = edits.tracks().list(**args).execute().get("tracks", [])
        print(f"## tracks\n{json.dumps(tracks, indent=2)}\n")
        for track in tracks:
            name = track["track"]
            show(f"testers {name}",
                 lambda: edits.testers().get(**args, track=name).execute())
            show(f"countries {name}",
                 lambda: edits.countryavailability().get(**args, track=name).execute())
        bundles = edits.bundles().list(**args).execute().get("bundles", [])
        print("## bundles (last 5)\n" + json.dumps(bundles[-5:], indent=2) + "\n")
        latest = max((int(b["versionCode"]) for b in bundles), default=None)
        if latest:
            show(f"generated APKs {latest}",
                 lambda: service.generatedapks().list(packageName=PACKAGE,
                                                      versionCode=latest).execute())
    finally:
        edits.delete(**args).execute()


if __name__ == "__main__":
    main()
