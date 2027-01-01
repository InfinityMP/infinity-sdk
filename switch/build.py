#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Infinity for a game on the Switch: from your own copy of the game to the zip that the Infinity app installs.

  build.py look <the game's exefs folder>
      What the game does online, and what this kit can do with it. Writes nothing.

  build.py look <the game's exefs folder> <patch folder> --game-version <as the console shows it>
      The same, and writes facts.toml there: what the patch must know of this build of the game. For another version of
      the game, do it again: a patch may know several. Without a patch.toml, it makes one for you to fill in.

  build.py make <patch folder> [--game <exefs folder>] [--key <key file>] [--authority <pem file>] [--version <1.2.3>]
      Tests the patch and builds it: nx-patch.zip, in target/switch/<app>. --out is another folder than target/switch, or
      "out" in patch.toml. With --game it also checks, against that copy, that the game will use
      the patch as planned: always do that before you try it on a console. --key signs it.
      To try things out: --log <ip:port> sends the module's log to your computer, and --home <ip:port> leads the game to
      a server on your own network and nowhere else. Neither belongs in a release.

  build.py test [patch folder]
      Only the tests. Without a folder: this kit's own.

  build.py key <key file>              a new key to sign with. Keep it private, and out of any repository
  build.py sign <zip> --key <key file> signs a zip that was made without one
  build.py show <zip>                  what is in it, and who signed it

Needs Python 3.11 or newer with the `cryptography` package, and LLVM (clang, ld.lld and llvm-ar) that can build for ARM64.
The one inside Visual Studio is found by itself. The tests run on Windows only. No console tools are needed, and nothing
of the game ever goes into the patch.
"""
from __future__ import annotations

import argparse
import ctypes
import ipaddress
import json
import os
import re
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KIT = Path(__file__).resolve().parent
SRC, BEARSSL = KIT / "src", KIT / "src" / "bearssl"
sys.path.insert(0, str(KIT / "tools"))
import config  # noqa: E402
import game  # noqa: E402
import link  # noqa: E402
import nso  # noqa: E402
import patch  # noqa: E402
import roots  # noqa: E402

CONSOLE = ["--target=aarch64-none-elf", "-march=armv8-a"]
CFLAGS = ["-O2", "-std=c11", "-fPIC", "-ffreestanding", "-fno-stack-protector", "-fno-plt", "-mno-outline-atomics", "-funwind-tables", "-fvisibility=hidden",
          "-ffixed-x18", "-ffunction-sections", "-fdata-sections", "-nostdlib", "-Wall", "-Wextra", "-Werror"]
# BearSSL without randomness and a clock of its own: https.h gives it the console's. Nothing that only an Intel processor has.
BEARSSL_FLAGS = [*(f"-DBR_{n}=0" for n in ("USE_URANDOM", "USE_WIN32_RAND", "USE_UNIX_TIME", "USE_WIN32_TIME", "RDRAND", "AES_X86NI", "SSE2")),
                 "-O2", "-std=c99", "-ffreestanding", "-fno-stack-protector", "-I", str(SRC / "libc"), "-I", str(BEARSSL / "inc"), "-I", str(BEARSSL / "src")]
INCLUDES = ["-I", str(KIT / "include"), "-I", str(SRC), "-I", str(SRC / "libc"), "-I", str(BEARSSL / "inc")]
LDFLAGS = ["-shared", "-z", "now", "-z", "noexecstack", "--hash-style=sysv", "--eh-frame-hdr", "--gc-sections"]
WINDOWS = ["--target=x86_64-pc-windows-msvc", "-O1", "-std=c11", "-ffreestanding", "-fno-stack-protector", "-mno-stack-arg-probe", "-nostdlib", "-shared", "-fuse-ld=lld",
           "-Wl,/noentry", "-Wall", "-Wextra", "-Werror"]

README = """{name} {version} for the Nintendo Switch.

