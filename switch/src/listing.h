// SPDX-License-Identifier: MIT
// Infinity's directory knows where a game's servers are: GET /v2/<app>/listings. Pure logic, no system calls; module.c does
// the asking. So no patch has the address of a server in it, and a server may move.
//
//     {"game":"examplegame","items":[{"endpoint":"https://play.example.net:7000","meta":{...},"name":"...","official":true}],"kind":"server"}
//
// Whoever runs a server writes its name and what is in its `meta`, and may call something there "official" or "endpoint" too. So a
// field counts only where the directory itself puts it: in the entry, not in something inside the entry.
#pragma once
#include "choice.h"
#include "dns.h"

static inline const char *json_space(const char *s) {
    while (*s == ' ' || *s == '\n' || *s == '\r' || *s == '\t') s++;
    return s;
}
// What follows the text that begins at `s`, or any value. 0: it is cut off.
static inline const char *json_text_end(const char *s) {
    for (s++; *s && *s != '"'; s++) if (*s == '\\' && !*++s) return 0;
    return *s ? s + 1 : 0;
}
static inline const char *json_end(const char *s) {
    u32 inside = 0;
    if (*s != '"' && *s != '{' && *s != '[') {
        while (*s > ' ' && *s != ',' && *s != '}' && *s != ']') s++;
        return *s ? s : 0;
    }
    do {
        if (*s == '{' || *s == '[') inside++, s++;
        else if (*s == '}' || *s == ']') inside--, s++;
        else if (*s != '"') s++;
        else if (!(s = json_text_end(s))) return 0;
    } while (inside && *s);
    return inside ? 0 : s;
}
// The value of a field of the object at `s` itself. 0: it has none of that name.
static inline const char *json_field(const char *s, const char *name) {
    for (s = json_space(s + 1); *s == '"'; s = json_space(s + 1)) {
        const char *key = skip(s + 1, name), *value = json_text_end(s);
        if (!value || *(value = json_space(value)) != ':') return 0;
        value = json_space(value + 1);
        if (key && *key == '"') return value;
        if (!(s = json_end(value)) || *(s = json_space(s)) != ',') return 0;
    }
    return 0;
}

// The list is read as it comes, and only one entry is ever kept: there may be hundreds, with those first that say they have the
// most players. So nobody can push the official one out of sight. What counts more comes later in this list:
enum { ENTRY_NONE, ENTRY_OFFICIAL, ENTRY_SAME, ENTRY_WANTED };  // the first official one, the official one that the game is on already, the one that the app left
typedef struct {
    const char *wanted, *current;  // addresses, "" for none
    Choice best;
    int rank;                      // of `best`
    _Bool text, escaped, items, whole;  // in a text, behind its backslash, in the list, and behind the list's end
    u32 inside, key_size, size;    // how many brackets are open, and how much is here of the last text of the outermost object and of the entry
    char key[8], entry[8 * 1024];  // (the directory's own limits allow an entry of about 3 KB)
} Listing;
static inline void list_begin(Listing *l, const char *wanted, const char *current) {
    l->wanted = wanted, l->current = current, l->rank = ENTRY_NONE;
    l->text = l->escaped = l->items = l->whole = 0, l->inside = l->key_size = l->size = 0, l->key[0] = 0;
}
static inline _Bool list_same(const char *a, const char *b) { return *a && (b = skip(b, a)) && !*b; }

static inline void list_entry(Listing *l) {
    const char *v;
    Choice c = {.port = 0};
    Text t = text_in(c.address, sizeof c.address);
    if ((v = json_field(l->entry, "endpoint")) && *v == '"') for (v++; *v && *v != '"'; v++) add_char(&t, *v);
    if (t.full || !read_place(&c) || (c.ip && !dns_public_address(c.ip))) return;  // never into the player's own home
    const _Bool official = (v = json_field(l->entry, "official")) && skip(v, "true");
    const int rank = list_same(c.address, l->wanted) ? ENTRY_WANTED : !official ? ENTRY_NONE : list_same(c.address, l->current) ? ENTRY_SAME : ENTRY_OFFICIAL;
    if (rank > l->rank) l->best = c, l->rank = rank;
}
static inline void list_char(Listing *l, char c) {
    if (l->size && l->size < sizeof l->entry) l->entry[l->size++] = c;
    if (l->text) {
        if (l->escaped) l->escaped = 0;
        else if (c == '\\') l->escaped = 1;
        else if (c == '"') l->text = 0;
        if (l->inside == 1 && l->text && l->key_size < sizeof l->key - 1) l->key[l->key_size++] = c, l->key[l->key_size] = 0;
    } else if (c == '"') {
        l->text = 1;
        if (l->inside == 1) l->key_size = 0, l->key[0] = 0;
    } else if (c == '{' || c == '[') {
        l->inside++;
        if (l->inside == 2) l->items = c == '[' && list_same(l->key, "items");
        if (l->inside == 3 && l->items && c == '{') l->entry[0] = c, l->size = 1;
    } else if ((c == '}' || c == ']') && l->inside) {
        l->inside--;
        if (l->inside == 2 && l->size) {
            if (l->size < sizeof l->entry) l->entry[l->size] = 0, list_entry(l);  // (one that is too long is passed over)
            l->size = 0;
        }
        if (l->inside == 1 && l->items) l->items = 0, l->whole = 1;
    }
}
// What the list says. Broken off, it only counts for what is in it: a server that it doesn't show, the picked one or the one that the
// game is on, may still be listed.
enum { LISTED_NONE, LISTED, LISTED_UNSURE };
static inline int list_says(const Listing *l, Choice *out) {
    if (!l->whole && l->rank < (*l->wanted ? ENTRY_WANTED : *l->current ? ENTRY_SAME : ENTRY_OFFICIAL)) return LISTED_UNSURE;
    if (!l->rank) return LISTED_NONE;
    *out = l->best;
    return LISTED;
}

// Whether a refusal has this code of the directory's own: {"error":{"code":"...","message":"..."}}, and nothing after it.
static inline _Bool list_refuses(const char *s, const char *code) {
    const char *v;
    s = json_space(s);
    if (*s != '{' || !(v = json_end(s)) || *json_space(v)) return 0;
    return (v = json_field(s, "error")) && *v == '{' && (v = json_field(v, "code")) && *v == '"' && (v = skip(v + 1, code)) && *v == '"';
}
