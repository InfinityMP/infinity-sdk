// SPDX-License-Identifier: MIT
// For this kit's own tests, and an example of rules that [[route]] can't describe: the game must see the server's real
// address, since the server tells it that one too, and an answer to a question about the player's router says inside to
// which of two servers it was sent.
#pragma once
#include "infinity_switch.h"

#define FIRST 0xC6336401u   // 198.51.100.1 and .2
#define SECOND 0xC6336402u
#define PORT 10025
#define OTHER_PORT 10125

enum { NAME_FIRST = NAME_SERVER + 1, NAME_SECOND };

static _Bool same_text(const char *a, const char *b) { return (a = skip(a, b)) && !*a; }

static int name_rule(const char *name) {
    const char *s = name;
    while ((*s >= '0' && *s <= '9') || *s == '.') s++;
    if (!*s) return *name ? NAME_NUMERIC : NAME_REFUSED;
    return same_text(name, "lobby.example-game.com") ? NAME_SERVER : same_text(name, "nat1.example-game.com") ? NAME_FIRST
           : same_text(name, "nat2.example-game.com") ? NAME_SECOND : NAME_REFUSED;
}
static u32 name_address(Endpoint server, int rule) { return rule == NAME_FIRST ? FIRST : rule == NAME_SECOND ? SECOND : server.ip; }

static _Bool tcp_out(Endpoint server, Endpoint *to) {
    if (to->ip != server.ip) return 0;
    if (to->port == 443) to->port = server.port;
    return 1;
}
static _Bool udp_out(Endpoint server, Endpoint *to) {
    const _Bool second = to->ip == SECOND;
    if (!second && to->ip != FIRST) return 0;
    *to = (Endpoint){server.ip, (u16)(server.port + (to->port == OTHER_PORT) + (second ? 2 : 0))};
    return 1;
}
static _Bool udp_in(Endpoint server, Endpoint *from, u8 *data, i64 size) {
    if (from->ip != server.ip || from->port < server.port || from->port > server.port + 3) return 0;
    const int n = from->port - server.port;
    *from = (Endpoint){n & 2 ? SECOND : FIRST, n & 1 ? OTHER_PORT : PORT};
    for (int i = 0; size >= 16 && i < 4; i++) data[12 + i] = (u8)(from->ip >> (24 - 8 * i));  // the address that was asked
    return 1;
}
