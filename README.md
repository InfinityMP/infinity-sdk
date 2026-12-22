# Infinity SDK

Online play for games that don't have it: accounts, friends, invitations, rooms that work through any router, and a list
of servers. It knows nothing about any game, so it fits all of them.

> **Design stage.** The interfaces are here to read and discuss. The library behind them isn't written yet.

## Pick your way in

| You have | Use | You write |
| --- | --- | --- |
| A game that can load a plugin, and you'd rather not tie it to any network | [`netplay.h`](include/netplay.h) | A few calls around your sockets ([example](examples/game_netplay.c)). The ready-made Infinity plugin does the rest |
| Your own game or mod | [`infinity.h`](include/infinity.h) | The screens you want. A whole online program is [one short file](examples/room.c) |
| A game with its own server | [`infinity_server.h`](include/infinity_server.h), or [plain HTTPS](docs/protocol.md) from any language | One check when a player connects ([example](examples/server.c)) |

`netplay.h` never mentions Infinity. A game that adopts it can work with any network, and with no plugin it plays as it
always did.

## What you get

- **Accounts.** Players sign in once, in the Infinity Launcher or in their browser, and are signed in to every game. Your
  game never sees a password.
- **Friends and invitations**, across all games on the network.
- **Rooms.** One player hosts and the others join, from the list, by a code or by invitation. Players connect directly
  when their routers allow it, else through a relay. Every packet is encrypted, and every name is proven.
- **Servers.** Yours appears in the list, and a pass tells it who each player is, even while Infinity is down.

## What stays yours

The game itself: its rules, its protocol, matchmaking, saves and scores. The SDK carries your packets and doesn't look
inside.

## Licence

[MIT](LICENSE). Use it in any project, open or closed.