The Infinity app installs this zip, from Infinity's list or by its link. Don't unpack it onto the card yourself.
It holds one code module for the game's version {versions}, and nothing of the game.
{source}"""


def fail(text: str) -> None:
    sys.exit(f"build: {text}")


def find_llvm() -> Path:
    exe = ".exe" if os.name == "nt" else ""
    places = [Path(p) for p in (os.environ.get("LLVM"),) if p]
    if found := shutil.which("clang"):
        places.append(Path(found).resolve().parent)
    for base in filter(None, (os.environ.get("ProgramFiles"), os.environ.get("ProgramFiles(x86)"))):
        places += [Path(base) / "LLVM" / "bin", *sorted(Path(base).glob("Microsoft Visual Studio/*/*/VC/Tools/Llvm/x64/bin"), reverse=True)]
    for place in places:
        if all((place / f"{tool}{exe}").is_file() for tool in ("clang", "ld.lld", "llvm-ar")):
            return place
    fail("clang, ld.lld and llvm-ar weren't found together in one folder. Install LLVM, or name that folder in the environment as LLVM")


def run(tool: Path, *command: object) -> None:
    r = subprocess.run([str(tool), *map(str, command)], capture_output=True, text=True)
    print(r.stdout + r.stderr, end="")
    if r.returncode:
        fail(f"{tool.stem} failed")


def address(text: str) -> tuple[int, int]:
    host, _, port = text.rpartition(":")
    try:
        ip, number = ipaddress.IPv4Address(host), int(port)
    except ValueError:
        fail(f"{text!r} is not <ip>:<port>")
    if not any(ip in ipaddress.ip_network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")) or not 1 <= number <= 65532:
        fail(f"{text} is not on a home network, or its port is above 65532")
    return int(ip), number


def bearssl(llvm: Path, target: list[str], out: Path) -> Path:
    """BearSSL as a library for one kind of processor. Built once; again when a source or the flags change."""
    out.mkdir(parents=True, exist_ok=True)
    library, stamp, sources = out / "libbearssl.a", out / "flags.txt", sorted(BEARSSL.glob("src/**/*.c"))
    flags = [*target, *BEARSSL_FLAGS]
    newest = max(p.stat().st_mtime for p in BEARSSL.rglob("*.[ch]"))
    if library.is_file() and library.stat().st_mtime > newest and stamp.is_file() and stamp.read_text() == "\n".join(flags):
        return library

    def one(source: Path) -> Path:
        made = out / f"{source.stem}.o"
        r = subprocess.run([str(llvm / "clang"), *flags, "-c", str(source), "-o", str(made)], capture_output=True, text=True)
        if r.returncode:
            fail(f"BearSSL's {source.name}: {r.stderr[:1500]}")
        return made

    with ThreadPoolExecutor(8) as pool:
        objects = list(pool.map(one, sources))
    library.unlink(missing_ok=True)
    listed = out / "objects.txt"
    listed.write_text("\n".join(f'"{p.as_posix()}"' for p in objects))
    run(llvm / "llvm-ar", "rcs", library, f"@{listed}")
    for made in (*objects, listed):
        made.unlink()
    stamp.write_text("\n".join(flags))
    return library


def build_module(llvm: Path, p: config.Patch, out: Path, settings: str) -> bytes:
    """The module for this game, from its settings: the bytes of exefs/subsdk<n>."""
    out.mkdir(parents=True, exist_ok=True)
    (out / "inf_config.h").write_text(settings, encoding="utf-8")
    (out / "inf_roots.h").write_text(roots.as_c(roots.ROOTS.read_bytes()), encoding="ascii")
    # It takes over what the game calls and this kit has. The linker drops the rest, with all that only the rest needs.
    names = sorted(p.calls & game.covered())
    (out / "exports.map").write_text("{\n    global:\n" + "".join(f"        {n};\n" for n in names) + "    local:\n        *;\n};\n", encoding="ascii")
    run(llvm / "clang", *CONSOLE, "-c", SRC / "start.s", "-o", out / "start.o")
    run(llvm / "clang", *CONSOLE, *CFLAGS, "-I", out, *INCLUDES, "-c", SRC / "module.c", "-o", out / "module.o")
    library = bearssl(llvm, [*CONSOLE, "-fPIC", "-fvisibility=hidden", "-mno-outline-atomics", "-ffixed-x18", "-ffunction-sections", "-fdata-sections"], out.parent / "bearssl" / "console")
    run(llvm / "ld.lld", *LDFLAGS, "-T", SRC / "module.ld", "--version-script", out / "exports.map", out / "start.o", out / "module.o", library, "-o", out / "module.elf")
    data = nso.from_elf((out / "module.elf").read_bytes())
    ours = link.Module("the patch", nso.in_memory(data))
    if ours.names()[1] != set(names) or nso.DT_INIT not in ours.tags:
        fail(f"the module offers {sorted(ours.names()[1])}, and should offer {names}")
    (out / f"subsdk{p.slot}").write_bytes(data)
    print(f"build: the module takes over {len(names)} of the system's functions and calls {len(ours.names()[0])}, {len(data)} bytes")
    return data


def check(p: config.Patch, data: bytes, folder: str) -> None:
    """The module against a copy of the game that the patch says it is for."""
    g = game.open_game(folder)
    if f"subsdk{p.slot}" in (m.label for m in g.own):
        fail(f"the game has a subsdk{p.slot} of its own: slot = {g.free_slot()} is free")
    number = game.build_id(g.main.image)[1].hex()
    known = next((b for b in p.builds if b["build_id"] == number), None)
    if not known:
        fail(f"facts.toml doesn't know the game in {folder}, build {number}. `build.py look` adds it")
    if not game.same_facts(known, game.facts(g, known["version"])):
        fail(f"facts.toml says something else of version {known['version']} than the game itself. Let `build.py look` write it again")
    if game.starts_sockets(game.facts(g, known["version"])) and not game.starts_sockets(known):
        print("check: facts.toml doesn't say yet how the game starts its sockets. `build.py look` adds that. Without it, a game that wants its token before then ends with an error")
    if g.title and g.title != p.game_id:
        fail(f"that game is {g.title}, and patch.toml says {p.game_id}")
    ours = link.Module("the patch", nso.in_memory(data))
    if found := link.problems(g.own, g.sdk, ours, g.order(ours, p.slot), set(game.PLACES), game.covered()):
        fail("on the console this would go wrong:\n  " + "\n  ".join(found))
    print(f"check: version {known['version']} of the game will use the patch as planned, as far as that can be told without a console")


# ---- Tests ----

# SERVER_*: the official server in the tests' own directory. The module itself knows none of these four.
TEST = {"SERVER_IP": "0xCB007114u", "SERVER_PORT": 44300, "SERVER_NAME": '"official.test.invalid"', "SERVER_ADDRESS": '"https://official.test.invalid:44300"', "LOG_IP": "0xC0A80115u",
        "LOG_PORT": 7777, "IDENTITY_NAME": '"id.test.invalid"', "IDENTITY_PORT": 443, "IDENTITY_IP": 1, "DIRECTORY_NAME": '"list.test.invalid"', "DIRECTORY_PORT": 443, "DIRECTORY_IP": 2,
        "AUTHORITY": '"-----BEGIN CERTIFICATE-----\\nAAAA\\n-----END CERTIFICATE-----\\n"'}


def test_module(llvm: Path, p: config.Patch, out: Path, home: tuple[int, int] | None = None) -> bool:
    """tests/module_test.c: the module with this game's settings, on this computer, in a made-up console. `home`: as made with --home."""
    out.mkdir(parents=True, exist_ok=True)
    values = TEST | {"CERTIFICATE_NAME": json.dumps(p.certificate_name), "TEST_IMAGE": max(b["build_id_at"] for b in p.builds) + 64}
    (out / "inf_config.h").write_text(config.defines(p, values, home), encoding="utf-8")
    own = p.folder / "game_test.h"
    dll = out / "module_test.dll"
    run(llvm / "clang", *WINDOWS, *([f'-DGAME_TEST="{own.as_posix()}"'] if own.is_file() else []), "-I", out, *INCLUDES, KIT / "tests" / "module_test.c", "-o", dll)
    failed = ctypes.c_int()
    library = ctypes.CDLL(str(dll))
    library.run_tests.restype = ctypes.c_char_p
    text = library.run_tests(ctypes.byref(failed)).decode()
    ctypes.windll.kernel32.FreeLibrary(ctypes.c_void_p(library._handle))
    print(f"test: {p.name}: {text}" + (f"{failed.value} check(s) failed" if failed.value else "all checks passed"))
    return not failed.value


