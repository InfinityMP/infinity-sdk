// SPDX-License-Identifier: MIT
// http.h on Windows: WinHTTP, one session per request.
#include "http.h"

#include <windows.h>
#include <winhttp.h>

#include <stdio.h>
#include <string.h>
#include <wchar.h>

static _Thread_local char g_error[160];

const char *infp_http_error(void) { return g_error; }

static int fail(const char *what) {
    snprintf(g_error, sizeof g_error, "%s (error %lu)", what, GetLastError());
    return 0;
}

int infp_http_get(const char *url, const char *user_agent, char *out, size_t cap, size_t *length, int timeout_ms) {
    wchar_t wurl[1024], agent[64], host[256], path[1536], extra[512];
    if (cap) out[0] = 0;
    *length = 0;
    g_error[0] = 0;
    if (!MultiByteToWideChar(CP_UTF8, 0, url, -1, wurl, 1024) || !MultiByteToWideChar(CP_UTF8, 0, user_agent, -1, agent, 64)) return fail("bad URL");
    URL_COMPONENTS u;
    memset(&u, 0, sizeof u);
    u.dwStructSize = sizeof u;
    u.lpszHostName = host, u.dwHostNameLength = 256;
    u.lpszUrlPath = path, u.dwUrlPathLength = 1024;
    u.lpszExtraInfo = extra, u.dwExtraInfoLength = 512;
    if (!WinHttpCrackUrl(wurl, 0, 0, &u)) return fail("bad URL");
    wcscat(path, extra);   // the query
    HINTERNET s = WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!s) s = WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!s) return fail("WinHttpOpen");
    // each step has a time of its own here: all of them together take twice timeout_ms at most, and one read more
    const ULONGLONG until = GetTickCount64() + (ULONGLONG)timeout_ms * 2;
    WinHttpSetTimeouts(s, timeout_ms / 3, timeout_ms / 3, timeout_ms / 3, timeout_ms);
    HINTERNET c = WinHttpConnect(s, host, u.nPort, 0);
    HINTERNET q = c ? WinHttpOpenRequest(c, L"GET", path, NULL, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES,
                                         u.nScheme == INTERNET_SCHEME_HTTPS ? WINHTTP_FLAG_SECURE : 0)
                  : NULL;
    int answer = 0;
    if (!q) {
        fail("WinHttpConnect");
    } else if (!WinHttpSendRequest(q, WINHTTP_NO_ADDITIONAL_HEADERS, 0, NULL, 0, 0, 0) || !WinHttpReceiveResponse(q, NULL)) {
        fail("no answer");
    } else {
        DWORD status = 0, size = sizeof status;
        WinHttpQueryHeaders(q, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &size,
                            WINHTTP_NO_HEADER_INDEX);
        size_t got = 0;
        for (;;) {
            DWORD there = 0, read = 0;
            char chunk[4096];
            if (GetTickCount64() > until || !WinHttpQueryDataAvailable(q, &there) || !there) break;
            if (!WinHttpReadData(q, chunk, there < sizeof chunk ? there : sizeof chunk, &read) || !read) break;
            if (cap && got < cap - 1) {
                size_t k = read < cap - 1 - got ? read : cap - 1 - got;
                memcpy(out + got, chunk, k);
                got += k;
            }
        }
        if (cap) out[got] = 0;
        *length = got;
        answer = (int)status;
    }
    if (q) WinHttpCloseHandle(q);
    if (c) WinHttpCloseHandle(c);
    WinHttpCloseHandle(s);
    return answer;
}
