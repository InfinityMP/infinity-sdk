# Infinity SDK

Online play for games that don't have it: accounts, friends, invitations, rooms that work through any router, a list of
servers, and leaderboards. It knows nothing about any game, so it fits all of them.

> **Early days.** The interfaces can still change, and only part of the library behind them is written.

| | |
| --- | --- |
| **Works** | Signing in, from the game or the Infinity Launcher. Friends and invitations, across rooms and servers. Rooms: host, list, join by code, talk, kick, leave, directly or through the relay. Servers: who a player is, the list, and word of players who may no longer play. Leaderboards. Games with their own socket. The `netplay.h` plugin, for all of that |
| **Not yet** | A server's own accounts |

A function that isn't written yet isn't in the library, so your linker tells you. It runs on Windows and Linux, the Steam
Deck included.

## Pick your way in

| You have | Use | You write |
| --- | --- | --- |
| A game that can load a plugin, and you'd rather not tie it to any network | [`netplay.h`](include/netplay.h) | A few calls around your sockets ([a small game](examples/game.c), and [what it adds](examples/game_netplay.c)). [One Infinity plugin](crates/infinity-netplay) serves every such game |
| Your own game or mod | [`infinity.h`](include/infinity.h) | The screens you want. A whole online program is [one short file](examples/room.c) |
| A game with its own server | [`infinity_server.h`](include/infinity_server.h), or [plain HTTPS](docs/protocol.md) from any language | One check when a player connects ([a whole server](examples/server.c), and [its game](examples/client.c)) |

`netplay.h` never mentions Infinity. A game that adopts it can work with any network, and with no plugin it plays as it
always did.

## What you get

- **Accounts.** Players sign in once, in the Infinity Launcher or in their browser, and are signed in to every game. Your
  game never sees a password.
- **Friends and invitations**, across all games on the network.
- **Rooms.** One player hosts and the others join, from the list, by a code or by invitation. Players connect directly
  when their routers allow it, else through a relay. Every packet is encrypted, and every name is proven.
- **Servers.** Yours appears in the list, and a pass tells it who each player is, even while Infinity is down.
- **Leaderboards**, for ever, by the month or by the week, among everybody or among friends. Your server reports the
  scores, or the players of a room do, and then a score counts only when most of the others agree.

Players come in with their Infinity account. A server that wants name-and-PIN accounts of its own can turn them on. They
are off unless you ask for them.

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
[[board]]
game = "examplegame"
id = "kills"
title = "Kills"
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

[MIT](LICENSE): use the SDK in any project, open or closed. The leaderboards' service, `infinity-scores`, is
[AGPL-3.0](crates/infinity-scores/LICENSE), and so is [`infinity-dev`](crates/infinity-dev/LICENSE), which contains the
network's own servers. No part of either goes into a game.
