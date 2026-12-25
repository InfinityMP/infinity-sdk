// SPDX-License-Identifier: MIT
// One HTTP(S) request, for the release list. Windows: WinHTTP. Linux: libcurl, loaded while the game runs, so that nothing
// is linked for it. http_win.c, http_posix.c.
#ifndef INFP_HTTP_H
#define INFP_HTTP_H

#include <stddef.h>

// GET url: the HTTP status, or 0 when there was no answer (offline, no such name, no TLS, too slow, no libcurl). The body
// goes into out, cut at cap - 1 and ended with a zero; *length says how much. Redirects are followed, never from https to
// http. Waits for at most timeout_ms. Any thread.
int infp_http_get(const char *url, const char *user_agent, char *out, size_t cap, size_t *length, int timeout_ms);
// Why this thread's last request had no answer.
const char *infp_http_error(void);

#endif
