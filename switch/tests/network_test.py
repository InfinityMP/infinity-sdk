#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""The module's own code on this computer (Windows), with its own name lookup and its own HTTPS, against real servers.

    network_test.py          a whole Infinity on this computer (infinity-dev) and a game's server with this SDK (examples/server.c).
                             First: cargo build -p infinity -p infinity-dev
    network_test.py live     only looks: a public page of the real Infinity and one of its directory, with their real names and certificates

tests/network_play.c runs module.c; the connections, the clock and the random numbers come from here. Between the module and
infinity-dev, which speaks plain HTTP, stands an HTTPS server with a certificate chain like a real one. The module must sign in
through it as a player whom the game's server then lets in, and refuse every server that isn't right.
"""
from __future__ import annotations

import ctypes
import datetime
import errno
import http.client
import http.server
import json
import os
import select
import shutil
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

KIT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(KIT), str(KIT / "tools")]
import build  # noqa: E402
import config  # noqa: E402
import roots  # noqa: E402

SDK, TARGET = KIT.parent, KIT.parent / "target"
PLAYER, PIN, GAME = "Ann", "246810", "examplegame"
INFINITY, BEHOLDER = "http://127.0.0.1:7461", "http://127.0.0.1:7462"  # infinity-dev's usual places
IDENTITY, DIRECTORY, SERVER, OTHER = "id.test.invalid", "list.test.invalid", "play.test.invalid", "other.test.invalid"
AT_IDENTITY, AT_DIRECTORY, AT_SERVER, AT_OTHER, BUILT_IN = "203.0.113.1", "203.0.113.4", "203.0.113.2", "203.0.113.3", "203.0.113.9"  # made-up addresses, led to 127.0.0.1 below
ROUTER, PORT = "192.168.1.1", 7000
NOT_YET, IN_PROGRESS, FAILED = -11, -115, -111  # the console's error numbers
HALF = "half a record"  # (see Front)


class Io(ctypes.Structure):
    i, p = ctypes.c_int, ctypes.c_void_p
    _fields_ = [("open", ctypes.CFUNCTYPE(i, i)), ("connect", ctypes.CFUNCTYPE(i, i, ctypes.c_uint32, i)), ("send", ctypes.CFUNCTYPE(i, i, p, i)),
                ("receive", ctypes.CFUNCTYPE(i, i, p, i)), ("send_to", ctypes.CFUNCTYPE(i, i, p, i, ctypes.c_uint32, i)),
                ("writable", ctypes.CFUNCTYPE(i, i)), ("error", ctypes.CFUNCTYPE(i, i)), ("close", ctypes.CFUNCTYPE(None, i)),
                ("pause", ctypes.CFUNCTYPE(None)), ("now", ctypes.CFUNCTYPE(ctypes.c_int64)), ("random", ctypes.CFUNCTYPE(None, p, i)), ("ticks", ctypes.CFUNCTYPE(ctypes.c_int64))]


class Network:
    """The connections of the module. `places`: made-up address -> port on 127.0.0.1. Without them it is the real internet."""

    def __init__(self, places: dict[str, int] | None) -> None:
        self.places, self.open_ones, self.answers, self.offline, self.pace = places, {}, {}, False, 1  # pace: how fast the console's time runs
        self.clock, self.names, self.asked, self.opened, self.largest_send = time.time, {IDENTITY: AT_IDENTITY, DIRECTORY: AT_DIRECTORY, SERVER: AT_SERVER, OTHER: AT_OTHER}, [], 0, 1 << 20

    def open(self, stream: int) -> int:
        s = socket.socket(socket.AF_INET, socket.SOCK_STREAM if stream else socket.SOCK_DGRAM)
        s.setblocking(False)
        self.open_ones[s.fileno()] = s
        self.opened += bool(stream)
        return s.fileno()

    def connect(self, fd: int, ip: int, port: int) -> int:
        to = socket.inet_ntoa(struct.pack(">I", ip)), port
        if self.offline:
            return FAILED
        if self.places is not None:
            if to[0] not in self.places or port != 443:
                return FAILED
            to = "127.0.0.1", self.places[to[0]]
        e = self.open_ones[fd].connect_ex(to)
        return 0 if not e else IN_PROGRESS if e in (errno.EINPROGRESS, errno.EWOULDBLOCK, getattr(errno, "WSAEWOULDBLOCK", 0)) else FAILED

    def send(self, fd: int, data: int, size: int) -> int:
        try:
            return self.open_ones[fd].send(ctypes.string_at(data, min(size, self.largest_send)))
        except BlockingIOError:
            return NOT_YET
        except OSError:
            return FAILED

    def receive(self, fd: int, to: int, size: int) -> int:
        if fd in self.answers:
            data = self.answers[fd].pop(0) if self.answers[fd] else None
        else:
            try:
                data = self.open_ones[fd].recv(size)
            except BlockingIOError:
                data = None
            except OSError:
                return FAILED
        if data is None:
            return NOT_YET
        ctypes.memmove(to, data, len(data))
        return len(data)

    def send_to(self, fd: int, data: int, size: int, ip: int, port: int) -> int:
        question, server = ctypes.string_at(data, size), socket.inet_ntoa(struct.pack(">I", ip))
        self.asked.append((server, port))
        if self.offline:
            return FAILED
        if self.places is None:
            try:
                return self.open_ones[fd].sendto(question, (server, port))
            except OSError:
                return FAILED
        waiting, name, at = self.answers.setdefault(fd, []), [], 12
        while question[at]:
            name.append(question[at + 1:at + 1 + question[at]].decode())
            at += 1 + question[at]
        if server == ROUTER and (address := self.names.get(".".join(name))):  # the player's router; no public one answers
            waiting += [b"\0\0garbage", question[:2] + b"\x81\x80\0\1\0\1\0\0\0\0" + question[12:] + b"\xc0\x0c\0\1\0\1\0\0\0\x3c\0\4" + socket.inet_aton(address)]
        return size

    def writable(self, fd: int) -> int:
        _, w, x = select.select([], [self.open_ones[fd]], [self.open_ones[fd]], 0)
        return int(bool(w or x))

    def error(self, fd: int) -> int:
        return 111 if self.open_ones[fd].getsockopt(socket.SOL_SOCKET, socket.SO_ERROR) else 0

    def close(self, fd: int) -> None:
        self.answers.pop(fd, None)
        self.open_ones.pop(fd).close()

    def io(self) -> Io:
        pause, kinds = 0.02 if self.places is None else 0.002, dict(Io._fields_)
        do = {"pause": lambda: time.sleep(pause), "now": lambda: int(self.clock()), "random": lambda to, n: ctypes.memmove(to, os.urandom(n), n) and None,
              "ticks": lambda: int(time.monotonic() * 19_200_000 * self.pace)}
        return Io(**{k: kinds[k](do.get(k) or getattr(self, k)) for k in kinds})


def chain(folder: Path, name: str, hosts: list[str], root: tuple | None = None) -> tuple:
    """A server certificate for `hosts` as Let's Encrypt makes them: a root, one in between, the server's own. Returns the root."""
    now, day = datetime.datetime.now(datetime.timezone.utc), datetime.timedelta(days=1)
    full = lambda n: x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, n)])

    def make(subject: str, key, issuer: str, by, authority: bool) -> x509.Certificate:
        b = (x509.CertificateBuilder().subject_name(full(subject)).issuer_name(full(issuer)).public_key(key.public_key())
             .serial_number(x509.random_serial_number()).not_valid_before(now - day).not_valid_after(now + 90 * day)
             .add_extension(x509.BasicConstraints(authority, None), True))
        if not authority:
            b = b.add_extension(x509.SubjectAlternativeName([x509.DNSName(h) for h in hosts]), False)
        return b.sign(by, hashes.SHA384())

    root = root or ((k := ec.generate_private_key(ec.SECP384R1())), make(f"Root {name}", k, f"Root {name}", k, True))
    middle, own = ec.generate_private_key(ec.SECP384R1()), ec.generate_private_key(ec.SECP256R1())
    issuer, pem = root[1].subject.get_attributes_for_oid(x509.NameOID.COMMON_NAME)[0].value, lambda c: c.public_bytes(serialization.Encoding.PEM)
    (folder / f"{name}.pem").write_bytes(pem(make(hosts[0], own, f"Middle {name}", middle, False)) + pem(make(f"Middle {name}", middle, issuer, root[0], True))
                                         + own.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    return root


class Front:
    """An HTTPS server that keeps its connections open and passes requests for IDENTITY and DIRECTORY on to infinity-dev, whose
    directory knows no secrets: `official` are the servers that it is to call so, and `hidden` those that it is to leave out.
    `instead`: what somebody else answers in the directory's place, a status and a page. `unknown`: the directory is asked for a game
    that it doesn't know.
    `slow`: the end of a path, and for each answer to it the pauses in seconds, with one byte after each and then the rest. None: it
    says nothing at all. HALF: a TLS record that never gets whole. `flood`: the directory sends an endless list as fast as it can."""

    def __init__(self, certificate: Path, versions: tuple = ()) -> None:
        front = self
        self.requests, self.break_off, self.official, self.hidden, self.instead, self.unknown = [], False, set(), set(), None, False
        self.slow, self.flood = {}, False

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version, timeout = "HTTP/1.1", 30

            def log_message(self, *args) -> None:
                pass

            def handle_any(self) -> None:
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                front.requests.append(f"{self.command} {self.path}")
                if front.break_off:
                    self.wfile.write(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{")
                    self.wfile.flush()
                    self.close_connection = True
                    return
                to = {IDENTITY: INFINITY, DIRECTORY: BEHOLDER}.get(self.headers.get("Host"))
                if not to:
                    return self.send_error(421)
                if to == BEHOLDER and front.flood:
                    self.wfile.write(b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{"items":[')
                    end = time.monotonic() + 12  # (a module without a limit fails the test, and doesn't stop it)
                    try:
                        while time.monotonic() < end:
                            self.wfile.write(b" " * 8192)
                    except OSError:
                        pass
                    self.close_connection = True
                    return
                if to == BEHOLDER and front.instead:
                    return self.send_error(*front.instead)
                c = http.client.HTTPConnection("127.0.0.1", int(to.rpartition(":")[2]), timeout=10)
                c.request(self.command, "/v2/no-such-game/listings" if to == BEHOLDER and front.unknown else self.path, body or None, {k: v for k, v in self.headers.items() if k in ("Authorization", "Content-Type")})
                r = c.getresponse()
                data = r.read()
                if to == BEHOLDER and r.status == 200:
                    answer = json.loads(data)
                    answer["items"] = [{**i, **({"official": True} if i["endpoint"] in front.official else {})} for i in answer["items"] if i["endpoint"] not in front.hidden]
                    data = json.dumps(answer).encode()
                c.close()
                waiting = next((v for k, v in front.slow.items() if self.path.endswith(k)), [])
                pauses = waiting.pop(0) if waiting else []
                if pauses is None:
                    time.sleep(6)
                    self.close_connection = True
                    return
                if pauses is HALF:
                    with socket.fromfd(self.connection.fileno(), socket.AF_INET, socket.SOCK_STREAM) as raw:
                        try:
                            raw.sendall(b"\x17\x03\x03\x10\x00")
                            for _ in range(20):
                                time.sleep(0.3)
                                raw.sendall(b"x")
                        except OSError:
                            pass
                    self.close_connection = True
                    return
                answer = b"HTTP/1.1 %d OK\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n" % (r.status, len(data)) + data
                try:
                    for pause in pauses:  # a byte after each, and then the rest
                        time.sleep(pause)
                        self.wfile.write(answer[:1])
                        answer = answer[1:]
                    self.wfile.write(answer)
                except OSError:
                    self.close_connection = True

            do_GET = do_POST = do_DELETE = handle_any

        class Server(http.server.ThreadingHTTPServer):
            daemon_threads = True

            def finish_request(self, request, client_address) -> None:  # (the handshake in the connection's own thread)
                try:
                    super().finish_request(context.wrap_socket(request, server_side=True), client_address)
                except (OSError, ssl.SSLError):
                    pass

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        if versions:
            context.minimum_version, context.maximum_version = versions
        context.load_cert_chain(certificate)
        self.server = Server(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


class Checks:
    failed = 0

    def __call__(self, ok: object, text: str) -> None:
        self.failed += not ok
        print(f"{'ok  ' if ok else 'FAIL'}  {text}", flush=True)


def load(folder: Path, settings: str, authorities: bytes) -> ctypes.CDLL:
    llvm, out = build.find_llvm(), folder / "network_play.dll"
    (folder / "inf_roots.h").write_text(roots.as_c(authorities), encoding="ascii")
    (folder / "inf_config.h").write_text(settings, encoding="utf-8")
    library = build.bearssl(llvm, ["--target=x86_64-w64-windows-gnu", "-mno-stack-arg-probe"], folder.parent / "bearssl" / "windows")
    build.run(llvm / "clang", *build.WINDOWS, "-I", folder, *build.INCLUDES, KIT / "tests" / "network_play.c", library, "-o", out)
    dll = ctypes.CDLL(str(out))
    dll.play.restype = dll.log_lines.restype = dll.game_server.restype = dll.look_up.restype = dll.ask_directory.restype = ctypes.c_char_p
    return dll


def look(dll: ctypes.CDLL, path: str, who: int = 0) -> tuple[int, bytes]:
    body = ctypes.c_char_p()
    return dll.fetch(who, path.encode(), ctypes.byref(body)), body.value or b""


def unknown_game(dll: ctypes.CDLL) -> bool:
    """Whether the directory refuses a game that it doesn't know with the words that the module looks for (list_refuses)."""
    status, body = look(dll, "/v2/no-such-game/listings", 2)
    return status == 404 and json.loads(body)["error"]["code"] == "UNKNOWN_GAME"


