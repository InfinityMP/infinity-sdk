/* SPDX-License-Identifier: MIT
 *
 * infinity_server.h, version 1: what a game's own server needs. It checks who players are and lists the server.
 *
 * A server in another language can do the same with a few HTTPS calls: docs/protocol.md. The rules are those of
 * infinity.h: nothing waits on the network, every struct starts with its size, any thread. */
#ifndef INFINITY_SERVER_H
#define INFINITY_SERVER_H

#include "infinity.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct InfinityServer InfinityServer;

typedef struct InfinityServerConfig {
    uint32_t size;
    uint32_t flags;                 /* 0, or INFINITY_OWN_ACCOUNTS: this server also keeps name-and-PIN accounts */
    const char *game;               /* "examplegame" */
    const char *version;
    const char *address;            /* the public address players connect to, exactly: passes are made out to it */
    const char *key_file;           /* made on the first start. It is what makes this server official: keep a copy. Its
                                       own accounts are kept beside it */
    const char *identity;           /* NULL: Infinity */
    const char *beholder;           /* NULL: Infinity */
    void (*log)(void *user, const char *line);
    void *user;
} InfinityServerConfig;

INFINITY_API int infinity_server_open(const InfinityServerConfig *config, InfinityServer **out);
INFINITY_API void infinity_server_close(InfinityServer *server);

typedef struct InfinityPlayer {
    uint32_t size;
    char name[32];
    char id[64];                    /* keep saves, scores and bans under this, never under the name */
    int64_t until;                  /* when the pass ends, in Unix seconds */
    uint32_t own;                   /* 1: an account of this server's own. Its id is never an Infinity one */
    uint32_t zero;
} InfinityPlayer;

/* Who brings this pass: INFINITY_OK, or INFINITY_E_REFUSED when it is not good, not for this server or out of date.
 * Checked here, with no call to the network, so players get in even while Infinity is down. */
INFINITY_API int infinity_check(InfinityServer *server, const char *pass, InfinityPlayer *out);

/* The player who brought this pass plays here until infinity_left. While they do, the network is asked now and then
 * whether they still may. */
INFINITY_API int infinity_entered(InfinityServer *server, const char *pass);
INFINITY_API int infinity_left(InfinityServer *server, const char *id);
/* The next player who may no longer play (banned, or the account is gone): 1, or 0 when there is none. */
INFINITY_API int infinity_gone(InfinityServer *server, InfinityPlayer *out);

/* Lists the server, or changes what the list says. Renewed by itself until infinity_server_close. */
INFINITY_API int infinity_announce(InfinityServer *server, const char *name, const char *region, uint32_t players,
                                   uint32_t max_players);

/* The result of a match, for a leaderboard that takes this server's word. match: another text for each match, so that a
 * result sent twice counts once. Players with an account of the server's own are left out. */
typedef struct InfinityServerResult {
    uint32_t size;
    uint32_t info_size;
    char id[64];                    /* InfinityPlayer.id */
    int64_t score;
    uint8_t info[64];
} InfinityServerResult;
INFINITY_API int infinity_server_report(InfinityServer *server, const char *board, const char *match,
                                        const InfinityServerResult *results, uint32_t count);

#ifdef __cplusplus
}
#endif
#endif
