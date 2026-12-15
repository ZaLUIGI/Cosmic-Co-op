#!/usr/bin/env python3
"""Self-test for coop_relay. Start the relay first, e.g.:
    coop_relay --room-timeout 3 --pair-timeout 3
then run:  python test_relay.py [--room-timeout 3] [--pair-timeout 3]
"""
import argparse
import socket
import struct
import sys
import time

ap = argparse.ArgumentParser()
ap.add_argument("--host", default="127.0.0.1")
ap.add_argument("--port", type=int, default=27016)
ap.add_argument("--room-timeout", type=float, default=3.0)
ap.add_argument("--pair-timeout", type=float, default=3.0)
args = ap.parse_args()

MAGIC = b"G2CR"
ALPHA = set("ABCDEFGHJKMNPQRSTUVWXYZ23456789")
RELAY = (args.host, args.port)
fails = 0


def check(name, cond, extra=""):
    global fails
    print(("PASS " if cond else "FAIL ") + name + ((" -- " + str(extra)) if (extra and not cond) else ""))
    if not cond:
        fails += 1


def sock():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    s.settimeout(1.0)
    return s


def recv(s, t=1.0):
    s.settimeout(t)
    try:
        return s.recvfrom(2048)
    except socket.timeout:
        return None, None


def register(s):
    s.sendto(MAGIC + b"\x01", RELAY)
    d, _ = recv(s)
    return d


def join(s, code, nonce):
    s.sendto(MAGIC + b"\x04" + code + struct.pack(">I", nonce), RELAY)
    return recv(s)[0]


# --- register / code format
h = sock()
d = register(h)
check("ROOM reply shape", d is not None and len(d) == 11 and d[:5] == MAGIC + b"\x02", d)
code = d[5:11] if d else b"??????"
check("code alphabet", set(code.decode("latin1")) <= ALPHA, code)
d2 = register(h)
check("re-register returns same code", d2 is not None and d2[5:11] == code)

codes = set()
others = []
for _ in range(40):
    o = sock()
    others.append(o)
    r = register(o)
    codes.add(r[5:11] if r else None)
check("40 rooms have unique valid codes", len(codes) == 40 and all(c and set(c.decode()) <= ALPHA for c in codes))

# --- garbage must not crash
g = sock()
for junk in (b"", b"G2", b"G2CR", b"G2CR\x04abc", b"hello world", b"G2CR\xff" * 3, b"G2CR\x03zz"):
    g.sendto(junk, RELAY)

# --- join unknown
d = join(g, b"AAAAAA", 0x01020304)
check("JOIN_FAIL no such room", d == MAGIC + b"\x06" + struct.pack(">I", 0x01020304) + b"\x01", d)

# --- join ok (everything on one port: JOIN_OK {nonce, host ip, host port, guest id, flags})
def data(gid, payload):
    return MAGIC + b"\x0c" + struct.pack(">H", gid) + payload


nonce = 0xDEADBEEF
gs = sock()
d = join(gs, code, nonce)
check("JOIN_OK shape", d is not None and len(d) == 5 + 4 + 4 + 2 + 2 + 1 and d[:5] == MAGIC + b"\x05", d)
gid = None
if d and len(d) == 18:
    n, ip, hp, gid, flags = struct.unpack(">I4sHHB", d[5:])
    check("JOIN_OK nonce", n == nonce)
    check("JOIN_OK host endpoint", (socket.inet_ntoa(ip), hp) == h.getsockname(), ((socket.inet_ntoa(ip), hp), h.getsockname()))
    check("JOIN_OK: no direct try between loopback players", flags == 0, flags)
d, _ = recv(h)
check("GUEST_COMING shape", d is not None and len(d) == 5 + 4 + 2 + 2 + 1 and d[:5] == MAGIC + b"\x07", d)
if d and len(d) == 14:
    ip, gp2, gid2, flags2 = struct.unpack(">4sHHB", d[5:])
    check("GUEST_COMING guest endpoint", (socket.inet_ntoa(ip), gp2) == gs.getsockname())
    check("GUEST_COMING guest id matches", gid2 == gid, (gid2, gid))

# --- rejoin keeps the id
d = join(gs, code, nonce + 1)
check("rejoin keeps the guest id", d is not None and len(d) == 18 and struct.unpack(">I4sHHB", d[5:])[3] == gid, d)
d, _ = recv(h)
check("rejoin resends GUEST_COMING", d is not None and len(d) == 14 and struct.unpack(">4sHHB", d[5:])[2] == gid, d)

