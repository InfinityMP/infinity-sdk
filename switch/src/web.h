// SPDX-License-Identifier: MIT
// Reading a web server's answer. Pure logic, no system calls; https.h brings the bytes.
#pragma once
#include "login.h"

typedef struct {
    int status;
    u32 size;             // of the body, once all of it is here
    _Bool close, pieces;  // the connection can't be used again; the body comes in pieces
    i64 length;           // of the body, as the server says. -1: it doesn't
} WebAnswer;

static inline char small(char c) { return c >= 'A' && c <= 'Z' ? (char)(c + 32) : c; }

// What follows `name` in the header line at `s`, without regard to capitals. 0: another line.
static inline const char *header_value(const char *s, const char *name) {
    while (*name) if (small(*s++) != *name++) return 0;
    while (*s == ' ') s++;
    return s;
}
static inline _Bool header_says(const char *s, const char *word) {  // the word is somewhere in the line
    for (; *s && *s != '\r'; s++) {
        const char *a = s, *b = word;
        while (*b && small(*a) == *b) a++, b++;
        if (!*b) return 1;
    }
    return 0;
}

// The parts of a body that comes in pieces, put together at `to`. Returns its size, -1: not all here, -2: broken.
static inline i64 join_pieces(const char *s, const char *end, char *to) {
    i64 all = 0;
    for (;;) {
        u64 n = 0;
        u32 digits = 0;
        for (; s < end && digits < 8; s++, digits++) {
            const char c = small(*s);
            if (c >= '0' && c <= '9') n = n << 4 | (u64)(c - '0');
            else if (c >= 'a' && c <= 'f') n = n << 4 | (u64)(c - 'a' + 10);
            else break;
        }
        while (s < end && *s != '\n') s++;
        if (s >= end) return -1;
        s++;
        if (!digits) return -2;
        if (!n) return end - s >= 2 && s[end - s - 1] == '\n' && s[end - s - 2] == '\r' ? all : -1;
        if ((u64)(end - s) < n + 2) return -1;
        for (u64 i = 0; to && i < n; i++) to[all + (i64)i] = s[i];
        all += (i64)n, s += n;
        if (s[0] != '\r' || s[1] != '\n') return -2;
        s += 2;
    }
}

// What comes before the body, as far as it is here. Returns its size, 0: more is to come, -1: this is no answer.
static inline i64 read_head(const char *data, u32 size, WebAnswer *a) {
    u32 head = 0;
    while (head < size && !skip(data + head, "\r\n\r\n")) head++;
    if (head >= size) return 0;
    head += 4;
    const char *s = skip(data, "HTTP/1.");
    if (!s || (*s != '0' && *s != '1') || s[1] != ' ') return -1;
    *a = (WebAnswer){.status = (int)number_of(s + 2), .close = *s == '0', .length = -1};
    if (a->status < 200 || a->status > 599) return -1;
    for (s = data; s < data + head - 2;) {
        while (*s != '\n') s++;
        const char *v;
        s++;
        if ((v = header_value(s, "content-length:"))) {
            if (*v < '0' || *v > '9') return -1;
            a->length = (i64)number_of(v);
        } else if ((v = header_value(s, "transfer-encoding:"))) a->pieces = header_says(v, "chunked");
        else if ((v = header_value(s, "connection:"))) a->close |= header_says(v, "close");
    }
    if (a->status == 204 || a->status == 304) a->length = 0, a->pieces = 0;
    return head;
}

// A body of any length, read as it comes: nothing has to hold all of it. `at`: 0 in a piece's size, 1 behind it, 2 in the piece, 3 behind it.
typedef struct { _Bool pieces, over; u32 at; u64 left; } WebBody;
static inline WebBody body_of(const WebAnswer *a) {
    return (WebBody){.pieces = a->pieces, .over = !a->pieces && !a->length, .left = a->pieces ? 0 : a->length < 0 ? ~0ull : (u64)a->length};
}
// Whether the next character of the answer belongs to the body itself. `over` is set with its last one.
static inline _Bool body_has(WebBody *b, char c) {
    if (b->over) return 0;
    if (!b->pieces || b->at == 2) {
        if (!--b->left) b->over = !b->pieces, b->at = 3;
        return 1;
    }
    const char d = small(c);
    if (!b->at && d >= '0' && d <= '9') b->left = b->left << 4 | (u64)(d - '0');
    else if (!b->at && d >= 'a' && d <= 'f') b->left = b->left << 4 | (u64)(d - 'a' + 10);
    else if (c != '\n') b->at |= 1;
    else if (b->at == 3) b->at = 0;
    else b->at = 2, b->over = !b->left;
    return 0;
}

