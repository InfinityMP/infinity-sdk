# infinity-scores

Leaderboards for every game on the network, as one service. A game reads its boards and gives its results through the
SDK (the leaderboards of `infinity.h`, and of `infinity_server.h` for a server of its own); the service knows the players
by the passes the Identity service signs. It is under the [AGPL](LICENSE), unlike the SDK.

## Running it

You need a Linux machine with systemd, a name for the service, and a TLS proxy (`deploy/Caddyfile` is one for Caddy).

```sh
cargo build --release -p infinity-scores
cd crates/infinity-scores/deploy
sudo ./install.sh ../../../target/release/infinity-scores
```

The first time, that leaves two files in `/etc/infinity-scores` to fill in: `settings`, with the service's own address, and
`boards.toml`, with the games' boards. Run it again to start the service. An update is the same command with the new
program; one that does not come up is taken back for the one before it.

Point `INFINITY_SCORES` at the address for a game to use your service instead of Infinity's.

- **Its boards:** change `boards.toml`, try it with `infinity-scores check /etc/infinity-scores/boards.toml`, then
  `systemctl restart infinity-scores`. A board that is taken out keeps its results, and shows them again when it is back.
- **Its log:** `journalctl -u infinity-scores`.

## What it keeps

Everything is in `/var/lib/infinity-scores`: the database, and the service's key. Of a player it keeps the account number,
the gamertag and the results. Every night there is a copy of both in `backups`, kept 7 days; copy that folder to another
machine too.

A player's results go with their account: the service asks Identity every hour whose accounts are gone, and forgets those a
day later. Where more than a quarter of the players would go it forgets nobody and says so in its log.

- **To put a copy back:** stop the service, put the copy in the place of `scores.db`, delete `scores.db-wal` and
  `scores.db-shm`, and start it.
- **For a player who asks:** `infinity-scores export <account> /var/lib/infinity-scores` gives everything kept of them, and
  `delete` forgets them. A copy made before that still has them until it is 7 days old.