# --- forwarding, all through the relay's one port
gs.sendto(b"\x01guest-to-host", RELAY)
d, a = recv(h)
check("guest->host: tagged with the guest id", d == data(gid, b"\x01guest-to-host"), d)
check("host sees the relay's port as source", a == RELAY, a)
h.sendto(data(gid, b"\x02host-to-guest"), RELAY)
d, a = recv(gs)
check("host->guest: forwarded raw", d == b"\x02host-to-guest", d)
check("guest sees the relay's port as source", a == RELAY, a)

# a second guest gets its own id, and each gets only its own traffic
gs2 = sock()
d = join(gs2, code, 7)
gid_b = struct.unpack(">I4sHHB", d[5:])[3] if d and len(d) == 18 else None
recv(h)
check("second guest, another id", gid_b is not None and gid_b != gid, (gid, gid_b))
gs2.sendto(b"from-b", RELAY)
d, _ = recv(h)
check("guest B's traffic tagged with B's id", d == data(gid_b or 0, b"from-b"), d)
h.sendto(data(gid_b or 0, b"to-b"), RELAY)
d, _ = recv(gs2)
check("host->guest B reaches B", d == b"to-b", d)
d, _ = recv(gs, 0.3)
check("... and not guest A", d is None, d)

# strangers get nothing through
stranger = sock()
stranger.sendto(b"intruder", RELAY)
d, _ = recv(h, 0.4)
check("datagram from an unknown address not forwarded", d is None, d)
stranger.sendto(data(gid, b"fake-host"), RELAY)
d, _ = recv(gs, 0.4)
check("DATA from someone not the host not forwarded", d is None, d)
h.sendto(data(65000, b"nobody"), RELAY)
d, _ = recv(gs, 0.3)
check("DATA for an unknown guest id dropped", d is None, d)
for junk in (MAGIC + b"\x0c", MAGIC + b"\x0c\x00", MAGIC + b"\x0c" + struct.pack(">H", gid)):
    h.sendto(junk, RELAY)
gs.sendto(b"still-there", RELAY)
d, _ = recv(h)
check("relay alive after short DATA", d == data(gid, b"still-there"), d)

# --- heartbeat keeps room alive, expiry kills it
wait = args.room_timeout + 1.5
t0 = time.time()
others_alive = others[0]
hb_code = register(others_alive)[5:11]
h2 = sock()
code2 = register(h2)[5:11]
while time.time() - t0 < wait:
    h2.sendto(MAGIC + b"\x03" + code2, RELAY)
    time.sleep(0.5)
d = join(sock(), code2, 9)
check("heartbeat keeps room alive", d is not None and d[:5] == MAGIC + b"\x05", d)
recv(h2)
d = join(sock(), code, 10)
check("room expired without heartbeat", d is not None and d[:5] == MAGIC + b"\x06" and d[-1] == 1, d)
d = join(sock(), hb_code, 11)
check("other silent room expired too", d is not None and d[:5] == MAGIC + b"\x06", d)
gs.sendto(b"after-expiry", RELAY)
d, _ = recv(h, 0.4)
check("an expired room's guests are forgotten", d is None, d)

# --- idle guest link closes (room kept alive by heartbeat)
h3 = sock()
code3 = register(h3)[5:11]
g3 = sock()
d = join(g3, code3, 12)
gid3 = struct.unpack(">I4sHHB", d[5:])[3]
recv(h3)
g3.sendto(b"x1", RELAY)
d, _ = recv(h3)
check("link 3 forwards before idle", d == data(gid3, b"x1"), d)
t0 = time.time()
while time.time() - t0 < args.pair_timeout + 1.5:
    h3.sendto(MAGIC + b"\x03" + code3, RELAY)
    time.sleep(0.5)
g3.sendto(b"x2", RELAY)
d, _ = recv(h3, 0.5)
check("idle link closed", d is None, d)

# --- public rooms: the heartbeat's summary, LIST, its limits
def text(t):
    b = t.encode("latin1")
    return bytes([len(b)]) + b


def heartbeat(s, code, flags, players, most, scenario, name, stage):
    s.sendto(MAGIC + b"\x03" + code + bytes([flags, players, most, scenario]) + text(name) + text(stage), RELAY)


def parse_list(d):
    if d is None or len(d) < 11 or d[:5] != MAGIC + b"\x0b":
        return None
    nonce, total, count = struct.unpack(">IBB", d[5:11])
    at, rooms = 11, []
    for _ in range(count):
        code = d[at:at + 6].decode("latin1")
        flags, players, most, scenario = d[at + 6:at + 10]
        at += 10
        n = d[at]
        name = d[at + 1:at + 1 + n].decode("latin1")
        at += 1 + n
        n = d[at]
        stage = d[at + 1:at + 1 + n].decode("latin1")
        at += 1 + n
        rooms.append(dict(code=code, flags=flags, players=players, max=most, scenario=scenario, name=name, stage=stage, mods=None))
    tail = at < len(d)  # a whole-list answer: each room's host mods after the rooms
    for r in rooms:
        if at >= len(d):
            break
        n = d[at]
        r["mods"] = d[at + 1:at + 1 + n].decode("latin1")
        at += 1 + n
    return dict(nonce=nonce, total=total, rooms=rooms, size=len(d), end=at, tail=tail)


