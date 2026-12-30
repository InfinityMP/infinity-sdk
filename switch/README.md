# Infinity SDK for the Switch

For patches that let a Switch game play on your own server, with players who sign in with their Infinity account. You need a
game that goes online through the console's system, and a server that speaks that game's protocol.

> **Early days.** This comes from two patches that play online on a real console. The one with `sign_in = "token"` has been
> built again from this code and plays there too. The one with `sign_in = "seat"` has only run in the tests since then. The
> interfaces can still change, as in the rest of the SDK. That the game itself asks Infinity's directory for its server is newer
> than both, and has only run in the tests. [The Infinity app for the Switch](https://github.com/InfinityMP/infinity-switch)
> installs the patches.

It is a kit of its own: nothing in this folder needs the library in the rest of the SDK. Your server does, or
[plain HTTPS](../docs/protocol.md).

## What it does, and what you do

A patch is one code module that the console loads together with the game. The game itself isn't changed. The module answers in
place of the system's functions for accounts, name lookups, connections and certificates, and with it the game

- **signs in** as the player who signed in to the Infinity app, under their gamertag. Your server gets a pass that proves it;
- **goes to the server that the player picked** in the app, or else to an official one: both only while Infinity's directory
  lists them. No patch has the address of a server in it;
- **trusts your server's certificate**: the authority that you name is added to those the system knows;
- **reaches no other server.** Every name that you didn't list gets no answer, and every other TCP connection is refused;
- **finds other players** directly, or through your server when their routers don't allow that, if your server can do it.

In a build of the game that you didn't prepare it for, it keeps the game offline.

What stays yours: finding out how the game goes online, a server that speaks its protocol, and testing it on your own console.

What it can't do yet: invitations, rooms and leaderboards. A game that brings a TLS of its own works if it takes the authorities it
trusts from the system. It also can't help a game that uses online functions which this kit doesn't have. `look` tells you, and
`make` refuses such a game.

## What you need

- Python 3.11 or newer, with `pip install cryptography`.
- LLVM: `clang`, `ld.lld` and `llvm-ar`. The one inside Visual Studio is found by itself. No console tools.
- A dump of **your own copy** of the game, with its update: the files of its ExeFS (`main`, `sdk`, `rtld`, `main.npdm`, and
  `subsdk0` and so on if it has them) in one folder. The kit only reads them.

It is used on Windows. The tests run only there, and a build on Linux hasn't been tried.

**Never put a file of the game in your repository or your patch.** The kit writes down numbers and the names of the system's
functions, nothing else. It is for playing online and not for getting around a game's copy protection.

## Your first patch

**1. Look at the game.**

```sh
python switch/build.py look <exefs folder>
```

It says what the game does online, whether this kit covers all of that, what the game may call its own files, and which names
in it may be servers. When that looks good, let it prepare a folder. The version is the one that the console shows:

```sh
python switch/build.py look <exefs folder> mypatch --game-version 1.2.3
```

Now `mypatch` has `facts.toml`, what the patch must know about this build of the game, and `patch.toml`, for you to fill in.
After an update of the game, do the same with the new files: the patch then works in both versions.

**2. Fill in `patch.toml`.** Every setting is explained [in the example](example/patch.toml). These need a decision:

| Setting | What to put there |
| --- | --- |
| `app` | Your app's short name on Infinity. The game finds your servers in Infinity's directory under it, so you enter no address anywhere. What puts a server there, and what makes it official, is in [protocol.md](../docs/protocol.md) |
| `[[route]]` | Which names lead to your server, and on which ports. The game's port 443 with `443 = 0` goes to your server's own port, with `= 1` to the one after it, up to 3 |
| `authority` | The authority that signed your server's certificate (PEM). It may be one that you made yourself |
| `certificate_name` | The name in that certificate, when it isn't the server's own. Everybody who runs a server for your mod needs a certificate from the same authority, for this name |
| `sign_in` | What your server gets where the game would send its account token (below) |

These are optional: `licence`, a file with your own licence, and `source`, where the source code is, both for the zip. `out` is
another folder to build in, seen from `patch.toml`. `identity` and `directory` are another Identity service and another directory
(a Beholder) than Infinity's.

Some games ask the console for more than a connection. Without these settings the console itself answers, as before:

| Setting | What it does |
| --- | --- |
| `account` | The game takes the player's account number from the patch, made from this text and the gamertag. Your server must know the player by the same one: [`numbers.h`](src/numbers.h) says how it is made. A server with npln-protocol can do it that way |
| `friends = true` | The game's friends are the player's friends on Infinity, with the numbers that `account` gives them. It learns their names, not whether they play |
| `news` | Folders of the console's news service that the game waits for before it goes online. Each has one file, without any news |

`look` writes down which of these the game asks for, and `make` refuses a setting that the game has no use for.

**3. Build it, and check it against your copy.**

```sh
python switch/build.py make mypatch --game <exefs folder>
```

That tests the module with your settings on your computer, builds it, and follows what the console's linker would do with your
copy of the game. The result is `target/switch/<app>/nx-patch.zip`.

**4. Try it on your own console.** Two options help. Neither belongs in a release:

- `--log <ip:port>` sends the module's log to your computer, as UDP: names, connections, certificates and sign-in, never a key
  or a pass.
- `--home <ip:port>` leads the game to a server on your own network and nowhere else. Infinity's directory isn't asked, so this
  works before you have any server on the internet. The player's pass is made out to `https://<ip:port>`: that has to be the
  server's own address. It can't announce that one in the directory, and doesn't have to.

## Which server the game goes to

Your servers say in Infinity's directory where they are, and the game asks there, `GET /v2/<app>/listings`: each time it signs in
(with a seat server: each time it needs a new seat), and at its first lookup of a server, which with some games comes long before. So
a server can move, close or come back, and no patch has to change.

1. The server that the app left for the game is the player's own choice, or the closest one. The game goes there while the
   directory lists it.
2. If it isn't listed any more, or the app left none, the game goes to an official one: the one it is on already, or else the first of
   the list.
3. If the list has neither, or the directory doesn't know your app any more, nobody can sign in. A game that is on a server already
   isn't cut off. By itself it never picks a community server.
4. Without a good answer, because the directory can't be reached, is too busy, or something in front of it answers in its place, the
   game stays with the last server that it named, to the app or to the game.

A server is official because the directory marks it so, which takes your app's secret. What a server writes about itself doesn't
count, even if it says "official".

The port in a server's address can be 65532 at most: the three after it belong to the server too. The game passes over a server with a
higher one, even an official one.

## How your server knows who is playing

The module trades the player's login for a **pass**: Infinity's signed word on who this is, for your server alone, and good
for minutes. The game sends it where it would send its account token. In `patch.toml`, `sign_in` says how:

- **`"pass"`**: as it is. Your server gives it to `infinity_check` in [`infinity_server.h`](../include/infinity_server.h), or
  checks it [by itself](../docs/protocol.md).
- **`"token"`**: inside a token of the game's own form, when the game or your server wants one. You write `game_token` in a
  `game.h` beside `patch.toml`. [Here is one](tests/games/token/game.h) that makes a JSON Web Token.
- **`"seat"`**: for a server with a seat server, as [npln-protocol](https://github.com/anarqz/npln-protocol) has
  one. That takes the pass, gives the game a ticket, and says where to go and which authority to trust. Leave `authority` out.

Send the pass over an encrypted connection only: until it runs out, whoever reads it could come in as that player, to that
server.

## When the settings aren't enough

If names and ports need more than a table, leave out `[[route]]` and write five small functions in `game.h`: what to do with a
name, a connection and a packet, there and back. [`infinity_switch.h`](include/infinity_switch.h) explains them, and
[this one](tests/games/seat/game.h) is an example. A `game_test.h` beside it holds your own checks, which `make` runs with the
rest ([example](tests/games/seat/game_test.h)).

## Players who can't reach each other

Some routers don't let two players connect. If your server passes packets on, tell the kit with `[relay]`. Every player is tried
directly first; after three seconds without an answer, packets go to your server instead, on the UDP port you named:

| Bytes | |
| --- | --- |
| 4 | the `mark` that you chose |
| 4 | the other player's IPv4 address |
| 2 | their port, low byte first |
| up to 1500 | the game's packet |

Your server sends it on to that player, with the sender's address in place of theirs. A packet with a zero address and nothing
after it only keeps the way through the player's router open. Pass packets on only between players who are signed in, or
strangers can send their traffic through you.

## The zip

`nx-patch.zip` is what the Infinity app installs. One zip is for one game.

| File | |
| --- | --- |
| `patch.json` | For which game and versions it is, and your app's short name |
| `exefs/subsdk4` | The module. Another number if you changed `slot` |
| `LICENSE.txt`, `README.txt` | Yours, this SDK's and BearSSL's licences, and a few words for whoever opens it |
| `patch.sig` | Who made it, if you signed it |

Sign it, so that the app can tell your updates from somebody else's zip:

```sh
python switch/build.py key my.key                          # once. Keep it private, with a copy in a safe place
python switch/build.py make mypatch --game <exefs folder> --key my.key
python switch/build.py show target/switch/<app>/nx-patch.zip
```

**The app takes an update only from the key that signed the patch before it.** If you lose that key, players have to remove the
patch and add it again.

`patch.sig` has two lines, both base64 for web addresses without `=`: the Ed25519 public key, and its signature of this text,
with the other files sorted by name:

```
infinity patch 1
<SHA-256>  <file>
```

`make` keeps to what the app and Infinity's site take in `patch.json`: a name of up to 63 bytes in letters, digits and plain
signs, a version such as `1.2.0` or `1.2.0-rc.1`, and up to 8 versions of the game. On Infinity's list the name can't have
"Infinity" or "official" in it, and every version of your patch needs a link of its own whose file never changes.

The same sources, settings and compiler make the same zip, as long as Infinity's own two services haven't moved. So anybody can
check that a release is what its source says.

## What the app and the module agree on

The app puts the module in `atmosphere/contents/<title ID>/exefs/`, and two small files among the game's own, in `infinity/`:

```
login.txt                          server.txt, once the directory has told the app one
v=1                                v=1
name=<gamertag>                    address=https://play.example.net:7000
key=d.<8 hex>.<32 hex>             name=<what the list calls it>
uid=<32 hex>                       #end
#end
```

The key belongs to the player. The module sends it to the Identity service, over HTTPS, and nowhere else. If you change the
module, keep it so.

It finds Infinity and your server by itself: it asks the player's router and four public name servers, for the names of the
Identity service, the directory and your server only, since many players have set the console's own name server to one that
answers nothing. If nobody answers for one of Infinity's two, it uses the address from the day you built it. It
has none for your server, and only remembers where that one was earlier in the same run.

## Tests

```sh
python switch/build.py test                 # the kit: its tools, and the module with three made-up games
cargo build -p infinity -p infinity-dev
python switch/tests/network_test.py         # the module's real HTTPS, with a whole Infinity on your computer
```

The second one has [two servers with this SDK](../examples/server.c) announce themselves in the directory, signs a player in, has
the right one let them in, and tries servers with wrong certificates.

## Licence

[MIT](../LICENSE), as the rest of the SDK. The module contains [BearSSL](src/bearssl/README.md), also MIT. `make` puts both
licences in the zip.

This is not made or approved by Nintendo.
