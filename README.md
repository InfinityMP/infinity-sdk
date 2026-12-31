# Infinity SDK

Online play for games that don't have it: accounts, friends, invitations, rooms that work through any router, a list of
servers, and leaderboards. It knows nothing about any game, so it fits all of them.

> **Early days.** Everything below is written and tested, but no released game uses it yet, and the interfaces can still
> change.

It runs on Windows and Linux, the Steam Deck included. For Switch games there is [a kit of its own](switch/README.md), which makes
a patch from your settings: players sign in, and the game goes to your server. For PS5 homebrew titles, [the library is linked
into them](ps5/README.md); that hasn't run on a console yet.

## Pick your way in

| You have | Use | You write |
| --- | --- | --- |
| A game that can load a plugin, and you'd rather not tie it to any network | [`netplay.h`](include/netplay.h) | A few calls around your sockets ([a small game](examples/game.c), and [what it adds](examples/game_netplay.c)). [One Infinity plugin](crates/infinity-netplay) serves every such game |
| Your own game or mod | [`infinity.h`](include/infinity.h) | The screens you want. A whole online program is [one short file](examples/room.c). A mod loads the library while the game runs, with [`infinity_load.h`](include/infinity_load.h) |
| A game with its own server | [`infinity_server.h`](include/infinity_server.h), or [plain HTTPS](docs/protocol.md) from any language | One check when a player connects ([a whole server](examples/server.c), and [its game](examples/client.c)) |
| A PS5 title that you build yourself | [`infinity.h`](include/infinity.h), with [the library for the PS5](ps5/README.md) | The same as on a PC |
| A Switch game, and a server that speaks its protocol | [The Switch kit](switch/README.md) | A few settings, and for some games one short file |

`netplay.h` never mentions Infinity. A game that adopts it can work with any network, and with no plugin it plays as it
always did.

## What you get

- **Accounts.** Players sign in with the Infinity Launcher, once for every game, or from your game: a page opens in their
  browser, names your game, and asks whether it may play as them. Your game never sees a password, and gets a key that
  plays your game and does nothing else.
- **Friends and invitations**, across all games on the network. Friends can read what a player does in the game, and be
  called to help, in the words of the game's own release.
- **The player's Discord** shows what they do in the game, with its name and picture. That goes straight to the Discord on
  their computer.
- **Rooms.** One player hosts and the others join, from the list, by a code or by invitation. Players connect directly
  when their routers allow it, else through a relay. Every packet is encrypted, and every name is proven.
- **Servers.** Yours appears in the list, and a pass tells it who each player is, even while Infinity is down.
- **Leaderboards**, for ever, by the month or by the week, among everybody or among friends. Your server reports the
  scores, or the players of a room do, and then a score counts only when most of the others agree. Each game keeps its own,
  on its server or on a small service you run, and launchers and web pages show them: [records.md](docs/records.md).

Players come in with their Infinity account. A server that wants name-and-PIN accounts of its own can turn them on, for
players who have none. They are off unless you ask for them, in the server and in the game, and they are for that one
server: no friends, rooms or leaderboards. The server never sees the PIN.

## Your app

The code here is MIT: use it in any project, with any network. **Infinity's own network takes only games that are free and
open source**, and playing online there never costs anything.

On that network each game is an app, which its developer makes on Infinity's site and which carries a name, a description
and a picture for players. You get two things with it, an App ID and a secret:

| What | Where it goes | Secret? |
| --- | --- | --- |
| `app_<id>_...` | In the game, mod or launcher: `app_key` in `infinity.h`, or one of `keys` in `netplay.h` | No |
| `secret_<id>_...` | On your own servers, the same on all of them: `secret_key` in `infinity_server.h`. It makes them official, wherever they run | Yes. The site shows it once and keeps only its public half |

A new app is in test: you and the players you send a link to can use it. It opens to everybody once Infinity has looked at
it. When a player, a game or a server is turned away, the SDK says why, in words you can show.

All of this can be done from a script, your build or an AI agent too, with an API key and the command `infinity-apps`:
[apps-api.md](docs/apps-api.md).

> The site's pages for this aren't open yet. Until then, develop with `infinity-dev`, which needs no app.

## Optional parts

[`parts/`](parts/README.md) has what many mods write again and again: an account page that you draw in your game's own look, an
updater that installs your releases from GitHub, and a bug report that leaves the player's secrets out.

## What stays yours

The game itself: its rules, its protocol, matchmaking and saves. The SDK carries your packets and doesn't look inside.

## Try it with nobody else

