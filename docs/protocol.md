# A game server without the SDK

What [`infinity_server.h`](../include/infinity_server.h) does, for a server in any language. You need HTTPS, JSON and
Ed25519. `IDENTITY` and `BEHOLDER` are the network's two addresses.

## 1. Check a player's pass

The game sends your server a pass, made out to your server's address. It looks like `nplnid1.<payload>.<signature>`,
both parts in base64url without padding. The payload is JSON:

```json
{"v":1,"iss":"https://id.example.net","kid":"id1","sub":"<name key>","uid":"<account id>","name":"Peppy",
 "aud":"https://play.example.net:8000","iat":1800000000,"exp":1800000600}
```

Let the player in only when all of this holds:

1. There are exactly three parts, the first is `nplnid1`, and `v` is 1.
2. `kid` is a key you know from `GET IDENTITY/identity/v1/keys`: `{"issuer","keys":[{"kid","publicKey"}]}`, the keys in
   base64url. Fetch it at start, and again when a pass names a key you don't know, at most every 30 seconds. Keep the
   last answer in a file, and players get in even when you start while the network is down.
3. The signature is that key's Ed25519 signature of the text `nplnid1.<payload>`.
4. `iss` is the network's address, and `aud` is **your server's own public address, exactly**.
5. The time is between `iat` and `exp`, with 60 seconds of slack for clocks.

Then `uid` is the player. Keep saves, scores and bans under it. `name` is what to show, and it can change.

Never skip the `aud` check. Without it, any other server a player visits could use their pass on yours.

## 2. Notice when a player may no longer play

A pass is checked once, and people stay for hours. Every 30 seconds, send the passes your seated players brought:

`POST IDENTITY/identity/v1/seats/check` `{"aud":"<your address>","tokens":["…"]}`, at most 32 passes a call and 30 calls
a minute. With more players than that, ask about those first who have waited longest.

The answer is `{"gone":[{"index","name","reason"}],"unread":[index]}`. Put out those in `gone`, and refuse their
passes from before that moment. When the call fails, nobody leaves. Passes that ran out still work here.

## 3. Appear in the server list

Make an Ed25519 key once and keep it: it is your server's identity. Every 30 seconds while you're open:

`POST BEHOLDER/v2/<game>/announce`

```json
{"publicKey":"<base64>","issuedAt":1800000000,"name":"Example server","region":"eu-west","version":"1.0.0",
 "players":12,"capacity":64,"endpoint":"https://play.example.net:8000","identity":"https://id.example.net"}
```

`meta` may say more, for the game or for pages that show servers: at most 8 names of letters and digits, each with a whole
number, a boolean or a text of at most 48 characters. Keep it under 200 bytes, so that games with the SDK can read it.

Send it with the header `Beholder-Signature`: the base64 of your key's signature of these bytes, where the last line is the exact
body you send:

```
beholder-v2\nannounce\n<game>\n\n<body>
```

When you close, `POST BEHOLDER/v2/<game>/withdraw` `{"publicKey","issuedAt"}`, signed the same way with `withdraw`. A
server that just stops leaves the list after 90 seconds.
