#!/usr/bin/env python3
"""Sets the Twitch channel title from the site's director.json (docs/ladder.md, "Channel overlays").

Root-run on the VPS, stdlib only. Every 15 s it reads the director feed; when it carries a new
title it refreshes the Twitch token (public client, the refresh token rotates and is written back
before the access token is used) and PATCHes the channel. Never prints a token, the overlay key
or a URL holding it.

  --dry-run   do everything except the token refresh and the PATCH; print the title it would set.
"""
import json
import os
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

TWITCH_DIR = "/etc/autobracket/twitch"
KEY_FILE = "/etc/autobracket/channel-overlay-key"
DIRECTOR = "http://172.17.0.1:8791/overlay/channel/{key}/director.json"
BROADCASTER_ID = "1618872711"
IDLE_TITLE = "melee.rs ladder"  # the title while nothing is on air (director title is null)
POLL_SECS = 15
MAX_BACKOFF = 300
EXPIRY_MARGIN = 300


def log(msg):
    print(msg, flush=True)


def read_file(path):
    with open(path, "r", encoding="utf-8") as f:
        return f.read().strip()


def write_atomic(path, text):
    """Writes `text` to `path` through a temp file in the same directory (mode 600) and a rename."""
    d = os.path.dirname(path) or "."
    fd, tmp = tempfile.mkstemp(dir=d, prefix=".tmp-")
    try:
        if hasattr(os, "fchmod"):
            os.fchmod(fd, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def should_set(title, last):
    """Whether `title` (from the director feed) is one to set now."""
    return isinstance(title, str) and title != "" and title != last


class Http:
    """The network, replaceable in tests: request(method, url, headers, body) -> (status, bytes)."""

    def request(self, method, url, headers=None, body=None):
        req = urllib.request.Request(url, data=body, method=method, headers=headers or {})
        try:
            with urllib.request.urlopen(req, timeout=15) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()


class Twitch:
    def __init__(self, http, twitch_dir, clock=time.time):
        self.http = http
        self.dir = twitch_dir
        self.clock = clock
        self.token = None
        self.expires = 0.0
        self.client_id = read_file(os.path.join(twitch_dir, "client-id"))
        self.refresh_path = os.path.join(twitch_dir, "refresh-token")
        read_file(self.refresh_path)  # must exist

    def refresh(self):
        form = "grant_type=refresh_token&client_id={}&refresh_token={}".format(
            urllib.parse.quote(self.client_id, safe=""), urllib.parse.quote(read_file(self.refresh_path), safe="")
        ).encode()
        status, body = self.http.request(
            "POST", "https://id.twitch.tv/oauth2/token", {"Content-Type": "application/x-www-form-urlencoded"}, form
        )
        if status != 200:
            raise RuntimeError("token refresh: http %d" % status)
        data = json.loads(body)
        # The refresh token rotates: keep the new one before the access token is used.
        if data.get("refresh_token"):
            write_atomic(self.refresh_path, data["refresh_token"] + "\n")
        self.token = data["access_token"]
        self.expires = self.clock() + float(data.get("expires_in", 0))

    def access(self):
        if self.token is None or self.clock() > self.expires - EXPIRY_MARGIN:
            self.refresh()
        return self.token

    def set_title(self, title):
        for attempt in (0, 1):
            headers = {
                "Client-Id": self.client_id,
                "Authorization": "Bearer " + self.access(),
                "Content-Type": "application/json",
            }
            url = "https://api.twitch.tv/helix/channels?broadcaster_id=" + BROADCASTER_ID
            status, _ = self.http.request("PATCH", url, headers, json.dumps({"title": title}).encode())
            if status == 401 and attempt == 0:
                self.token = None
                continue
            if status not in (200, 204):
                raise RuntimeError("title patch: http %d" % status)
            return


def poll(http, key):
    """The director feed: (status, parsed or None)."""
    status, body = http.request("GET", DIRECTOR.format(key=key))
    if status != 200:
        return status, None
    return status, json.loads(body)


def step(http, key, twitch, last, dry_run):
    """One poll; returns (new last title, http status of the feed)."""
    status, feed = poll(http, key)
    if feed is None:
        return last, status
    title = feed.get("title")
    if not isinstance(title, str) or title == "":
        title = IDLE_TITLE
    if should_set(title, last):
        if dry_run:
            log("dry run, would set: " + title)
        else:
            twitch.set_title(title)
            log("title set: " + title)
        return title, status
    return last, status


def main(argv):
    dry_run = "--dry-run" in argv
    try:
        key = read_file(KEY_FILE)
        twitch = None
        if not dry_run:
            twitch = Twitch(Http(), TWITCH_DIR)
        else:
            read_file(os.path.join(TWITCH_DIR, "client-id"))
            read_file(os.path.join(TWITCH_DIR, "refresh-token"))
    except OSError as e:
        log("missing file: %s" % getattr(e, "filename", "?"))
        return 1
    http = Http()
    last = None
    seen = None
    delay = POLL_SECS
    while True:
        try:
            last, status = step(http, key, twitch, last, dry_run)
            if status != seen:
                log("director: %d" % status)
                seen = status
            delay = POLL_SECS if status == 200 else min(max(delay * 2, 30), MAX_BACKOFF)
        except Exception as e:  # never log the message of a urllib error: it can hold the URL
            log("error: %s" % type(e).__name__ + (": " + str(e) if isinstance(e, RuntimeError) else ""))
            delay = min(max(delay * 2, 30), MAX_BACKOFF)
        time.sleep(delay)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
