# SPDX-License-Identifier: GPL-3.0-only
"""Directory-only ENet client. JSON Lines in/out, no disk access to peer data."""
import ipaddress
import json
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
TAGS = {1000: "X_HANDSHARK", 1018: "X_READY", 1017: "X_QUIT", 1003: "X_CHANGE_INFO"}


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
    # No messaging, groups, direct file reception, remote control or update service.
    info = dict(CORP_ID=config["uid"], CORP_TIME=int(time.time()),
                NAME=config["name"], DEPARTMENT=config["department"],
                GROUP="Default", STATUS=0, ACTIVE_SEND=0)
    capabilities = dict(MAJOR=3, MINOR=4, BUILD=3055, APP=1, MSG="", FILE_TRAN="", QGROUP="")
    return (
        document(1000, {"FEATURE": capabilities, "INFO": info, "NET": {}}),
        document(1018, {"USER_ID": config["uid"], "PARAM": 0})
    )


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
        current = (self.name, self.dept)
        if self.ready and self.initial and self.name and self.sent != current:
            self.sent = current
            return dict(uid=self.uid, name=self.name, department=self.dept)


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

    def close(self, ip):
        entry = self.sessions.pop(ip, None)
        if entry:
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
                    output(ip=ip, **profile)
                    if profile.get("quit"):
                        self.close(ip)
                        self.contacts.pop(ip, None)
        for ip, (_, state, start) in list(self.sessions.items()):
            # Keep live cards for department changes and QUIT. Rotate completed
            # lookups under load so a burst of announcements cannot starve a peer.
            if ((not state.sent and now - start > 6)
                    or (state.sent and self.pending and now - start > 2)):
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