// The answer to a request, as far as it is here: `size` bytes and a zero. `over`: the server has closed the connection.
// 1: whole, and its body stands at the start of `data`, ending with a zero. 0: more is to come. -1: this is no answer.
static inline int read_answer(char *data, u32 size, _Bool over, WebAnswer *a) {
    const i64 head = read_head(data, size, a);
    if (head <= 0) return head || over ? -1 : 0;
    i64 length = a->length;
    const char *body = data + head;
    if (a->pieces) {
        const i64 n = join_pieces(body, data + size, 0);
        if (n < 0) return n == -2 || over ? -1 : 0;
        length = join_pieces(body, data + size, data);
    } else {
        if (length < 0) {
            if (!over) return 0;
            length = (i64)size - head, a->close = 1;
        }
        if ((i64)size - head < length) return over ? -1 : 0;
        for (i64 i = 0; i < length; i++) data[i] = body[i];
    }
    data[length] = 0;
    a->size = (u32)length;
    return 1;
}

// A text from JSON that may hold line ends ("\n"), such as a certificate. Any other escape is refused, as in json_value.
static inline u32 json_lines(const char *json, const char *name, char *out, u32 cap) {
    for (const char *s = json; *s; s++) {
        const char *v;
        if (*s != '"' || !(v = skip(s + 1, name)) || !(v = skip(v, "\""))) continue;
        while (*v == ' ') v++;
        if (*v++ != ':') continue;
        while (*v == ' ') v++;
        if (*v++ != '"') return 0;
        Text t = text_in(out, cap);
        for (; *v && *v != '"'; v++) {
            if (*v != '\\') { add_char(&t, *v); continue; }
            if (*++v != 'n') return 0;
            add_char(&t, '\n');
        }
        return *v == '"' && !t.full ? t.size : 0;
    }
    return 0;
}

// The last certificate of a PEM text, as the bytes themselves (DER): of a chain, that is the one that the others hang on.
// Returns its size, 0: there is none, or it doesn't fit.
static inline u32 last_certificate(const char *pem, u8 *out, u32 cap) {
    const char *at = 0, *v;
    u32 bits = 0, have = 0, size = 0;
    for (; *pem; pem++) if ((v = skip(pem, "-----BEGIN CERTIFICATE-----"))) at = v;
    if (!at) return 0;
    for (; *at && *at != '-'; at++) {
        const int n = *at == '+' ? 62 : *at == '/' ? 63 : *at == '_' ? -1 : from_base64(*at);
        if (n < 0 && *at != '=' && *at != '\n' && *at != '\r') return 0;
        if (n < 0) continue;
        bits = bits << 6 | (u32)n, have += 6;
        if (have < 8) continue;
        if (size == cap) return 0;
        have -= 8, out[size++] = (u8)(bits >> have);
    }
    return skip(at, "-----END CERTIFICATE-----") ? size : 0;
}

// "<ip>:<port>" of a game server. The three ports after it are its own too.
static inline _Bool read_endpoint(const char *s, Endpoint *out) {
    u32 ip = 0;
    for (int i = 0; i < 4; i++) {
        if (*s < '0' || *s > '9') return 0;
        const u64 part = number_of(s);
        while (*s >= '0' && *s <= '9') s++;
        if (part > 255 || *s++ != (i < 3 ? '.' : ':')) return 0;
        ip = ip << 8 | (u32)part;
    }
    const u64 port = number_of(s);
    if (*s < '0' || *s > '9') return 0;
    while (*s >= '0' && *s <= '9') s++;
    if (*s || !port || port > 65532) return 0;
    *out = (Endpoint){ip, (u16)port};
    return 1;
}