def ask(path: str, body: dict, bearer: str = "") -> dict:
    request = urllib.request.Request(INFINITY + "/identity/v1" + path, json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": f"Bearer {bearer}"})
    return json.loads(urllib.request.urlopen(request, timeout=10).read())


def say_to(text: str, port: int = PORT) -> str:
    """One word with examples/server.c, which has a datagram for each thing. From a new place each time: a late answer isn't taken for the next one."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.settimeout(0.25)
        for _ in range(40):  # it may still be waiting for Infinity's keys
            s.sendto(text.encode(), ("127.0.0.1", port))
            try:
                return s.recv(2000).rstrip(b"\0").decode()
            except (TimeoutError, ConnectionResetError):
                pass
    return "nothing"


def refusals(check: Checks, dll: ctypes.CDLL, net: Network, front: Front, folder: Path, root: tuple) -> None:
    """The module's HTTPS: whom it takes, and whom not."""
    chain(folder, "stranger", [IDENTITY])
    chain(folder, "other-name", ["example.com"], root)
    stranger, other = Front(folder / "stranger.pem"), Front(folder / "other-name.pem")
    newest_only = Front(folder / "good.pem", (ssl.TLSVersion.TLSv1_3, ssl.TLSVersion.TLSv1_3))
    keys = "/identity/v1/keys"
    check(look(dll, keys)[0] == 200, "a server with the right certificate is accepted")
    check((ROUTER, 53) in net.asked and len(set(net.asked)) == 5, "the router and four public name servers were asked")
    net.names.pop(IDENTITY)
    check(look(dll, keys)[0] == 200, "without a name server it goes to the address that is built in")
    net.names[IDENTITY], net.largest_send = AT_IDENTITY, 7
    check(look(dll, keys)[0] == 200, "it works in pieces of 7 bytes too")
    net.largest_send = 1 << 20
    seen, right = len(front.requests), net.places[AT_IDENTITY]
    for text, port in (("another authority", stranger.port), ("a certificate for another name", other.port), ("a server with TLS 1.3 only", newest_only.port),
                       ("a server that speaks no TLS", int(INFINITY.rpartition(":")[2])), ("nobody at that port", 1)):
        net.places[AT_IDENTITY] = port
        check(look(dll, keys)[0] == 0, f"refused: {text}")
    net.places[AT_IDENTITY] = right
    for text, clock in (("before the certificate began", time.time() - 9 * 86400), ("after it ended", time.time() + 200 * 86400), ("a clock that was never set", 0)):
        net.clock = lambda clock=clock: clock
        check(look(dll, keys)[0] == 0, f"refused: {text}")
    net.clock = time.time
    check(not stranger.requests and not other.requests and len(front.requests) == seen, "none of those servers got to see a request")
    front.break_off = True
    check(look(dll, keys)[0] == 0, "an answer that breaks off is no answer")
    front.break_off = False
    check("look at the console's date and time" in dll.log_lines().decode(), "the log says when the clock is wrong")


def slow_servers(check: Checks, dll: ctypes.CDLL, net: Network, front: Front, login: bytes) -> None:
    """A request has 20 seconds, whatever the server does. The console's time runs ten times as fast here."""
    keys, tokens = "/identity/v1/keys", "/identity/v1/tokens"

    def timed(what) -> tuple[object, float]:
        began = time.monotonic()
        return what(), (time.monotonic() - began) * net.pace

    net.pace = 10
    front.slow = {keys: [[0.08] * 13]}
    (status, body), took = timed(lambda: look(dll, keys))
    check(status == 200 and b'"publicKey"' in body and 10 < took < 20, f"a server that is slow, but there within 20 seconds ({took:.0f}), is heard out")
    front.slow = {keys: [[0.3] * 40]}
    (status, _), took = timed(lambda: look(dll, keys))
    check(status == 0 and 19 < took < 30, f"one that sends a byte now and then isn't waited for any longer ({took:.0f} seconds)")
    # The same on a connection that has served a request before: signing in is on it.
    dll.choose(None)
    front.requests, front.slow = [], {tokens: [[0.3] * 40]}
    token, took = timed(lambda: dll.play(login))
    check(token == b"" and 19 < took < 35 and front.requests.count(f"POST {tokens}") == 1, f"nor on a connection that is open already ({took:.0f} seconds)")
    dll.choose(None)
    front.requests, front.slow = [], {tokens: [HALF]}
    token, took = timed(lambda: dll.play(login))
    check(token == b"" and 19 < took < 35 and front.requests.count(f"POST {tokens}") == 1, f"and not asked again when the bytes never make a whole ({took:.0f} seconds)")
    # That connection turns out to be dead, which takes up to 10 seconds. The second try has 20 of its own.
    dll.choose(None)
    front.requests, front.slow = [], {tokens: [None, [0.08] * 13]}
    token, took = timed(lambda: dll.play(login))
    check(token.startswith(b"nplnid1.") and took > 20 and front.requests.count(f"POST {tokens}") == 2, f"a second try has as much time as the first ({took:.0f} seconds in all)")
    front.slow, front.flood = {}, True
    dll.choose(None)
    at, took = timed(dll.ask_directory)
    check(at == b"" and 19 < took < 30, f"a list that comes fast and never ends is given up too ({took:.0f} seconds)")
    front.flood, net.pace = False, 1
    check("web: 20 seconds weren't enough" in dll.log_lines().decode() and dll.play(login).startswith(b"nplnid1."), "the log says so, and the next sign-in works")


def main() -> int:
    if os.name != "nt" or sys.argv[1:] not in ([], ["live"]):
        sys.exit(__doc__)
    folder, check = TARGET / "switch" / "network-test", Checks()
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    example, number = config.read(KIT / "example"), lambda ip: f"{struct.unpack('>I', socket.inet_aton(ip))[0]:#x}u"
    values = {**build.TEST, "CERTIFICATE_NAME": '""', "IDENTITY_NAME": json.dumps(IDENTITY), "IDENTITY_IP": number(BUILT_IN), "DIRECTORY_NAME": json.dumps(DIRECTORY), "DIRECTORY_IP": number(BUILT_IN)}
    if sys.argv[1:]:
        dll, net = load(folder, config.defines(example, {**values, **config.site(config.INFINITY, "IDENTITY"), **config.site(config.DIRECTORY, "DIRECTORY")}), roots.ROOTS.read_bytes()), Network(None)
        io = net.io()
        dll.start(ctypes.byref(io))
        status, body = look(dll, "/identity/v1/keys")
        check(status == 200 and b'"publicKey"' in body, f"{config.INFINITY} answers with its keys")
        status, body = look(dll, "/v2/games", 2)
        check(status == 200 and body.startswith(b"{"), f"{config.DIRECTORY} answers too")
        check(unknown_game(dll), "and says in its own words that it doesn't know a game")
        check("as built in" not in dll.log_lines().decode(), "a name server gave their addresses")
        net.clock = lambda: 0
        check(look(dll, "/identity/v1/keys")[0] == 0, "with a wrong clock it is refused")
        return check.failed

    network_exe = TARGET / "debug" / "infinity-dev.exe"
    if not network_exe.is_file() or not (TARGET / "debug" / "infinity.dll").is_file():
        sys.exit("network test: first, cargo build -p infinity -p infinity-dev")
    with socket.socket() as s:
        if s.connect_ex(("127.0.0.1", int(INFINITY.rpartition(":")[2]))) == 0:
            sys.exit("network test: infinity-dev is running already. Stop it first")
    shutil.copy(TARGET / "debug" / "infinity.dll", folder)
    subprocess.run([str(build.find_llvm() / "clang.exe"), "-O1", "-I", str(SDK / "include"), str(SDK / "examples" / "server.c"), str(TARGET / "debug" / "infinity.dll.lib"), "-lws2_32",
                    "-o", str(folder / "server.exe")], check=True)
    root = chain(folder, "good", [IDENTITY, DIRECTORY])
    dll = load(folder, config.defines(example, values), root[1].public_bytes(serialization.Encoding.PEM))
    front = Front(folder / "good.pem")
    net = Network({AT_IDENTITY: front.port, AT_DIRECTORY: front.port, BUILT_IN: front.port})
    io = net.io()
    dll.start(ctypes.byref(io))

    # Everything that infinity-dev and the servers write stays in this folder.
    # The servers are told where Infinity is, as `infinity-dev play` does it.
    here = {**os.environ, "TMP": str(folder), "TEMP": str(folder), "INFINITY_IDENTITY": INFINITY, "INFINITY_BEHOLDER": BEHOLDER, "INFINITY_SCORES": "http://127.0.0.1:7464"}
    running, logs = [], []

    def start(name: str, at: Path, *command: object) -> None:
        logs.append(open(folder / f"{name}.log", "w", encoding="utf-8"))
        running.append(subprocess.Popen([str(c) for c in command], cwd=at, env=here, stdout=logs[-1], stderr=logs[-1], stdin=subprocess.PIPE))

    try:
        start("infinity", folder, network_exe, "servers", GAME)
        for _ in range(100):
            with socket.socket() as s:
                if s.connect_ex(("127.0.0.1", int(INFINITY.rpartition(":")[2]))) == 0:
                    break
            time.sleep(0.1)
        refusals(check, dll, net, front, folder, root)

        # What the Infinity app does: it signs its player in, and gets the game a key that plays this game and does nothing else.
        signed = ask("/presence", {"name": PLAYER, "pin": PIN})
        key = ask("/play-keys", {"game": GAME}, signed["token"])["key"]
        login = f"v=1\nname={PLAYER}\nkey={key}\nuid={signed['uid']}\n#end\n".encode()
        for name, port in ((SERVER, PORT), (OTHER, PORT + 1)):
            (folder / name).mkdir()
            shutil.copy(folder / "infinity.dll", folder / name)
            start(name, folder / name, shutil.copy(folder / "server.exe", folder / name), port, f"https://{name}:{port}")  # (each has a key of its own there)

        # Both servers say in the directory where they are. No patch does.
        first, second, listed = f"https://{SERVER}:{PORT}", f"https://{OTHER}:{PORT + 1}", f"/v2/{GAME}/listings"
        there = lambda: {i["endpoint"] for i in json.loads(urllib.request.urlopen(BEHOLDER + listed, timeout=10).read())["items"]}
        for _ in range(100):
            if there() == {first, second}:
                break
            time.sleep(0.2)
        check(there() == {first, second}, "the directory lists both servers")
        ip, port, size = ctypes.c_uint32(), ctypes.c_int(), ctypes.c_uint32()

        def leads_to() -> tuple[str, int]:
            dll.game_server(ctypes.byref(ip), ctypes.byref(port), ctypes.byref(size))
            return socket.inet_ntoa(struct.pack(">I", ip.value)), port.value

        check(dll.play(login) == b"" and leads_to()[0] == "0.0.0.0", "neither is official, and the player picked none: the game goes nowhere")
        front.official = {first}
        dll.choose(None)
        front.requests = []
        check(dll.look_up(b"login.example-game.com") == b"198.51.100.1" and leads_to() == (AT_SERVER, PORT) and front.requests == [f"GET {listed}"],
              "a game that looks up its server before it signs in is led to the official one")
        net.opened, front.requests = 0, []
        dll.choose(None)
        token = dll.play(login).decode()
        check(token.startswith("nplnid1.") and leads_to() == (AT_SERVER, PORT), f"the module gets a pass of {len(token)} characters for the official server")
        check(front.requests == [f"GET {listed}", "POST /identity/v1/presence", "POST /identity/v1/tokens", "DELETE /identity/v1/presence"] and net.opened == 2, "in four requests on two connections, and it signs out again")
        check(say_to(f"pass {token}") == f"in {PLAYER}", "a server with this SDK lets the player in under their name")
        check(say_to(f"pass {token[:-6]}AAAAAA").startswith("out"), "and refuses the pass once it is changed")
        check(say_to(f"pass {token}", PORT + 1).startswith("out"), "another server refuses it: a pass is for one server only")
        check(dll.play(login.replace(key.encode(), key[:-4].encode() + b"0000")) == b"", "with a wrong key there is no pass")

        keep = f"v=1\naddress={second}\nname=Other\n#end\n".encode()
        dll.choose(keep)
        token = dll.play(login).decode()
        check(leads_to() == (AT_OTHER, PORT + 1), "a server that the player chose is looked up, and the game is led there")
        check(say_to(f"pass {token}", PORT + 1) == f"in {PLAYER}", "that one lets the player in with the new pass")
        front.hidden = {second}
        token = dll.play(login).decode()
        check(leads_to() == (AT_SERVER, PORT) and say_to(f"pass {token}") == f"in {PLAYER}", "it isn't listed any more: the official one takes the player")
        front.hidden, right = set(), net.places[AT_DIRECTORY]
        dll.choose(keep)
        net.places[AT_DIRECTORY] = 1
        net.names[DIRECTORY] = AT_DIRECTORY
        check(say_to(f"pass {dll.play(login).decode()}", PORT + 1) == f"in {PLAYER}", "without the directory it is the server that the app left")
        net.places[AT_DIRECTORY] = right
        dll.choose(keep)
        front.instead = 404, "Not Found"
        check(say_to(f"pass {dll.play(login).decode()}", PORT + 1) == f"in {PLAYER}", "nor does a 404 of somebody else in the directory's place change that")
        front.instead = None
        check("that 404 isn't the directory's own" in dll.log_lines().decode() and unknown_game(dll), "the log says so, and the directory's own 404 has its code")
        dll.choose(keep)
        front.unknown = True
        check(dll.play(login) == b"" and "the directory doesn't know this game" in dll.log_lines().decode(), "when the directory itself says that it has no such game, nobody signs in")
        front.unknown = False
        dll.choose(keep)
        dll.play(login)
        slow_servers(check, dll, net, front, login)
        dll.choose(keep)
        dll.play(login)
        net.names.pop(OTHER)
        check(say_to(f"pass {dll.play(login).decode()}", PORT + 1) == f"in {PLAYER}", "no name server knows it any more: it is where it was")
        dll.choose(keep)
        check(dll.play(login) == b"" and leads_to()[0] == "0.0.0.0", "after a new start, no pass for a server that nobody knows")
        net.offline = True
        began = time.monotonic()
        dll.choose(keep)
        check(dll.look_up(b"login.example-game.com") == b"198.51.100.1" and time.monotonic() - began < 1, "a console that isn't online doesn't hold the game up")
        net.offline = False
        lines = dll.log_lines().decode()
        check(key not in lines and "nplnid1" not in lines, "the module's log has no secret in it")
    finally:
        for p in reversed(running):
            p.kill()
            p.wait(10)
        for log in logs:
            log.close()
    if check.failed:
        print(dll.log_lines().decode(), *((folder / f"{n}.log").read_text(encoding="utf-8", errors="replace")[-800:] for n in ("infinity", SERVER, OTHER)), sep="\n")
    print("network test: " + (f"{check.failed} failed" if check.failed else "all checks passed"))
    return check.failed


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    os._exit(1 if code else 0)  # (the test library stays loaded)
