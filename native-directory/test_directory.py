# SPDX-License-Identifier: GPL-3.0-only
import time
import unittest
import contextlib
import io
import json

import directory as d


def config(ip, letter, name):
    return dict(bind=ip, uid=letter * 32, instance=letter * 16, name=name, department=" 总部 /研发/平台 ")


A = config("127.0.0.1", "a", "甲")
B = config("127.0.0.2", "b", "乙 & <同事>")


class DirectoryTests(unittest.TestCase):
    def test_ready_and_profile_required(self):
        hello, ready = d.introduction(B)
        for first, second in ((hello, ready), (ready, hello)):
            session = d.Session(B["uid"])
            self.assertIsNone(session.receive(first))
            self.assertEqual(session.receive(second), dict(uid=B["uid"], name=B["name"], department="总部/研发/平台"))
            self.assertIsNone(session.receive(hello))
            change = d.document(1003, {"DEPARTMENT": "分部/技术"})
            self.assertEqual(session.receive(change)["department"], "分部/技术")
            self.assertIsNone(session.receive(change))
            self.assertEqual(session.receive(d.document(1017, {})), dict(uid=B["uid"], quit=True))

    def test_wrong_peer_or_invalid_fields(self):
        session = d.Session(A["uid"])
        for invalid in [b"short", b"X" * 65537, d.card(B["uid"], B["instance"], "127.255.255.255"),
                        d.introduction(B)[1], d.encode_payload(1000, "<!DOCTYPE foo><X_HANDSHARK/>")]:
            with self.assertRaises(ValueError):
                session.receive(invalid)
        self.assertIsNone(session.receive(d.document(1003, {"NAME": "bad"})))
        self.assertIsNone(session.receive(d.introduction(A)[1]))
        self.assertIsNone(session.receive(d.document(1017, {})))
        self.assertIsNone(session.receive(d.document(1000, {"INFO": {"NAME": " "}})))
        for bad in ("a//b", "a/b/c/d", "x"*33, "a\nb"):
            self.assertEqual(d.department(bad), "")

    def test_loopback_only(self):
        a, b = d.Directory(A), d.Directory(B)
        start = time.monotonic()
        a.observe(dict(ip=B["bind"], uid=B["uid"], subnet="127.255.255.255"), start)
        b.observe(dict(ip=A["bind"], uid=A["uid"], subnet="127.255.255.255"), start)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            while time.monotonic() < start+3 and output.getvalue().count("\n") < 2:
                a.poll(time.monotonic())
                b.poll(time.monotonic())
                time.sleep(.005)
            self.assertCountEqual([json.loads(line)["name"] for line in output.getvalue().splitlines()], [A["name"], B["name"]])
        a.observe(dict(reset=True), start)
        self.assertFalse(a.contacts or a.sessions)
        b.poll(start + 111)
        self.assertFalse(b.contacts or b.sessions)


if __name__ == "__main__":
    unittest.main()
