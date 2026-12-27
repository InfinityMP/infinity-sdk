# infinity-scores

A ready-made records server for your game: its leaderboards, and each player's places on them. It is for games whose rooms
their players keep, and for game servers that don't want a web server of their own. You run it, and its data is yours: the
network keeps none.

It answers [the standard questions](../../docs/records.md), so launchers and web pages can show your boards. A game reads them
and gives its results through the SDK (the leaderboards of `infinity.h`, and of `infinity_server.h` for a server); the
service knows the players by the passes the Identity service signs. It is under the [AGPL](LICENSE), unlike the SDK.

## Running it

You need a Linux machine with systemd, a name for the service, and a TLS proxy (`deploy/Caddyfile` is one for Caddy).

```sh
cargo build --release -p infinity-scores
cd crates/infinity-scores/deploy
sudo ./install.sh ../../../target/release/infinity-scores
```

The first time, that leaves two files in `/etc/infinity-scores` to fill in: `settings`, with the service's own address, and
`boards.toml`, with the game's boards. Run it again to start the service. An update is the same command with the new
program; one that does not come up is taken back for the one before it.

Write the same address on the page of your game's app, as its records server, or players get no pass for it. The
game finds it by that page, once the app is public. Your servers get it as `records` in `InfinityServerConfig`, when they report. One service is for one
game.

- **Its boards:** change `boards.toml`, try it with `infinity-scores check /etc/infinity-scores/boards.toml`, then
  `systemctl restart infinity-scores`. A board that is taken out keeps its results, and shows them again when it is back.
- **Its log:** `journalctl -u infinity-scores`.

## What it keeps

Everything is in `/var/lib/infinity-scores`: the database, and the service's key. Of a player it keeps the account number,
the gamertag and the results. Every night there is a copy of both in `backups`, kept 7 days; copy that folder to another
machine too.

**Whose results count:** on a board with the word of its players, a player's line counts when their own game reported the match too and the
others say the same of them. So nobody can write anything under somebody else's gamertag. But whoever quits and never reports gets nothing
from that match, good or bad, and two players who make up matches can still give each other results. For a board where that matters, let
your servers have the word.

**Friends:** when a player looks at their friends' lines, the service asks Identity which of them are friends, and keeps the answer in
memory for two minutes.

A player's results go with their account: the service asks Identity every hour whose accounts are gone, and forgets those a
day later. Where more than a quarter of the players would go it forgets nobody and says so in its log.

- **To put a copy back:** stop the service, put the copy in the place of `scores.db`, delete `scores.db-wal` and
  `scores.db-shm`, and start it.
- **For a player who asks:** `infinity-scores export <account> /var/lib/infinity-scores` gives everything kept of them, and
  `delete` forgets them. A copy made before that still has them until it is 7 days old.
