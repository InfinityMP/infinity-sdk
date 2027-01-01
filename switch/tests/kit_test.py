# SPDX-License-Identifier: MIT
"""Tests the kit's own tools, with a made-up console and a made-up game, both built here: from `look` to a signed zip."""
from __future__ import annotations

import contextlib
import hashlib
import io
import re
import shutil
import struct
import subprocess
import sys
import zipfile
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

import build
import config
import game
import link
import nso
import patch

BUILD_ID = bytes(range(0x40, 0x54))
TITLE = "0100ABCDEF012000"


class Checks:
    def __init__(self) -> None:
        self.done = self.failed = 0

    def __call__(self, ok: object, text: str) -> None:
        self.done += 1
        if not ok:
            self.failed += 1
            print(f"FAILED: {text}")

    def refused(self, text: str, do, *wanted: str) -> None:
        """`do` must end with an error that says this."""
        said = io.StringIO()
        try:
            with contextlib.redirect_stdout(said):
                do()
        except (SystemExit, ValueError) as e:
            return self(all(w in str(e) for w in wanted), f"{text}: it says {e}")
        self(False, f"{text}: nothing was wrong with it")


def compile_module(llvm: Path, folder: Path, name: str, code: str, exports: list[str]) -> Path:
    """A module for the console, as the files of a game are, from a few lines of C."""
    source, objects, elf = folder / f"{name}.c", [folder / "start.o", folder / f"{name}.o"], folder / f"{name}.elf"
    source.write_text(code, encoding="ascii")
    (folder / f"{name}.map").write_text("{ global: " + " ".join(f"{n};" for n in exports) + " local: *; };\n", encoding="ascii")
    build.run(llvm / "clang", *build.CONSOLE, "-c", build.SRC / "start.s", "-o", objects[0])
    build.run(llvm / "clang", *build.CONSOLE, "-O1", "-fPIC", "-fsemantic-interposition", "-ffreestanding", "-c", source, "-o", objects[1])
    build.run(llvm / "ld.lld", "-shared", "-z", "now", "--hash-style=both", "--eh-frame-hdr", "-T", build.SRC / "module.ld", "--version-script", folder / f"{name}.map",
              *objects, "-o", elf)
    path = folder / name
    path.write_bytes(nso.from_elf(elf.read_bytes()))
    return path


def newer(image: bytes) -> bytes:
    """The same module in memory with GNU's table of its names only, as newer games have their library."""
    table = struct.unpack_from("<I", image, 4)[0]
    at, changed = table + struct.unpack_from("<i", image, table + 4)[0], bytearray(image)
    while (tag := struct.unpack_from("<Q", image, at)[0]) != nso.DT_HASH:
        assert tag
        at += 16
    struct.pack_into("<Q", changed, at, 0x6FFFFEF0)  # nobody reads this one
    return bytes(changed)


def library(calls: dict[str, str], leave_out: str = "") -> tuple[str, list[str]]:
    """The console's own library: every function that the module needs or replaces. `calls`: which of them calls which."""
    text = "".join((build.SRC / name).read_text(encoding="utf-8") for name in ("module.c", "https.h", "friends.h", "news.h"))
    names = sorted(set(re.findall(r'NAME\("(\w+)"\)', text)) - set(game.PLACES) - {leave_out})
    code = "".join(f'void f{i}(void) __asm__("{n}");\n' for i, n in enumerate(names))
    number = {n: i for i, n in enumerate(names)}
    for i, n in enumerate(names):
        code += f"void f{i}(void) {{ " + (f"f{number[calls[n]]}(); __asm__ volatile(\"nop\");" if n in calls else "") + " }\n"
    return code, names


def made_up_game(asks: list[str], build_id: bytes = BUILD_ID) -> tuple[str, list[str]]:
    code = "".join(f'void f{i}(void) __asm__("{n}");\n' for i, n in enumerate(asks))
    code += "".join(f'int g{i}(void) __asm__("{n}");\nint g{i}(void) {{ return {i}; }}\n' for i, n in enumerate(game.PLACES[1:]))
    note = b"\x04\0\0\0" + struct.pack("<II", len(build_id), 3) + b"GNU\0" + build_id
    code += f"__attribute__((aligned(4))) const unsigned char note[] = {{{', '.join(map(str, note))}}};\n"
    code += r'const char texts[] = "\0content:/\0lobby.example-game.com\0";' "\n"
    code += "int nnMain(void) { " + "".join(f"f{i}(); " for i in range(len(asks))) + "return note[0] + texts[1]; }\n"
    return code, list(game.PLACES)


