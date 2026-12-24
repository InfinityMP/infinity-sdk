// SPDX-License-Identifier: MIT
// The player's own login: what is read, sent and made. Pure logic, no system calls; module.c does the reading and sending.
//
// The Infinity app leaves infinity/login.txt among the game's own files:
//     v=1
//     name=<gamertag>
//     key=d.<8 hex>.<32 hex>
//     uid=<32 hex>
//     #end
// The key goes to Infinity's Identity service and nowhere else. That gives a pass for one server in return, good for minutes.
#pragma once
#include "infinity_switch.h"

typedef struct { char name[33], key[44], uid[33]; } Login;

static inline int from_base64(char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    return c == '-' ? 62 : c == '_' ? 63 : -1;
}
static inline _Bool is_hex(char c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); }

// ---- The file ----

// One line "<name><value>\n" into `out`; returns what follows it. 0: it isn't there or doesn't fit.
static inline const char *line_value(const char *s, const char *name, char *out, u32 cap) {
    Text t = text_in(out, cap);
    if (!(s = skip(s, name))) return 0;
    while (*s && *s != '\n') add_char(&t, *s++);
    return *s && !t.full ? s + 1 : 0;
}

// Whole and well formed, or nothing: a login that is cut or changed is no login.
static inline _Bool read_login(const char *s, Login *out) {
    Login l;
    if (!(s = skip(s, "v=1\n")) || !(s = line_value(s, "name=", l.name, sizeof l.name)) || !(s = line_value(s, "key=", l.key, sizeof l.key)) ||
        !(s = line_value(s, "uid=", l.uid, sizeof l.uid)) || !(s = skip(s, "#end\n")) || *s) return 0;
    // (letters that need no escape in JSON, which is all that a gamertag may have)
    for (s = l.name; *s; s++)
        if (!((*s >= 'a' && *s <= 'z') || (*s >= 'A' && *s <= 'Z') || (*s >= '0' && *s <= '9') || *s == '_' || *s == '-')) return 0;
    if (!l.name[0] || l.key[0] != 'd' || l.key[1] != '.') return 0;
    for (u32 i = 2; i < 43; i++) if (i == 10 ? l.key[i] != '.' : !is_hex(l.key[i])) return 0;
    for (u32 i = 0; i < 32; i++) if (!is_hex(l.uid[i])) return 0;
    *out = l;
    return 1;
}

// What a pass says ("nplnid1.<claims>.<signature>"). The server checks it; the game only needs to read it.
static inline _Bool read_pass(const char *pass, char *claims, u32 cap) {
    Text t = text_in(claims, cap);
    u32 bits = 0, have = 0;
    if (!(pass = skip(pass, "nplnid1."))) return 0;
    for (; *pass && *pass != '.'; pass++) {
        int v = from_base64(*pass);
        if (v < 0) return 0;
        bits = bits << 6 | (u32)v, have += 6;
        if (have >= 8) have -= 8, add_char(&t, (char)(bits >> have & 255));
    }
    return *pass == '.' && t.size && !t.full;
}