def test(folder: str | None, out: Path) -> bool:
    if os.name != "nt":
        print("test: left out. They run on Windows only")
        return True
    llvm = find_llvm()
    if folder:
        p = config.read(folder)
        return test_module(llvm, p, out / p.app)
    import kit_test
    good = kit_test.run(llvm, out / "kit")
    for own in (KIT / "example", *sorted((KIT / "tests" / "games").iterdir())):
        good &= test_module(llvm, config.read(own), out / "kit" / own.name)
    good &= test_module(llvm, config.read(KIT / "example"), out / "kit" / "home", address("192.168.1.20:7000"))
    return good


# ---- The commands ----

def look(a: argparse.Namespace) -> None:
    g = game.open_game(a.exefs)
    build = game.facts(g, a.game_version or "")
    print(game.report(g, build))
    if not a.folder:
        return
    if not a.game_version or len(a.game_version) > 16:
        fail("--game-version is missing: the game's version as the console shows it, up to 16 characters")
    folder, facts, mine = Path(a.folder), Path(a.folder) / "facts.toml", Path(a.folder) / "patch.toml"
    folder.mkdir(parents=True, exist_ok=True)
    others = [b for b in (game.read_facts(facts) if facts.is_file() else []) if b["build_id"] != build["build_id"]]
    game.write_facts(facts, [*others, build])
    print(f"\nlook: {facts} knows {', '.join(b['version'] for b in (*others, build))}")
    if not mine.is_file():
        text = (KIT / "example" / "patch.toml").read_text(encoding="utf-8")
        text = re.sub(r'(?m)^game_id = "[^"]*"', f'game_id = "{g.title or "0" * 16}"', text)
        mine.write_text(re.sub(r"(?m)^slot = \d", f"slot = {4 if g.free_slot() is None else g.free_slot()}", text), encoding="utf-8", newline="\n")
        print(f"look: {mine} is the example's. Fill it in")


