# coop_relay

Small standalone UDP room server for SMG-CosmicCoop online play: room codes, the public session list, and a relay for players who can't connect to each other directly. Single file, single thread, no third-party dependencies (Winsock2 on Windows, BSD sockets elsewhere).

**Everything goes through one UDP port** (27016 by default): control messages and the relayed game traffic alike. That is what a single forwarded port gives, so the room server can run on a home PC with just that one port forwarded, or on a VPS.

**Inside the game:** the same file is also compiled into Galaxy2Coop (`COOP_RELAY_EMBED`, set in the root `CMakeLists.txt`): it runs on a thread of the game, `g2c::roomServerStart(port)` / `roomServerStop()`. Turn it on with Advanced > "Run a room server on this PC", or start the game with `--room-server [port]` (default 27016). The game also asks the router to forward the port (UPnP). The standalone tool below is unchanged (the macro is undefined there).

A host registers and gets a 6-character room code. A guest joins with that code. When both players came with real addresses, the guest first tries to connect to the host directly (hole punching) and falls back to the relay after 2 seconds; when either came through a tunnel (the relay sees `127.0.0.1`), it goes through the relay at once. Players are told apart only by the address and port the relay sees, since behind a tunnel they all arrive from `127.0.0.1`.

## Build

    cmake -S tools/coop_relay -B tools/coop_relay/build
    cmake --build tools/coop_relay/build --config Release

## Run

    coop_relay [--port 27016] [--bind 0.0.0.0] [--room-timeout 15] [--pair-timeout 30] [--verbose]

It prints one line per event, so its window shows the live traffic:
- a room opened, made public or private, closed;
- a guest joining, their game traffic starting through the relay, a guest leaving (with the KB relayed each way);
- a status line every minute while anything is going on.

### On your own PC (port forwarding)

1. Start the room server and leave its window open: `tools\coop_relay\build\Release\coop_relay.exe --port 27016`
2. In your router's settings, forward **UDP** port **27016** to this PC. A connection that can't forward a port (mobile 4G/5G, CGNAT) can't run a room server; use a Linux server instead.
3. Your public IP and the port, such as `203.0.113.5:27016`, is the room server's address for everyone, you included.
4. Give the players that address, one of two ways:
   - **a build with it as the default:**
     - configure with `cmake -S . -B build -DG2C_DEFAULT_RELAY_SERVER=203.0.113.5:27016`, then build;
     - settings files still holding the old `127.0.0.1:27016` move to it by themselves;
   - **a build with several, tried in order** (the second is a backup): `-DG2C_DEFAULT_RELAY_SERVER="cosmiccoop.duckdns.org:27016,51.170.134.149:27016"`. A name (a free DuckDNS one works) lets the server move without a new release, and settings files holding the plain address the list keeps as its backup move to the list by themselves;
   - **by hand:** each player sets `relay_server=203.0.113.5:27016` in `%APPDATA%\Galaxy2Coop\settings.ini`.

The PC running the room server has to stay on while anyone plays online by room code. Direct IP joining doesn't need it.

### On a Linux server

**One-command setup** (Debian or Ubuntu, as root): `setup_server.sh`
- builds the relay with g++;
- installs it as the `coop-relay` systemd service: its own user, restarted if it stops, started at boot;
- opens UDP 27016 in ufw or iptables.

Run it like this:

    scp tools/coop_relay/coop_relay.cpp tools/coop_relay/setup_server.sh root@<server>:
    ssh root@<server> sh setup_server.sh

A cloud provider's own firewall (Hetzner Firewall, Oracle security list, AWS security group) must allow UDP 27016 in its console.

## Protocol

Integers are big-endian. Every control message is `"G2CR"` + type byte; everything else that reaches the port is a guest's game traffic.

