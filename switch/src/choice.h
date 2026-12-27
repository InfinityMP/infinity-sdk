// SPDX-License-Identifier: MIT
// The server that the Infinity app got from Infinity's directory for this game: the one that the player picked, or the closest.
// Pure logic, no system calls; module.c does the reading. The game asks the directory again itself (listing.h).
//
// The app leaves infinity/server.txt among the game's own files:
//     v=1
//     address=https://play.example.net:8460
//     name=Example
//     #end
#pragma once
#include "web.h"

// `address`: to the letter as the server announces it, because a pass names the server by it. `ip`: when the host is a number.
typedef struct { char address[256], host[254]; u16 port; u32 ip; } Choice;

// The host, the port and the number of c->address. 0: that is no server's address.
static inline _Bool read_place(Choice *c) {
    char number[24];
    const char *at = skip(c->address, "https://");
    c->port = at ? 443 : 80;
    if (!at && !(at = skip(c->address, "http://"))) return 0;
    Text t = text_in(c->host, sizeof c->host);
    for (; *at && *at != ':'; at++) {
        if (!((*at >= 'a' && *at <= 'z') || (*at >= 'A' && *at <= 'Z') || (*at >= '0' && *at <= '9') || *at == '.' || *at == '-')) return 0;
        add_char(&t, *at);
    }
    if (!t.size || t.full) return 0;
    if (*at++ == ':') {
        const u64 port = number_of(at);
        u32 digits = 0;
        while (at[digits] >= '0' && at[digits] <= '9') digits++;
        if (!digits || digits > 5 || at[digits] || !port || port > 65532) return 0;
        c->port = (u16)port;
    }
    Endpoint e;
    t = text_in(number, sizeof number);
    add(&t, c->host), add(&t, ":1");
    c->ip = !t.full && read_endpoint(number, &e) ? e.ip : 0;
    return 1;
}

// Whole and well formed, or nothing. Lines that this doesn't know are skipped.
static inline _Bool read_choice(const char *s, Choice *out) {
    Choice c = {.port = 0};
    const char *end;
    if (!(s = skip(s, "v=1\n"))) return 0;
    while (!(end = skip(s, "#end\n"))) {
        if (!c.address[0] && skip(s, "address=")) {
            if (!(s = line_value(s, "address=", c.address, sizeof c.address))) return 0;
            continue;
        }
        while (*s && *s != '\n') s++;
        if (!*s++) return 0;  // cut off
    }
    if (*end || !read_place(&c)) return 0;
    *out = c;
    return 1;
}
