# SPDX-License-Identifier: MIT
"""patch.toml and facts.toml: read, checked, and turned into the settings that src/module.c is compiled with."""
from __future__ import annotations

import hashlib
import ipaddress
import json
import re
import socket
import tomllib
import urllib.parse
from dataclasses import dataclass, field
from pathlib import Path

import game

INFINITY, DIRECTORY = "https://id.infinitymp.dev", "https://beholder.infinitymp.dev"
NEWS_TEXT = b"no news\n"  # what is in the one file of each news folder
SIGN_IN = {"pass": 0, "token": 1, "seat": 2}  # as in module.c
# What the Infinity app and Infinity's site take in patch.json. A pre-release's numbers have no zero in front either.
NAME = r"[ !#-\[\]-z|~\u00c0-\u00d6\u00d8-\u00f6\u00f8-\u017f\u2013\u2014\u2019\u2122\u00ae]+"
NUMBER, WORD = r"(0|[1-9]\d{0,8})", r"(0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)"
VERSION = rf"{NUMBER}\.{NUMBER}\.{NUMBER}(-{WORD}(\.{WORD})*)?"
KEYS = {"name": str, "version": str, "version_file": str, "app": str, "game_id": str, "slot": int, "files": str, "authority": str, "certificate_name": str,
        "sign_in": str, "identity": str, "directory": str, "licence": str, "source": str, "out": str, "route": list, "relay": dict,
        "account": str, "friends": bool, "news": list}


class Wrong(ValueError):
    pass


@dataclass
class Route:
    names: list[str]
    tcp: dict[int, int]
    udp: dict[int, int]


@dataclass
class Patch:
    folder: Path
    name: str
    version: str
    app: str
    game_id: str
    files: str
    builds: list[dict]
    slot: int = 4
    sign_in: str = "pass"
    identity: str = INFINITY
    directory: str = DIRECTORY
    certificate_name: str = ""
    authority: Path | None = None
    licence: Path | None = None
    source: str = ""
    out: Path | None = None
    routes: list[Route] = field(default_factory=list)
    relay: tuple[bytes, int] | None = None
    account: str = ""
    friends: bool = False
    news: list[str] = field(default_factory=list)

    @property
    def own_file(self) -> Path | None:
        path = self.folder / "game.h"
        return path if path.is_file() else None

    @property
    def versions(self) -> list[str]:
        """The game's versions, each once: two builds can have the same one."""
        return list(dict.fromkeys(b["version"] for b in self.builds))

    @property
    def calls(self) -> set[str]:
        """What the module takes over, or should: what the game calls to go online, and the extras that patch.toml asks for."""
        wanted = {"friends": self.friends, "news": bool(self.news)}
        return {n for b in self.builds for n in (*b["calls"], *(e for e in b.get("extras", ()) if wanted[game.extra(e)]))}


def steps(table: object, what: str) -> dict[int, int]:
    """{ 443 = 0, 3074 = 1 }: the game's port, and how far after the server's first one the real one is."""
    if not isinstance(table, dict):
        raise Wrong(f"{what} is a table such as {{ 443 = 0 }}")
    for port, step in table.items():
        if not re.fullmatch(r"\d{1,5}", port) or not 1 <= int(port) <= 65535 or type(step) is not int or not 0 <= step <= 3:
            raise Wrong(f"{what}: {port} = {step!r}. It is the game's port, and 0 to 3: how far after your server's port its own is")
    return {int(p): s for p, s in table.items()}


