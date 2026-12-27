/* SPDX-License-Identifier: MIT
 *
 * netplay.h, version 1: a small, neutral way for a game to let a plugin provide its online play.
 *
 * The game keeps its rooms, its players and its protocol. A provider finds rooms, says who a player is, and carries
 * the game's datagrams. The game never learns which network that is, and with no provider it plays as it always did.
 * This one header is all a game needs. It has no library and no dependency.
 *
 * A game takes part in one of two ways, or both (NetplayGame.shape):
 *   NETPLAY_ROOMS    players host for each other: the provider lists rooms and carries datagrams between players
 *   NETPLAY_SERVER   players connect to a server: the provider gives its address and a pass that proves who the player is
 *
 * How the two meet: the provider's library exports netplay_provider (below). The game loads the library that the
 * environment variable NETPLAY_PROVIDER names, which is how a launcher brings its network along, or one from a place of
 * its own. A game with a plugin system may instead hand NetplayGame to a plugin its own way.
 *
 * Rules, for both sides:
 *   - Every table and struct starts with its size. Version 1 only ever grows, at the end: check the size before using
 *     something newer than what you were built with.
 *   - Any function in a table may be NULL: that side does not do it.
 *   - Texts are UTF-8 and end with a zero. What is handed to a function is valid until it returns: copy what you keep.
 *   - Nothing here may wait on the network. Answers come later, through the other table.
 *   - The game calls the provider from one thread at a time. The provider may call the game from any thread. */
#ifndef NETPLAY_H
#define NETPLAY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define NETPLAY_VERSION 1

enum { NETPLAY_ROOMS = 1, NETPLAY_SERVER = 2 }; /* NetplayGame.shape */

/* Where a datagram goes or comes from, as the game sees it. A provider makes up one address per player, which stays the
 * same, and the game uses it like any other. Its port means nothing. */
typedef struct NetplayAddress {
    uint8_t ip[4]; /* in written order: 192, 168, 1, 20 */
    uint16_t port;
    uint16_t zero;
} NetplayAddress;

/* A room, as those outside it see it. */
typedef struct NetplayRoom {
    uint32_t size;
    uint32_t players;
    uint32_t max_players;
    uint32_t hidden;       /* 1: nobody finds it by searching; an invitation still opens it */
    const char *name;      /* what players read */
    const uint8_t *data;   /* the game's own description of it (map, mode), carried as it is: at most 200 bytes */
    uint32_t data_size;
    NetplayAddress host;   /* in a room that was found: where the game connects. The first datagram to it is the way in:
                            * send nothing to a room the player did not choose */
} NetplayRoom;

/* The player on this computer, or one who wants to come in. */
typedef struct NetplayPlayer {
    uint32_t size;
    uint32_t proven;       /* 1: the provider vouches for the name. 0: it does not know them, and name and id are "" */
    char name[48];
    char id[64];           /* stays the same when the name changes: keep bans and scores under it. "" when not known, or
                            * not yet */
} NetplayPlayer;

/* A server to play on. */
typedef struct NetplayServer {
    uint32_t size;
    uint32_t ready;        /* 0: not yet, ask again; 1: use it; 2: there is none (nobody is signed in, the player chose no
                            * server, or the network says no) */
    char address[256];     /* "https://play.example.net:7000" */
    char pass[1024];       /* sent to that server as it is, never kept or logged; ask again before each connection */
} NetplayServer;

enum {                     /* why a join ended: NetplayGame.join_failed */
    NETPLAY_UNREACHABLE = 1,
    NETPLAY_REFUSED = 2,
    NETPLAY_FULL = 3,
    NETPLAY_OTHER_VERSION = 4,
    NETPLAY_GONE = 5
};

/* A line of a leaderboard, or of a match's result. */
typedef struct NetplayScore {
    uint32_t size;
    uint32_t place;            /* 1 is the best. 0 in a result */
    int64_t score;
    int64_t also[4];           /* other numbers shown beside it (deaths, laps), or 0 */
    int64_t when;              /* Unix seconds. 0 in a result */
    char name[48];
    char id[64];               /* NetplayPlayer.id, in a result; where it has none, the name says who it is. "" in the rows of
                                * a leaderboard, which tell nobody's */
    uint8_t info[64];          /* the game's own, carried as it is: the first info_size */
    uint32_t info_size;
    uint32_t me;               /* 1: the player on this computer */
} NetplayScore;

enum {                     /* which rows of a leaderboard. The places are always those on the whole board */
    NETPLAY_SCORES_ALL = 0,
    NETPLAY_SCORES_FRIENDS = 1,   /* the player and their friends */
    NETPLAY_SCORES_AROUND_ME = 2  /* the player in the middle: first is not looked at */
};

