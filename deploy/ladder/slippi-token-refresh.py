#!/usr/bin/env python3
"""Keep the ladder viewer's Firebase ID token fresh.

`melee slippi-viewer --token-file` reads a one-hour Firebase ID token and re-reads it on every
(re)connect. This trades the Slippi account's refresh token for a new ID token at Google's
secure-token endpoint (what the Launcher's Firebase SDK does) and writes it atomically for the
viewer's user. Run as root from slippi-token-refresh.timer (every 45 min).

Files (defaults):
  /etc/ladder/slippi-refresh-token  root:root 0600   refresh token (rotated in place if Google rotates it)
  /etc/ladder/firebase-api-key      root:root 0644   the Launcher's public Firebase web API key
  /etc/ladder/slippi-token          ladder:ladder 0600  the ID token the viewer reads (written here)

Never prints either token or a response body. Errors go to stderr with a syslog <3> prefix (journal
priority "err") and exit non-zero, so the unit shows as failed.
"""
import argparse
import json
import os
import pwd
import re
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request

ENDPOINT = "https://securetoken.googleapis.com/v1/token"
TOKEN_CHARS = re.compile(r"[A-Za-z0-9_\-]+")
JWT = re.compile(r"[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+")
API_KEY = re.compile(r"AIza[0-9A-Za-z_\-]{35}")


def fail(msg: str, code: int = 1) -> "None":
    print(f"<3>slippi-token-refresh: {msg}", file=sys.stderr, flush=True)
    sys.exit(code)


def info(msg: str) -> None:
    print(f"<6>slippi-token-refresh: {msg}", file=sys.stderr, flush=True)


def read_one_line(path: str, what: str) -> str:
    try:
        with open(path, "r", encoding="ascii") as f:
            s = f.read(64 << 10).strip()
    except FileNotFoundError:
        fail(f"{what} file {path} is missing")
    except (OSError, UnicodeDecodeError) as e:
        fail(f"{what} file {path}: {type(e).__name__}")
    if not s:
        fail(f"{what} file {path} is empty (fill it: owner step)")
    if "\n" in s or "\r" in s:
        fail(f"{what} file {path} is not one line")
    return s


def write_atomic(path: str, data: str, uid: int, gid: int, mode: int = 0o600) -> None:
    d = os.path.dirname(path) or "."
    fd, tmp = tempfile.mkstemp(prefix="." + os.path.basename(path) + ".", dir=d)
    try:
        os.fchmod(fd, mode)
        os.fchown(fd, uid, gid)
        with os.fdopen(fd, "w", encoding="ascii") as f:
            f.write(data + "\n")
            f.flush()
            os.fsync(f.fileno())
        os.rename(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
    dfd = os.open(d, os.O_DIRECTORY)
    try:
        os.fsync(dfd)
    finally:
        os.close(dfd)


def google_error(body: bytes) -> str:
    """Google's error code (e.g. INVALID_REFRESH_TOKEN), never free text that could echo input."""
    try:
        msg = json.loads(body.decode("utf-8", "replace"))["error"]["message"]
    except Exception:
        return "unrecognised error body"
    if isinstance(msg, str) and re.fullmatch(r"[A-Z_]{3,64}( : [A-Za-z ]{0,80})?", msg):
        return msg.split(" : ")[0]
    if isinstance(msg, str) and msg.startswith("API key not valid"):
        return "API key not valid"
    return "unrecognised error message"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--refresh-token-file", default="/etc/ladder/slippi-refresh-token")
    ap.add_argument("--api-key-file", default="/etc/ladder/firebase-api-key")
    ap.add_argument("--out", default="/etc/ladder/slippi-token")
    ap.add_argument("--user", default="ladder", help="owner of --out")
    a = ap.parse_args()

    try:
        pw = pwd.getpwnam(a.user)
    except KeyError:
        fail(f"no user {a.user}")
    refresh = read_one_line(a.refresh_token_file, "refresh token")
    if not TOKEN_CHARS.fullmatch(refresh):
        fail(f"refresh token file {a.refresh_token_file} has unexpected characters")
    key = read_one_line(a.api_key_file, "API key")
    if not API_KEY.fullmatch(key):
        fail(f"API key file {a.api_key_file} does not hold a Firebase web API key (AIza...)")

    body = urllib.parse.urlencode({"grant_type": "refresh_token", "refresh_token": refresh}).encode()
    req = urllib.request.Request(
        ENDPOINT + "?key=" + urllib.parse.quote(key),
        data=body,
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            raw = r.read(1 << 20)
    except urllib.error.HTTPError as e:
        fail(f"token endpoint said HTTP {e.code}: {google_error(e.read(1 << 16))}")
    except urllib.error.URLError as e:
        fail(f"token endpoint unreachable: {type(e.reason).__name__}")
    except OSError as e:
        fail(f"token endpoint request failed: {type(e).__name__}")

    try:
        j = json.loads(raw)
        id_token = j["id_token"]
        expires = int(j.get("expires_in", 0))
        new_refresh = j.get("refresh_token")
    except Exception:
        fail("token endpoint answer was not the expected JSON")
    if not isinstance(id_token, str) or not JWT.fullmatch(id_token):
        fail("token endpoint answer had no usable id_token")

    try:
        write_atomic(a.out, id_token, pw.pw_uid, pw.pw_gid)
    except OSError as e:
        fail(f"writing {a.out}: {type(e).__name__}")
    info(f"ID token written to {a.out}, valid for {expires} s")

    if isinstance(new_refresh, str) and new_refresh != refresh:
        if not TOKEN_CHARS.fullmatch(new_refresh):
            fail("token endpoint returned a malformed refresh token; kept the old one")
        try:
            write_atomic(a.refresh_token_file, new_refresh, 0, 0)
        except OSError as e:
            fail(f"saving the rotated refresh token: {type(e).__name__}")
        info("refresh token rotated and saved")


if __name__ == "__main__":
    main()
