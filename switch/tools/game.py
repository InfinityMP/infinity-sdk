# SPDX-License-Identifier: MIT
"""Reads your own copy of a game: what the module must know of this build (facts.toml), and what you need to write a patch.

Facts are names of the system's functions, a few addresses and the build's ID. Nothing of the game itself is ever kept."""
from __future__ import annotations

import re
import struct
import tomllib
from dataclasses import dataclass
from pathlib import Path

import link
import nso

SOURCES = [Path(__file__).resolve().parent.parent / "src" / name for name in ("module.c", "friends.h", "news.h")]  # with functions in place of the system's
PLACES = ("nnMain", "malloc", "free", "_Znwm", "nninitStartup")  # the same five as in module.c, in its order
# The functions through which a game reaches a server or asks who its player is.
DOORS = {
    "looks up a server's name": r"_ZN2nn6socket(8resolver)?\d+GetHost(Ent)?ByName|_ZN2nn6socket(8resolver)?\d+GetAddrInfo|nnsocketGet(AddrInfo|HostByName)|(getaddrinfo|gethostbyname)$",
    "connects": r"_ZN2nn6socket7Connect|nnsocketConnect|connect$",
    "starts and ends its sockets": r"_ZN2nn6socket(10Initialize|8Finalize)E|nnsocket(Initialize|Finalize)$",
    "sends or receives packets with an address": r"_ZN2nn6socket\d(SendTo|SendMsg|SendMMsg|RecvFrom|RecvMsg|RecvMMsg)E|nnsocket(SendTo|SendMsg|RecvFrom|RecvMsg)|(sendto|sendmsg|recvfrom|recvmsg)$",
    "checks a server's certificate": r"_ZN2nn3ssl10Connection(6Create|11SetHostName|11DoHandshake)E|nnsslConnection(Create|SetHostName|DoHandshake)",
    "asks for the console's authorities, to check certificates itself": r"_ZN2nn3ssl14BuiltInManager\d",
    "asks who its player is": r"_ZN2nn7account(11GetNickname|29LoadCachedNintendoAccountInfo|12AsyncContext(14GetSystemEvent|6Cancel|7HasDone|9GetResult)|\d+\w*(NetworkServiceAccount(Available|Id)|IdToken|AuthorizationRequest|"
                              r"ShowLicenseRequirements))",
}
# What the module takes over only when patch.toml asks for it. What reads and makes the game's own objects stays the system's.
EXTRAS = {
    "friends": r"_ZNK?2nn7friends(?!(6Friend|7Profile|14FriendPresence)([CD][012]Ev|\d+(Get(?!ProfileImage)|Is)))",
    "news": r"_ZNK?2nn4bcat",
}
TOKEN = "_ZN2nn7account37LoadNetworkServiceAccountIdTokenCacheEPmPcmRKNS0_10UserHandleE"
CHECKS = "nnsslConnectionCreate"
OWN_CHECKS = "_ZN2nn3ssl14BuiltInManager22GetBuiltInCertificates"


class Unusable(ValueError):
    pass


def covered() -> set[str]:
    """What the module has a function of its own for."""
    return {n for source in SOURCES for n in re.findall(r'^EXPORT [^;{]*?NAME\("(\w+)"\)', source.read_text(encoding="utf-8"), re.M)}


def extra(name: str) -> str | None:
    return next((what for what, names in EXTRAS.items() if re.match(names, name)), None)


def door(name: str) -> str | None:
    if re.search(r"C[12]E|D[012]E", name):  # making and clearing an object
        return None
    return next((what for what, names in DOORS.items() if re.match(names, name)), None)


@dataclass
class Game:
    own: list[link.Module]     # main, and what it brings along: subsdk0 to subsdk9, by their places
    sdk: link.Module
    title: str | None          # 16 digits, from main.npdm

    @property
    def main(self) -> link.Module:
        return self.own[0]

    def free_slot(self) -> int | None:
        taken = {m.label for m in self.own}
        return next((n for n in (4, 5, 6, 7, 8, 9, 3, 2, 1, 0) if f"subsdk{n}" not in taken), None)

    def order(self, ours: link.Module, slot: int) -> list[link.Module]:
        """All modules as the console loads them."""
        return sorted([*self.own, ours], key=lambda m: (m.label != "main", f"subsdk{slot}" if m is ours else m.label)) + [self.sdk]


