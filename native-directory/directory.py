# SPDX-License-Identifier: GPL-3.0-only
"""Directory and direct text ENet client. JSON Lines in/out, no disk access to peer data."""
import ipaddress
import json
import os
import queue
import struct
import sys
import threading
import time
import xml.etree.ElementTree as xml

import enet
from wire_codec import encode_payload, decode_payload

PORT = 9012
LIMIT = 64
TAGS = {1000: "X_HANDSHARK", 1018: "X_READY", 1017: "X_QUIT", 1003: "X_CHANGE_INFO",
        1004: "X_SEND_MSG", 1005: "X_SEND_MSG_ACK"}
MAX_TEXT = 4096


def valid_uid(uid):
    return len(uid) == 32 and uid != "0" * 32 and all(c in "abcdef0123456789" for c in uid)


def card(uid, instance, subnet):
    data = bytearray(304)
    struct.pack_into(">IIII", data, 0, 304, 4, 1, 0x5FC1D8EC)
    data[20:24] = ipaddress.IPv4Address(subnet).packed
    struct.pack_into(">HHH", data, 24, 9011, PORT, PORT)
    data[30:62] = uid.encode("ascii")
    data[95:111] = instance.encode("ascii")
    struct.pack_into(">II", data, 160, 500, 0xC00700)
    return bytes(data)


def document(command, content):
    root = xml.Element(TAGS[command], docver="1")
    for name, value in content.items():
        node = xml.SubElement(root, name)
        if isinstance(value, dict):
            for key, field in value.items():
                xml.SubElement(node, key).text = str(field)
        else:
            node.text = str(value)
    return encode_payload(command, xml.tostring(root, encoding="unicode"))


def introduction(config):
    # No groups, direct file reception, remote control or update service.
    info = dict(CORP_ID=config["uid"], CORP_TIME=int(time.time()),
                NAME=config["name"], DEPARTMENT=config["department"],
                GROUP="Default", STATUS=0, ACTIVE_SEND=0)
    capabilities = dict(MAJOR=3, MINOR=4, BUILD=3055, APP=1, MSG="2:1", FILE_TRAN="", QGROUP="")
    return (
        document(1000, {"FEATURE": capabilities, "INFO": info, "NET": {}}),
        document(1018, {"USER_ID": config["uid"], "PARAM": 0})
    )


def valid_text(value):
    return (isinstance(value, str) and 0 < len(value) <= MAX_TEXT and value.strip()
            and all((c in "\t\r\n" or ord(c) >= 32) and c not in "\ufffe\uffff"
                    and not 0xD800 <= ord(c) <= 0xDFFF for c in value))


def message_id(value):
    if (isinstance(value, str) and 1 <= len(value) <= 20
            and value.isascii() and value.isdecimal() and 0 < int(value) < 2**64):
        return int(value)


def text_packet(number, text):
    if not valid_text(text) or not message_id(str(number)):
        raise ValueError("invalid text")
    body = {"app": "shiyeline", "type": "0", "ver": "6.0", "id": os.urandom(16).hex(),
            "dt": [{"txt": {"t": "normal", "v": text}}],
            "ft": {"n": "微软雅黑", "s": "9", "c": "0x000000", "b": "0", "i": "0", "u": "0"}}
    # Classic uses XML-escaped JSON and the HTML space entity within MSG.
    data = json.dumps(body, ensure_ascii=False, indent=3, separators=(",", " : ")) + "\n"
    node = xml.Element("MSG")
    node.text = data
    field = xml.tostring(node, encoding="unicode").replace('"', "&quot;").replace(" ", "&nbsp;")
    frame = (f'<X_SEND_MSG docver="1"><MSG_ID>{number}</MSG_ID><RECEIPT>0</RECEIPT>'
             f'{field}<MSG_TIME>0</MSG_TIME><OFFLINE>0</OFFLINE><HIDE_RECORD>0</HIDE_RECORD></X_SEND_MSG>')
    packet = encode_payload(1004, frame)
    if len(packet) > 65536:
        raise ValueError("size")
    return packet


def link_text(value):
    # Show the actual web address as plain text, never follow it or trust a label.
    for _ in range(2):
        if not isinstance(value, dict):
            break
        value = next((value[k] for k in ("href", "url", "lnk", "link", "target", "v") if k in value), None)
    if (isinstance(value, str) and value.lower().startswith(("http://", "https://"))
            and value.isprintable() and not any(c.isspace() for c in value)):
        return value