def read(folder: str | Path, version: str | None = None, authority: str | None = None) -> Patch:
    folder = Path(folder).resolve()
    path = folder / "patch.toml"
    try:
        t = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as e:
        raise Wrong(f"{path}: {e}") from None
    for key, value in t.items():
        if key == "server":
            raise Wrong(f"{path}: leave server out. No patch names a server: the game asks Infinity's directory for those of your app")
        if key not in KEYS:
            raise Wrong(f"{path}: there is no setting {key!r}")
        if type(value) is not KEYS[key]:
            raise Wrong(f"{path}: {key} is {'a table' if KEYS[key] is dict else 'a list' if KEYS[key] is list else 'true or false' if KEYS[key] is bool else 'a number' if KEYS[key] is int else 'a text'}")
    need = lambda key, pattern, says: t[key] if key in t and re.fullmatch(pattern, t[key]) else fail(key, says)

    def fail(key: str, says: str) -> str:
        raise Wrong(f"{path}: {key} {'is missing' if key not in t else f'is {t[key]!r}'}. It is {says}")

    def file(key: str) -> Path | None:
        if key not in t:
            return None
        found = (folder / t[key]).resolve()
        return found if found.is_file() else fail(key, f"a file, seen from {folder}")

    if ("version" in t) == ("version_file" in t) and not version:
        raise Wrong(f"{path}: it needs a version, or a version_file with nothing else in it")
    number = version or t.get("version") or file("version_file").read_text(encoding="utf-8").strip()
    if not re.fullmatch(VERSION, number, re.ASCII) or len(number) > 47:
        raise Wrong(f"the version is {number!r}. It looks like 1.2.0 or 1.2.0-rc.1, without a zero in front of a number, and has up to 47 characters")
    address = r"https://[a-z0-9-]+(\.[a-z0-9-]+)+(:\d{1,5})?"
    p = Patch(folder, need("name", NAME, "what players see: letters, digits and plain signs, without quotes, backslashes and braces"), number,
              need("app", r"[a-z0-9]{3,24}", "your app's short name on Infinity, 3 to 24 of a-z and 0-9"),
              need("game_id", r"(?!0{16})[0-9A-Fa-f]{16}", "the game's title ID, 16 digits that aren't all 0").upper(),
              need("files", r"[A-Za-z0-9_@-]{1,15}:/", "what the game calls its own files, such as content:/"), game.read_facts(folder / "facts.toml"))
    if p.name != p.name.strip() or len(p.name.encode()) > 63:
        fail("name", "what players see, up to 63 bytes (an accented letter takes two), without a space around it")
    if not 1 <= len(p.versions) <= 8 or not all(re.fullmatch(r"[!-~]([ -~]{0,14}[!-~])?", v) for v in p.versions):
        raise Wrong(f"{folder / 'facts.toml'}: it has the versions {p.versions}. A patch is for 1 to 8 of them, each as the console shows it, of up to 16 characters")
    p.slot, p.sign_in, p.identity, p.directory = t.get("slot", 4), t.get("sign_in", "pass"), t.get("identity", INFINITY), t.get("directory", DIRECTORY)
    p.source, p.certificate_name = t.get("source", ""), t.get("certificate_name", "")
    p.licence, p.authority = file("licence"), Path(authority) if authority else file("authority")
    p.out = (folder / t["out"]).resolve() if "out" in t else None
    if not 0 <= p.slot <= 9:
        fail("slot", "0 to 9: which exefs/subsdk<n> the patch is, one that the game doesn't have")
    if p.sign_in not in SIGN_IN:
        fail("sign_in", "pass, token or seat")
    if not re.fullmatch(address, p.identity):
        fail("identity", "the https:// address of an Identity service")
    if not re.fullmatch(address, p.directory):
        fail("directory", "the https:// address of the directory with the game's servers, a Beholder")
    if p.certificate_name and not re.fullmatch(r"[A-Za-z0-9.-]{1,250}", p.certificate_name):
        fail("certificate_name", "a server's name")

    for r in t.get("route", []):
        if not isinstance(r, dict) or set(r) - {"names", "tcp", "udp"} or not r.get("names") or not all(isinstance(n, str) and re.fullmatch(r"[a-z0-9_.?*%-]{1,253}", n) for n in r["names"]):
            raise Wrong(f"{path}: a [[route]] has names, a list of them in small letters, and tcp or udp")
        p.routes.append(Route(r["names"], steps(r.get("tcp", {}), "tcp"), steps(r.get("udp", {}), "udp")))
    udp = [s for r in p.routes for s in r.udp.values()]
    if len(p.routes) > 32 or len(set(udp)) != len(udp):
        raise Wrong(f"{path}: two ports for UDP go to the same one of your server, so the game couldn't tell its answers apart")
    if not p.routes and not p.own_file:
        raise Wrong(f"{path}: it needs a [[route]]: which names lead to your server, and which ports. Or a game.h that decides it")
    if p.sign_in == "token" and not p.own_file:
        raise Wrong(f'{path}: sign_in = "token" needs a game.h with game_token')
    if "relay" in t:
        r = t["relay"]
        if set(r) != {"mark", "port"} or not isinstance(r["mark"], str) or not re.fullmatch(r"[ -~]{4}", r["mark"]) or type(r["port"]) is not int or not 0 <= r["port"] <= 3:
            raise Wrong(f"{path}: [relay] has mark, four characters, and port, 0 to 3")
        if p.routes and r["port"] not in udp:
            raise Wrong(f"{path}: the relay's port must be one that the game itself talks to over UDP, or the player's router lets nothing back in")
        p.relay = r["mark"].encode(), r["port"]
    p.account, p.friends, p.news = t.get("account", ""), t.get("friends", False), t.get("news", [])
    if not re.fullmatch(r"[a-z0-9/_.-]{0,64}", p.account):
        fail("account", "what your server puts before a player's name to make their number: up to 64 of a-z, 0-9 and /_.-")
    if p.friends and not p.account:
        raise Wrong(f"{path}: friends = true needs account, because a friend's number is made from their name")
    if len(p.news) > 16 or not all(isinstance(n, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,31}", n) for n in p.news):
        raise Wrong(f"{path}: news is a list of up to 16 folders, each a name of up to 31 letters, digits, _ and -")
    for what, wanted in (("friends", p.friends), ("news", p.news)):
        if wanted and any(what not in map(game.extra, b.get("extras", ())) for b in p.builds):
            raise Wrong(f"{path}: {what} is set, and facts.toml has a version of the game that never asks for any. If it does, let `build.py look` write that version again")
    return p


def site(text: str, what: str) -> dict[str, object]:
    """One of Infinity's own two addresses, and where it leads today: what the module falls back on when no name server answers it."""
    url = urllib.parse.urlsplit(text)
    ip = ipaddress.IPv4Address(0)
    try:
        ip = ipaddress.IPv4Address(socket.getaddrinfo(url.hostname, None, socket.AF_INET)[0][4][0])
    except OSError:
        print(f"build: {url.hostname} can't be found today. The module will ask again on the console")
    if int(ip) and not ip.is_global:
        raise Wrong(f"{url.hostname} is at {ip} for this computer, which is not on the internet")
    return {f"{what}_NAME": json.dumps(url.hostname), f"{what}_PORT": url.port or 443, f"{what}_IP": f"{int(ip):#x}u"}


def certificate(p: Patch) -> str:
    """The authority that vouches for the game's server, as the console wants it."""
    if p.sign_in == "seat":
        if p.authority:
            raise Wrong('with sign_in = "seat" the server itself tells its authority: leave it out')
        return ""
    if not p.authority:
        if any(n == game.CHECKS or n.startswith(game.OWN_CHECKS) for n in p.calls):
            raise Wrong("this game checks its server's certificate, so the patch needs its authority: authority = \"ca.pem\" in patch.toml, or --authority")
        return ""
    text = p.authority.read_text(encoding="ascii").strip() + "\n"
    if text.count("BEGIN CERTIFICATE") != 1 or "PRIVATE KEY" in text:
        raise Wrong(f"{p.authority} should be one certificate (PEM), without its private key")
    return text


def defines(p: Patch, test: dict[str, object] | None = None, home: tuple[int, int] | None = None, log: tuple[int, int] = (0, 0)) -> str:
    """inf_config.h. `test`: values of a test, in place of the real addresses. `home`: the server is this one, on your own network."""
    rows = lambda items: ", ".join("{" + ", ".join(map(str, i)) + "}" for i in items)
    ports = lambda kind: "".join(f"{{{port}, {step}, {n}}}, " for n, r in enumerate(p.routes) for port, step in getattr(r, kind).items())
    builds = [(json.dumps(b["version"]), "{" + ", ".join(f"{b['places'].get(n, 0):#x}" for n in game.PLACES) + "}", hex(b["build_id_at"]), len(b["build_id"]) // 2,
               "{" + ", ".join(f"0x{x:02x}" for x in bytes.fromhex(b["build_id"])) + "}") for b in p.builds]
    v: dict[str, object] = {"APP": json.dumps(p.app), "BUILDS": rows(builds), "FILES": json.dumps(p.files), "SIGN_IN": SIGN_IN[p.sign_in], "OWN_RULES": int(not p.routes), "HOME": int(bool(home)), "HOME_IP": f"{home[0] if home else 0:#x}u", "HOME_PORT": home[1] if home else 0,
                            "HOME_HOST": json.dumps(str(ipaddress.IPv4Address(home[0])) if home else ""), "HOME_ADDRESS": json.dumps(f"https://{ipaddress.IPv4Address(home[0])}:{home[1]}" if home else ""),
                            "LOG_IP": f"{log[0]:#x}u", "LOG_PORT": log[1], "RELAY": int(bool(p.relay)), "SOCKETS": int(all(map(game.starts_sockets, p.builds))),
                            "ACCOUNT": json.dumps(p.account), "FRIENDS": int(p.friends), "NEWS_COUNT": len(p.news)}
    if p.news:
        v |= {"NEWS": ", ".join(map(json.dumps, p.news)), "NEWS_TEXT": json.dumps(NEWS_TEXT.decode()),
              "NEWS_DIGEST": ", ".join(f"0x{x:02x}" for x in hashlib.md5(NEWS_TEXT, usedforsecurity=False).digest())}
    if p.own_file:
        v["GAME_FILE"] = json.dumps(p.own_file.as_posix())
    if p.routes:
        v |= {"NAMES": rows((json.dumps(name), n) for n, r in enumerate(p.routes) for name in r.names), "TCP": ports("tcp"), "UDP": ports("udp")}
    if p.relay:
        v |= {"RELAY_MARK": ", ".join(map(str, p.relay[0])), "RELAY_STEP": p.relay[1]}
    if test is not None:
        v |= test
    else:
        v |= site(p.identity, "IDENTITY") | site(p.directory, "DIRECTORY")
        v |= {"CERTIFICATE_NAME": json.dumps(p.certificate_name), "AUTHORITY": json.dumps(certificate(p))}
    return "// Made by build.py from patch.toml and facts.toml.\n#pragma once\n" + "".join(f"#define INF_{k} {x}\n" for k, x in v.items())
