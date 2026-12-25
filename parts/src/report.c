// SPDX-License-Identifier: MIT
// infinity_report.h: the bug report's zip and the issue form's address.
#include "../include/infinity_report.h"

#include "os.h"
#include "zip_write.h"

#include <ctype.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { FILE_MAX = 64 << 20, DIR_MAX = 512, SECRET_LEAST = 4, STAR_MOST = 64 };

static int is_letter(char c) { return isalpha((unsigned char)c) != 0; }
static int is_word(char c) { return isalnum((unsigned char)c) != 0; }
static char low(char c) { return (char)tolower((unsigned char)c); }

// The whole file, or the last FILE_MAX of it: *cut is then 1.
static char *read_whole(const char *path, size_t *n, int *cut) {
    *n = 0, *cut = 0;
    FILE *f = infp_os_fopen(path, "rb");
    if (!f) return NULL;
#ifdef _WIN32
    const int64_t size = _fseeki64(f, 0, SEEK_END) ? 0 : _ftelli64(f);
    *cut = size > FILE_MAX;
    _fseeki64(f, *cut ? size - FILE_MAX : 0, SEEK_SET);
#else
    const int64_t size = fseeko(f, 0, SEEK_END) ? 0 : (int64_t)ftello(f);
    *cut = size > FILE_MAX;
    fseeko(f, (off_t)(*cut ? size - FILE_MAX : 0), SEEK_SET);
#endif
    size_t cap = 1 << 16, len = 0;
    char *buf = malloc(cap + 1);
    while (buf) {
        if (len == cap) {
            if (cap >= FILE_MAX) break;
            cap = cap * 2 > FILE_MAX ? FILE_MAX : cap * 2;
            char *more = realloc(buf, cap + 1);
            if (!more) {
                free(buf);
                buf = NULL;
                break;
            }
            buf = more;
        }
        size_t got = fread(buf + len, 1, cap - len, f);
        if (!got) break;
        len += got;
    }
    fclose(f);
    if (buf) buf[len] = 0, *n = len;
    return buf;
}

// ---- the secrets
// A secret anywhere in a file: as UTF-8 and as UTF-16, the same size. A crash dump is a piece of the game's memory.
static void overwrite(uint8_t *b, size_t n, const char *secret, size_t least) {
    size_t k = secret ? strlen(secret) : 0;
    if (k < least) return;
    for (size_t i = 0; i + k <= n; i++)
        if (!memcmp(b + i, secret, k)) memset(b + i, 'x', k);
    for (size_t i = 0; i + 2 * k <= n; i++) {
        size_t j = 0;
        while (j < k && b[i + 2 * j] == (uint8_t)secret[j] && !b[i + 2 * j + 1]) j++;
        if (j == k)
            for (j = 0; j < k; j++) b[i + 2 * j] = 'x';
    }
}

