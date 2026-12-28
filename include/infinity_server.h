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
    const char *game;               /* the game's id: "examplegame", 3 to 24 of a-z and 0-9. NULL when the secret_key says it */
    const char *version;
    const char *address;            /* the public address players connect to: passes are made out to it, and the list says
                                       it to them. "https://play.example.net:7000" */
    const char *key_file;           /* a file this server keeps for itself, "server.key", made on the first start. Without a
                                       secret_key its key is in there: keep a copy, and let nobody else read it. The
                                       server's own accounts and the network's keys are kept beside it. Two servers never
                                       share one */
    const char *identity;           /* NULL: INFINITY_IDENTITY of its environment, else Infinity */
    const char *beholder;           /* NULL: INFINITY_BEHOLDER of its environment, else Infinity */
    const char *records;            /* the address of the game's records server, for infinity_server_report. NULL: there is
                                       none, as for a server that keeps its leaderboards itself (docs/records.md) */
    void (*log)(void *user, const char *line);
    void *user;
    const char *secret_key;         /* your app's secret, from its page: "secret_examplegame_...". A server that has it is an
                                       official one, wherever it runs, and all of yours have the same. So it is never in
                                       the code, nor in anything players get: read it from a file or the environment. NULL
                                       or "": the server makes a key for itself, in key_file. That does for infinity-dev,
                                       and for servers that players run when the app allows it */
} InfinityServerConfig;

/* INFINITY_E_ARGUMENT: the log says what is wrong. It also says when the network does not list this server, or gives
 * players no pass for it. */
INFINITY_API int infinity_server_open(const InfinityServerConfig *config, InfinityServer **out);
/* Takes the server off the list, so it may take a few seconds. */
INFINITY_API void infinity_server_close(InfinityServer *server);

typedef struct InfinityPlayer {
    uint32_t size;
    char name[32];
    char id[64];                    /* keep saves, scores and bans under this, never under the name */
    int64_t until;                  /* when the pass ends, in Unix seconds */
    uint32_t own;                   /* 1: an account of this server's own. Its id is never an Infinity one, but its name
                                       may be the same as an Infinity player's: show which it is */
    uint32_t platform;              /* what they play on, as in InfinityPeer: 1 a PC, 2 a Switch, 3 a PlayStation 5, 0 not known */
} InfinityPlayer;

/* Who brings this pass: INFINITY_OK, or INFINITY_E_REFUSED when it is not good, not for this server or out of date.
 * Checked here, with no call to the network, so players get in even while Infinity is down. INFINITY_WAIT: the network's
 * keys are on their way, which is so for a moment after the very first start: ask again, for some seconds at most.
 *
 * With INFINITY_OWN_ACCOUNTS a pass can also be for an account of the server's own, which is made here when its player
 * asked for that. Tell the player's game what came of it: INFINITY_E_REFUSED: the PIN is wrong, or the name taken when
 * they wanted a new account. INFINITY_E_GONE: there is no account of this name. INFINITY_E_FULL: too many wrong PINs for
 * this name, or too many new accounts: in a minute. */
INFINITY_API int infinity_check(InfinityServer *server, const char *pass, InfinityPlayer *out);

/* For the server's own accounts, by InfinityPlayer.id. They are in a file beside the key's, ending in .accounts, with no
 * PIN in it. A short PIN can be guessed by whoever has the file, though: keep it as safe as the key, and copy it too.
 *
 * reset: the player forgot the PIN, or somebody else knows it. The next one who makes an account of this name gets this
 * one, with the PIN they choose, so tell the player at once. remove: forgets the account. Whoever plays with it now
 * comes out of infinity_gone. INFINITY_E_GONE: there is no such account. */
INFINITY_API int infinity_own_reset(InfinityServer *server, const char *id);
INFINITY_API int infinity_own_remove(InfinityServer *server, const char *id);

