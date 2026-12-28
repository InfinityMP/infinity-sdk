#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""The Infinity library for a PS5 title: libinfinity.a, to be linked into it.

  build.py make [--sdk <ps5-payload-sdk>] [--cc <compiler>] [--target-dir <folder>]
      Builds it and prints where it is: <target-dir>/x86_64-sie-ps5/ps5/libinfinity.a. --target-dir is Cargo's, the SDK's own
      target/ unless you say otherwise: a title that builds the library as part of itself names a folder of its own build.
      --cc is a compiler that makes the PS5's objects (the payload SDK's prospero-clang, or your wrapper around it).

  build.py test [--cc <compiler>]
      The tests of src/console.c, on this Linux computer. Needs no PS5 and no payload SDK.

Runs on Linux, or on Windows under WSL. Needs Rust {rust} or newer with its source (rustup component add rust-src), and for
make the PS5 payload SDK: --sdk, else $PS5_PAYLOAD_SDK.
"""
from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

KIT = Path(__file__).resolve().parent
ROOT = KIT.parent
TARGET = "x86_64-sie-ps5"
RUST = (1, 99)
__doc__ = __doc__.replace("{rust}", ".".join(map(str, RUST)))

# The library's calls that go to src/console.c, which says why for each
REDIRECT = ["getrandom", "arc4random_buf", "getaddrinfo", "freeaddrinfo", "gai_strerror", "_umtx_op", "clock_nanosleep",
            "pthread_setname_np", "socket", "setsockopt", "fcntl", "ioctl", "rename", "stat", "lstat", "fstat", "getcwd",
            "realpath"]
SHIM = {name: "infinity_ps5_" + name.lstrip("_") for name in REDIRECT}
# FreeBSD 12 changed these, and the console has the older ones. console.c has its own answer for the three stats; the library
# uses none of the rest today
OLDER = {"readdir", "readdir_r", "fdopendir", "opendir", "getdirentries", "fstatat", "statfs", "fstatfs", "getfsstat", "mknod", "mknodat", "kevent"}


def fail(text: str) -> None:
    sys.exit(f"build: {text}")


def run(cmd: list, **kw) -> str:
    r = subprocess.run([str(c) for c in cmd], stdout=subprocess.PIPE, text=True, **kw)
    if r.returncode:
        fail(f"{Path(str(cmd[0])).name} failed")
    return r.stdout


def symbols(nm: Path, archive: Path) -> tuple[set[str], set[str]]:
    """What the archive defines, and what it wants of others."""
    has, wants = set(), set()
    for line in run([nm, archive], stderr=subprocess.DEVNULL).splitlines():
        part = line.split()
        if len(part) == 3:
            has.add(part[2])
        elif len(part) == 2 and part[0] in "Uwv":
            wants.add(part[1])
    return has, wants - has


def make(sdk: Path, cc: str, target_dir: Path) -> Path:
    tool = {name: sdk / "bin" / f"llvm-{name}" for name in ("ar", "nm", "objcopy")}
    for f in tool.values():
        if not f.exists():
            fail(f"there is no {f}: is {sdk} the PS5 payload SDK?")
    version = re.search(r"(\d+)\.(\d+)", run(["rustc", "--version"]))
    if not version or tuple(map(int, version.groups())) < RUST:
        fail(f"Rust {RUST[0]}.{RUST[1]} or newer is needed")
    if not Path(run(["rustc", "--print", "sysroot"]).strip(), "lib/rustlib/src/rust/library/Cargo.lock").exists():
        fail("Rust's own source is needed: rustup component add rust-src")

    under = TARGET.replace("-", "_")
    env = {**os.environ,
           # Rust's standard library is built with the rest: stable Rust does that only when told so
           "RUSTC_BOOTSTRAP": "1",
           "PS5_PAYLOAD_SDK": str(sdk),
           f"CC_{under}": cc, f"AR_{under}": str(tool["ar"]), f"CFLAGS_{under}": "-march=znver2 -fPIC"}
    env.pop("RUSTFLAGS", None), env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    # Without std's backtraces: they ask for dl_iterate_phdr, which a title doesn't have
    run(["cargo", "rustc", "--locked", "-Z", "build-std=std,panic_unwind", "-Z", "build-std-features=", "-Z", "json-target-spec",
         "--target", KIT / f"{TARGET}.json", "--target-dir", target_dir, "--release", "-p", "infinity", "--lib",
         "--crate-type", "staticlib"], cwd=ROOT, env=env)

    built, out = target_dir / TARGET / "release" / "libinfinity.a", target_dir / TARGET / "ps5"
    out.mkdir(parents=True, exist_ok=True)
    lib, shim, names = out / "libinfinity.a", out / "console.o", out / "names.txt"
    _, wants = symbols(tool["nm"], built)
    if older := sorted(wants & OLDER):
        fail(f"the library uses {', '.join(older)} now, in FreeBSD 12's form: src/console.c needs an answer for it")
    names.write_text("".join(f"{name} {SHIM[name]}\n" for name in sorted(wants & set(SHIM))))
    lib.unlink(missing_ok=True)
    run([tool["objcopy"], f"--redefine-syms={names}", built, lib])
    run([cc, "-std=gnu11", "-O2", "-fPIC", "-march=znver2", "-Wall", "-Wextra", "-Werror", "-fvisibility=hidden",
         "-ffunction-sections", "-c", KIT / "src" / "console.c", "-o", shim], env=env)
    run([tool["ar"], "rcs", lib, shim])
    check(sdk, tool["nm"], lib)
    return lib


def check(sdk: Path, nm: Path, lib: Path) -> None:
    """Every function of the headers is there, and all that the library wants, a title can have."""
    has, wants = symbols(nm, lib)
    header = "".join((ROOT / "include" / h).read_text(encoding="utf-8") for h in ("infinity.h", "infinity_server.h"))
    if gone := sorted(set(re.findall(r"INFINITY_API [^;(]*?\b(infinity_\w+)\(", header)) - has):
        fail(f"not in the library: {', '.join(gone)}")
    if wrong := sorted(wants & set(REDIRECT)):
        # console.c itself calls some of them, on purpose
        own = {"fcntl", "ioctl", "rename", "setsockopt", "socket", "_umtx_op", "stat", "fstat"}
        if wrong := sorted(set(wrong) - own):
            fail(f"still asked of the title: {', '.join(wrong)}")
    exported = set()
    for so in (sdk / "target" / "lib").glob("*.so"):
        # Their modules give a title nothing
        if so.name not in ("libkernel_sys.so", "libScePosixForWebKit.so"):
            exported |= {line.split()[-1] for line in run([nm, "-D", "--defined-only", so], stderr=subprocess.DEVNULL).splitlines() if line}
    left = sorted(s for s in wants - exported if not s.startswith("_Unwind_"))
    if left:
        fail(f"no module of the console has {', '.join(left)}")


def test(cc: str) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        exe = Path(tmp) / "console_test"
        run([cc, "-std=gnu11", "-O1", "-g", "-Wall", "-Wextra", "-Werror", "-D_GNU_SOURCE", "-DINFINITY_PS5_TEST=1", "-o", exe,
             KIT / "tests" / "console_test.c", "-lpthread"])
        print(run([exe, tmp], timeout=60), end="")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("what", choices=["make", "test"])
    ap.add_argument("--sdk", type=Path, default=os.environ.get("PS5_PAYLOAD_SDK"))
    ap.add_argument("--cc")
    ap.add_argument("--target-dir", type=Path, default=ROOT / "target")
    a = ap.parse_args()
    if a.what == "test":
        return test(a.cc or shutil.which("clang") or "cc")
    if not a.sdk:
        ap.error("make needs the PS5 payload SDK: --sdk, or $PS5_PAYLOAD_SDK")
    sdk = Path(a.sdk).resolve()
    print(make(sdk, a.cc or str(sdk / "bin" / "prospero-clang"), a.target_dir.resolve()))


if __name__ == "__main__":
    main()