// The value after a word that names a secret: "pin=123456", "refreshToken": "ab12...", Bearer eyJ..., Cookie: a=b; c=d
static void overwrite_named(char *t, size_t n) {
    static const struct {
        const char *word;
        int line;   // what follows it is a list or a scheme with its value: all of it, to the end of the line
    } kWords[] = {{"pin", 0},    {"ticket", 0}, {"token", 0},  {"password", 0},      {"passwd", 0},
                  {"secret", 0}, {"apikey", 0}, {"api_key", 0}, {"api-key", 0}, {"bearer", 0}, {"authorization", 1}, {"cookie", 1}};
    for (size_t w = 0; w < sizeof kWords / sizeof kWords[0]; w++) {
        const char *word = kWords[w].word;
        const size_t k = strlen(word);
        for (size_t i = 0; i + k < n; i++) {
            size_t j = 0;
            while (j < k && low(t[i + j]) == word[j]) j++;
            if (j < k || is_letter(t[i + k])) continue;
            // a word by itself, or the last one of a name: access_token, refreshToken, SESSIONTOKEN (but no "spin")
            const char before = i ? t[i - 1] : 0;
            const int hump = islower((unsigned char)before) && isupper((unsigned char)t[i]);
            if (is_word(before) && !hump && k < 5) continue;
            size_t key = i;
            while (key && (is_word(t[key - 1]) || t[key - 1] == '_' || t[key - 1] == '-')) key--;
            const char closes = key && (t[key - 1] == '"' || t[key - 1] == '\'') ? t[key - 1] : 0;   // the quote the name stands in

            // to the value: over what separates it, and the quote it stands in
            size_t v = i + k;
            int named = 0, opens = 0, closed = !closes;   // = or :, a quote, the name's own quote passed
            for (size_t seps = 0; v < n && seps < 16 && t[v] && strchr(" \t:=\"'\\_", t[v]) && !opens; v++, seps++) {
                if (t[v] == ':' || t[v] == '=') named = t[v];
                else if (!closed && t[v] == closes) closed = 1;
                else if (t[v] == '"' || t[v] == '\'') opens = t[v];
            }
            if (is_word(before) && !hump && !named) continue;   // "nontoken 12": no name of anything
            const int escaped = opens && v >= 2 && t[v - 2] == '\\';   // JSON in a string: \"token\": \"ab12\"
            size_t end = v, digits = 0;
            while (end < n && t[end] && t[end] != '\n' && t[end] != '\r') {
                if (opens) {
                    if (t[end] == opens) break;
                    if (t[end] == '\\' && !escaped && end + 1 < n && t[end + 1] && t[end + 1] != '\n' && t[end + 1] != '\r') end++;
                } else if (!(kWords[w].line && named) && (isspace((unsigned char)t[end]) || (closes && strchr(",]}", t[end])))) break;
                digits += isdigit((unsigned char)t[end]) != 0, end++;
            }
            if (escaped && end > v && t[end - 1] == '\\') end--;
            // a word after it ("token was refreshed", "ticket: refused") stays; what else stands there is a value
            const int sure = opens || named == '=' || (named && (kWords[w].line || word[0] == 'p' || !strcmp(word, "secret")));
            if (end > v && (sure || digits || end - v >= 16)) memset(t + v, 'x', end - v);
            i = end > i ? end - 1 : i;
        }
    }
}
// The account's name in a folder path: C:\Users\<name>\..., /home/<name>/...
static void overwrite_account(char *t, size_t n, const char *user) {
    static const char *const kParents[] = {"users\\", "users\\\\", "users/", "home/"};   // JSON doubles '\'
    size_t k = strlen(user);
    if (k < 2) return;
    for (size_t i = 0; i + k <= n; i++) {
        for (size_t p = 0; p < sizeof kParents / sizeof kParents[0]; p++) {
            size_t pl = strlen(kParents[p]), j = 0;
            if (i < pl) continue;
            while (j < pl && low(t[i - pl + j]) == kParents[p][j]) j++;
            if (j < pl) continue;
            j = 0;
            while (j < k && low(t[i + j]) == low(user[j])) j++;
            if (j == k && (i + k == n || strchr("\\/\"'", t[i + k]) || isspace((unsigned char)t[i + k]))) memset(t + i, '*', k);
        }
    }
}

// By what is in it, whatever it is called (a log may be game.log.1): a crash dump or a save has zeros at its start.
static int is_text(const char *data, size_t n) { return !memchr(data, 0, n < 4096 ? n : 4096); }

// Text is also what a name says, with zeros or without: a log may begin with some after a crash.
static int is_log(const char *name) {
    static const char *const kText[] = {".log", ".txt", ".ini", ".json", ".toml", ".cfg", ".yaml", ".yml", ".xml", ".conf"};
    for (size_t i = 0; i < sizeof kText / sizeof kText[0]; i++) {
        const size_t k = strlen(kText[i]);
        for (const char *p = strchr(name, '.'); p; p = strchr(p + 1, '.')) {
            size_t j = 0;
            while (j < k && low(p[j]) == kText[i][j]) j++;
            if (j == k && !is_letter(p[k])) return 1;   // .log, .LOG, .log.1
        }
    }
    return 0;
}

// ---- the form's address
static void url_raw(char *out, size_t cap, size_t *at, const char *s) {
    while (*s && *at + 1 < cap) out[(*at)++] = *s++;
    out[*at] = 0;
}
static void url_put(char *out, size_t cap, size_t *at, const char *s) {
    static const char hex[] = "0123456789ABCDEF";
    for (; *s && *at + 4 < cap; s++) {
        unsigned char c = (unsigned char)*s;
        if (isalnum(c) || c == '-' || c == '_' || c == '.' || c == '~') out[(*at)++] = (char)c;
        else out[(*at)++] = '%', out[(*at)++] = hex[c >> 4], out[(*at)++] = hex[c & 15];
    }
    out[*at] = 0;
}