def ask(s, nonce, pad=256):
    s.sendto((MAGIC + b"\x0a" + struct.pack(">I", nonce)).ljust(pad, b"\x00"), RELAY)
    return parse_list(recv(s)[0])


time.sleep(args.room_timeout + 1.0)  # the earlier rooms have expired
asker = sock()
lst = ask(asker, 0x11223344)
check("LIST shape (no public rooms)", lst is not None and lst["nonce"] == 0x11223344 and lst["total"] == 0 and lst["rooms"] == [], lst)

hp = sock()
pcode = register(hp)[5:11]
hpriv = sock()
privcode = register(hpriv)[5:11]
hpriv.sendto(MAGIC + b"\x03" + privcode, RELAY)  # an old heartbeat: private
heartbeat(hp, pcode, 1, 2, 4, 1, "HostWario", "IslandFleetGalaxy")
time.sleep(0.6)
lst = ask(asker, 1)
codes_listed = [r["code"] for r in lst["rooms"]] if lst else []
check("public room listed", lst is not None and pcode.decode() in codes_listed, lst)
check("private room (old heartbeat) not listed", privcode.decode() not in codes_listed, lst)
r = next((r for r in (lst["rooms"] if lst else []) if r["code"] == pcode.decode()), None)
check("LIST entry fields", r is not None and r["name"] == "HostWario" and r["stage"] == "IslandFleetGalaxy" and r["players"] == 2 and r["max"] == 4
      and r["scenario"] == 1 and r["flags"] == 1, r)
check("LIST size matches its entries", lst is not None and lst["end"] == lst["size"], lst)

d = ask(asker, 2)
check("second LIST within 0.5 s gets no answer", d is None, d)

# a name with control characters, too long: cut to 23, printable ASCII only
time.sleep(0.6)
heartbeat(hp, pcode, 1, 2, 4, 1, "Bad\x01Name" + "x" * 40, "S" * 80)
time.sleep(0.3)
lst = ask(asker, 3)
r = next((r for r in (lst["rooms"] if lst else []) if r["code"] == pcode.decode()), None)
check("name sanitised and cut", r is not None and r["name"] == ("Bad?Name" + "x" * 40)[:23] and len(r["stage"]) == 47, r)

# full rooms after the others
hfull = sock()
fcode = register(hfull)[5:11]
heartbeat(hfull, fcode, 3, 4, 4, 2, "Full", "WorldMap01Galaxy")
hopen = sock()
ocode = register(hopen)[5:11]
heartbeat(hopen, ocode, 1, 1, 4, 1, "Open", "MarioFaceShipGalaxy")
time.sleep(0.6)
lst = ask(asker, 4)
order = [r["code"] for r in lst["rooms"]] if lst else []
check("full room listed after open ones", fcode.decode() in order and ocode.decode() in order and order.index(fcode.decode()) > order.index(ocode.decode())
      and order.index(fcode.decode()) > order.index(pcode.decode()), order)

# truncated heartbeats don't crash and keep the room
for junk in (MAGIC + b"\x03" + pcode + b"\x01", MAGIC + b"\x03" + pcode + b"\x01\x02\x03\x04\x30abc", MAGIC + b"\x0a\x01"):
    hp.sendto(junk, RELAY)
time.sleep(0.6)
lst = ask(asker, 5)
check("relay alive after truncated heartbeats", lst is not None and pcode.decode() in [r["code"] for r in lst["rooms"]], lst)

# public -> private
time.sleep(0.6)
heartbeat(hp, pcode, 0, 2, 4, 1, "HostWario", "IslandFleetGalaxy")
time.sleep(0.3)
lst = ask(asker, 6)
check("room made private leaves the list", lst is not None and pcode.decode() not in [r["code"] for r in lst["rooms"]], lst)

# many public rooms: at most 32 entries and 1,200 bytes, the total told
many = []
for i in range(40):
    s2 = sock()
    c = register(s2)[5:11]
    heartbeat(s2, c, 1, 1, 16, 1, "Player%02d-with-a-long-name" % i, "SomeQuiteLongStageNameGalaxy")
    many.append((s2, c))