def read_text(root):
    # Never save hidden conversations or misreport unsupported media as delivered text.
    if root.findtext("HIDE_RECORD", "0") != "0":
        return
    try:
        body = json.loads(root.findtext("MSG", ""))
    except (ValueError, RecursionError):
        return
    if (not isinstance(body, dict) or body.get("app") != "shiyeline"
            or str(body.get("type")) not in ("0", "1")):
        return
    parts = body.get("dt")
    if not isinstance(parts, list) or not 1 <= len(parts) <= 256:
        return
    lines = []
    for part in parts:
        if not isinstance(part, dict) or any(k in part for k in ("img", "file", "file2", "retrieve")):
            return
        run = part.get("txt", part.get("text"))
        link_keys = ("lnk", "link", "href", "url", "hyperlink")
        explicit = next((key for key in link_keys if key in part), None)
        if explicit:
            run = link_text(part[explicit])
        elif isinstance(run, dict):
            if run.get("t") in link_keys or any(key in run for key in (*link_keys, "target")):
                run = link_text(run)
            elif run.get("t", "normal") in ("normal", "compatible", "sys", "md"):
                run = run.get("v")
            else:
                return
        if isinstance(run, str):
            lines.append(run)
        elif "nl" in part or "br" in part:
            lines.append("\n")
        elif "fmt" in part:
            fmt = part["fmt"]
            if isinstance(fmt, dict):
                fmt = fmt.get("t") or fmt.get("v")
            if fmt in ("nl", "br", "\n"):
                lines.append("\n")
        else:
            return
    text = "".join(lines)
    return text if valid_text(text) else None


def department(value):
    parts = [s.strip() for s in value.split("/")]
    if len(parts) > 3 or any(not p or len(p) > 32 or not p.isprintable() for p in parts):
        return ""
    return "/".join(parts)


class Session:
    """Accept only a live peer matching the caller's discovery announcement."""
    def __init__(self, uid):
        self.uid = uid
        self.ready = False
        self.initial = False
        self.name = ""
        self.dept = ""
        self.sent = None
        self.chat = False
        self.last_text = None

    def receive(self, payload):
        if not 8 <= len(payload) <= 65536:
            raise ValueError("size")
        size, cmd = struct.unpack_from(">II", payload)
        if size != len(payload):
            raise ValueError("framing")
        if cmd == 4:
            if (size != 304 or payload[8:16] != struct.pack(">II", 1, 0x5FC1D8EC)
                    or payload[62] or payload[30:62].lower() != self.uid.encode("ascii")):
                raise ValueError("identity")
            return
        if cmd not in TAGS:
            return
        decoded = decode_payload(payload)
        if not decoded or decoded[0] != cmd or b"<!" in decoded[1]:
            raise ValueError("invalid packet")
        text = decoded[1].decode("utf-8").rstrip("\x00")
        root = xml.fromstring(text.replace("&nbsp;", " "))
        if root.tag != TAGS[cmd] or len(list(root.iter())) > 600:
            raise ValueError("document")
        if cmd in (1004, 1005):
            number = message_id(root.findtext("MSG_ID"))
            if not (self.sent and self.chat and number):
                return
            if cmd == 1005:
                return dict(uid=self.uid, ack=number)
            content = read_text(root)
            if content:
                return dict(uid=self.uid, message=number, text=content)
            return
        if cmd == 1017:
            if self.ready and self.sent:
                return dict(uid=self.uid, quit=True)
            return
        if cmd == 1018:
            if root.findtext("USER_ID", "").lower() != self.uid:
                raise ValueError("identity")
            self.ready = True
        else:
            fields = root.find("INFO")
            if fields is None:
                if cmd != 1003:
                    raise ValueError("profile")
                fields = root
            if cmd == 1003 and not (self.ready and self.initial):
                return
            name = fields.findtext("NAME", "").strip()
            if name and len(name) <= 64 and name.isprintable():
                self.name = name
            if fields.find("DEPARTMENT") is not None:
                self.dept = department(fields.findtext("DEPARTMENT", ""))
            if cmd == 1000:
                self.initial = True
                self.chat = root.findtext("FEATURE/MSG", "").strip() not in ("", "0")
        current = (self.name, self.dept, self.chat)
        if self.ready and self.initial and self.name and self.sent != current:
            self.sent = current
            return dict(uid=self.uid, name=self.name, department=self.dept, chat=self.chat)


def output(**fields):
    print(json.dumps(fields, separators=(",", ":")), flush=True)


