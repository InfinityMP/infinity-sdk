# Your apps, by command or API

Everything you do on your app's page can be done by a program too: a script, your build, or an AI agent. There is a command,
`infinity-apps`, and under it plain HTTPS with JSON. Both hold you to the same rules and limits as the site.

## Your API key

1. On the site, open **API keys** under "For developers", and make one. It is shown once.
2. Save it in a file that only you can read, outside any repository. The file has the key and nothing else. On Windows a file is as
   private as its folder: use one under your own user folder.
3. Tell the command where that file is: `--key-file <file>`, or `INFINITY_API_KEY_FILE`.

In a build service, put the key itself into the secret variable `INFINITY_API_KEY`. The command refuses a key on its command line,
where other programs and the shell's history see it. Don't paste one into a chat either: give an AI agent the file's name.

A key works for your own apps, and for nothing else: it signs nobody in, and your account, friends and profile are closed to it. You
have at most 10. One that isn't used for a year ends by itself. The site shows what each of them did, and ends one at once.

**What a key can't do**, because it doesn't come back or because players would get somebody else's files if your key was stolen:

- delete an app, or end an App ID;
- point a public app at another repository;
- send an `infinity.json` for a public app that players have already: put it into the next release;
- give a public app a patch for the console that is signed with another key than its last one.

## The command

```
cargo install --git https://github.com/InfinityMP/infinity-sdk infinity-apps
export INFINITY_API_KEY_FILE=~/infinity-key.txt        # PowerShell: $env:INFINITY_API_KEY_FILE = "..."

infinity-apps create starblazer --name "Star Blazer" --contact dev@example.net --servers listed --rooms yes \
    --secret-to starblazer.secret
infinity-apps set starblazer --description "Races for up to eight." --form mod --steamgriddb 5269 \
    --game-source https://github.com/you/starblazer --server-source https://github.com/you/starblazer
infinity-apps image starblazer icon.png
infinity-apps releases starblazer you/starblazer --windows "starblazer-*-windows.zip" --linux "starblazer-*-linux.zip"
infinity-apps publish starblazer
```

From then on each release on GitHub comes by itself. `infinity-apps help` lists every command; `show <app>` prints all there is to one.

- **The secret** goes into the file after `--secret-to`, which must not exist yet. It is never shown. Copy the file to your servers.
  Lost it? `infinity-apps secret starblazer --secret-to new.secret`, and once your servers have the new one, `secret-end` for the old.
- **`infinity.json`** belongs into your release or at the top of your repository. For a release that has none,
  `infinity-apps manifest starblazer infinity.json` sends one. `manifest-check` only says whether it is right.
- **`archive`** puts an app on hold: nobody signs in to it or plays it online, until `resume`.
- **It ends with** 0 when it is done, 1 when it isn't, 2 when the command isn't right, and 3 when it is done but the latest release
  can't be taken yet, with the reason. `--json` prints the whole answer, without the secret.

## The API

`https://id.infinitymp.dev/api/v1/developer`, with `Authorization: Bearer <your key>`. It doesn't follow you to other addresses: don't
let your program follow redirects with the key.

| Call | Body | What it does |
|---|---|---|
| `GET /` | | Whose key it is |
| `GET /apps` | | Your apps |
| `POST /apps` | `{"id", "name", "contact", ...}` | A new app, with its secret |
| `GET /apps/<id>` | | All there is to one |
| `PATCH /apps/<id>` | the fields that change | |
| `PUT /apps/<id>/image` | the picture itself | A square PNG, JPEG or WebP of 128 to 1024 pixels, at most 256 KB |
| `POST /apps/<id>/secrets` | | One more secret |
| `DELETE /apps/<id>/secrets/<number>` | | Ends one |
| `POST /apps/<id>/app-ids` | | One more App ID |
| `PUT /apps/<id>/releases` | `{"repository", "windows", "linux"}` | Where its releases are, and what its files are called there |
| `POST /apps/<id>/releases/look` | | Looks at the latest one now |
| `PUT /apps/<id>/manifest` | the `infinity.json` itself | For releases that have none; `GET` and `DELETE` too |
| `POST /apps/<id>/manifest/check` | the same | Only says whether it is right |
| `POST /apps/<id>/publish` | | Asks for it to be public; `take-back` doesn't any more |
| `POST /apps/<id>/pause`, `.../resume` | | On hold, and on again |
| `POST /apps/<id>/test-link` | | A new link for testers; the last one ends |
| `DELETE /apps/<id>/testers/<gamertag>` | | |
| `PUT /apps/<id>/platforms/pc` | `{"on": true}` | Whether it is offered there; `switch` where the network has that |
| `POST /apps/<id>/patches` | `{"link"}` | A patch for the console |
| `POST /apps/<id>/versions/<number>/withdraw` | `{"reason"}` | Whoever has that version reads why; `.../take-back` for one that waits |

**The fields of an app** are `name`, `description`, `contact`, `form` (`mod` or `recomp`), `steamgriddb` (the game's number there),
`authors` (`[{"name", "link"}]`), `rooms` (true or false), `servers` (`none`, `listed`: only yours, `anyone`), `gameSource`,
`serverSource` and `records`. What you don't send stays as it is.

**Every answer** is JSON. After a change it has `said`, a sentence about what was done, and `app`, the app as it is now. A new secret
is in `secret`, this once. `problem` says why the app's latest release can't be taken yet, though the change itself was made.

**A refusal** is `{"error": {"code": "APP_ID_TAKEN", "message": "..."}}`, with 400 for something that isn't right, 401 for a key that
isn't good, 403 for what a key can't do, 404 for an app that isn't yours, 409 for something in the way, and 429 with `Retry-After` for
too many calls: 60 at once and then one a second.