def open_game(folder: str | Path) -> Game:
    folder = Path(folder)

    def module(name: str) -> link.Module | None:
        for path in (folder / name, folder / f"{name}.nso", folder / f"{name}.bin"):
            if path.is_file():
                return link.Module(name, nso.read(path))
        return None

    main, sdk = module("main"), module("sdk")
    if not main or not sdk:
        raise Unusable(f"{folder} has no `main` and `sdk`: it should be the game's exefs folder, or its update's, from a dump of your own copy")
    own = [main] + [m for n in range(10) if (m := module(f"subsdk{n}"))]
    title, npdm = None, folder / "main.npdm"
    if npdm.is_file() and (data := npdm.read_bytes())[:4] == b"META":
        at = struct.unpack_from("<I", data, 0x70)[0]
        if data[at:at + 4] == b"ACI0":
            title = f"{struct.unpack_from('<Q', data, at + 0x10)[0]:016X}"
    return Game(own, sdk, title)


def build_id(image: bytes) -> tuple[int, bytes]:
    found = [m for m in re.finditer(rb"\x04\0\0\0(.)\0\0\0\x03\0\0\0GNU\0", image, re.S) if 8 <= m[1][0] <= 32 and not m.start() % 4]
    if len(found) != 1:
        raise Unusable(f"the game's main has {len(found) or 'no'} build IDs, so this build can't be told from others")
    at = found[0].end()
    return at, image[at:at + found[0][1][0]]


def facts(game: Game, version: str) -> dict:
    main = game.main
    places = {n: at for n in PLACES if (at := main.address(n)) is not None}
    if "nnMain" not in places or len(places) < 3:
        raise Unusable(f"the game's main has only {', '.join(places) or 'none'} of {', '.join(PLACES)}: this kit can't recognise it")
    at, number = build_id(main.image)
    asked = set().union(*(m.names()[0] for m in game.own)) - set().union(*(m.names()[1] for m in game.own))
    return {"version": version, "build_id": number.hex(), "build_id_at": at, "places": places, "calls": sorted(n for n in asked if door(n)),
            "extras": sorted(n for n in asked if extra(n))}


# What the kit has learnt to take over since the first facts were written. A patch whose facts don't have it is made as before.
SOCKETS, INFO = r"_ZN2nn6socket(10Initialize|8Finalize)E|nnsocket(Initialize|Finalize)$", r"_ZN2nn7account29LoadCachedNintendoAccountInfo"


def starts_sockets(build: dict) -> bool:
    """Whether these facts say how the game starts its sockets, so that the module can have its own until then."""
    return any(re.match(r"_ZN2nn6socket10InitializeE|nnsocketInitialize$", n) for n in build["calls"])


def newer(known: dict, now: dict) -> list[str]:
    """What the game calls, and facts from an older kit don't say."""
    return [n for later in (SOCKETS, INFO) if not any(re.match(later, c) for c in known["calls"]) for n in now["calls"] if re.match(later, n)]


def same_facts(known: dict, now: dict) -> bool:
    """Facts from an older kit are still good: without `extras` for a patch without any, and without what it took over only later."""
    if "extras" not in known:
        now = {k: v for k, v in now.items() if k != "extras"}
    return known == now | {"calls": [n for n in now["calls"] if n not in newer(known, now)]}

