/* SPDX-License-Identifier: MIT
 *
 * infinity.h, version 1: accounts, friends, invitations, rooms and servers for any multiplayer game.
 *
 * A game that already speaks netplay.h needs none of this: the ready-made Infinity plugin does it all. Use this header
 * when you write your own game or plugin.
 *
 * The whole of it, each frame:
 *     InfinityEvent e;
 *     while (infinity_poll(inf, &e)) { ... what changed ... }
 *
 * Rules:
 *   - No call waits on the network, so all of them are safe on the game's thread. What they start is answered by an
 *     event. Reading functions copy the state as it is now.
 *   - Every function may be called from any thread.
 *   - Every struct starts with its size: set it to sizeof before the call. Version 1 only ever grows, at the end.
 *   - Functions that act return INFINITY_OK or an INFINITY_E_*. Functions that fill a list return how many there are,
 *     and write at most cap of them.
 *   - Texts are UTF-8 and end with a zero.
 *   - The game never sees a password, a PIN or an account key. There is no function that gives one. */
#ifndef INFINITY_H
#define INFINITY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32) && defined(INFINITY_SHARED)
#define INFINITY_API __declspec(dllimport)
#else
#define INFINITY_API
#endif

#define INFINITY_VERSION 1

typedef struct Infinity Infinity;

enum {
    INFINITY_OK = 0,
    INFINITY_WAIT = 1,              /* started; an event tells when it is ready */
    INFINITY_E_ARGUMENT = -1,
    INFINITY_E_SIGNED_OUT = -2,     /* needs a signed-in player */
    INFINITY_E_OFFLINE = -3,        /* the network does not answer */
    INFINITY_E_REFUSED = -4,        /* the network said no: InfinityEvent.text says why, in words for the player */
    INFINITY_E_VERSION = -5,        /* another version of the game */
    INFINITY_E_FULL = -6,
    INFINITY_E_GONE = -7,           /* the room, server or player is not there any more */
    INFINITY_E_UNREACHABLE = -8,    /* no path to the host, not even through the relay */
    INFINITY_E_UPDATE = -9          /* this game must be updated to play online */
};

/* ---- Start and stop ------------------------------------------------------------------------------------------- */

typedef struct InfinityConfig {
    uint32_t size;
    uint32_t flags;                 /* 0 */
    const char *game;               /* the game's id on the network: "examplemp" */
    const char *version;            /* players meet only with the same one: "1.4.0" */
    const char *data_folder;        /* a folder this game may write to */
    const char *identity;           /* NULL: Infinity. Another network's Identity service, or infinity-dev's */
    const char *beholder;           /* NULL: Infinity. The same, for the list of rooms and servers */
    void (*log)(void *user, const char *line); /* may be NULL; may come from any thread; never holds a secret */
    void *user;
} InfinityConfig;

/* Starts it. When the Infinity Launcher or another Infinity game signed the player in on this computer, they are signed
 * in here too. */
INFINITY_API int infinity_open(const InfinityConfig *config, Infinity **out);
/* Leaves the room and stops. Nothing of it runs once it returned. */
INFINITY_API void infinity_close(Infinity *inf);
INFINITY_API uint32_t infinity_version(void);

/* ---- Events --------------------------------------------------------------------------------------------------- */

enum {                              /* InfinityEvent.kind                 and what else is in it */
    INFINITY_EV_ACCOUNT = 1,        /* infinity_account changed */
    INFINITY_EV_FRIENDS = 2,        /* infinity_friends changed */
    INFINITY_EV_INVITE = 3,         /* an invitation came: name (who), id */
    INFINITY_EV_LISTINGS = 4,       /* infinity_listings changed, or error */
    INFINITY_EV_ROOM = 5,           /* infinity_room changed: hosting, joined, left, or error */
    INFINITY_EV_PEER_JOINED = 6,    /* peer, name */
    INFINITY_EV_PEER_LEFT = 7,      /* peer, name, text (why) */
    INFINITY_EV_PASS = 8,           /* infinity_server_pass has one for text (the server), or error */
    INFINITY_EV_PLAY = 9            /* the player chose this outside the game: id (give it to infinity_join), or text
                                       (a server's address) */
};

typedef struct InfinityEvent {
    uint32_t size;
    uint32_t kind;
    int32_t error;                  /* INFINITY_OK, or what went wrong */
    uint32_t peer;
    char id[64];
    char name[32];
    char text[256];
} InfinityEvent;