| Type | Name | Fields | Direction |
|---|---|---|---|
| 1 | HOST_REGISTER | optionally: version u8 (1 = this host can keep an owner secret) | host -> relay, replies ROOM |
| 2 | ROOM | code[6], then, if the host sent the version byte: secret[8] | relay -> host |
| 3 | HOST_HEARTBEAT | code[6], then optionally: flags u8 (1 public, 2 full), players u8, maxPlayers u8, scenario u8, nameLen u8 + name, stageLen u8 + stage, then, for a room with an owner secret: secret[8], then optionally modsLen u8 + mods | host -> relay, no reply |
| 4 | JOIN | code[6], nonce u32 | guest -> relay |
| 5 | JOIN_OK | nonce u32, hostIp u32, hostPort u16, guestId u16, flags u8 (1 try a direct connection first) | relay -> guest |
| 6 | JOIN_FAIL | nonce u32, reason u8 (1 no such room, 2 relay full) | relay -> guest |
| 7 | GUEST_COMING | guestIp u32, guestPort u16, guestId u16, flags u8 (1 hole-punch to the guest) | relay -> host |
| 8 | PUNCH | nonce u32 | peer to peer only, ignored by relay |
| 10 | LIST_REQUEST | nonce u32, optionally padding up to 256 bytes or more | anyone -> relay, replies LIST |
| 11 | LIST | nonce u32, publicCount u8, count u8, then count entries: code[6], flags u8, players u8, maxPlayers u8, scenario u8, nameLen u8 + name, stageLen u8 + stage; in an answer to a LIST_REQUEST of 256 bytes or more, then one modsLen u8 + mods per entry, in the same order | relay -> asker |
| 12 | DATA | guestId u16, then one ENet datagram | host <-> relay |

**Relayed game traffic.** A guest going through the relay sends ENet's datagrams to the relay's port unchanged, from the address it sent JOIN from; the relay passes each to the room's host as `DATA {guestId, datagram}`. The host answers with `DATA {guestId, datagram}` from the address it registered from, and the relay sends the datagram on to that guest unchanged. The id is what tells the host's datagrams for different guests apart, as they all leave from one address. The game keeps ENet's datagrams to 1,200 bytes, so with the 7-byte header (and a tunnel's own) they never split. A guest link with no traffic for `--pair-timeout` seconds (default 30) is closed. A DATA from anyone but the room's host, or for an unknown id, is dropped, and so is a non-`G2CR` datagram from an address that never joined.

**Public rooms.** A heartbeat with the summary fields describes the room; flag 1 makes it public (a heartbeat without them, as older hosts send, leaves it private). LIST returns the public rooms still alive (a room is deleted `--room-timeout` seconds after its last heartbeat), those that are not full first, then the oldest; at most 32 entries and 1,200 bytes, `publicCount` telling how many there are in all. Names are cut to 23 characters and stages to 47, printable ASCII only. One LIST per asking address per half second; faster requests get no answer (the 128-byte cut for short requests is under Limits).

**Host mods.** A current host ends its heartbeat with the mods it plays with (mod folder names separated by `|`, cut to 63 characters), after the secret when the room has one. A heartbeat without them clears them. A whole LIST (an answer to a padded request) ends with each listed room's mods, after all the entries, so older clients, which stop reading after the entries, are not affected. The launcher shows them after the host's name.

**Owner secret.** Room codes are public (they are shared and listed), so they can't prove who owns a room. A host that sends HOST_REGISTER with the version byte 1 gets a random 64-bit secret after the code in the ROOM reply (from the system's random device); from then on every HOST_HEARTBEAT for that room has to end with it (after the stage text), and a heartbeat without the right one is ignored, which also stops anyone from moving the room to another host address. A HOST_REGISTER without the version byte (hosts of 0.9.0 to 0.9.2) opens a room without a secret that works as before; the relay logs which kind it opened. Hosts that got no secret back (an older relay) send heartbeats without one.

**Limits.** An address can hold at most 8 rooms and 64 guest links (loopback is exempt: a tunnel or a test shows every player as 127.0.0.1); the total caps stay 4096 and 4096. LIST is answered once per half second per address (per address and port for loopback). A LIST_REQUEST of 256 bytes or more (current clients pad theirs) gets the whole list; a shorter one (older clients) gets a list cut to 128 bytes, a few rooms, so a forged request can't use the relay to flood someone with a big answer. `publicCount` still tells how many rooms there are.

Codes use `ABCDEFGHJKMNPQRSTUVWXYZ23456789`. A room whose host has not registered or sent a heartbeat for `--room-timeout` seconds (default 15) is deleted together with its guest links. IPs are the 4 address bytes in network order.

## Test

    coop_relay --room-timeout 3 --pair-timeout 3
    python tools/coop_relay/test_relay.py --room-timeout 3 --pair-timeout 3

Two copies of the game through it, on one PC (both arrive from `127.0.0.1`, so the game traffic goes through the relay, as behind a tunnel): `ROOM=1 tools/coop_loopback_test.sh` (`PUBLIC=1` to join from the public list, `RELAY_PORT=` for another port, `G2C_NET_LAG=120 G2C_NET_LOSS=3` for a simulated internet connection).