def files_test(check: Checks) -> None:
    text = bytes(range(256)) * 3 + b"a" * 700
    # By hand: 5 letters as they are, then 12 more from 5 back, then the last 3.
    packed = bytes([0x58]) + b"hello" + struct.pack("<H", 5) + bytes([0x30]) + b"end"
    check(nso.lz4_block(packed, 20) == b"hellohellohellohe" + b"end", "LZ4 with a repeated piece")
    long = bytes([0xF0, 255, 3]) + text[:273]
    check(nso.lz4_block(long, 273) == text[:273], "LZ4 with a long plain piece")
    long = bytes([0x1F]) + b"a" + struct.pack("<H", 1) + bytes([255, 0]) + bytes([0x10]) + b"b"
    check(nso.lz4_block(long, 1 + 274 + 1) == b"a" * 275 + b"b", "LZ4 with a long repeated piece")
    for broken, size in ((packed, 19), (packed, 21), (bytes([0x10]) + b"a" + struct.pack("<H", 2) + bytes([0]), 6), (bytes([0x10]) + b"a\0\0\0", 6)):
        check.refused("damaged LZ4", lambda broken=broken, size=size: nso.lz4_block(broken, size), "damaged")


def stored_with_hashes(plain: bytes) -> bytes:
    """The same module as a game has it: its parts compressed (as plain LZ4 pieces) and with their hashes checked."""
    header, body = bytearray(plain[:nso.HEADER]), b""
    for i in range(3):
        offset, _address, size = struct.unpack_from("<III", plain, nso.PLACES[i])
        part = plain[offset:offset + size]
        more = size - 15
        packed = bytes([0xF0]) + b"\xff" * (more // 255) + bytes([more % 255]) + part
        struct.pack_into("<I", header, nso.PLACES[i], nso.HEADER + len(body))
        struct.pack_into("<I", header, nso.STORED[i], len(packed))
        body += packed
    struct.pack_into("<I", header, 0x0C, 0x3F)
    return bytes(header) + body


def run(llvm: Path, out: Path) -> bool:
    check, folder = Checks(), out / "made-up"
    shutil.rmtree(folder, ignore_errors=True)
    exefs, mine = folder / "exefs", folder / "patch"
    exefs.mkdir(parents=True)
    files_test(check)

    example = config.read(build.KIT / "example")
    quiet = io.StringIO()
    with contextlib.redirect_stdout(quiet):
        everything = config.defines(example, {**build.TEST, "CERTIFICATE_NAME": '""'})
        build.build_module(llvm, example, out / "example-module", everything)
    everything_asked = sorted(game.covered())
    asks, extras = [n for n in everything_asked if not game.extra(n)], [n for n in everything_asked if game.extra(n)]
    code, names = library({"nnsocketConnect": "_ZN2nn6socket7ConnectEiPK8sockaddrj"})
    sdk = compile_module(llvm, exefs, "sdk", code, names)
    compile_module(llvm, exefs, "main", *made_up_game(everything_asked))
    (exefs / "main").write_bytes(stored_with_hashes((exefs / "main").read_bytes()))
    (exefs / "main.npdm").write_bytes(b"META" + bytes(0x6C) + struct.pack("<I", 0x80) + bytes(12) + b"ACI0" + bytes(12) + struct.pack("<Q", int(TITLE, 16)))

    def tool(*words: str) -> str:
        said, before = io.StringIO(), sys.argv
        sys.argv = ["build.py", *map(str, words)]
        try:
            with contextlib.redirect_stdout(said):
                if build.main():
                    raise SystemExit("it failed")
        finally:
            sys.argv = before
        return said.getvalue()

    # From the game's files to facts and a patch.toml.
    said = tool("look", exefs)
    check(TITLE in said and BUILD_ID.hex() in said and "content:/" in said and "lobby.example-game.com" in said and "subsdk4" in said and "!" not in said, f"look says what it found: {said}")
    check(not mine.exists(), "and writes nothing by itself")
    check.refused("look without the version", lambda: tool("look", exefs, mine), "--game-version")
    tool("look", exefs, mine, "--game-version", "1.2.3")
    facts = game.read_facts(mine / "facts.toml")
    check([b["version"] for b in facts] == ["1.2.3"] and facts[0]["calls"] == asks and facts[0]["extras"] == extras and facts[0]["build_id"] == BUILD_ID.hex(), "facts.toml says the same as the game")
    text = (mine / "patch.toml").read_text(encoding="utf-8")
    check(f'game_id = "{TITLE}"' in text, "patch.toml has the title ID")
    shutil.copy(build.KIT / "example" / "ca.pem", mine)

    # From those to the zip. (The example's server is nobody's, so its name isn't found, and that is no mistake.)
    key = folder / "my.key"
    tool("key", key)
    check.refused("a key that is there already", lambda: tool("key", key), "there already")
    target = folder / "out"
    said = tool("make", mine, "--game", exefs, "--key", key, "--out", target, "--no-tests")
    check("will use the patch as planned" in said, f"the check against the game passes: {said}")
    zipped = target / "examplegame" / "nx-patch.zip"
    with zipfile.ZipFile(zipped) as z:
        files = {n: z.read(n) for n in z.namelist()}
    check(sorted(files) == ["LICENSE.txt", "README.txt", "exefs/subsdk4", "patch.json", "patch.sig"], f"the zip has {sorted(files)}")
    public, signature = files.pop("patch.sig").decode().split()
    listed = "infinity patch 1\n" + "".join(f"{hashlib.sha256(files[n]).hexdigest()}  {n}\n" for n in sorted(files))
    raw = lambda t: patch.base64.urlsafe_b64decode(t + "=" * (-len(t) % 4))
    Ed25519PublicKey.from_public_bytes(raw(public)).verify(raw(signature), listed.encode())
    first = zipped.read_bytes()
    tool("make", mine, "--game", exefs, "--key", key, "--out", target, "--no-tests")
    check(zipped.read_bytes() == first, "the same sources make the same zip")
    tool("make", mine, "--out", target, "--no-tests")
    check(zipped.read_bytes() != first, "one without a key is another")
    tool("sign", zipped, "--key", key)
    check(zipped.read_bytes() == first, "and the same once it is signed")
    check.refused("signing twice", lambda: tool("sign", zipped, "--key", key), "signed already")
    with zipfile.ZipFile(zipped, "w") as z:   # packed again by another tool, which lists the folders too
        z.writestr("exefs/", b"")
        for n, data in files.items():
            z.writestr(n, data)
    tool("sign", zipped, "--key", key)
    check(zipped.read_bytes() == first, "a zip that lists its folders gets the same signature, without them")

    # The module itself.
    module = nso.in_memory(files["exefs/subsdk4"])
    ours = link.Module("the patch", module)
    check(ours.names()[1] == set(asks), "it offers what the game asks for")
    check(module[:4] == bytes(4), "it begins with a zero, which the linkers of older and newer games take")
    other_start = bytearray((out / "example-module" / "module.elf").read_bytes())
    code = struct.unpack_from("<Q", other_start, struct.unpack_from("<Q", other_start, 32)[0] + 8)[0]
    struct.pack_into("<I", other_start, code, 0xD65F03C0)
    check.refused("a module that begins with an instruction", lambda: nso.from_elf(bytes(other_start)), "begin with a zero")
    check(not any(s in module.lower() for s in (b":\\", b"/users/", b"/home/", Path.home().name.lower().encode())), "no path of this computer is in it")
    hosts = set(re.findall(rb"(?:[a-z0-9-]+\.)+[a-z]{2,}", module)) - {b"login.example-game.com", b"lobby.example-game.com", b"stun2.example-game.com", b"login.txt", b"server.txt"}
    check(hosts == {b"id.infinitymp.dev", b"beholder.infinitymp.dev"} and b"/v2/examplegame/listings" in module, f"the only names in it are Infinity's own two: {hosts}")
    g = game.open_game(exefs)
    problems = lambda g: link.problems(g.own, g.sdk, ours, g.order(ours, 4), set(game.PLACES))
    check(problems(g) == [], f"nothing is wrong with it: {problems(g)}")

    # A library with the newer table of names. Both tables lead to the same symbols.
    new = game.Game(g.own, link.Module("sdk", newer(nso.read(sdk))), None)
    check(not new.sdk.old and g.sdk.old and all(new.sdk.find(n.encode()) == g.sdk.find(n.encode()) is not None for n in names) and new.sdk.find(b"nobody") is None, "the newer table has the same names")
    check(new.sdk.names()[1] == set(names) and problems(new) == [], f"and the check of the module comes to the same: {problems(new)}")

    # What must be noticed: a library that isn't as we think.
    def other_library(calls: dict[str, str], leave_out: str = "") -> list[str]:
        code, names = library(calls, leave_out)
        return problems(game.Game(g.own, link.Module("sdk", nso.read(compile_module(llvm, folder, "sdk", code, names))), None))

    connect = "_ZN2nn6socket7ConnectEiPK8sockaddrj"
    found = other_library({"nnsocketConnect": connect, "nnsocketSend": "nnsocketConnect"})
    check(any("lead back to us: nnsocketSend -> nnsocketConnect" in p for p in found), f"a call that comes back to us: {found}")
    # Most inner functions have no name. A call that comes back through one of them counts, and what only lies beside it doesn't.
    code, names = library({"nnsocketConnect": connect})
    at = {n: f"void f{names.index(n)}(void) {{ " for n in ("nnsocketSend", "nnsocketClose", "nnsocketConnect")}
    inner = "".join(f"__attribute__((noinline)) static void {n}(void) {{ {calls} __asm__ volatile(\"nop\"); }}\n" for n, calls in (("one", ""), ("two", f"f{names.index('nnsocketConnect')}();"), ("three", "")))
    code = code.replace(at["nnsocketSend"], inner + at["nnsocketSend"] + 'two(); __asm__ volatile("nop");').replace(at["nnsocketClose"], at["nnsocketClose"] + 'one(); three(); __asm__ volatile("nop");')
    if names.index("nnsocketClose") < names.index("nnsocketSend"):
        code = code.replace(inner, "").replace(at["nnsocketClose"], inner + at["nnsocketClose"], 1)
    unnamed = compile_module(llvm, folder, "sdk", code, names)
    for image in (nso.read(unnamed), newer(nso.read(unnamed))):
        found = problems(game.Game(g.own, link.Module("sdk", image), None))
        check(any("lead back to us: nnsocketSend -> nnsocketConnect" in p for p in found) and not any("nnsocketClose" in p for p in found), f"calls through functions without a name: {found}")
    found = other_library({"nnsocketConnect": connect}, "_ZN2nn2os11SleepThreadENS_8TimeSpanE")
    check(found == ["our module gets _ZN2nn2os11SleepThreadENS_8TimeSpanE from nobody"], f"a function that isn't there: {found}")
    code, names = library({"nnsocketConnect": connect})
    code = code.replace(f"void f{names.index('nnsslConnectionSetHostName')}(void) {{ ", "void strange(void) __asm__(\"strange\");\nvoid strange(void) { __asm__ volatile(\"nop\"); }\n"
                        f"void f{names.index('nnsslConnectionSetHostName')}(void) {{ strange(); __asm__ volatile(\"nop\");")
    found = problems(game.Game(g.own, link.Module("sdk", nso.read(compile_module(llvm, folder, "sdk", code, [*names, "strange"]))), None))
    check(any("nnsslConnectionSetHostName is something else here: it calls strange" in p for p in found), f"another function of the same name: {found}")

    # Another game, or another build of it.
    other = folder / "other"
    shutil.copytree(exefs, other)
    compile_module(llvm, other, "main", *made_up_game(everything_asked, bytes(reversed(BUILD_ID))))
    check.refused("another build", lambda: tool("make", mine, "--game", other, "--out", target, "--no-tests"), "facts.toml doesn't know the game")
    tool("look", other, mine, "--game-version", "1.2.4")
    check([b["version"] for b in game.read_facts(mine / "facts.toml")] == ["1.2.3", "1.2.4"], "a second version is added")
    check("will use the patch as planned" in tool("make", mine, "--game", other, "--out", target, "--no-tests"), "and the patch is for both")
    check("will use the patch as planned" in tool("make", mine, "--game", exefs, "--out", target, "--no-tests"), "and still for the first")
    compile_module(llvm, other, "main", *made_up_game([*everything_asked, "_ZN2nn6socket9SendMMsgE", "getaddrinfo", "_ZN2nn3ssl10Connection6CreateEPNS0_7ContextE"]))
    said = tool("look", other, folder / "third", "--game-version", "1")
    check("not in this SDK yet: _ZN2nn6socket9SendMMsgE" in said and "not in this SDK yet: getaddrinfo" in said, f"look says what the kit can't do: {said}")
    shutil.copy(mine / "ca.pem", folder / "third")
    check.refused("a game that could reach somebody else", lambda: tool("make", folder / "third", "--no-tests"), "_ZN2nn6socket9SendMMsgE", "_ZN2nn3ssl10Connection6Create")
    shutil.copy(sdk, other / "subsdk4")
    shutil.copy(exefs / "main", other / "main")
    check.refused("a place that the game uses", lambda: tool("make", mine, "--game", other, "--out", target, "--no-tests"), "slot = 5")

    # Friends and news: only when patch.toml asks for them, and facts.toml from before they were known still does without.
    good = (mine / "patch.toml").read_text(encoding="utf-8")
    known = (mine / "facts.toml").read_text(encoding="utf-8")
    more = good.replace("[[route]]", 'account = "example-user/"\nfriends = true\nnews = ["us-default"]\n\n[[route]]', 1)
    (mine / "patch.toml").write_text(more, encoding="utf-8")
    check("will use the patch as planned" in tool("make", mine, "--game", exefs, "--out", target, "--no-tests"), "a patch with friends and news")
    with zipfile.ZipFile(zipped) as z:
        check(link.Module("the patch", nso.in_memory(z.read("exefs/subsdk4"))).names()[1] == set(everything_asked), "it takes over those functions too")
    before = re.sub(r"(?s)# What the module takes over only.*?\]\n", "", known)
    check("extras" not in before, "facts as they were before")
    (mine / "facts.toml").write_text(before, encoding="utf-8")
    check.refused("friends that the facts don't know", lambda: tool("make", mine, "--no-tests", "--out", target), "friends", "again")
    (mine / "patch.toml").write_text(good, encoding="utf-8")
    check("will use the patch as planned" in tool("make", mine, "--game", exefs, "--out", target, "--no-tests"), "the older facts are still good")
    settings = lambda: config.defines(config.read(mine), dict(build.TEST))
    check("#define INF_SOCKETS 1\n" in settings(), "the facts say how the game starts its sockets")
    older = re.sub(r'    "(_ZN2nn6socket10Initialize|_ZN2nn6socket8Finalize|nnsocketInitialize|nnsocketFinalize|_ZN2nn7account29Load)\w*",\n', "", before)
    check(before.count("\n") - older.count("\n") == 2 * 6, "facts from before the kit knew of that and of the account's details")
    (mine / "facts.toml").write_text(older, encoding="utf-8")
    said = tool("make", mine, "--game", exefs, "--out", target, "--no-tests")
    check("will use the patch as planned" in said and "may leave these to the system" in said and "29LoadCached" in said and "nnsocketFinalize" in said and "#define INF_SOCKETS 0\n" in settings(), f"those are good too, and it says what they lack: {said}")
    with zipfile.ZipFile(zipped) as z:
        check(not any(re.search("socket.*(Initialize|Finalize)|29LoadCached", n) for n in link.Module("the patch", nso.in_memory(z.read("exefs/subsdk4"))).names()[1]), "then it leaves the game's sockets alone")
    (mine / "facts.toml").write_text(before.replace('"nnsocketInitialize"', '"nnsocketInitializ"', 1), encoding="utf-8")
    check.refused("facts that are wrong", lambda: tool("make", mine, "--game", exefs, "--out", target, "--no-tests"), "")
    (mine / "facts.toml").write_text(known, encoding="utf-8")

    # Mistakes in patch.toml.
    for was, now, says in (('app = "examplegame"', 'app = "Example Game"', "app"), ('name = "Example Game Online"', "", "name is missing"), ("slot = 4", 'slot = "4"', "slot is a number"),
                           ('version = "0.1.0"', 'version = "1"', "1.2.0"), ('files = "content:/"', 'files = "content"', "files"),
                           ('version = "0.1.0"', 'version = "0.01.0"', "zero in front"), ('version = "0.1.0"', 'version = "0.1.0-rc.01"', "zero in front"), ('version = "0.1.0"', 'version = "0.1.0-a..b"', "1.2.0"),
                           ('version = "0.1.0"', f'version = "0.1.0-{"a" * 42}"', "47 characters"), ('version = "0.1.0"', 'version = "0.1.0+1"', "1.2.0"), ("Example Game Online", "a" * 64, "63 bytes"),
                           ("Example Game Online", "\u00e9" * 32, "63 bytes"), ("Example Game Online", "Example ", "a space around it"), ("Example Game Online", "Example \u2605", "plain signs"),
                           ("Example Game Online", "{Example}", "plain signs"), (f'game_id = "{TITLE}"', f'game_id = "{"0" * 16}"', "aren't all 0"), ("slot = 4", 'server = "https://play.example.net"', "No patch names a server"),
                           ("slot = 4", 'directory = "beholder.example.net"', "directory"), ("slot = 4", 'identity = "http://id.example.net"', "identity"), ("sign_in = ", "sign_on = ", "sign_on"), ('sign_in = "pass"', 'sign_in = "token"', "game.h"), ('sign_in = "pass"', 'sign_in = "x"', "pass, token or seat"),
                           ('sign_in = "pass"', 'sign_in = "seat"', "leave it out"), ('authority = "ca.pem"', "", "needs its authority"), ('authority = "ca.pem"', 'authority = "x.pem"', "authority"),
                           ("udp = { 5000 = 2 }", "udp = { 5000 = 1 }", "tell its answers apart"), ("443 = 0", "443 = 9", "0 to 3"), ("slot = 4", "friends = true", "needs account"), ("slot = 4", 'friends = "yes"', "true or false"), ("slot = 4", 'account = "A b"', "account"),
                           ("slot = 4", 'news = ["a/b"]', "news"), ("slot = 4", 'news = "x"', "a list"), ("port = 1 ", "port = 3 ", "relay's port"), ('"EXR1"', '"EX"', "four characters"),
                           ('"login.example-game.com"', '"Login.example-game.com"', "small letters")):
        changed = good.replace(was, now, 1)
        check(changed != good, f"the example still has {was}")
        (mine / "patch.toml").write_text(changed, encoding="utf-8")
        check.refused(f"{was} -> {now}", lambda: tool("make", mine, "--no-tests", "--out", target), says)
    (mine / "patch.toml").write_text(good, encoding="utf-8")
    for was, now in (("Example Game Online", "\u00c9" + "a" * 61), ('version = "0.1.0"', f'version = "0.1.0-{"a" * 41}"'), ('version = "0.1.0"', 'version = "999999999.0.10-rc.0.x-1.01a"')):
        (mine / "patch.toml").write_text(good.replace(was, now, 1), encoding="utf-8")
        p = config.read(mine)
        check(now in (p.name, f'version = "{p.version}"'), f"{now} is taken")
    (mine / "patch.toml").write_text(good, encoding="utf-8")
    (mine / "facts.toml").write_text(known.replace('"1.2.4"', '"1.2.3"'), encoding="utf-8")
    check(len(config.read(mine).builds) == 2 and config.read(mine).versions == ["1.2.3"], "two builds of one version name it once")
    (mine / "facts.toml").write_text(known.replace('"1.2.4"', '"1.2.4 "'), encoding="utf-8")
    check.refused("a version with a space behind it", lambda: tool("make", mine, "--no-tests", "--out", target), "as the console shows it")
    (mine / "facts.toml").write_text(known, encoding="utf-8")
    for option, value in (("--home", "8.8.8.8:7000"), ("--log", "192.168.1.5"), ("--log", "192.168.1.5:70000")):
        check.refused(f"{option} {value}", lambda: tool("make", mine, "--no-tests", "--out", target, option, value), "")
    said = tool("make", mine, "--no-tests", "--out", target, "--home", "192.168.1.5:7000", "--log", "192.168.1.5:7001")
    check("FOR TESTS ONLY" in said, "a build for tests says so")

    print(f"test: the kit's tools: {check.done} checks, " + (f"{check.failed} failed" if check.failed else "all passed"))
    return not check.failed
