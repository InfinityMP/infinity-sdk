// SPDX-License-Identifier: MIT
// The number that a server gives a player by their name. Pure logic, no system calls.
//
// For patch.toml's `account`: a server made with npln-protocol knows its players by a UUID made from `account` and the name in small
// letters (version 5, in the namespace for addresses). The number is its first 64 bits without the highest one, and never 0. A
// game that looks for its friends compares the numbers, so the game, the friends list and the server must all agree on them.
#pragma once
#include "infinity_switch.h"

typedef struct { u32 h[5]; u8 block[64]; u32 size; } Sha1;

static inline u32 turned(u32 v, u32 by) { return v << by | v >> (32 - by); }
static inline void sha1_block(Sha1 *s) {
    u32 w[80], v[5];
    for (u32 i = 0; i < 16; i++) w[i] = (u32)s->block[4 * i] << 24 | (u32)s->block[4 * i + 1] << 16 | (u32)s->block[4 * i + 2] << 8 | s->block[4 * i + 3];
    for (u32 i = 16; i < 80; i++) w[i] = turned(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
    for (u32 i = 0; i < 5; i++) v[i] = s->h[i];
    for (u32 i = 0; i < 80; i++) {
        const u32 f = i < 20 ? ((v[1] & v[2]) | (~v[1] & v[3])) + 0x5A827999u : i < 40 ? (v[1] ^ v[2] ^ v[3]) + 0x6ED9EBA1u
                    : i < 60 ? ((v[1] & v[2]) | (v[1] & v[3]) | (v[2] & v[3])) + 0x8F1BBCDCu : (v[1] ^ v[2] ^ v[3]) + 0xCA62C1D6u;
        const u32 next = turned(v[0], 5) + f + v[4] + w[i];
        v[4] = v[3], v[3] = v[2], v[2] = turned(v[1], 30), v[1] = v[0], v[0] = next;
    }
    for (u32 i = 0; i < 5; i++) s->h[i] += v[i];
}
static inline void sha1_add(Sha1 *s, u8 byte) {
    s->block[s->size++ % 64] = byte;
    if (s->size % 64 == 0) sha1_block(s);
}

static inline u64 named_number(const char *before, const char *name) {
    static const u8 addresses[16] = {0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8};
    Sha1 s = {.h = {0x67452301u, 0xEFCDAB89u, 0x98BADCFEu, 0x10325476u, 0xC3D2E1F0u}};
    for (u32 i = 0; i < 16; i++) sha1_add(&s, addresses[i]);
    while (*before) sha1_add(&s, (u8)*before++);
    for (; *name; name++) sha1_add(&s, (u8)(*name >= 'A' && *name <= 'Z' ? *name + 32 : *name));
    const u32 bits = s.size * 8;
    sha1_add(&s, 0x80);
    while (s.size % 64 != 60) sha1_add(&s, 0);
    for (int shift = 24; shift >= 0; shift -= 8) sha1_add(&s, (u8)(bits >> shift));
    const u64 n = ((u64)s.h[0] << 32 | ((s.h[1] & 0xFFFF0FFFu) | 0x5000u)) & ~(1ull << 63);  // 5: the version
    return n ? n : 1;
}