/* What the game offers. It stays valid until the provider's stop returned. */
typedef struct NetplayGame {
    uint32_t size;
    uint32_t version;          /* NETPLAY_VERSION */
    void *ctx;                 /* given back in every call */
    const char *id;            /* the game, in lower case: "examplegame" */
    const char *build;         /* players meet only with the same build: "1.4.0" */
    uint32_t shape;            /* NETPLAY_ROOMS, NETPLAY_SERVER or both */
    uint32_t max_players;
    const char *data_folder;   /* where the provider may keep files */

    void (*log)(void *ctx, const char *line);
    /* The signed-in player changed (or signed out): the game may ask NetplayProvider.player again. */
    void (*player_changed)(void *ctx);

    /* NETPLAY_ROOMS */
    /* The answer to search. Rooms may be added in later calls with the same request. */
    void (*rooms_found)(void *ctx, uint32_t request, const NetplayRoom *rooms, uint32_t count);
    /* The player chose this room outside the game, or accepted an invitation: join it now. What is not known of it is 0
     * or empty; host is always there. */
    void (*join_room)(void *ctx, const NetplayRoom *room);
    void (*join_failed)(void *ctx, NetplayAddress host, uint32_t why);
    /* Sends a datagram from the game's own socket, untouched. 1 when sent. */
    int (*send)(void *ctx, const uint8_t *data, uint32_t length, NetplayAddress to);

    /* NETPLAY_SERVER */
    /* The player chose this server outside the game: play there. */
    void (*join_server)(void *ctx, const char *address);

    /* The answer to scores: these rows, of total there are (players on the board, or friends on it). rows NULL: they could not be had. */
    void (*scores_found)(void *ctx, uint32_t request, const NetplayScore *rows, uint32_t count, uint32_t total);
    /* What became of the player's line in a result the game reported for this board: counts 1, or 0 when it does not,
     * since the other players' games said something else. It can take a minute or two. */
    void (*counted)(void *ctx, const char *board, int counts);

    /* What networks gave this game to be known by, with a space between them, or NULL. None is a secret. A provider takes
     * its own network's and leaves the rest. */
    const char *keys;
    /* The address of the server that keeps this game's leaderboards: "https://records.example.net". NULL: the server the
     * game is on has them, or the one that the network knows for this game, or there are none. */
    const char *records;
} NetplayGame;

enum {                     /* what NetplayProvider.inbound did with a datagram */
    NETPLAY_PASS = 0,      /* the game reads it as it came */
    NETPLAY_TAKEN = 1,     /* it was the provider's: the game never sees it */
    NETPLAY_REPLACED = 2   /* the game reads what is in out, as if it came from *from */
};

/* What the provider does. */
typedef struct NetplayProvider {
    uint32_t size;
    uint32_t version;          /* NETPLAY_VERSION */
    void *user;                /* given back in every call */
    const char *name;          /* what players read: "Play on <name>" */

    /* The game's own UDP socket is there, on this port (0: it has none). Once, and before anything below but player,
     * open_page and tick. */
    void (*start)(void *user, uint16_t port);
    /* Last of all. Nothing of the provider runs once it returned. */
    void (*stop)(void *user);
    /* Every few milliseconds, from the beginning, and while the game loads too if it can. The provider calls the game
     * from here, but for send, which may come from any of these. */
    void (*tick)(void *user);

    /* 1 and *out filled in when a player is signed in, else 0. One who signed in before has their name from the very
     * beginning; when more is known, player_changed says so. */
    int (*player)(void *user, NetplayPlayer *out);
    /* The player wants to sign in, see friends, or invite someone. 1 when the provider shows something of its own, in
     * the game or in the browser. */
    int (*open_page)(void *user, const char *page); /* "account", "friends", "invite" */

    /* NETPLAY_ROOMS */
    /* Answered with NetplayGame.rooms_found and the same request. 0: search the local network instead. */
    int (*search)(void *user, uint32_t request);
    /* The room this computer hosts, each time something about it changes; NULL when it closed. What the game tells the
     * players right after that still goes out. */
    void (*hosting)(void *user, const NetplayRoom *room);
    /* May the one at from come into this computer's room? 1 and who they are, or 0. In a room of somebody else's, its
     * host's address tells who they are. */
    int (*admit)(void *user, NetplayAddress from, NetplayPlayer *who);
    /* The one at who left this computer's room, or was put out of it (kicked). In a room of somebody else's, who is its
     * host: the player left the room. What the game sends them right after that, a goodbye for one, still goes out. */
    void (*left)(void *user, NetplayAddress who, int kicked);
    /* A datagram came to the game's socket. Returns NETPLAY_PASS, NETPLAY_TAKEN or NETPLAY_REPLACED. */
    int (*inbound)(void *user, const uint8_t *data, uint32_t length, NetplayAddress *from, uint8_t *out,
                   uint32_t out_size, uint32_t *out_length);
    /* The game sends a datagram. 1: the provider sent it. 0: the game sends it itself. */
    int (*outbound)(void *user, const uint8_t *data, uint32_t length, NetplayAddress to);

    /* NETPLAY_SERVER */
    /* The server to play on, and a pass for it. address NULL: the player's choice. Quick: with ready 0, ask again. */
    void (*server)(void *user, const char *address, NetplayServer *out);
    /* The game is on this server now; NULL: it left. Friends see it, and can follow. */
    void (*playing_on)(void *user, const char *address);

    /* Leaderboards, whatever the shape */
    /* A match ended like this. In a room every player's game reports the whole result, with the same text for match, and
     * another for each match in this room: the provider decides from that what counts. It may be reported when the room
     * is closed, but before the next one. match NULL: the player played alone, and results is their own line. */
    void (*report)(void *user, const char *board, const char *match, const NetplayScore *results, uint32_t count);
    /* Up to 100 rows from this place on, answered with NetplayGame.scores_found and the same request. which:
     * NETPLAY_SCORES_*. 0: there are no leaderboards. */
    int (*scores)(void *user, uint32_t request, const char *board, uint32_t which, uint32_t first, uint32_t count);
} NetplayProvider;

/* A provider's library exports this. It returns its table, or NULL when it cannot serve this game. */
#if defined(_WIN32)
#define NETPLAY_EXPORT __declspec(dllexport)
#else
#define NETPLAY_EXPORT __attribute__((visibility("default")))
#endif
typedef const NetplayProvider *(*NetplayProviderFn)(const NetplayGame *game);
#define NETPLAY_PROVIDER_SYMBOL "netplay_provider"
#define NETPLAY_PROVIDER_VARIABLE "NETPLAY_PROVIDER"

#ifdef __cplusplus
}
#endif
#endif
