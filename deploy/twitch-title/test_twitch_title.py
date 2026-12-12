import importlib.util
import json
import os
import stat
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("tt", os.path.join(os.path.dirname(__file__), "twitch-title.py"))
tt = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tt)


class FakeHttp:
    def __init__(self, feeds, patch_statuses=None):
        self.feeds = list(feeds)
        self.calls = []
        self.patch_statuses = list(patch_statuses or [])
        self.n = 0

    def request(self, method, url, headers=None, body=None):
        self.calls.append((method, url, headers, body))
        if "director.json" in url:
            return 200, json.dumps({"title": self.feeds.pop(0)}).encode()
        if "oauth2/token" in url:
            self.n += 1
            return 200, json.dumps({"access_token": "acc%d" % self.n, "refresh_token": "ref%d" % self.n, "expires_in": 3600}).encode()
        if method == "PATCH":
            return (self.patch_statuses.pop(0) if self.patch_statuses else 204), b""
        raise AssertionError(url)


def make_dir():
    d = tempfile.mkdtemp()
    for name, text in (("client-id", "cid\n"), ("refresh-token", "ref0\n")):
        with open(os.path.join(d, name), "w") as f:
            f.write(text)
    return d


class Tests(unittest.TestCase):
    def test_should_set(self):
        self.assertTrue(tt.should_set("a", None))
        self.assertFalse(tt.should_set("a", "a"))
        self.assertTrue(tt.should_set("b", "a"))

    def test_atomic_write_mode_and_content(self):
        d = tempfile.mkdtemp()
        p = os.path.join(d, "t")
        tt.write_atomic(p, "one\n")
        tt.write_atomic(p, "two\n")
        self.assertEqual(open(p).read(), "two\n")
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(os.stat(p).st_mode), 0o600)
        self.assertEqual(os.listdir(d), ["t"])

    def test_title_changes_set_once_and_rotate_token(self):
        d = make_dir()
        http = FakeHttp(["A", "A", None, "B", None, None])
        tw = tt.Twitch(http, d, clock=lambda: 1000.0)
        last = None
        for _ in range(6):
            last, status = tt.step(http, "k", tw, last, False)
            self.assertEqual(status, 200)
        patches = [c for c in http.calls if c[0] == "PATCH"]
        self.assertEqual([json.loads(c[3])["title"] for c in patches], ["A", tt.IDLE_TITLE, "B", tt.IDLE_TITLE])
        self.assertEqual(tt.IDLE_TITLE, "melee.rs ladder")
        # One refresh served both (token cached), and the rotated refresh token was stored.
        self.assertEqual(http.n, 1)
        self.assertEqual(open(os.path.join(d, "refresh-token")).read().strip(), "ref1")
        self.assertEqual(patches[0][2]["Authorization"], "Bearer acc1")

    def test_refresh_near_expiry_and_on_401(self):
        d = make_dir()
        now = [1000.0]
        http = FakeHttp(["A", "B"], patch_statuses=[401, 204, 204])
        tw = tt.Twitch(http, d, clock=lambda: now[0])
        last, _ = tt.step(http, "k", tw, None, False)  # 401 -> refresh again -> 204
        self.assertEqual(http.n, 2)
        self.assertEqual(last, "A")
        now[0] += 3600 - 100  # within 5 minutes of expiry
        tt.step(http, "k", tw, last, False)
        self.assertEqual(http.n, 3)
        self.assertEqual(open(os.path.join(d, "refresh-token")).read().strip(), "ref3")

    def test_dry_run_touches_nothing(self):
        d = make_dir()
        http = FakeHttp(["A"])
        last, _ = tt.step(http, "k", None, None, True)
        self.assertEqual(last, "A")
        self.assertEqual([c[0] for c in http.calls], ["GET"])
        self.assertEqual(open(os.path.join(d, "refresh-token")).read().strip(), "ref0")


if __name__ == "__main__":
    unittest.main()
