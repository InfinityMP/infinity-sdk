/* SPDX-License-Identifier: MIT
 *
 * infinity_switch.h: what a game's own file, game.h, is written with. Most games need none: patch.toml says it all.
 *
 * Write one, beside patch.toml, for either of these:
 *
 *   A token of its own: the game's server wants the pass inside something else, such as a JSON Web Token. In patch.toml,
 *   sign_in = "token", and here
 *       static u32 game_token(const Pass *pass, char *out, u32 room);
 *   which writes it and returns its length. 0: it can't be made, and the game is told that nobody could sign in.
 *
 *   Rules of its own: names and ports that the [[route]] tables can't describe. Leave those out of patch.toml, and write all
 *   five here:
 *       static int   name_rule(const char *name);
 *       static u32   name_address(Endpoint server, int rule);
 *       static _Bool tcp_out(Endpoint server, Endpoint *to);
 *       static _Bool udp_out(Endpoint server, Endpoint *to);
 *       static _Bool udp_in(Endpoint server, Endpoint *from, u8 *data, i64 size);
 *   They are explained below. src/routes.h is what they do for the tables, and a good start.
 *
 * All of it is plain C with no library and no system calls: it runs inside the game, and in the tests on your computer. */
#ifndef INFINITY_SWITCH_H
#define INFINITY_SWITCH_H

typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef long long i64;

/* An IPv4 address and a port, as numbers: {0xC6336401, 443} is 198.51.100.1:443. */
typedef struct { u32 ip; u16 port; } Endpoint;

/* With sign_in = "seat": the UDP port where the server answers the question about the player's router, when that has a port of
 * its own (`natPort` in the seat server's status). 0: it says none, or isn't known yet. For udp_out and udp_in. */
__attribute__((unused)) static u16 nat_port;

/* What name_rule says of a name that the game looks up:
 *   NAME_REFUSED   nobody may be reached under it. The rule for every name you don't know
 *   NAME_NUMERIC   it is an address written in digits already, and stays as it is
 *   NAME_SERVER    your server. Any number from here on is yours to use: name_address gets it, and gives the address
 *                  that the game is told
 *
 * The game may be told any address, as long as tcp_out, udp_out and udp_in know it. Those from 198.51.100.1 to .254 belong
 * to nobody on the internet. With one of them the game never takes your server for another player at the same address, who
 * may well be there: somebody who runs a server at home.
 *
 * tcp_out: where a connection really goes. Change `to`, which is where the game wants to go. 0: it is refused. Refuse all
 * that isn't your server, or the game may still reach somebody else.
 *
 * udp_out: the same for a packet. 0: not for your server, and it is sent unchanged. Players' packets to each other come
 * through here too.
 *
 * udp_in: the way back. 1: `from` was your server, and is now the address that the game sent to. The packet may be changed,
 * but not its size. */
enum { NAME_REFUSED, NAME_NUMERIC, NAME_SERVER };

/* ---- Texts ---- */

/* Always ends with a zero. What doesn't fit is left out, and makes it `full`: look at that before you use it. */
typedef struct { char *at; u32 size, cap; _Bool full; } Text;

static inline Text text_in(char *to, u32 cap) { to[0] = 0; return (Text){to, 0, cap, 0}; }
static inline void add_char(Text *t, char c) {
    if (t->size + 1 >= t->cap) { t->full = 1; return; }
    t->at[t->size++] = c, t->at[t->size] = 0;
}
static inline void add(Text *t, const char *s) { while (*s) add_char(t, *s++); }
/* In base 10 or 16, with zeros in front until it has that many digits. */
static inline void add_number(Text *t, u64 value, u32 base, u32 digits) {
    char all[24];
    u32 n = 0;
    do all[n++] = "0123456789abcdef"[value % base], value /= base; while (value || n < digits);
    while (n) add_char(t, all[--n]);
}
/* Base64 for web addresses, without "=". */
static inline void add_base64(Text *t, const u8 *data, u32 size) {
    static const char letters[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    for (u32 i = 0; i < size; i += 3) {
        const u32 left = size - i, v = (u32)data[i] << 16 | (left > 1 ? (u32)data[i + 1] << 8 : 0) | (left > 2 ? data[i + 2] : 0);
        for (u32 k = 0; k < (left > 2 ? 4 : left + 1); k++) add_char(t, letters[v >> (18 - 6 * k) & 63]);
    }
}

/* What follows `prefix` at the start of `s`. NULL: it starts with something else. */
static inline const char *skip(const char *s, const char *prefix) {
    while (*prefix) if (*s++ != *prefix++) return 0;
    return s;
}
static inline u64 number_of(const char *digits) {
    u64 n = 0;
    while (*digits >= '0' && *digits <= '9') n = n * 10 + (u64)(*digits++ - '0');
    return n;
}

/* A text without escapes, or a whole number, from JSON that is one object. 0: it isn't there, or doesn't fit. */
static inline _Bool json_value(const char *json, const char *name, char *out, u32 cap) {
    for (const char *s = json; *s; s++) {
        const char *v;
        if (*s != '"' || !(v = skip(s + 1, name)) || *v++ != '"') continue;
        while (*v == ' ') v++;
        if (*v++ != ':') continue;
        while (*v == ' ') v++;
        const _Bool quoted = *v == '"';
        Text t = text_in(out, cap);
        for (v += quoted; *v && (quoted ? *v != '"' : *v >= '0' && *v <= '9'); v++) {
            if (*v == '\\') return 0;
            add_char(&t, *v);
        }
        return t.size && !t.full && (!quoted || *v == '"');
    }
    return 0;
}

/* ---- The player ---- */

/* Infinity's word on who the player is, made out to the one server that they play on, and good for minutes. */
typedef struct {
    const char *text;    /* the pass itself. Your server checks it: infinity_check in infinity_server.h */
    const char *claims;  /* what it says, as JSON. json_value(pass->claims, "iat", ...) is when it was made, in Unix seconds */
    const char *name;    /* the gamertag */
    const char *uid;     /* the account, 32 hexadecimal digits */
    char *work;          /* room to build in, wiped afterwards */
    u32 work_size;
} Pass;

/* The number that the game knows its player by: 60 bits of the account, the top one set, and the lowest three left for more
 * players on one console. GetNetworkServiceAccountId gives the game the same one. */
static inline u64 account_number(const char *uid) {
    u64 n = 0;
    for (int i = 0; i < 16; i++) n = n << 4 | (u64)(uid[i] <= '9' ? uid[i] - '0' : uid[i] - 'a' + 10);
    return (n >> 4 | 1ull << 59) & ~7ull;
}

#endif
