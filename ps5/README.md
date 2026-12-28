# Infinity SDK for the PS5

For homebrew titles on the PS5: a port or a recompiled game that you build yourself with the
[PS5 payload SDK](https://github.com/ps5-payload-dev/sdk). Your title gets the same library that a PC game has, with
[`infinity.h`](../include/infinity.h) in front of it: accounts, friends, rooms, the list of servers and leaderboards.

> **Early days.** The library builds, and links into a real title. It has not run on a console yet. What this kit does
> about the console's own ways comes from titles that do run there, and is tested on a PC, with a console that is made up.

It is not a kit like [the Switch's](../switch/README.md). There, a patch goes in front of a game that already plays online, so
the kit speaks for the system. Here the title is yours, and it calls the library as it would on a PC.

## Build it

On Linux, or on Windows under WSL:

```sh
rustup component add rust-src
python3 ps5/build.py make --sdk <ps5-payload-sdk> --target-dir <your title's build folder>/infinity
```

It prints where `libinfinity.a` is. `--cc` names your own compiler wrapper, if you have one. The first build takes about a
minute, for Rust's standard library is built with it: Rust has none ready for the PS5.

## Link it

Give the linker `libinfinity.a`, and with it, from the payload SDK: `libunwind.a`, and the stubs of `libkernel`,
`libSceLibcInternal` and `libSceNet`. Your link needs `--eh-frame-hdr`, and the unwinder must find the table: the library
catches its own errors that way, and without it one of them ends the title.

A console title loads no libraries, so define `INFINITY_LINKED` where you use [`infinity_load.h`](../include/infinity_load.h).
A mod that loads the library on a PC then compiles unchanged. Or include `infinity.h` and call it.

## Use it

As on a PC, and with the same App ID: an app is the game, on whatever it runs. What is different:

- **`data_folder` holds the player's account too**, as `accounts.dat`. No folder on the console is shared between titles, so
  players sign in to each one. Give it a folder that an update of your title leaves alone, and never put that file in a log or a
  bug report. `INFINITY_ACCOUNTS_DIR`, set before `infinity_open`, names another folder.
- **Signing in.** Show the address, the code and the QR code: a phone is the easiest way. The [account page](../parts/README.md)
  does all of it: with `phone = 1` it shows a large QR code and waits, and never opens the console's browser. Compile
  `src/os_ps5.c` with it, and link `libSceSystemService`. The player's list of devices says
  "PlayStation 5".
- **The clock must be right**, give or take a little: certificates and passes have dates. A console that is kept away from Sony's
  servers doesn't set it by itself.
- **IPv4 only**, as the console's name resolver.
- **The updater and the bug report** of [`parts/`](../parts/README.md) are a computer's.

## What the kit does

`x86_64-sie-ps5.json` tells Rust what a title is: FreeBSD, one static program, no thread-local storage of its own.
[`src/console.c`](src/console.c) answers what the console refuses or does in another way, and `build.py` leads the library's calls
there by renaming them inside `libinfinity.a`. So nothing in your title is replaced, and what your title's link does with the same
names, as `ps5platform`'s does, doesn't reach the library.

| The library asks for | It gets |
| --- | --- |
| Random numbers | The kernel's generator, else `/dev/urandom`, else the processor's. Never anything weaker: then there are none, and it stays offline |
| `getaddrinfo` | The console's resolver, `libSceNet` |
| Rust's locks, `clock_nanosleep` | A wait for some time, not until some time |
| `socket`, `setsockopt`, `fcntl` | The same, without the flags that a console refuses |
| `rename` | Replaces the file on exFAT too, and keeps the old one if the new one can't take its place |
| `stat` and its like | FreeBSD 12's form, made from the console's, which is FreeBSD 11's |

`build.py make` fails when the library asks for something that no module of the console has. A new version of Rust, or of the
library, can bring that: `src/console.c` is where the answer goes.

`python3 ps5/build.py test` tests `console.c` on Linux. It needs no console and no payload SDK.
