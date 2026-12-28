# Optional parts for a mod

What many mods need beside [`infinity.h`](../include/infinity.h), in C11, each by itself. Take the files into your mod's own
build, or leave them.

| Part | What it does | Compile |
| --- | --- | --- |
| [`infinity_page.h`](include/infinity_page.h) | The account page: signing in with a code and a QR code, choosing a gamertag, signing out. You draw it, with your game's own buttons. [25 languages](texts) | `src/page.c`, `src/qrcodegen.c` |
| [`infinity_update.h`](include/infinity_update.h) | Finds your newer release on GitHub and installs it, with a small updater program that ships in your mod's folder | `src/update.c`, `src/json.c`, `updater/upd_semver.c`, `src/http_win.c` or `src/http_posix.c` |
| [`infinity_report.h`](include/infinity_report.h) | "Found a bug?": one zip on the player's Desktop with your logs, without their secrets, and your issue form filled in | `src/report.c`, `src/zip_write.c` |

With any of them, once: `src/os_win.c` or `src/os_posix.c` (link `pthread` and `dl`). On the PS5, the account page alone, with `src/os_ps5.c`. `src/http_win.c` links `winhttp`. They need gcc, clang or Zig,
not Microsoft's compiler; their headers work with any, and in C++. `infinity_update.h` and `infinity_report.h` don't need an
Infinity account or anything else of the SDK.

They all draw nothing and start nothing by themselves. Each header says how to use it.

## The updater

```sh
python parts.py updater --id examplemp --name ExampleMP --repo example/examplemp --env EXAMPLEMP --target windows --out dist
```

builds `examplemp-updater.exe`; `--target linux` builds `examplemp-updater`, with the `examplemp-updater.sh` that starts it. Both go into
your mod's folder, `<game>/mods/examplemp`. Give the same names to your mod's compiler: `defines()` in `parts.py` makes the flags.

A release on GitHub, tagged `v1.4.0`, has:

- `examplemp-mod-1.4.0.zip`, with everything under `examplemp/`, and in it a `mod.json` with `"id"` and `"version"`;
- `SHA256SUMS`, and `SHA256SUMS.sig` if you sign your releases: `write_sums` in [`signing.py`](signing.py) makes both.

**Sign them if you can.** With `--release-key`, your public key is inside the updater, and a player installs only what you signed, even if
somebody else gets into your GitHub account. Keep the private half away from the repository. Without a key, the updater can tell that a
package arrived whole, but not who made it.

A struct with a `size` may be shorter than today's, as in a mod built with an older header: what it lacks is taken as zero.

## Tests

`python parts.py test` builds and runs them with [Zig](https://ziglang.org) 0.15. They stay on your computer: the releases that they install come from 127.0.0.1.

## Licence

[MIT](LICENSE), like the SDK. `src/qrcodegen.c` is [Project Nayuki's](https://www.nayuki.io/page/qr-code-generator-library), under the MIT as well.
