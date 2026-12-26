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
            self.assertEqual(session.receive(second), dict(uid=B["uid"], name=B["name"], department="总部/研发/平台", chat=True))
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

    def test_native_text_requires_ready_and_capability(self):
        s = d.Session(A["uid"])
        hello, ready = d.introduction(A)
        number = 2**62+33
        text = ' 研发 & <项目> "test" &nbsp; 🐈\n下一行：  空格 '
        message = d.text_packet(number, text)
        self.assertIsNone(s.receive(message))
        s.receive(ready)
        self.assertIsNone(s.receive(message))
        s.receive(d.document(1000, {"INFO": {"NAME": "旧版"}}))
        self.assertIsNone(s.receive(message))
        self.assertTrue(s.receive(hello)["chat"])
        self.assertEqual(s.receive(message), dict(uid=A["uid"], message=number, text=text))
        self.assertEqual(s.receive(d.document(1005, {"MSG_ID": number}))["ack"], number)
        for invalid in ("", "-1", "0", str(2**64), "2.1", "0xff"):
            self.assertIsNone(s.receive(d.document(1005, {"MSG_ID": invalid})))
        for invalid in ("", "\x00", "a"*4097, "\uFFFF"):
            with self.assertRaises(ValueError):
                d.text_packet(1, invalid)

    def test_fragments_and_unsupported_content(self):
        s = d.Session(B["uid"])
        for packet in d.introduction(B):
            s.receive(packet)
        def incoming(parts, kind=0, hidden=0):
            body = json.dumps(dict(app="shiyeline", type=kind, dt=parts))
            return s.receive(d.document(1004, dict(MSG_ID=7, MSG=body, HIDE_RECORD=hidden)))
        parts = [{"txt":{"v":"第一行"}}, {"fmt":{"t":"br"}}, {"text":"第二行"}]
        self.assertEqual(incoming(parts, 1)["text"], "第一行\n第二行")
        self.assertEqual(incoming([{"lnk":{"href":"https://example.test/a","v":"label"}}])["text"], "https://example.test/a")
        self.assertIsNone(incoming([{"lnk":{"v":"file:///example"}}]))
        self.assertIsNone(incoming(parts, hidden=1))
        self.assertIsNone(incoming(parts, 8))
        self.assertIsNone(incoming(parts + [{"img":{}}]))
        self.assertIsNone(incoming([{"txt":"x"}]*257))
        self.assertIsNone(incoming([{"txt":{"v":"\ud800"}}]))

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
        with contextlib.redirect_stdout(io.StringIO()):
            b.poll(start + 111)
        self.assertFalse(b.contacts or b.sessions)


if __name__ == "__main__":
    unittest.main()