def write_facts(path: Path, builds: list[dict]) -> None:
    text = ["# Written by `build.py look` from a copy of the game: names of the system's functions, and numbers. Keep it with your patch.\n"]
    for b in builds:
        places = ", ".join(f"{n} = {at:#x}" for n, at in b["places"].items())
        rows = lambda names: "".join(f'    "{n}",\n' for n in names)
        extras = f'# What the module takes over only if patch.toml says so.\nextras = [\n{rows(b["extras"])}]\n' if "extras" in b else ""
        text.append(f'\n[[build]]\nversion = "{b["version"]}"  # as the console shows it\nbuild_id = "{b["build_id"]}"\n'
                    f'build_id_at = {b["build_id_at"]:#x}\nplaces = {{ {places} }}\ncalls = [\n{rows(b["calls"])}]\n{extras}')
    path.write_text("".join(text), encoding="utf-8", newline="\n")


def read_facts(path: Path) -> list[dict]:
    try:
        builds = tomllib.loads(path.read_text(encoding="utf-8"))["build"]
        for b in builds:
            if not (isinstance(b["version"], str) and 0 < len(b["version"]) <= 16 and 8 <= len(bytes.fromhex(b["build_id"])) <= 32 and b["build_id_at"] > 0
                    and "nnMain" in b["places"] and len(b["places"]) >= 3 and set(b["places"]) <= set(PLACES) and b["calls"]):
                raise ValueError("a [[build]] in it is not whole")
        return builds
    except (OSError, KeyError, TypeError, ValueError) as e:
        raise Unusable(f"{path}: {e!r}. `build.py look` writes it") from None


def uncovered(calls: set[str]) -> list[str]:
    return sorted(calls - covered())


def report(game: Game, build: dict) -> str:
    """What somebody who starts a patch wants to know. Only shown, never kept: the names are the game's."""
    image, calls, out = b"".join(m.image for m in game.own), set(build["calls"]), []
    out.append(f"title     {game.title or 'unknown: there is no main.npdm in that folder'}")
    out.append(f"build ID  {build['build_id']}")
    out.append(f"modules   {', '.join(m.label for m in game.own)}, sdk. Free for the patch: {'none' if game.free_slot() is None else f'subsdk{game.free_slot()}'}")
    out.append("\nOnline, the game")
    for what, names in DOORS.items():
        used = [n for n in sorted(calls) if re.match(names, n)]
        missing = [n for n in used if n not in covered()]
        out.append(f"  {'-' if not used else '!' if missing else '+'} {what}" + ("" if used else ": no") + "".join(f"\n      not in this SDK yet: {n}" for n in missing))
    if TOKEN not in calls:
        out.append("  It never asks for the player's online token, so your server can't learn from the game who is playing.")
    if CHECKS not in calls and not any(n.startswith(OWN_CHECKS) for n in calls):
        out.append("  It checks no certificate with the system's TLS. If it has a TLS of its own, this SDK can't lead that to your server.")
    for what, says in (("friends", "asks the console for the player's friends"), ("news", "wants news that the console got for it")):
        if used := [n for n in build["extras"] if extra(n) == what]:
            missing = [n for n in used if n not in covered()]
            out.append(f"  {'!' if missing else '+'} {says}: {what} in patch.toml" + "".join(f"\n      not in this SDK yet: {n}" for n in missing))
    mounts = sorted({m.decode() for m in re.findall(rb"\0([a-zA-Z][a-zA-Z0-9_]{1,14}):/", image)} - {"http", "https", "ftp", "ftps", "ws", "wss", "file", "mailto"})
    out.append(f"\nIts own files may be called   {' '.join(f'{m}:/' for m in mounts) or 'nothing that stands out'}")
    ends = rb"(?:com|net|org|io|jp|eu|co|gg|dev|games|online|cloud|tv|me)"
    hosts = sorted({m.decode() for m in re.findall(rb"\0(?:https?://|wss?://)?([a-z0-9%][a-z0-9%_-]*(?:\.[a-z0-9%_-]+)*\." + ends + rb")(?=[\0/:])", image)}, key=lambda h: h.split(".")[::-1])
    out.append("Names in it that may be servers" + ("".join(f"\n    {h}" for h in hosts[:60]) or ": none") + (f"\n    and {len(hosts) - 60} more" if len(hosts) > 60 else ""))
    return "\n".join(out)