time.sleep(0.6)
lst = ask(asker, 7)
check("LIST capped (32 entries, 1200 bytes)", lst is not None and len(lst["rooms"]) <= 32 and lst["size"] <= 1200 and lst["total"] >= 40, lst and (len(lst["rooms"]), lst["size"], lst["total"]))

# silent public rooms expire from the list
t0 = time.time()
while time.time() - t0 < args.room_timeout + 1.5:
    heartbeat(hopen, ocode, 1, 1, 4, 1, "Open", "MarioFaceShipGalaxy")
    time.sleep(0.5)
lst = ask(asker, 8)
listed = [r["code"] for r in lst["rooms"]] if lst else []
check("silent public rooms expire, live one stays", lst is not None and ocode.decode() in listed and fcode.decode() not in listed and len(listed) == 1, listed)

# --- owner secret: a host that sends the version byte gets one; heartbeats need it
time.sleep(0.6)
hs = sock()
hs.sendto(MAGIC + b"\x01\x01", RELAY)
d, _ = recv(hs)
check("register with the version byte: ROOM carries a secret", d is not None and len(d) == 19 and d[:5] == MAGIC + b"\x02", d)
scode, secret = d[5:11], d[11:19]
def hb_secret(sk, code, name, sec):
    sk.sendto(MAGIC + b"\x03" + code + bytes([1, 1, 4, 1]) + text(name) + text("S") + sec, RELAY)
hb_secret(hs, scode, "Owner", secret)
time.sleep(0.3)
lst = ask(asker, 20)
check("secret room listed with the right secret", lst and scode.decode() in [r["code"] for r in lst["rooms"]], lst)
# a hijacker with the code only (no secret, and a wrong one) changes nothing
thief = sock()
thief.sendto(MAGIC + b"\x03" + scode + bytes([1, 1, 4, 1]) + text("Thief") + text("S"), RELAY)
hb_secret(thief, scode, "Thief2", b"\x00" * 8)
time.sleep(0.6)
lst = ask(asker, 21)
mine = [r for r in lst["rooms"] if r["code"] == scode.decode()] if lst else []
check("heartbeat without or with a wrong secret changes nothing", len(mine) == 1 and mine[0]["name"] == "Owner", mine)
g = sock()
d = join(g, scode, 77)
check("the room still points at its owner", d is not None and d[4] == 5 and struct.unpack(">H", d[13:15])[0] == hs.getsockname()[1], d)
# with the secret the host can come from a new address
hs2 = sock()
hb_secret(hs2, scode, "Owner", secret)
time.sleep(0.3)
g2 = sock()
d = join(g2, scode, 78)
check("right secret moves the host address", d is not None and d[4] == 5 and struct.unpack(">H", d[13:15])[0] == hs2.getsockname()[1], d)
# a short (older client) list request gets a short list
time.sleep(0.6)
lst = ask(asker, 22, pad=9)
check("short LIST request: answer at most 128 bytes", lst is not None and lst["size"] <= 128, lst and lst["size"])
check("short LIST request: no mods tail (an older client's)", lst is not None and not lst["tail"], lst)

# --- the host's mods: after the summary (and the secret), listed after the rooms in a whole list
hb_secret(hs2, scode, "Owner", secret + text("Painful Green Stars|Wario"))
hm = sock()
hm.sendto(MAGIC + b"\x01", RELAY)
d, _ = recv(hm)
mcode = d[5:11]
heartbeat(hm, mcode, 1, 1, 4, 1, "Modder", "S")
hm.sendto(MAGIC + b"\x03" + mcode + bytes([1, 1, 4, 1]) + text("Modder") + text("S") + text("OnlyMod"), RELAY)
time.sleep(0.6)
lst = ask(asker, 23)
byc = {r["code"]: r for r in lst["rooms"]} if lst else {}
check("mods after the secret are listed", byc.get(scode.decode(), {}).get("mods") == "Painful Green Stars|Wario", byc.get(scode.decode()))
check("mods after the summary (no secret) are listed", byc.get(mcode.decode(), {}).get("mods") == "OnlyMod", byc.get(mcode.decode()))
check("whole LIST with mods: size matches", lst is not None and lst["end"] == lst["size"] and lst["size"] <= 1200, lst)
hb_secret(hs2, scode, "Owner", secret)  # a heartbeat with no mods (an older host, or mods turned off) clears them
time.sleep(0.6)
lst = ask(asker, 24)
byc = {r["code"]: r for r in lst["rooms"]} if lst else {}
check("heartbeat without mods clears them", byc.get(scode.decode(), {}).get("mods") == "", byc.get(scode.decode()))

print("\n%s (%d failure(s))" % ("ALL PASSED" if fails == 0 else "FAILED", fails))
sys.exit(1 if fails else 0)