def make(a: argparse.Namespace) -> None:
    p = config.read(a.folder, a.version, a.authority)
    out = Path(a.out).resolve() if a.out else p.out or KIT.parent / "target" / "switch"
    if missing := game.uncovered(p.calls):
        fail("the game goes online through functions that this kit doesn't have yet, so it could reach somebody else than your server:\n  " + "\n  ".join(missing))
    if a.home and p.sign_in == "seat":
        fail('--home is not for sign_in = "seat": the seat server says where the game goes')
    if os.name == "nt" and not a.no_tests and not test(a.folder, out):
        fail("the tests failed")
    settings = config.defines(p, home=address(a.home) if a.home else None, log=address(a.log) if a.log else (0, 0))
    data = build_module(find_llvm(), p, out / p.app, settings)
    if a.game:
        check(p, data, a.game)
    manifest = {"infinity_patch": 1, "name": p.name, "version": p.version, "game_id": p.game_id, "game_versions": p.versions, "login": True, "servers": p.app}
    own = p.licence.read_text(encoding="utf-8").rstrip() + f"\n\n\n{'=' * 78}\n" if p.licence else ""
    licences = f"{own}The patch contains the Infinity SDK, under this licence:\n\n{(KIT.parent / 'LICENSE').read_text(encoding='utf-8').rstrip()}\n\n\n{'=' * 78}\n" \
               f"and BearSSL (https://www.bearssl.org), under this one:\n\n{(BEARSSL / 'LICENSE.txt').read_text(encoding='utf-8')}"
    readme = README.format(name=p.name, version=p.version, versions=" or ".join(p.versions), source=f"\nSource code: {p.source}\n" if p.source else "")
    files = {"patch.json": json.dumps(manifest, indent=1, ensure_ascii=False).encode() + b"\n", f"exefs/subsdk{p.slot}": data, "LICENSE.txt": licences.encode(), "README.txt": readme.encode()}
    path = out / p.app / "nx-patch.zip"
    patch.pack(path, files, patch.load_key(Path(a.key)) if a.key else None)
    patch.show(path)
    print(f"build: {path}" + ("" if a.key else ", not signed yet") + (". FOR TESTS ONLY: it was made with --home or --log" if a.home or a.log else ""))
    if not a.game:
        print("build: it wasn't checked against the game. --game <exefs folder> does that")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=argparse.SUPPRESS)
    sub = ap.add_subparsers(dest="what", required=True, metavar="")
    c = sub.add_parser("look")
    c.add_argument("exefs")
    c.add_argument("folder", nargs="?")
    c.add_argument("--game-version")
    c = sub.add_parser("make")
    c.add_argument("folder")
    for name in ("game", "key", "authority", "version", "log", "home", "out"):
        c.add_argument(f"--{name}")
    c.add_argument("--no-tests", action="store_true")
    c = sub.add_parser("test")
    c.add_argument("folder", nargs="?")
    c.add_argument("--out")
    sub.add_parser("key").add_argument("file")
    c = sub.add_parser("sign")
    c.add_argument("zip")
    c.add_argument("--key", required=True)
    sub.add_parser("show").add_argument("zip")
    a = ap.parse_args()
    try:
        if a.what == "look":
            look(a)
        elif a.what == "make":
            make(a)
        elif a.what == "test":
            sys.path.insert(0, str(KIT / "tests"))
            return 0 if test(a.folder, Path(a.out).resolve() if a.out else KIT.parent / "target" / "switch") else 1
        elif a.what == "key":
            if Path(a.file).exists():
                fail(f"{a.file} is there already")
            print(f"key: players see it as {patch.fingerprint(patch.public(patch.new_key(Path(a.file))))}")
        elif a.what == "sign":
            patch.sign(Path(a.zip), patch.load_key(Path(a.key)))
        else:
            patch.show(Path(a.zip))
    except (config.Wrong, game.Unusable, nso.BadModule) as e:
        fail(str(e))
    return 0


if __name__ == "__main__":
    sys.exit(main())