static void form(const InfinityReportConfig *in, const char *zip_name, const char *when, char *out, size_t cap) {
    size_t at = 0;
    char text[400];
    out[0] = 0;
    if (!in->issues || !*in->issues) return;
    url_raw(out, cap, &at, in->issues);
    url_raw(out, cap, &at, strchr(in->issues, '?') ? "&version=" : "?version=");
    snprintf(text, sizeof text, "%s %s", in->name, in->version);
    url_put(out, cap, &at, text);
    url_raw(out, cap, &at, "&platform=");
#ifdef _WIN32
    url_put(out, cap, &at, "Windows");
#else
    url_put(out, cap, &at, "Linux");
#endif
    url_raw(out, cap, &at, "&time=");
    snprintf(text, sizeof text, "%s UTC (when the report was saved)", when);
    url_put(out, cap, &at, text);
    if (!zip_name) return;
    url_raw(out, cap, &at, "&logs=");
    snprintf(text, sizeof text, "Drag `%s` here.", zip_name);
    url_put(out, cap, &at, text);
}

// ---- the zip
typedef struct {
    InfpZip *z;
    char index[16384];
    size_t index_n;
    uint32_t files, left_out;
    const InfinityReportConfig *in;
    char user[128];
} Pack;

static void index_line(Pack *p, const char *name, size_t size, const char *what) {
    if (p->index_n >= sizeof p->index - 1) return;
    int k = snprintf(p->index + p->index_n, sizeof p->index - p->index_n, "%s  %llu bytes%s\n", name, (unsigned long long)size, what);
    if (k > 0) p->index_n += (size_t)k;
    if (p->index_n > sizeof p->index - 1) p->index_n = sizeof p->index - 1;
}

static void put(Pack *p, const char *name, char *data, size_t n, int cut, int if_room, int64_t when) {
    const int text = is_log(name) || is_text(data, n);
    for (uint32_t i = 0; i < p->in->secret_count; i++) overwrite((uint8_t *)data, n, p->in->secrets[i], SECRET_LEAST);
    if (text) overwrite_named(data, n), overwrite_account(data, n, p->user);
    else overwrite((uint8_t *)data, n, p->user, 3);
    int r = infp_zip_add(p->z, name, data, n, when, if_room ? INFINITY_REPORT_MOST - 64 * 1024 : 0);
    if (r == 1) p->files++, index_line(p, name, n, cut ? ": the end of a longer file" : "");
    else if (r == 2) p->left_out++, index_line(p, name, n, ": left out, the zip would be too big");
}

static void put_file(Pack *p, const char *path, const char *name, int if_room, int64_t when) {
    size_t n;
    int cut;
    char *data = read_whole(path, &n, &cut);
    if (!data) return;
    put(p, name, data, n, cut, if_room, when ? when : (int64_t)time(NULL));
    free(data);
}

static int newer_first(const void *a, const void *b) {
    const InfpOsDirEntry *x = a, *y = b;
    return x->mtime < y->mtime ? 1 : x->mtime > y->mtime ? -1 : strcmp(x->name, y->name);
}

// <folder>/<start>*: the newest first
static void put_many(Pack *p, const InfinityReportFile *f) {
    char dir[1024];
    if (snprintf(dir, sizeof dir, "%s", f->path) >= (int)sizeof dir) return;
    dir[strlen(dir) - 1] = 0;   // the *
    char *slash = strrchr(dir, '/'), *back = strrchr(dir, '\\');
    if (back > slash) slash = back;
    if (!slash) return;
    char start[256];
    snprintf(start, sizeof start, "%s", slash + 1);
    *slash = 0;
    InfpOsDirEntry *e = malloc(DIR_MAX * sizeof *e);
    int n = e ? infp_os_list_dir(dir, e, DIR_MAX) : -1;
    if (n > 0) qsort(e, (size_t)n, sizeof *e, newer_first);
    for (int i = 0, taken = 0; i < n && taken < STAR_MOST; i++) {
        if (e[i].dir || strncmp(e[i].name, start, strlen(start))) continue;
        char path[1400], name[600];
        snprintf(path, sizeof path, "%s/%s", dir, e[i].name);
        snprintf(name, sizeof name, "%s%s", f->in_zip, e[i].name);
        put_file(p, path, name, (f->flags & INFINITY_REPORT_IF_ROOM) != 0, e[i].mtime);
        taken++;
    }
    free(e);
}

static void utc(char *out, size_t cap, const char *format) {
    time_t now = time(NULL);
    struct tm t;
#ifdef _WIN32
    gmtime_s(&t, &now);
#else
    gmtime_r(&now, &t);
#endif
    strftime(out, cap, format, &t);
}

