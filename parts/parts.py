#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""The SDK's optional parts: what a mod compiles of them, the updater program, and their tests.

    parts.py updater --id examplemp --name ExampleMP --repo example/examplemp --env EXAMPLEMP [--release-key kid:key]
                     --target windows|linux --out FOLDER
        Builds the updater that ships in the mod's folder, with those names in it.

    parts.py test
        Builds and runs the tests, for this computer. They reach nobody: a made-up release on 127.0.0.1, files in a
        temporary folder.

As a module, for a mod's own build script: PARTS and SYSTEM are the sources and what they link, defines() makes the compiler's
flags of the mod's names, and updater_command() is the command for the updater.

Needs Zig 0.15 (--zig PATH, else $ZIG, else zig on PATH). The parts themselves are C11
with GNU attributes: any gcc or clang builds them into a mod.
"""
import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
TESTS = HERE / "tests"
BUILD = HERE.parent / "target" / "parts"
WARN = ["-Wall", "-Wextra", "-Werror", "-std=c11", "-I", str(HERE.parent / "include")]

# What each part is made of, beside the system layer
PARTS = {
    "update": ["src/update.c", "src/json.c", "updater/upd_semver.c"],   # and the names of defines()
    "report": ["src/report.c", "src/zip_write.c"],
    "page": ["src/page.c", "src/qrcodegen.c"],
}
SYSTEM = {   # for every part, once; http only for update
    "windows": {"sources": ["src/os_win.c"], "http": ["src/http_win.c"], "link": ["-lwinhttp"]},
    "linux": {"sources": ["src/os_posix.c"], "http": ["src/http_posix.c"], "link": ["-lpthread", "-ldl"]},
    "ps5": {"sources": ["src/os_ps5.c"], "http": [], "link": ["-lSceSystemService"]},   # for "page" alone
}
UPDATER = ["updater/updater.c", "updater/upd_crypto.c", "updater/upd_zip.c", "updater/upd_semver.c"]
UPDATER_LINK = ["-lwinhttp", "-lshell32", "-luser32", "-lgdi32", "-lntdll"]
UPDATER_TARGETS = {"windows": ("x86_64-windows-gnu", ".exe", ["-Wl,--subsystem,windows", *UPDATER_LINK]), "linux": ("x86_64-linux-musl", "", ["-static"])}
WINDOWS = sys.platform == "win32"
SYSTEM_HERE = SYSTEM["windows" if WINDOWS else "linux"]
EXE = ".exe" if WINDOWS else ""


def zig_path(given=None):
    z = given or os.environ.get("ZIG") or shutil.which("zig") or "zig"
    if not pathlib.Path(z).exists() and not shutil.which(z):
        sys.exit(f"there is no zig at {z}: --zig says where")
    return z


def defines(id=None, name=None, repo=None, env=None, release_key=None):
    """The -D flags of a mod's names (include/infinity_product.h); None keeps the header's."""
    out = []
    for macro, value in {"ID": id, "NAME": name, "REPO": repo, "ENV": env, "RELEASE_KEY": release_key}.items():
        if value is not None:
            if '"' in value or "\\" in value or "%" in value:
                sys.exit(f"{value!r} cannot be a name here")
            out.append(f'-DINFINITY_PRODUCT_{macro}="{value}"')
    return out


def updater_command(zig, out, triple, link, names, test_key=None, testing=False):
    """names: defines()'. test_key: a second key that a test build takes; testing: a build without a key that can hide its
    window all the same."""
    return [zig, "cc", *(["-target", triple] if triple else []), "-O2", "-s", "-Wall", "-Wextra", "-Werror", *names,
            *([f'-DUPDATER_TEST_KEY="{test_key}"'] if test_key else []), *(["-DUPDATER_TESTING=1"] if testing else []),
            "-o", str(out), *[str(HERE / s) for s in UPDATER], *link]


def run(cmd, **kw):
    print("+", " ".join(str(c) for c in cmd), flush=True)
    return subprocess.run([str(c) for c in cmd], **kw).returncode


# ---- the texts of the page: texts/<language>.json
def check_texts():
    """Every language has every key of the code and no other, with the same % parts, and en.json is what the code says."""
    code, problems = {}, []
    source = (HERE / "src" / "page.c").read_text(encoding="utf-8")
    for key, english in re.findall(r'tr\(ui,\s*"([^"]+)",\s*"((?:[^"\\]|\\.)*)"\)', source):
        code[key] = english.replace('\\"', '"')
    files = sorted((HERE / "texts").glob("*.json"))
    for f in files:
        table = json.loads(f.read_text(encoding="utf-8"))
        if set(table) != set(code):
            problems.append(f"{f.name}: {sorted(set(table) ^ set(code))} on one side only")
        for key, text in table.items():
            if not text or re.findall(r"%.", text) != re.findall(r"%.", code.get(key, text)):
                problems.append(f"{f.name}: {key} is empty, or has other % parts")
        if f.stem == "en" and table != code:
            problems.append("en.json is not what the code says")
    print(f"texts: {len(files)} languages, {len(code)} texts, {len(problems)} wrong", *problems, sep="\n  ", flush=True)
    return len(problems)


def c_test(zig, name, sources, names=(), args=(), env=None):
    exe = BUILD / (name + EXE)
    linux = [] if WINDOWS else ["-D_GNU_SOURCE="]
    if run([zig, "cc", "-O1", "-g", *WARN, *linux, *names, "-o", exe, TESTS / f"{name}.c", *[HERE / s for s in sources], *SYSTEM_HERE["link"]]):
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        return run([exe, *(a.replace("TMP", tmp) for a in args)], env={**os.environ, "INFINITY_NO_BROWSER": "1", "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1", **(env or {})}, timeout=180) != 0


def test_updates(zig):
    sys.path.insert(0, str(TESTS))
    import fake_release
    with tempfile.TemporaryDirectory() as tmp:
        for tag, notes in (("v1.1.0", "What is new in 1.1.0\r\n\r\n---\r\nWhat was new in 1.0.0\n"), ("v0.9.0", "old"), ("alpha-v1.2.0-rc.1", "to try out"), ("nightly", "?")):
            (pathlib.Path(tmp) / tag).mkdir()
            (pathlib.Path(tmp) / tag / "notes.md").write_bytes(notes.encode())
        server = fake_release.serve(tmp, "example/example")
        api = f"http://127.0.0.1:{server.server_address[1]}"
        failed = c_test(zig, "test_updates", PARTS["update"] + SYSTEM_HERE["sources"] + SYSTEM_HERE["http"], args=["TMP"],
                        env={"EXAMPLE_UPDATE_API": api, "OTHER_API": api + "/nowhere"})
        server.shutdown()
    return failed


def test_updater(zig):
    """An update from end to end (tests/test_updater.py): the updater as a test build and as it ships, the game with the mod's
    side of it, and both for a mod without a release key."""
    sys.path.insert(0, str(TESTS))
    import test_updater as tu
    link = UPDATER_LINK if WINDOWS else []
    names = {"id": tu.ID, "name": tu.NAME, "repo": tu.REPO, "env": tu.ENV}
    signed, unsigned = defines(**names, release_key=tu.key_entry("release")), defines(**names)
    exe = {n: BUILD / (n + EXE) for n in ("updater", "shipped", "game", "unsigned-updater", "unsigned-game")}

    def game(out, product):
        return [zig, "cc", "-O1", "-g", *WARN, *([] if WINDOWS else ["-D_GNU_SOURCE="]), *product, "-o", out, TESTS / "update_game.c",
                *[HERE / s for s in PARTS["update"] + SYSTEM_HERE["sources"] + SYSTEM_HERE["http"]], *SYSTEM_HERE["link"]]
    for cmd in (updater_command(zig, exe["updater"], None, link, signed, test_key=tu.key_entry("test")), updater_command(zig, exe["shipped"], None, link, signed),
                game(exe["game"], signed), updater_command(zig, exe["unsigned-updater"], None, link, unsigned, testing=True), game(exe["unsigned-game"], unsigned)):
        if run(cmd):
            return 1
    with tempfile.TemporaryDirectory() as tmp:
        cmd = [sys.executable, "-I", TESTS / "test_updater.py", "--work", tmp, *(x for n, p in exe.items() for x in (f"--{n}", p))]
        if not WINDOWS:
            cmd += ["--sh", HERE / "updater" / "updater.sh"]
        return run(cmd, env={**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1", "TEMP": tmp, "TMP": tmp, "TMPDIR": tmp}) != 0


def test(zig):
    BUILD.mkdir(parents=True, exist_ok=True)
    system = SYSTEM_HERE["sources"]
    results = {
        "texts": check_texts(),
        "page": c_test(zig, "test_page", PARTS["page"] + system),
        "report": c_test(zig, "test_report", PARTS["report"] + ["updater/upd_zip.c"] + system, args=["TMP"]),
        "zip": c_test(zig, "test_zip", ["src/zip_write.c", "updater/upd_zip.c"] + system, args=["TMP"]),
        "versions": c_test(zig, "test_versions", ["updater/upd_semver.c"]),
        "updates": test_updates(zig),
        "updater": test_updater(zig),
    }
    print("parts:", ", ".join(f"{n} {'FAILED' if bad else 'ok'}" for n, bad in results.items()), flush=True)
    return any(results.values())


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=["updater", "test"])
    ap.add_argument("--zig")
    for name in ("id", "name", "repo", "env", "release-key", "out"):
        ap.add_argument(f"--{name}")
    ap.add_argument("--target", choices=list(UPDATER_TARGETS))
    a = ap.parse_args()
    zig = zig_path(a.zig)
    if a.what == "test":
        sys.exit(test(zig))
    if not all((a.id, a.name, a.repo, a.env, a.target, a.out)):
        ap.error("updater needs --id, --name, --repo, --env, --target and --out")
    triple, ext, link = UPDATER_TARGETS[a.target]
    out = pathlib.Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    if run(updater_command(zig, out / f"{a.id}-updater{ext}", triple, link, defines(a.id, a.name, a.repo, a.env, a.release_key))):
        sys.exit(1)
    if a.target == "linux":
        (out / f"{a.id}-updater.sh").write_bytes((HERE / "updater" / "updater.sh").read_bytes().replace(b"\r\n", b"\n"))


if __name__ == "__main__":
    main()