`infinity-dev` is a whole Infinity on your own computer, with four made-up players. You need [Rust](https://rustup.rs) and a
C compiler.

```sh
cargo build -p infinity -p infinity-dev
cc -Iinclude examples/room.c -Ltarget/debug -linfinity -o room

infinity-dev network examplegame           # in one window
infinity-dev play Ann ./room host          # in another: it shows a code
infinity-dev play Bob ./room join <code>   # and in a third
```

A game with its own server, and two players on it:

```sh
cc -Iinclude examples/server.c -Ltarget/debug -linfinity -o server    # on Windows, with ws2_32.lib
cc -Iinclude examples/client.c -Ltarget/debug -linfinity -o client

infinity-dev servers examplegame           # instead of `network`: a game lists servers, or its players' rooms
infinity-dev play Ann ./server 7000        # an account does nothing for a server: this only tells it where the network is
infinity-dev play Ann ./client http://127.0.0.1:7000
infinity-dev play Bob ./client http://127.0.0.1:7000
```

Type `ban Bob` in the network's window, and the server puts Bob out. `friends Ann Bob` makes them friends, and as the
player `new` you try your game's sign-in: a page stands in for Discord. To try a server before its game can sign in,
`infinity-dev pass Ann <the server's address>` prints a pass to send it.

With accounts of the server's own, `./server 7000 own`, and a player who has none on the network:

```sh
infinity-dev play new ./client http://127.0.0.1:7000 Dora 123456 new
```

And a game that only knows `netplay.h`, with the plugin and without it:

```sh
cargo build -p infinity-netplay
cc -Iinclude examples/game.c examples/game_netplay.c -o game       # on Windows, with ws2_32.lib

infinity-dev play Ann ./game host target/debug/libinfinity_netplay.so    # on Windows, infinity_netplay.dll
infinity-dev play Bob ./game join target/debug/libinfinity_netplay.so
./game host                                                               # on the local network, as it always could
```

That network has three leaderboards: `wins`, which a room's players report, `ranked`, which any server reports, and `best`,
for playing alone. To try your own, write them into an `infinity-boards.toml` where you start it:

```toml
game = "examplegame"

[[board]]
id = "kills"
title = "Kills"
columns = [{ title = "Kills" }, { title = "Deaths" }]  # what the numbers are; unit = "ms" for a time
word = "players"             # who reports: "players", "server" or "player"
better = "more"              # or "less", for times
keep = "sum"                 # of a player: the "best", the "sum" or the "last"
periods = ["ever", "month"]  # and "week". Asked for as "kills" and "kills:month"
most = 500                   # the most one result may give
```

A launcher sets two variables for the games it starts: `NETPLAY_PROVIDER` names the plugin, and `INFINITY_PLAY`, when the
player chose one there, the room's code or the server's address to go straight to.

`cargo test --workspace` checks the library, has real players, servers and games meet on that network, and compiles
and runs these examples.

## Licence

[MIT](LICENSE): use the SDK in any project, open or closed. Infinity's own network has [rules of its own](#your-app) for the
games on it. The ready-made records server, `infinity-scores`, is
[AGPL-3.0](crates/infinity-scores/LICENSE), and so is [`infinity-dev`](crates/infinity-dev/LICENSE), which contains the
network's own servers. No part of either goes into a game.

**Your game is under the GPL, version 2 only?** The library brings its own HTTPS, and with it
[`ring`](https://github.com/briansmith/ring), which is under the Apache-2.0 alone: those two licences don't go together. Build
the library without it. By itself, not together with `infinity-dev`:

```sh
# Windows: Windows does the HTTPS
cargo build --release -p infinity --no-default-features --features system-tls      # or -p infinity-netplay
# Linux: graviola does what ring did
cargo build --release -p infinity --no-default-features --features graviola-tls    # or -p infinity-netplay
```

It is the same library with the same calls, and it trusts the certificates that the player's system trusts (on Linux, those that
`SSL_CERT_FILE` and `SSL_CERT_DIR` name come first). If something else in your build brings `ring` back, it doesn't compile. What
to know before you choose it:

- **Windows:** tried on Windows 11 so far, not on Windows 10 or under Proton.
- **Linux:** [graviola](https://github.com/ctz/graviola) calls itself very new. It needs a processor with AVX2, ADX, BMI and AES: Intel's
  Core have them since 2015 and AMD's Ryzen since 2017, many older and cheaper ones don't. There, the game runs and stays offline,
  and the library's log says why. Not tried on a real Steam Deck yet.
- **Linux, linked statically:** one file of graviola, SHA-3 for x86-64, is under the Apache-2.0 alone. The library doesn't use it, and
  `libinfinity.so` doesn't contain it. `libinfinity.a` does: link your game with `-Wl,--gc-sections`, and look at the finished program
  before it is stripped (`nm game | grep -i keccak` must find nothing).

Every Rust package left in it can be taken under the MIT, the BSD-3-Clause, the ISC or the Unicode-3.0, but for that one file.
`cargo test`, with the same features, checks what the packages say, and that `libinfinity.so` is without that file. What it doesn't
look at is Rust's own standard library and your compiler's C runtime, which is linked in with Microsoft's compiler
(`.cargo/config.toml`). This is how we read these licences, not legal advice.