/* The next event: 1, or 0 when there is none. */
INFINITY_API int infinity_poll(Infinity *inf, InfinityEvent *out);

/* ---- Account -------------------------------------------------------------------------------------------------- */

enum {                              /* InfinityAccount.state */
    INFINITY_SIGNED_OUT = 0,
    INFINITY_SIGN_IN_OPEN = 1,      /* show code and url (as a QR code too): the player confirms in a browser */
    INFINITY_CHOOSE_NAME = 2,       /* a new player: ask for a gamertag (name holds a suggestion), infinity_sign_in_name */
    INFINITY_SIGNED_IN = 3,
    INFINITY_ACCOUNT_HELD = 4       /* cannot play: message says why, in words for the player */
};

typedef struct InfinityAccount {
    uint32_t size;
    uint32_t state;
    uint32_t online;                /* 0: signed in, but the network does not answer right now */
    char name[32];                  /* the gamertag */
    char id[64];                    /* the account: stays the same when the gamertag changes */
    char avatar_url[256];
    char code[16];
    char url[256];
    char message[256];
} InfinityAccount;

INFINITY_API int infinity_account(Infinity *inf, InfinityAccount *out);
/* Starts a sign-in in the player's browser. Not needed when the Launcher signed them in. */
INFINITY_API int infinity_sign_in(Infinity *inf);
INFINITY_API int infinity_sign_in_name(Infinity *inf, const char *gamertag);
INFINITY_API int infinity_sign_in_cancel(Infinity *inf);
/* Signs out of every Infinity game on this computer. */
INFINITY_API int infinity_sign_out(Infinity *inf);

/* ---- Friends and invitations ---------------------------------------------------------------------------------- */

enum {                              /* InfinityFriend.state */
    INFINITY_FRIEND_OFFLINE = 0,
    INFINITY_FRIEND_ONLINE = 1,
    INFINITY_FRIEND_PLAYING = 2,
    INFINITY_FRIEND_ASKS_YOU = 3,   /* wants to be friends: infinity_friend_add accepts */
    INFINITY_FRIEND_ASKED = 4       /* you asked; no answer yet */
};

typedef struct InfinityFriend {
    uint32_t size;
    uint32_t state;
    uint32_t joinable;              /* plays this game where you can follow: give join to infinity_join */
    char name[32];
    char id[64];
    char avatar_url[256];
    char game[48];                  /* what they play, for the player to read */
    char join[64];
} InfinityFriend;

INFINITY_API int infinity_friends(Infinity *inf, InfinityFriend *out, uint32_t cap);
/* Asks to be friends, or accepts when they asked first. */
INFINITY_API int infinity_friend_add(Infinity *inf, const char *name);
/* Ends a friendship, or declines or takes back a request. */
INFINITY_API int infinity_friend_remove(Infinity *inf, const char *name);

typedef struct InfinityInvite {
    uint32_t size;
    char id[64];                    /* infinity_join takes it */
    char from[32];
    char text[128];                 /* the room's or server's name */
} InfinityInvite;

/* Invites a friend to the room or server this player is in. */
INFINITY_API int infinity_invite(Infinity *inf, const char *name);
INFINITY_API int infinity_invites(Infinity *inf, InfinityInvite *out, uint32_t cap);
INFINITY_API int infinity_invite_dismiss(Infinity *inf, const char *id);

/* ---- Finding rooms and servers -------------------------------------------------------------------------------- */

enum { INFINITY_LISTING_ROOM = 1, INFINITY_LISTING_SERVER = 2 };

typedef struct InfinityListing {
    uint32_t size;
    uint32_t kind;                  /* INFINITY_LISTING_* */
    uint32_t players;
    uint32_t max_players;
    uint32_t official;              /* a server of the game's own developer */
    uint32_t compatible;            /* the same version of the game */
    char id[64];                    /* infinity_join takes it */
    char name[64];
    char region[20];
    char version[36];
    char address[256];              /* a server's */
    uint8_t data[200];              /* a room's own description, as its host gave it */
    uint32_t data_size;
} InfinityListing;

/* Asks for the list again; INFINITY_EV_LISTINGS when it is there. Asking often is fine: it is fetched at most every
 * 10 seconds. */
INFINITY_API int infinity_browse(Infinity *inf);
INFINITY_API int infinity_listings(Infinity *inf, InfinityListing *out, uint32_t cap);

/* ---- Rooms: one player hosts, the others join ------------------------------------------------------------------ */

