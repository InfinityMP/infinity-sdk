// SPDX-License-Identifier: MIT
// http.h on Linux: libcurl, loaded while the game runs. Without it every request says "libcurl not found".
// The option and info numbers are libcurl's stable ABI (curl/curl.h: CURLOPT_* = type base + number).
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "http.h"

#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>

enum {
    OPT_WRITEDATA = 10001, OPT_URL = 10002, OPT_USERAGENT = 10018, OPT_WRITEFUNCTION = 20011, OPT_NOSIGNAL = 99, OPT_TIMEOUT_MS = 155,
    OPT_CONNECTTIMEOUT_MS = 156, OPT_FOLLOWLOCATION = 52, OPT_MAXREDIRS = 68, OPT_REDIR_PROTOCOLS = 182,
    PROTO_HTTP = 1, PROTO_HTTPS = 2,
    INFO_RESPONSE_CODE = 0x200002,
    GLOBAL_DEFAULT = 3,
};

static struct {
    int loaded;
    void *(*easy_init)(void);
    int (*easy_setopt)(void *, int, ...);
    int (*easy_perform)(void *);
    int (*easy_getinfo)(void *, int, ...);
    void (*easy_cleanup)(void *);
    const char *(*easy_strerror)(int);
    int (*global_init)(long);
} C;

static pthread_once_t once = PTHREAD_ONCE_INIT;
static _Thread_local char g_error[160];

const char *infp_http_error(void) { return g_error; }

static void load(void) {
    static const char *const names[] = {"libcurl.so.4", "libcurl-gnutls.so.4", "libcurl.so"};
    void *lib = NULL;
    for (size_t i = 0; i < sizeof names / sizeof *names && !lib; i++) lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
    if (!lib) return;
#define SYM(field, name) *(void **)&C.field = dlsym(lib, name)
    SYM(easy_init, "curl_easy_init");
    SYM(easy_setopt, "curl_easy_setopt");
    SYM(easy_perform, "curl_easy_perform");
    SYM(easy_getinfo, "curl_easy_getinfo");
    SYM(easy_cleanup, "curl_easy_cleanup");
    SYM(easy_strerror, "curl_easy_strerror");
    SYM(global_init, "curl_global_init");
#undef SYM
    if (!C.easy_init || !C.easy_setopt || !C.easy_perform || !C.easy_getinfo || !C.easy_cleanup || !C.global_init) return;
    C.global_init(GLOBAL_DEFAULT);   // once, before any thread uses curl
    C.loaded = 1;
}

typedef struct {
    char *out;
    size_t cap, got;
} Sink;

static size_t on_body(char *data, size_t size, size_t n, void *user) {
    Sink *s = user;
    size_t len = size * n;
    if (s->cap && s->got < s->cap - 1) {
        size_t k = len < s->cap - 1 - s->got ? len : s->cap - 1 - s->got;
        memcpy(s->out + s->got, data, k);
        s->got += k;
    }
    return len;
}

int infp_http_get(const char *url, const char *user_agent, char *out, size_t cap, size_t *length, int timeout_ms) {
    if (cap) out[0] = 0;
    *length = 0;
    g_error[0] = 0;
    pthread_once(&once, load);
    void *h = C.loaded ? C.easy_init() : NULL;
    if (!h) {
        snprintf(g_error, sizeof g_error, "%s", C.loaded ? "curl_easy_init failed" : "libcurl not found");
        return 0;
    }
    Sink sink = {out, cap, 0};
    C.easy_setopt(h, OPT_URL, url);
    C.easy_setopt(h, OPT_USERAGENT, user_agent);
    C.easy_setopt(h, OPT_NOSIGNAL, 1L);
    C.easy_setopt(h, OPT_TIMEOUT_MS, (long)timeout_ms);
    C.easy_setopt(h, OPT_CONNECTTIMEOUT_MS, (long)timeout_ms);
    C.easy_setopt(h, OPT_FOLLOWLOCATION, 1L);   // GitHub answers a renamed repository's old address with one
    C.easy_setopt(h, OPT_MAXREDIRS, 10L);
    C.easy_setopt(h, OPT_REDIR_PROTOCOLS, !strncasecmp(url, "https:", 6) ? (long)PROTO_HTTPS : (long)(PROTO_HTTP | PROTO_HTTPS));
    C.easy_setopt(h, OPT_WRITEFUNCTION, on_body);
    C.easy_setopt(h, OPT_WRITEDATA, &sink);
    int e = C.easy_perform(h);
    long status = 0;
    if (e == 0) C.easy_getinfo(h, INFO_RESPONSE_CODE, &status);
    else snprintf(g_error, sizeof g_error, "%s", C.easy_strerror ? C.easy_strerror(e) : "curl error");
    if (cap) out[sink.got] = 0;
    *length = sink.got;
    C.easy_cleanup(h);
    return (int)status;
}