class Directory:
    def __init__(self, config):
        self.bind = ipaddress.IPv4Address(config["bind"])
        if not valid_uid(config["uid"]) or len(config["instance"]) != 16:
            raise ValueError("identity")
        self.config = config
        self.hello = introduction(config)
        self.host = enet.Host(enet.Address(config["bind"].encode(), PORT), LIMIT, 1, 0, 0)
        self.contacts = {}
        self.sessions = {}
        self.pending = {}

    def observe(self, request, now):
        if request.get("reset"):
            for peer, _, _ in self.sessions.values():
                peer.reset()
            self.sessions.clear()
            self.contacts.clear()
            self.pending.clear()
            return
        ip, uid = request["ip"], request["uid"]
        address = ipaddress.IPv4Address(ip)
        if (address.is_unspecified or address.is_multicast or address == self.bind
                or address.is_loopback != self.bind.is_loopback
                or not valid_uid(uid) or uid == self.config["uid"]):
            return
        if "message" in request or "ack" in request:
            self.send_text_event(ip, uid, request, now)
            return
        old = self.contacts.get(ip)
        if not old and len(self.contacts) >= 2048:
            return
        if old and old[0] != uid:
            self.close(ip)
        self.contacts[ip] = (uid, request["subnet"], now)
        if ip not in self.sessions:
            self.pending[ip] = uid

    def dial(self, now):
        for ip in list(self.pending):
            if len(self.sessions) >= LIMIT:
                break
            uid = self.pending.pop(ip)
            if ip not in self.contacts or ip in self.sessions:
                continue
            peer = self.host.connect(enet.Address(ip.encode(), PORT), 1, 0)
            if peer:
                self.sessions[ip] = (peer, Session(uid), now)

    def send_text_event(self, ip, uid, request, now):
        active = self.sessions.get(ip)
        entry = self.contacts.get(ip)
        message = request.get("message")
        if (active and entry and entry[0] == uid and now - entry[2] <= 110
                and active[1].uid == uid and active[1].sent and active[1].chat):
            peer, state, _ = active
            try:
                packet = (text_packet(message, request["text"]) if message
                          else document(1005, {"MSG_ID": request["ack"]}))
                peer.send(0, enet.Packet(packet, enet.PACKET_FLAG_RELIABLE))
                state.last_text = now
                return
            except (ValueError, OverflowError, RuntimeError, OSError):
                pass
        if message:
            output(ip=ip, uid=uid, failed=message)

    def close(self, ip, notify=True):
        entry = self.sessions.pop(ip, None)
        if entry:
            if entry[1].sent and entry[1].chat and notify:
                output(ip=ip, uid=entry[1].uid, lost=True)
            entry[0].disconnect_now(0)

    def poll(self, now):
        self.dial(now)
        for _ in range(128):
            ev = self.host.service(0)
            if ev.type == enet.EVENT_TYPE_NONE:
                break
            peer = ev.peer
            ip = peer.address.host
            if isinstance(ip, bytes):
                ip = ip.decode("ascii")
            active = self.sessions.get(ip)
            if ev.type == enet.EVENT_TYPE_DISCONNECT:
                if active and active[0].incomingPeerID == peer.incomingPeerID:
                    self.sessions.pop(ip, None)
                    if active[1].sent and active[1].chat:
                        output(ip=ip, uid=active[1].uid, lost=True)
                continue
            info = self.contacts.get(ip)
            if not info or now - info[2] > 110 or peer.address.port != PORT:
                peer.reset()
                continue
            if ev.type == enet.EVENT_TYPE_CONNECT:
                if active and active[0].incomingPeerID != peer.incomingPeerID:
                    # Both endpoints may dial at once. Keep the same connection on both sides.
                    if active[1].ready or self.config["uid"] < info[0]:
                        peer.reset()
                        continue
                    active[0].reset()
                self.sessions[ip] = (peer, Session(info[0]), now)
                hello = card(self.config["uid"], self.config["instance"], info[1])
                for data in (hello, *self.hello):
                    peer.send(0, enet.Packet(data, enet.PACKET_FLAG_RELIABLE))
            elif active and active[0].incomingPeerID == peer.incomingPeerID:
                try:
                    profile = active[1].receive(ev.packet.data)
                except (ValueError, ArithmeticError, struct.error, xml.ParseError, IndexError):
                    self.close(ip)
                    continue
                if profile:
                    if "message" in profile or "ack" in profile:
                        active[1].last_text = now
                    output(ip=ip, **profile)
                    if profile.get("quit"):
                        self.close(ip, notify=False)
                        self.contacts.pop(ip, None)
        for ip, (_, state, start) in list(self.sessions.items()):
            # Keep live cards for department changes and QUIT. Rotate completed
            # lookups under load so a burst of announcements cannot starve a peer.
            if ((not state.sent and now - start > 6)
                    or (state.sent and self.pending and now - start > 2
                        and (state.last_text is None or now - state.last_text > 30))):
                self.close(ip)
        for ip, entry in list(self.contacts.items()):
            if now - entry[2] > 110:
                self.close(ip)
                self.pending.pop(ip, None)
                del self.contacts[ip]
        self.host.flush()


def run():
    config = json.loads(sys.stdin.buffer.readline(4096))
    service = Directory(config)
    requests = queue.Queue(maxsize=512)
    def read():
        for line in sys.stdin.buffer:
            requests.put(json.loads(line))
        requests.put(None)
    threading.Thread(target=read, daemon=True).start()
    output(ready=True)
    while True:
        now = time.monotonic()
        for _ in range(64):
            try:
                item = requests.get_nowait()
            except queue.Empty:
                break
            if item is None:
                return
            service.observe(item, now)
        service.poll(now)
        time.sleep(0.02 if service.sessions else 0.08)


if __name__ == "__main__":
    run()