typedef struct InfinityRoomInfo {
    uint32_t size;
    uint32_t max_players;
    uint32_t players;               /* 0: those connected here. Else what the game counts (two on one screen, say) */
    uint32_t hidden;                /* 1: not listed; friends with an invitation or the code still get in */
    const char *name;
    const uint8_t *data;            /* the game's own description (map, mode): at most 200 bytes */
    uint32_t data_size;
} InfinityRoomInfo;

enum { INFINITY_ROOM_NONE = 0, INFINITY_ROOM_OPENING = 1, INFINITY_ROOM_HOSTING = 2, INFINITY_ROOM_JOINING = 3,
       INFINITY_ROOM_JOINED = 4 };

typedef struct InfinityRoom {
    uint32_t size;
    uint32_t state;                 /* INFINITY_ROOM_* */
    uint32_t me;                    /* this player's peer number; the host is always 1 */
    uint32_t peers;
    char id[64];
    char code[16];                  /* to read out or type: "K7Q2-M9XD" */
    char name[64];
    int32_t error;                  /* why the last one ended */
} InfinityRoom;

typedef struct InfinityPeer {
    uint32_t size;
    uint32_t peer;
    uint32_t relayed;               /* 1: through the relay, a little slower */
    uint32_t ping_ms;
    char name[32];                  /* proven: the network vouches for both */
    char id[64];
    uint8_t ip[4];                  /* the made-up address that stands for this player: infinity_outbound */
    uint16_t port;
    uint16_t zero;
} InfinityPeer;

/* Opens a room, or changes the one that is open. */
INFINITY_API int infinity_host(Infinity *inf, const InfinityRoomInfo *info);
/* A listing's, friend's or invitation's id, or a code the player typed. For a server, INFINITY_EV_PLAY names it. */
INFINITY_API int infinity_join(Infinity *inf, const char *id_or_code);
INFINITY_API int infinity_leave(Infinity *inf);
INFINITY_API int infinity_room(Infinity *inf, InfinityRoom *out);
INFINITY_API int infinity_peers(Infinity *inf, InfinityPeer *out, uint32_t cap);
/* The host only: out, and not back into this room. */
INFINITY_API int infinity_kick(Infinity *inf, uint32_t peer);

/* Packets, the simple way: the SDK has a socket of its own. Every packet is encrypted, comes from a proven player, and
 * may be lost or arrive out of order, as with UDP. */
enum { INFINITY_EVERYONE = 0, INFINITY_MAX_PACKET = 8192 };
INFINITY_API int infinity_send(Infinity *inf, uint32_t peer, const void *data, uint32_t length);
/* The next packet's length, and who sent it; 0 when there is none. */
INFINITY_API int infinity_receive(Infinity *inf, uint32_t *peer, void *out, uint32_t cap);

/* Packets, for a game with a UDP socket of its own (most existing games). Its players are then the made-up addresses in
 * InfinityPeer, and the game can keep its network code. Call infinity_use_socket first, before a room.
 *   infinity_inbound    for each datagram received: 0 the game's as it is, 1 taken, 2 read out instead, from ip and port
 *   infinity_outbound   for each datagram sent: 1 taken care of, 0 send it yourself
 *   infinity_next       until it returns 0: a datagram for the game's socket to send, to ip and port */
INFINITY_API int infinity_use_socket(Infinity *inf, uint16_t port);
INFINITY_API int infinity_inbound(Infinity *inf, const void *data, uint32_t length, uint8_t ip[4], uint16_t *port,
                                  void *out, uint32_t cap, uint32_t *out_length);
INFINITY_API int infinity_outbound(Infinity *inf, const void *data, uint32_t length, const uint8_t ip[4], uint16_t port);
INFINITY_API int infinity_next(Infinity *inf, void *out, uint32_t cap, uint8_t ip[4], uint16_t *port);

/* ---- Servers -------------------------------------------------------------------------------------------------- */

/* A pass that proves to this one server who the player is: INFINITY_OK and the pass, or INFINITY_WAIT and
 * INFINITY_EV_PASS later. It lasts minutes and is renewed by itself: ask again before each use. */
INFINITY_API int infinity_server_pass(Infinity *inf, const char *address, char *out, uint32_t cap);
/* The game plays there now, so friends see it and can follow; NULL: it left. */
INFINITY_API int infinity_playing_on(Infinity *inf, const char *address);

#ifdef __cplusplus
}
#endif
#endif