static FILE *create(InfinityReport *r, const char *folder, const char *name) {
    if (snprintf(r->zip, sizeof r->zip, "%s/%s", folder, name) >= (int)sizeof r->zip) return NULL;
#ifdef _WIN32
    for (char *c = r->zip; *c; c++)
        if (*c == '/') *c = '\\';
#endif
    return infp_os_fopen(r->zip, "wb");
}

int infinity_report_make(const InfinityReportConfig *config, InfinityReport *out) {
    if (!config || !out || config->size < sizeof(uint32_t) || out->size < sizeof(uint32_t)) return 0;
    InfinityReportConfig in = {0};
    memcpy(&in, config, config->size < sizeof in ? config->size : sizeof in);
    InfinityReport r = {.size = out->size};
    char stamp[32], when[32], zip_name[128], os[128] = "?", desktop[900], text[4096];
    Pack *p = NULL;
    FILE *f = NULL;
    int ok = 0;
    utc(stamp, sizeof stamp, "%Y%m%d-%H%M%S");
    utc(when, sizeof when, "%Y-%m-%d %H:%M:%S");
    if (!in.id || !*in.id || !in.name || !in.version || (in.secret_count && !in.secrets) || (in.file_count && !in.files)) {
        snprintf(r.error, sizeof r.error, "id, name, version, secrets or files is missing");
        goto done;
    }
    snprintf(zip_name, sizeof zip_name, "%.80s-bug-%s.zip", in.id, stamp);
    if (!in.to_folder && infp_os_desktop_dir(desktop, sizeof desktop)) f = create(&r, desktop, zip_name), r.on_desktop = f != NULL;
    if (!f && in.folder && *in.folder && infp_os_mkdirs(in.folder)) f = create(&r, in.folder, zip_name);
    p = calloc(1, sizeof *p);
    if (!f || !p) {
        if (f) fclose(f);
        r.zip[0] = 0, r.on_desktop = 0;
        snprintf(r.error, sizeof r.error, "there is no folder to save the report in");
        form(&in, NULL, when, r.url, sizeof r.url);
        goto done;
    }
    p->in = &in;
    p->index_n = (size_t)snprintf(p->index, sizeof p->index, "The files of this report. Secrets, and the account's name on this computer, are overwritten.\n\n");
    if (!infp_os_user_name(p->user, sizeof p->user)) p->user[0] = 0;
    infp_os_os_text(os, sizeof os);
    p->z = infp_zip_new(f);
    snprintf(text, sizeof text, "%s bug report\n\n%s: %s\nSystem: %s\nSaved: %s UTC\n%s\n\nWhat happened, how to get there and what you expected go in the issue. This zip goes with it.\n",
             in.name, in.name, in.version, os, when, in.facts ? in.facts : "");
    put(p, "report.txt", text, strlen(text), 0, 0, (int64_t)time(NULL));
    for (uint32_t i = 0; i < in.file_count; i++) {
        const InfinityReportFile *file = &in.files[i];
        const size_t n = file->path ? strlen(file->path) : 0;
        if (!n || !file->in_zip) continue;
        if (file->path[n - 1] == '*') put_many(p, file);
        else put_file(p, file->path, file->in_zip, (file->flags & INFINITY_REPORT_IF_ROOM) != 0, 0);
    }
    r.files = p->files, r.left_out = p->left_out;
    put(p, "index.txt", p->index, strlen(p->index), 0, 0, (int64_t)time(NULL));   // last: it lists everything before it
    r.files++;
    r.bytes = infp_zip_size(p->z);
    ok = infp_zip_close(p->z);
    form(&in, ok ? zip_name : NULL, when, r.url, sizeof r.url);
    if (!ok) {
        infp_os_remove(r.zip);
        r.zip[0] = 0, r.on_desktop = 0;
        snprintf(r.error, sizeof r.error, "the report could not be written: is the disk full?");
    }
done:
    free(p);
    memcpy(out, &r, out->size < sizeof r ? out->size : sizeof r);
    return ok;
}

int infinity_report_open(const InfinityReport *report) {
    if (!report) return 0;
    InfinityReport r = {0};
    memcpy(&r, report, report->size < sizeof r ? report->size : sizeof r);
    if (r.zip[0]) infp_os_show_file(r.zip);
    return r.url[0] ? infp_os_open_url(r.url) : 0;
}
