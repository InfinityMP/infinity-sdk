# A game server without the SDK

What [`infinity_server.h`](../include/infinity_server.h) does, for a server in any language. You need HTTPS, JSON and
Ed25519. `IDENTITY` and `BEHOLDER` are the network's addresses.

## 0. Your server's key

On a network with apps, as Infinity, your server is registered on your app's page: with the exact public address players
connect to, and a key. The page gives you that key once, as `secret_<game>_<43 characters>`. The 43 characters are the seed
(the private half) of an Ed25519 key, in base64url without padding, and may have `_` and `-` in them. Or make a key yourself,
and register its public half.

Players get no pass for an address that isn't registered: their game says so, with the code `SERVER_NOT_REGISTERED`. To
notice it yourself, look for your game in `GET IDENTITY/identity/v1/apps`. A 404 there means a network without apps, which
takes every server.

```json
{"apps":[{"id":"starblazer","kind":"game","state":"public","servers":"listed",
          "serverKeys":[{"publicKey":"<base64url>","name":"Europe","address":"https://play.example.net:8000"}]}]}
```

- `state` is `test`, `public`, `paused` or `banned`. Nobody gets a pass for a game that is paused or banned, and in test only
  its developer and its testers do.
- `servers` is `listed` (those in `serverKeys`), `anyone` or `none`.

## 1. Check a player's pass

The game sends your server a pass, made out to your server's address. It looks like `nplnid1.<payload>.<signature>`,
both parts in base64url without padding. The payload is JSON:

```json
{"v":1,"iss":"https://id.example.net","kid":"id1","sub":"<name key>","uid":"<account id>","name":"Peppy",
 "aud":"https://play.example.net:8000","game":"starblazer","iat":1800000000,"exp":1800000600}
```

Let the player in only when all of this holds:

1. There are exactly three parts, the first is `nplnid1`, and `v` is 1.
2. `kid` is a key you know from `GET IDENTITY/identity/v1/keys`: `{"issuer","keys":[{"kid","publicKey"}],"gameAliases"}`,
   the keys in base64url. Fetch it at start, and again when a pass names a key you don't know, at most every 30 seconds. Keep the
   last answer in a file, and players get in even when you start while the network is down.
3. The signature is that key's Ed25519 signature of the text `nplnid1.<payload>`.
4. `iss` is the network's address, and `aud` is **your server's own public address, exactly**.
5. `game` is your game's id, or the one `gameAliases` gives for it: `{"<your id>":"<the id in passes>"}`. A pass without
   `game` is good too.
6. The time is between `iat` and `exp`, with 60 seconds of slack for clocks.

Then `uid` is the player. Keep saves, scores and bans under it. `name` is what to show, and it can change.

Never skip the `aud` check. Without it, any other server a player visits could use their pass on yours. The `game` check
keeps a key that was given to one game from opening another.

## 2. Notice when a player may no longer play

A pass is checked once, and people stay for hours. Every 30 seconds, send the passes your seated players brought:

`POST IDENTITY/identity/v1/seats/check` `{"aud":"<your address>","tokens":["…"]}`, at most 32 passes a call and 30 calls
a minute. With more players than that, ask about those first who have waited longest.

The answer is `{"gone":[{"index","name","reason"}],"unread":[index]}`. Put out those in `gone`, and refuse their
passes from before that moment. When the call fails, nobody leaves. Passes that ran out still work here.

## 3. Appear in the server list

Your server's key is its identity in the list. Every 30 seconds while you're open:

`POST BEHOLDER/v2/<game>/announce`

```json
{"publicKey":"<base64>","issuedAt":1800000000,"name":"Example server","region":"eu-west","version":"1.0.0",
 "players":12,"capacity":64,"endpoint":"https://play.example.net:8000","identity":"https://id.example.net"}
```

`meta` may say more, for the game or for pages that show servers: at most 8 names of letters and digits, each with a whole
number, a boolean or a text of at most 48 characters. Keep it under 200 bytes, so that games with the SDK can read it.

Send it with the header `Beholder-Signature`: the base64 of your key's signature of these bytes, where the last line
is the exact body you send:

```
beholder-v2\nannounce\n<game>\n\n<body>
```

When you close, `POST BEHOLDER/v2/<game>/withdraw` `{"publicKey","issuedAt"}`, signed the same way with `withdraw`. A
server that just stops leaves the list after 90 seconds.

## 4. Leaderboards and careers

Keep them yourself, in any way you like, and answer the questions in [records.md](records.md): then launchers and web pages
show them.

If you would rather have them kept by [`infinity-scores`](../crates/infinity-scores/README.md), which you run beside your
server, report each match to it. `RECORDS` is its address, and a board that takes your server's word names your server's id
in its `servers`: its public key in base64url without padding, as the server list shows it.

`POST RECORDS/v1/boards/<board>/server-results`

```json
{"to":"https://records.example.net","publicKey":"<base64>","issuedAt":1800000000,"match":"6f1c0f6c1c8b4f0e9a37",
 "lines":[{"id":"<uid>","name":"Peppy","value":12,"also":[3,0,0,0],"info":""}]}
```

- `to` is `RECORDS` itself, so that nobody can use your result elsewhere.
- `match` is 16 to 64 letters, digits, `-` or `_`, and another one for each match. A result sent twice counts once.
- `id` and `name` are from the player's pass. At most 64 lines, and one for each player.
- `also` has up to four more numbers, kept by the board's own rule, and `info` up to 64 bytes of your own, in base64. Both
  may be left out.

Send it with the header `Infinity-Signature`: the base64 of your key's signature of these bytes:

```
beholder-v2\nresult\n<game>\n<board>\n<body>
```

It answers `{"state":"counts"}`. After a 429 or a 5xx, wait and send it again with a new `issuedAt` and signature. Any other
error stays: `{"error":{"code"}}` says why.

## 5. Know which of your players are friends

`POST IDENTITY/identity/v1/seats/friends` `{"token":"<the pass>","among":["<uid>",…]}`, soon after the player came in: the
pass has to be in date. `among` are the accounts of those who play on your server, from their own passes, at most 400 in
one question. The answer is `{"uid","friends":["<uid>",…]}`: those among them who are friends of this player.

You are not told of friends who never came to you: where else somebody plays is not your server's business. Ask for each
player who comes in, and believe the later of two players' answers.
After a 429 or a 5xx, ask again later. After any other error, go on without.

## Accounts of your server's own

They are optional, and nothing of the network's: a server in another language can keep them any way it likes. The SDK's
own way is a pass that the player's game makes from a name and a PIN: `own1.<payload>.<signature>`, with the payload

```json
{"name":"Dora","key":"<base64url>","aud":"https://play.example.net:8000","iat":1800000000,"new":false}
```

`key` is the public half of an Ed25519 key made from the PIN, and the signature is that key's, of `own1.<payload>`. The key's
seed is Argon2id of the PIN (version 19, 32 MiB, 3 passes, 1 lane, 32 bytes), salted with `infinity/own\n<game>\n<name in
lower case>`. The server keeps the name with the key it first came with, when `new` is true, and from then on takes only
that key for the name. It checks `aud` as above, takes a pass for ten minutes and allows for clocks that are 15 minutes
wrong. Limit the wrong keys for each name: ten, then one a minute.
