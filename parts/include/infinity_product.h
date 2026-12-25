/* SPDX-License-Identifier: MIT
 *
 * infinity_product.h: the names your mod is released as. The update part and the updater program are built with them:
 * give them to the compiler (-DINFINITY_PRODUCT_ID="\"examplemp\"" ...), the same ones for both. parts.py makes the flags.
 * They are compiled in, and in no file beside the mod. No setting on a player's computer changes the key; and the one that
 * changes where releases come from (<ENV>_UPDATE_API, for tests) names another host only for a mod with a key, whose
 * packages are checked against it wherever they come from. Without a key it can name this computer alone. */
#ifndef INFINITY_PRODUCT_H
#define INFINITY_PRODUCT_H

/* Lowercase: mods/<id>, <id>-updater, <id>-mod-<version>.zip, .<id>-update, the first line of SHA256SUMS. */
#ifndef INFINITY_PRODUCT_ID
#define INFINITY_PRODUCT_ID "example"
#endif
/* The name players read. */
#ifndef INFINITY_PRODUCT_NAME
#define INFINITY_PRODUCT_NAME "Example"
#endif
/* The GitHub repository of its releases, "owner/name". */
#ifndef INFINITY_PRODUCT_REPO
#define INFINITY_PRODUCT_REPO "example/example"
#endif
/* What its environment variables start with, without the underscore: <ENV>_UPDATE_API, for a test's releases. */
#ifndef INFINITY_PRODUCT_ENV
#define INFINITY_PRODUCT_ENV "EXAMPLE"
#endif
/* The public half of the key its releases are signed with, "kid:base64url". "": they are not signed, and the updater can
 * only tell that a package arrived whole, not who made it. */
#ifndef INFINITY_PRODUCT_RELEASE_KEY
#define INFINITY_PRODUCT_RELEASE_KEY ""
#endif

#endif