/* The player who brought this pass plays here until infinity_left, which takes InfinityPlayer.id. While they do, the
 * network is asked now and then whether they still may. One player is here once, however often they connect. */
INFINITY_API int infinity_entered(InfinityServer *server, const char *pass);
INFINITY_API int infinity_left(InfinityServer *server, const char *id);
/* The next player who may no longer play (banned, or the account is gone): 1, or 0 when there is none. Put them out: they
 * need no infinity_left, and the passes they have are refused from now on. When the network says that of everybody at
 * once, it is not believed. */
INFINITY_API int infinity_gone(InfinityServer *server, InfinityPlayer *out);

/* Which of those who play here (infinity_entered) are friends of this one: how many, and the first cap of them in out.
 * Friends who play elsewhere are not told: that is not this server's business. Ask when you need it. It is known a moment
 * after somebody came in, and is as the network said then. INFINITY_E_GONE: this one does not play here. */
INFINITY_API int infinity_server_friends(InfinityServer *server, const char *id, InfinityPlayer *out, uint32_t cap);

/* For a protocol that asks who somebody is again and again: a pass is long, and good for ten minutes. A ticket is 32
 * letters, digits, dashes and underscores, for a player who is here. Give it to their game. It is good until infinity_left
 * or infinity_gone takes them out, or the server stops, and is the same however often you ask. INFINITY_E_GONE: this one
 * does not play here. */
INFINITY_API int infinity_ticket(InfinityServer *server, const char *id, char out[33]);
/* Who brings this ticket: INFINITY_OK, or INFINITY_E_REFUSED. */
INFINITY_API int infinity_ticket_check(InfinityServer *server, const char *ticket, InfinityPlayer *out);

/* Whether somebody may do something once more, against floods: 1, and it counts, or 0: not now. They may burst times at
 * once, and then per_minute times a minute. what: "join". who: their IP address, with a port or without, or whatever
 * else names them. All the IPv6 addresses of one home are one. */
INFINITY_API int infinity_allow(InfinityServer *server, const char *what, const char *who, uint32_t burst,
                                uint32_t per_minute);

/* Lists the server, or changes what the list says: call it as often as you like. Renewed by itself until
 * infinity_server_close. INFINITY_E_ARGUMENT: no name, a region that is not letters, digits and dashes, details that
 * are not as below, or an address that is not public, which the list does not take. */
typedef struct InfinityServerInfo {
    uint32_t size;
    uint32_t players;
    uint32_t max_players;
    uint32_t zero;
    const char *name;
    const char *region;             /* "eu-west", or NULL */
    const char *details;            /* NULL, or what else players and pages should know: a JSON object of at most 8 names,
                                       each with a number, true, false or a short text, and 200 bytes in all:
                                       {"map":"harbour","rooms":3}. Your game reads it in InfinityListing.data */
} InfinityServerInfo;
INFINITY_API int infinity_announce(InfinityServer *server, const InfinityServerInfo *info);

/* The result of a match, for a leaderboard that takes this server's word (the board's keeper knows it by the id the log
 * shows at the start). match: another text for each match, also after a restart: a result sent twice counts once.
 * Players with an account of the server's own are left out, and so is one this server never checked a pass of. While the
 * records server does not answer it is kept and sent again, for as long as the server runs. INFINITY_E_REFUSED: there is no
 * records server, or too much waits already. */
typedef struct InfinityServerResult {
    uint32_t size;
    uint32_t info_size;
    char id[64];                    /* InfinityPlayer.id */
    int64_t score;
    int64_t also[4];                /* other numbers shown beside it, kept by the same rule (deaths, laps), or 0 */
    uint8_t info[64];               /* the game's own, shown back in InfinityScore: the first info_size */
} InfinityServerResult;
INFINITY_API int infinity_server_report(InfinityServer *server, const char *board, const char *match,
                                        const InfinityServerResult *results, uint32_t count);

#ifdef __cplusplus
}
#endif
#endif
