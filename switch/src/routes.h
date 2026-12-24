// SPDX-License-Identifier: MIT
// The rules that infinity_switch.h describes, for a game whose patch.toml has [[route]] tables. build.py writes those into
// inf_config.h: INF_NAMES, INF_TCP and INF_UDP. Pure logic, no system calls.
//
// To the game, each route is an address that exists only inside it (TEST-NET-2, never a real host): 198.51.100.1 for the
// first, .2 for the second. So your server is never taken for another player at the same address, and two names that must
// be two servers to the game can both be yours.
#pragma once
#include "infinity_switch.h"

typedef struct { const char *name; u8 route; } RouteName;
typedef struct { u16 port; u8 step, route; } RoutePort;  // the game's port, and how far after the server's first one the real one is
static const RouteName route_names[] = {INF_NAMES};
static const RoutePort route_tcp[] = {INF_TCP {0, 0, 0}}, route_udp[] = {INF_UDP {0, 0, 0}};  // (port 0 ends them)

#define ROUTE_INSIDE 0xC6336401u

// "*" stands for one letter or more, "?" for exactly one. Capitals make no difference in names.
static _Bool route_fits(const char *name, const char *pattern) {
    for (; *pattern; name++, pattern++) {
        if (*pattern == '*') {
            while (*name) if (route_fits(++name, pattern + 1)) return 1;
            return 0;
        }
        const char c = *name >= 'A' && *name <= 'Z' ? (char)(*name + 32) : *name;
        if (!c || (*pattern != '?' && *pattern != c)) return 0;
    }
    return !*name;
}

static int name_rule(const char *name) {
    const char *s = name;
    while ((*s >= '0' && *s <= '9') || *s == '.') s++;
    if (!*s) return *name ? NAME_NUMERIC : NAME_REFUSED;
    for (u32 i = 0; i < sizeof route_names / sizeof *route_names; i++)
        if (route_fits(name, route_names[i].name)) return NAME_SERVER + route_names[i].route;
    return NAME_REFUSED;
}

static u32 name_address(Endpoint server, int rule) {
    (void)server;
    return ROUTE_INSIDE + (u32)(rule - NAME_SERVER);
}

static _Bool route_out(const RoutePort *r, Endpoint server, Endpoint *to) {
    for (; r->port; r++) {
        if (to->ip != ROUTE_INSIDE + r->route || to->port != r->port) continue;
        *to = (Endpoint){server.ip, (u16)(server.port + r->step)};
        return 1;
    }
    return 0;
}
static _Bool tcp_out(Endpoint server, Endpoint *to) { return route_out(route_tcp, server, to); }
static _Bool udp_out(Endpoint server, Endpoint *to) { return route_out(route_udp, server, to); }

// (build.py takes no two routes for UDP with the same step, so the way back is clear)
static _Bool udp_in(Endpoint server, Endpoint *from, u8 *data, i64 size) {
    (void)data, (void)size;
    for (const RoutePort *r = route_udp; r->port; r++) {
        if (from->ip != server.ip || from->port != server.port + r->step) continue;
        *from = (Endpoint){ROUTE_INSIDE + r->route, r->port};
        return 1;
    }
    return 0;
}
