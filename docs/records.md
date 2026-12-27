# Leaderboards and careers

A game's server keeps its own leaderboards and careers, in any way it likes. When it answers the three questions below, launchers
and web pages can show them, and nobody has to build that for your game. There is no central place for them on the network.

The questions go to `ADDRESS`, which is one of these:

- your game server's public address, the one players connect to and passes are made out to;
- for a game whose rooms its players keep, and for a server that has no web address: a **records server**, whose address you name on your
  app's page. The network's list of your game tells it to everyone (`records` in Beholder's `GET /v2/<game>/listings`), and the SDK
  reads it there, so your game doesn't have to know it. [`infinity-scores`](../crates/infinity-scores/README.md) is a ready-made one.

They are HTTPS requests with JSON answers, in UTF-8. **Everybody may ask, without a sign-in.** Whoever reads an answer skips what they
don't know, so you may say more than what is here.

## 1. Which leaderboards there are

`GET ADDRESS/v1/boards`

```json
{"boards":[
  {"id":"kills","title":"Kills","columns":[{"title":"Kills"},{"title":"Deaths"}],"periods":["ever","month"]},
  {"id":"lap-canyon","title":"Canyon","group":"Best laps","columns":[{"title":"Time","unit":"ms"}],"periods":["ever"]}
]}
```

- The first board is the one that is shown first. At most 500.
- `id` is 1 to 32 lower-case letters, digits and dashes. It stays the same for ever; `title` may change. Titles, those of groups and
  columns too, have 48 characters at most: what is longer may be cut.
- `group` (optional) puts boards together under one heading: the tracks of a game, its modes.
- `columns`: what the numbers of a line are. The first is its `value`, the next ones are `also`, in that order; 5 in all. `unit` is
  `number`, which it is when it isn't there, or `ms`: a time in milliseconds, shown as `1:23.456`, and from an hour on as `1:30:00`.
- `periods`: what the board is kept for. `ever`, `month` and `week`, in the order in which you want them shown; `ever` alone when it
  isn't there. Months and weeks (ISO
  8601, from Monday) begin at midnight UTC.
- `"checked":false` (optional) says that nobody could check these results: players reported their own, alone. It is shown beside the
  board.

With `?top=1`, each board also has its first line as `top`, for its first period, when it has any. So a page with the records of
all tracks takes one request.

## 2. The lines of one

`GET ADDRESS/v1/boards/<id>?period=month&first=1&count=50`

```json
{"lines":[{"place":1,"name":"Peppy","value":120,"also":[34],"note":"B+","at":1800000000}],"total":431}
```

- `period` is one of the board's, or `last-month` or `last-week`, or one by its name: `2026-11`, `2026-w48`. Without it, or when it is
  empty: the board's first.
- `first` is the line to begin with, 1 when it isn't there. `count` is 10 when it isn't there, and 100 at most.
- `place`: 1 is the best. Players with the same value share a place, and the next one counts all of them: 1, 2, 2, 4.
- `name` is the gamertag. It is empty while the server doesn't know the player's new one: see "Names" below.
- `value` and `also` are whole numbers, up to 2^53 either way. A number that has no column isn't shown.
- `note` (optional) is a short text to show beside the value, 32 characters at most: a grade, a car.
- `at` (optional) is when it was reached, in Unix seconds.
- `total` is how many lines the board has for that period.

A period nobody has played in yet is an empty list, not an error.

**With a sign-in there is more.** A game or launcher whose player is signed in may send their pass, made out to `ADDRESS`, as
`Authorization: Bearer <pass>`; [check it](protocol.md#1-check-a-players-pass) as you do when they come to play. Then:

- the player's own line has `"me":true`;
- `?around=me&count=11` gives the lines around the player's, with theirs in the middle, or none when they have none;
- `POST ADDRESS/v1/boards/<id>/among?period=month&first=1&count=50` `{"ids":["<uid>",…]}` gives the lines of those accounts alone, at most
  500 of them, with their places on the whole board; `total` is how many of them have one. Games ask it for the player's friends, whose
  accounts they know from Identity. **Answer only for the player and their friends**, and leave out everybody else: whoever has seen an
  account id could otherwise ask which gamertag it has by now. [Identity says](protocol.md#5-know-which-of-your-players-are-friends)
  which of the `ids` are friends of the one who brought the pass.

Leave these out if you like: answer `404`.

## 3. A player's career

`GET ADDRESS/v1/players/<gamertag>`, in any case

```json
{"name":"Peppy",
 "places":[{"board":"kills","period":"ever","place":3,"of":431,"value":1200,"also":[340]},
           {"board":"kills","period":"month","place":1,"of":87,"value":120,"also":[34]}],
 "facts":[{"title":"Matches","value":212},
          {"title":"Time played","value":5400000,"unit":"ms"},
          {"title":"Favourite map","text":"Harbour"}]}
```

- `places`: where the player stands on your leaderboards by now, with what their line there says. `of` is that board's `total`.
- `facts` (optional): whatever else you want to show of them, in this order; 64 at most. Each has a `title`, and a `value` with a `unit`
  as above, or a `text` of 48 characters at most. `group` (optional) puts them under one heading.
- `name` is their gamertag as it is written, and always there.
- A player you know nothing of is `404 NO_PLAYER`.

A career belongs to whoever had that gamertag when they last came to your server. After somebody takes another one, that may be out of
date for a while: whoever has to know for certain who a player is checks their pass.

## Names, and what never goes out

- **Show gamertags and nothing else that tells who somebody is.** No account ids (`uid`), no Discord names or ids, no addresses.
- Keep everything under the pass's `uid`, never under the name: a player can take another gamertag. Take the new name from the next pass
  they bring.
- **Take a name from a pass and from nothing else.** What other players' games report about somebody may be made up. Keep nothing of an
  account that never came to you with a pass, and count nothing for a player whose own game didn't report that match.
- A gamertag belongs to one player at a time. When somebody brings a pass with a name that you have for another account, that account's
  name is out of date: show it as empty until its player comes back, and find the newcomer under it.
- **Deleted accounts.** What you keep of a player goes within 30 days of the end of their account. Ask now and then, at best every day:
  `POST IDENTITY/identity/v1/accounts/gone` `{"accounts":["<uid>",…]}`, at most 400 in one question and one question a second. The answer
  is `{"gone":["<uid>",…]}`. Wait a day before you delete, because a player can take their account back. When far more are gone than you
  would expect, something is wrong: delete nobody.

## Errors and limits

An error is `{"error":{"code":"NO_BOARD"}}` with its HTTP status: `404 NO_BOARD` for a board you don't have, `400 PERIOD` for a period
the board isn't kept for, `404 NO_PLAYER`, `401 TOKEN_INVALID` for a pass that isn't good.

Limit how often one address may ask, and allow at least 60 questions a minute. Say `429` with `Retry-After` beyond that. An answer to
somebody without a pass may be a minute old: `Cache-Control: public, max-age=60`. Give it, and an error, `Access-Control-Allow-Origin: *`
too, so that a web page can ask you itself. If you answer somebody with a pass otherwise, add `Vary: Authorization`.

Answer within a few seconds, all of it: a launcher does not wait for longer, and takes no more than 1 MB. It asks when a page opens, and
may show the last answer, with a word that it is old, while your server is off.

A server that answers `404` to `/v1/boards` has none of this, and nothing is shown for it.
