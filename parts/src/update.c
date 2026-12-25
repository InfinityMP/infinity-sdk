// SPDX-License-Identifier: MIT
// infinity_update.h: finds a newer release, and starts the updater (updater/updater.c) that installs it.
// Nothing in the release list is trusted: it only says that a version exists. The updater checks what it installs.
#include "../include/infinity_product.h"
#include "../include/infinity_update.h"

#include "../updater/upd_semver.h"
#include "http.h"
#include "json.h"
#include "os.h"

#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifndef _WIN32
#include <unistd.h>
#endif

#define REPO INFINITY_PRODUCT_REPO
#define DEFAULT_API "https://api.github.com"
#define WORK_DIR "." INFINITY_PRODUCT_ID "-update"
#define RESULT_FALLBACK "updater-result.txt"   // updater.c: in the mod's folder, when it could not use the game's
#ifdef _WIN32
#define SEP "\\"
#define UPDATER_FILE INFINITY_PRODUCT_ID "-updater.exe"
#else
#define SEP "/"
#define UPDATER_FILE INFINITY_PRODUCT_ID "-updater.sh"
#endif
enum { FEED_CAP = 4 << 20, KEPT_SECONDS = 6 * 3600, NOTES = sizeof((InfinityUpdate *)0)->notes, ERRORS = sizeof((InfinityUpdate *)0)->error };

static InfpOsLock g_lock = INFP_OS_LOCK_INIT;   // S, tag, and the threads' own words below
static InfinityUpdate S;
static char g_tag[64];                 // the release's tag, for the updater
static int g_has_package;              // it carries the package and its list (signed, for a product with a key)
static InfinityUpdateConfig C;         // its strings are the copies below
static char g_mod_dir[700], g_data_dir[700];
static int32_t g_open, g_closing;
static InfpOsThread *g_check, *g_watch;
static int g_check_runs, g_check_again, g_watch_runs;
static uintptr_t g_proc;               // the updater that is watched (0: it can't be)

// ---- the host
static const char *tr(const char *key, const char *english) __attribute__((format_arg(2)));
static const char *tr(const char *key, const char *english) {
    const char *t = C.text ? C.text(C.user, key, english) : NULL;
    return t && *t ? t : english;
}
static void say(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void say(const char *fmt, ...) {
    char line[1400];
    if (!C.log) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    C.log(C.user, line);
}
static void changed(void) {
    if (C.changed) C.changed(C.user);
}

int infinity_update_state(InfinityUpdate *out) {
    if (!out || out->size < sizeof(uint32_t) || !infp_os_load(&g_open)) return 0;
    const uint32_t size = out->size;
    infp_os_lock(&g_lock);
    memcpy(out, &S, size < sizeof S ? size : sizeof S);
    infp_os_unlock(&g_lock);
    out->size = size;
    return 1;
}

// ---- the kept answer
static int data_path(char *out, size_t cap, const char *name) {
    char dir[700];
    if (g_data_dir[0]) snprintf(dir, sizeof dir, "%s", g_data_dir);
    else if (!infp_os_user_data_dir(dir, sizeof dir, INFINITY_PRODUCT_ID)) return 0;
    size_t n = strlen(dir);
    while (n && (dir[n - 1] == '/' || dir[n - 1] == '\\')) dir[--n] = 0;
    if (!n || !infp_os_mkdirs(dir)) return 0;
    return snprintf(out, cap, "%s" SEP "%s", dir, name) < (int)cap;
}

static int line_value(const char *text, const char *key, char *out, size_t cap) {
    size_t kn = strlen(key);
    for (const char *p = text; p && *p; p = strchr(p, '\n'), p = p ? p + 1 : NULL) {
        if (strncmp(p, key, kn) || p[kn] != '=') continue;
        size_t n = strcspn(p + kn + 1, "\r\n");
        if (n >= cap) n = cap - 1;
        memcpy(out, p + kn + 1, n);
        out[n] = 0;
        return 1;
    }
    out[0] = 0;
    return 0;
}

// One line per value; the notes with their line breaks as "\n". No lock is held: v and tag are copies.
static void keep(const InfinityUpdate *v, const char *tag, int package) {
    char path[800], text[NOTES * 2 + 600], notes[NOTES * 2];
    const int newer = v->state == INFINITY_UPDATE_AVAILABLE;
    size_t n = 0;
    for (const char *p = v->notes; *p && n + 3 < sizeof notes; p++) {
        if (*p == '\n' || *p == '\\') notes[n++] = '\\', notes[n++] = *p == '\n' ? 'n' : '\\';
        else if (*p != '\r') notes[n++] = *p;
    }
    notes[n] = 0;
    int len = snprintf(text, sizeof text, "checked=%lld\ncurrent=%s\nalpha=%u\nlatest=%s\ntag=%s\npackage=%d\nnotes=%s\n",
                       (long long)v->checked, v->current, v->trials, newer ? v->latest : "", newer ? tag : "", package, notes);
    if (len > 0 && len < (int)sizeof text && data_path(path, sizeof path, "update-check.txt")) infp_os_write_private(path, text, (size_t)len);
}

static int tag_ok(const char *tag) {
    if (!tag[0]) return 0;
    for (; *tag; tag++)
        if (!((*tag >= '0' && *tag <= '9') || (*tag >= 'A' && *tag <= 'Z') || (*tag >= 'a' && *tag <= 'z') || *tag == '.' || *tag == '-' || *tag == '_'))
            return 0;
    return 1;
}

static int updater_present(void) {
    char path[800], byte;
    return snprintf(path, sizeof path, "%s" SEP UPDATER_FILE, g_mod_dir) < (int)sizeof path && infp_os_read_file(path, &byte, 1) >= 0;
}

static void forget(void) {   // g_lock held
    S.latest[0] = S.notes[0] = g_tag[0] = 0;
    S.can_install = 0, g_has_package = 0;
}

// The kept answer into S when it is this version's and this channel's: 1 when it was. g_lock held.
static int recall(void) {
    char path[800], value[NOTES * 2], tag[64];
    static char text[NOTES * 2 + 600];
    if (!data_path(path, sizeof path, "update-check.txt")) return 0;
    long n = infp_os_read_file(path, text, sizeof text - 1);
    if (n <= 0) return 0;
    text[n] = 0;
    if (!line_value(text, "current", value, sizeof value) || strcmp(value, S.current)) return 0;
    line_value(text, "alpha", value, sizeof value);
    if ((uint32_t)atoi(value) != S.trials) return 0;
    line_value(text, "checked", value, sizeof value);
    long long at = strtoll(value, NULL, 10);
    if (at <= 0) return 0;
    S.checked = at;
    InfpUpdSemVer latest, tagged, current;
    line_value(text, "latest", S.latest, sizeof S.latest);
    line_value(text, "tag", tag, sizeof tag);
    // a file is not trusted more than the list: the same checks again
    if (!(S.latest[0] && infp_upd_semver_parse(S.latest, &latest) && infp_upd_semver_parse(S.current, &current) &&
          infp_upd_semver_cmp(&latest, &current) > 0 && tag_ok(tag) && infp_upd_tag_version(tag, &tagged, NULL) &&
          !infp_upd_semver_cmp(&tagged, &latest))) {
        forget();
        S.state = INFINITY_UPDATE_CURRENT;
        return 1;
    }
    snprintf(g_tag, sizeof g_tag, "%s", tag);
    line_value(text, "package", value, sizeof value);
    g_has_package = atoi(value) == 1;
    S.can_install = g_has_package && updater_present();
    line_value(text, "notes", value, sizeof value);
    size_t k = 0;
    for (const char *p = value; *p && k + 1 < sizeof S.notes; p++) {
        if (*p == '\\' && p[1]) S.notes[k++] = *++p == 'n' ? '\n' : *p;
        else S.notes[k++] = *p;
    }
    S.notes[k] = 0;
    S.state = INFINITY_UPDATE_AVAILABLE;
    return 1;
}

// ---- the check
typedef struct {
    InfpUpdSemVer version;
    char text[INFP_UPD_SEMVER_TEXT], tag[64], notes[NOTES];
    int package;
} Found;

// The newest release of the list above current: 1 when the text is a release list (found->tag is "" when none is newer).
static int newest(const char *body, const InfpUpdSemVer *current, int trials, Found *found) {
    const char *list = infp_json_value(body);
    if (!infp_json_is_array(list)) return 0;
    found->tag[0] = 0;
    for (const char *e = infp_json_first(list); e; e = infp_json_next(e)) {
        char tag[64], text[INFP_UPD_SEMVER_TEXT], name[160], want[160];
        InfpUpdSemVer v;
        int draft = 0, prerelease = 0;
        if (!infp_json_is_object(e)) return 0;
        if (!infp_json_str(infp_json_get(e, "tag_name"), tag, sizeof tag) || !tag_ok(tag) || !infp_upd_tag_version(tag, &v, text)) continue;
        infp_json_bool(infp_json_get(e, "draft"), &draft), infp_json_bool(infp_json_get(e, "prerelease"), &prerelease);
        int stable = !prerelease && tag[0] == 'v' && !v.pre[0];
        if (draft || !(stable || (trials && infp_upd_semver_is_rc(&v)))) continue;
        if (infp_upd_semver_cmp(&v, current) <= 0 || (found->tag[0] && infp_upd_semver_cmp(&v, &found->version) <= 0)) continue;
        found->version = v;
        snprintf(found->tag, sizeof found->tag, "%s", tag);
        snprintf(found->text, sizeof found->text, "%s", text);
        found->notes[0] = 0;
        infp_json_text(infp_json_get(e, "body"), found->notes, sizeof found->notes);
        int zip = 0, sums = 0, sig = 0;
        snprintf(want, sizeof want, INFINITY_PRODUCT_ID "-mod-%s.zip", text);
        for (const char *a = infp_json_first(infp_json_get(e, "assets")); a; a = infp_json_next(a)) {
            if (!infp_json_str(infp_json_get(a, "name"), name, sizeof name)) continue;
            zip |= !strcmp(name, want), sums |= !strcmp(name, "SHA256SUMS"), sig |= !strcmp(name, "SHA256SUMS.sig");
        }
        found->package = zip && sums && (sig || sizeof INFINITY_PRODUCT_RELEASE_KEY == 1);   // no key: its releases are not signed
    }
    // the notes: this version's section only (up to the first rule), without carriage returns
    char *rule = strstr(found->notes, "\n---");
    if (rule) *rule = 0;
    size_t k = 0;
    for (const char *p = found->notes; *p; p++)
        if (*p != '\r') found->notes[k++] = *p;
    while (k && (found->notes[k - 1] == '\n' || found->notes[k - 1] == ' ')) k--;
    found->notes[k] = 0;
    return 1;
}

static int at_work(void) { return S.state == INFINITY_UPDATE_STARTED || S.state == INFINITY_UPDATE_INSTALLED; }   // g_lock held

static void check_now(void) {
    char api[200], url[400], version[48];
    InfpUpdSemVer current;
    infp_os_lock(&g_lock);
    snprintf(version, sizeof version, "%s", S.current);
    const uint32_t trials = S.trials;
    infp_os_unlock(&g_lock);
    if (!infp_os_getenv(INFINITY_PRODUCT_ENV "_UPDATE_API", api, sizeof api) || !api[0]) snprintf(api, sizeof api, "%s", DEFAULT_API);
    size_t n = strlen(api);
    while (n && api[n - 1] == '/') api[--n] = 0;
    snprintf(url, sizeof url, "%s/repos/" REPO "/releases?per_page=50", api);

    char *body = malloc(FEED_CAP);
    Found *found = calloc(1, sizeof *found);
    char error[ERRORS] = "";
    int ok = 0;
    if (!body || !found || !infp_upd_semver_parse(version, &current)) {
        snprintf(error, sizeof error, "%s", tr("update.feed_memory", "Not enough memory to read the release list."));
    } else {
        size_t length = 0;
        int status = infp_http_get(url, INFINITY_PRODUCT_ID, body, FEED_CAP, &length, 15000);
        if (status == 0) {
            say("update: %s", infp_http_error());
            snprintf(error, sizeof error, "%s", tr("update.feed_unreachable", "The release list could not be reached. Check the connection and try again."));
        } else if (status != 200) snprintf(error, sizeof error, tr("update.feed_http", "The release list could not be read (HTTP %d). Try again later."), status);
        else if (length >= FEED_CAP - 1 || !newest(body, &current, trials != 0, found)) snprintf(error, sizeof error, "%s", tr("update.feed_bad", "The release list could not be understood."));
        else ok = 1;
    }
    say("update: check of %s%s: %s", version, trials ? " (with releases to try out)" : "", !ok ? error : found->tag[0] ? found->tag : "nothing newer");
    infp_os_lock(&g_lock);
    int fresh = 0;
    S.checking = 0;
    if (!at_work() && trials == S.trials) {   // (else: the answer is to an old question, and the next check is on its way)
        if (!ok) {
            snprintf(S.error, sizeof S.error, "%s", error);
            if (S.state != INFINITY_UPDATE_AVAILABLE) S.state = INFINITY_UPDATE_FAILED;   // what an earlier answer found still stands
        } else {
            S.error[0] = 0;
            S.checked = (int64_t)time(NULL);
            forget();
            S.state = found->tag[0] ? INFINITY_UPDATE_AVAILABLE : INFINITY_UPDATE_CURRENT;
            if (found->tag[0]) {
                snprintf(S.latest, sizeof S.latest, "%s", found->text);
                snprintf(g_tag, sizeof g_tag, "%s", found->tag);
                snprintf(S.notes, sizeof S.notes, "%s", found->notes);
                g_has_package = found->package;
                S.can_install = found->package && updater_present();
            }
            fresh = 1;
        }
    }
    if (g_check_again) S.checking = 1;
    const InfinityUpdate copy = S;
    char tag[64];
    const int package = g_has_package;
    snprintf(tag, sizeof tag, "%s", g_tag);
    infp_os_unlock(&g_lock);
    if (fresh) keep(&copy, tag, package);
    free(body);
    free(found);
    changed();
}

static void check_thread(void *arg) {
    (void)arg;
    for (int more = 1; more;) {
        check_now();
        infp_os_lock(&g_lock);
        more = g_check_again && !infp_os_load(&g_closing);
        g_check_again = 0;
        if (!more) g_check_runs = 0;   // from here on the thread only ends: ask_locked may wait for it
        infp_os_unlock(&g_lock);
    }
}

// g_lock held. again: also while a check runs, for the one after it.
static int ask_locked(int again) {
    if (S.state == INFINITY_UPDATE_DEVELOPMENT || at_work() || infp_os_load(&g_closing) || (S.checking && !again)) return 0;
    if (g_check_runs) {   // the thread still tells of the last one: it goes on with this one
        g_check_again = 1, S.checking = 1;
        return 1;
    }
    infp_os_thread_join(g_check);
    g_check = infp_os_thread_new(check_thread, NULL);   // (it waits for g_lock first)
    if (!g_check) return 0;
    g_check_runs = 1, S.checking = 1;
    return 1;
}

int infinity_update_check(void) {
    if (!infp_os_load(&g_open)) return 0;
    infp_os_lock(&g_lock);
    const int asked = ask_locked(0);
    infp_os_unlock(&g_lock);
    if (asked) changed();
    return asked;
}

int infinity_update_trials(int on) {
    if (!infp_os_load(&g_open)) return 0;
    infp_os_lock(&g_lock);
    const int other = S.trials != (uint32_t)(on != 0);
    S.trials = on != 0;
    if (other && S.state != INFINITY_UPDATE_DEVELOPMENT && !at_work()) {
        forget();
        S.state = INFINITY_UPDATE_NONE, S.checked = 0;
        ask_locked(1);
    }
    infp_os_unlock(&g_lock);
    if (other) changed();
    return 1;
}

// ---- open and close
int infinity_update_open(const InfinityUpdateConfig *config) {
    char path[800], byte;
    InfpUpdSemVer v;
    if (!config || config->size < sizeof(uint32_t)) return 0;
    InfinityUpdateConfig c = {0};
    memcpy(&c, config, config->size < sizeof c ? config->size : sizeof c);
    if (!c.version || !c.version[0] || strlen(c.version) >= sizeof S.current || !c.mod_folder || !c.mod_folder[0] ||
        strlen(c.mod_folder) >= sizeof g_mod_dir || (c.data_folder && strlen(c.data_folder) >= sizeof g_data_dir))
        return 0;
    if (!infp_os_take(&g_open, 0, 2)) return 0;   // 2: nobody else's yet
    infp_os_lock(&g_lock);
    C = c;
    snprintf(g_mod_dir, sizeof g_mod_dir, "%s", c.mod_folder);
    snprintf(g_data_dir, sizeof g_data_dir, "%s", c.data_folder ? c.data_folder : "");
    for (size_t n = strlen(g_mod_dir); n > 1 && (g_mod_dir[n - 1] == '/' || g_mod_dir[n - 1] == '\\');) g_mod_dir[--n] = 0;
    memset(&S, 0, sizeof S);
    forget();
    S.size = sizeof S;
    S.trials = (c.flags & INFINITY_UPDATE_TRIALS) != 0;
    snprintf(S.current, sizeof S.current, "%s", c.version);
    C.version = S.current, C.mod_folder = g_mod_dir, C.data_folder = g_data_dir;
    infp_os_store(&g_closing, 0);
    int fresh = 0;
    const int known = infp_upd_semver_parse(S.current, &v), release = known && (!v.pre[0] || infp_upd_semver_is_rc(&v));
    if (!known) S.state = INFINITY_UPDATE_DEVELOPMENT;
    else fresh = recall() && (int64_t)time(NULL) - S.checked < KEPT_SECONDS;
    const int installed = snprintf(path, sizeof path, "%s" SEP "mod.json", g_mod_dir) < (int)sizeof path && infp_os_read_file(path, &byte, 1) >= 0;
    infp_os_store(&g_open, 1);
    if ((c.flags & INFINITY_UPDATE_ASK) && release && installed && !fresh) ask_locked(0);
    infp_os_unlock(&g_lock);
    return 1;
}

void infinity_update_close(void) {
    if (!infp_os_take(&g_open, 1, 2)) return;
    infp_os_lock(&g_lock);
    infp_os_store(&g_closing, 1);
    InfpOsThread *check = g_check, *watch = g_watch;
    g_check = g_watch = NULL;
    infp_os_unlock(&g_lock);
    infp_os_thread_join(check);
    infp_os_thread_join(watch);
    infp_os_lock(&g_lock);
    memset(&C, 0, sizeof C);
    infp_os_unlock(&g_lock);
    infp_os_store(&g_open, 0);
}

// ---- the updater
#ifndef _WIN32
// sh <script> <args>, in a session of its own, a child of this process: *proc is its pid, for infp_os_proc_ended (its end
// and its exit code while the game runs; a --live updater does not have to outlive the game). args: words without
// blanks inside.
static int spawn_script(const char *script, const char *args, uintptr_t *proc) {
    *proc = 0;
    char line[600], *argv[24] = {"/bin/sh", (char *)(uintptr_t)script};
    int n = 2;
    if (snprintf(line, sizeof line, "%s", args) >= (int)sizeof line) return 0;
    char *save = NULL;
    for (char *word = strtok_r(line, " ", &save); word && n < 23; word = strtok_r(NULL, " ", &save)) argv[n++] = word;
    argv[n] = NULL;
    pid_t pid = fork();
    if (pid < 0) return 0;
    if (pid == 0) {
        setsid();
        execv(argv[0], argv);
        _exit(127);
    }
    *proc = (uintptr_t)pid;
    return 1;
}
#endif

// name in the game's folder: two above the mod's (<game>/mods/<mod>), as the updater takes it.
static int game_path(char *out, size_t cap, const char *name) {
    return snprintf(out, cap, "%s" SEP ".." SEP ".." SEP "%s", g_mod_dir, name) < (int)cap;
}
// <game>/.<id>-update/result.txt: the updater's outcome (updater.c write_result); RESULT_FALLBACK in the mod's folder
// when it could not use the game's.
static int result_path(char *out, size_t cap) { return game_path(out, cap, WORK_DIR SEP "result.txt"); }
static int fallback_path(char *out, size_t cap) { return snprintf(out, cap, "%s" SEP RESULT_FALLBACK, g_mod_dir) < (int)cap; }

// A finished result file (code=, then a whole line): 1, with its code and message.
static int read_result(const char *path, char code[16], char message[400]) {
    char text[700];
    long n = infp_os_read_file(path, text, sizeof text - 1);
    if (n <= 0) return 0;
    text[n] = 0;
    if (!line_value(text, "code", code, 16) || !strchr(text, '\n')) return 0;
    line_value(text, "message", message, 400);
    return 1;
}
static int read_results(char code[16], char message[400]) {
    char path[800];
    return (result_path(path, sizeof path) && read_result(path, code, message)) ||
           (fallback_path(path, sizeof path) && read_result(path, code, message));
}

// What the player can always do, after the problem: the release's package, by hand.
static void append_by_hand(char *out, size_t cap, const char *latest) {
    size_t n = strlen(out);
    if (n + 2 >= cap) return;
    out[n++] = ' ', out[n] = 0;
    snprintf(out + n, cap - n, tr("update.by_hand", "Install it by hand: download " INFINITY_PRODUCT_ID "-mod-%s.zip from github.com/" REPO "/releases."), latest);
}

static const char *no_game(void) { return tr("update.no_game", "The mod is not in the game's mods folder, so it cannot update itself."); }
static const char *no_write(void) { return tr("update.no_write", "The game's folder cannot be written to, so the mod cannot update itself."); }
static const char *no_start(void) {
    return tr("update.updater_failed", "The updater could not be started. Install " INFINITY_PRODUCT_NAME " again to repair it.");
}

// 1 when the mod's folder is one of a folder named mods: the updater takes no other place for an install.
static int in_mods_folder(void) {
    size_t end = strlen(g_mod_dir);
    while (end && g_mod_dir[end - 1] != '/' && g_mod_dir[end - 1] != '\\') end--;   // the mod's own name
    while (end && (g_mod_dir[end - 1] == '/' || g_mod_dir[end - 1] == '\\')) end--;
    if (end < 5 || (g_mod_dir[end - 5] != '/' && g_mod_dir[end - 5] != '\\')) return 0;
    for (int i = 0; i < 4; i++) {
        char c = g_mod_dir[end - 4 + (size_t)i];
#ifdef _WIN32
        if (c >= 'A' && c <= 'Z') c = (char)(c + 32);
#endif
        if (c != "mods"[i]) return 0;
    }
    return 1;
}

// Why the updater could not install anything here, asked before it is started: the mod in the game's mods folder, a
// game folder this user can write (the updater keeps its work there). NULL when both hold.
static const char *folder_problem(void) {
    char path[800];
    if (!in_mods_folder()) return no_game();
    if (!game_path(path, sizeof path, WORK_DIR) || !infp_os_mkdirs(path) || !game_path(path, sizeof path, WORK_DIR SEP "write-test") ||
        !infp_os_write_private(path, "1", 1) || !infp_os_remove(path))
        return no_write();
    return NULL;
}

// The updater ended with no result file: why, as far as the mod can tell. Exit 1 and 6 are the updater's own (no game,
// a folder it could not write); one that is gone from the mod's folder, or that ended at once with any other code, was
// most likely stopped by a security program.
static void no_answer(long code, int quick, char *out, size_t cap) {
#ifndef _WIN32
    quick = 0;   // no security program to blame here: what 1 and 6 mean, or the code (127: /bin/sh could not run it)
    if (!updater_present()) {
        snprintf(out, cap, "%s", no_start());
        return;
    }
#endif
    if (!updater_present() || (quick && code != 1 && code != 6))
        snprintf(out, cap, tr("update.blocked", "The updater stopped without an answer (code %ld): Windows Security or an antivirus may have "
                                                "blocked or removed " INFINITY_PRODUCT_ID "-updater.exe."), code);
    else if (code == 1) snprintf(out, cap, "%s", no_game());
    else if (code == 6) snprintf(out, cap, "%s", no_write());
    else snprintf(out, cap, tr("update.no_answer", "The updater ended without an answer (code %ld)."), code);
}

static void failed(char *error, size_t cap, const char *latest) {
    append_by_hand(error, cap, latest);
    infp_os_lock(&g_lock);
    S.state = INFINITY_UPDATE_AVAILABLE;
    snprintf(S.error, sizeof S.error, "%s", error);
    infp_os_unlock(&g_lock);
}

// The program again, with the mod just installed: the updater waits for its end and starts it. 1 when it closes.
static int restart(void) {
#ifdef _WIN32
    char exe[800], args[120];
    if (!C.restart || snprintf(exe, sizeof exe, "%s" SEP UPDATER_FILE, g_mod_dir) >= (int)sizeof exe) return 0;
    snprintf(args, sizeof args, "--relaunch --wait-pid %lu --wait-seconds 60 --quiet", infp_os_process_id());
    const int started = infp_os_spawn(exe, args);
    say("update: %s %s: %s", UPDATER_FILE, args, started ? "started" : "did not start");
    if (!started) return 0;
    AllowSetForegroundWindow(ASFW_ANY);   // the new window comes to the front
    return C.restart(C.user) == 1;
#else
    return 0;
#endif
}

// The updater's end, on a thread of its own: its result, read every half second for as long as it runs, or ten minutes
// where that cannot be told (it writes one whatever happens, also when another one is at work). An updater that ends
// without one is told at once, with what its end says. One that waits for this game to quit gives up too, when it doesn't.
static void watch_thread(void *arg) {
    (void)arg;
    char code[16], value[400], latest[48], error[ERRORS] = "";
    infp_os_lock(&g_lock);
    snprintf(latest, sizeof latest, "%s", S.latest);
    const uintptr_t proc = g_proc;
    const int live = S.at_once != 0;
    infp_os_unlock(&g_lock);
    int done = 0, runs = 1;
    for (int i = 0; (i < 1200 || runs) && !done; i++) {
        for (int k = 0; k < 10 && !infp_os_load(&g_closing); k++) infp_os_sleep_ms(50);
        if (infp_os_load(&g_closing)) break;   // the updater goes on without this
        long exit_code = -1;
        const int end = infp_os_proc_ended(proc, &exit_code), ended = end == 1;   // asked first: the result is written before the end
        runs = end == 0;
        if (read_results(code, value)) {
            done = 1;
            if (!strcmp(code, "0")) {
                // closing: "started" stays until the process ends; one that stays says "installed" after all
                if (live && restart())
                    for (int k = 0; k < 200 && !infp_os_load(&g_closing); k++) infp_os_sleep_ms(50);
                infp_os_lock(&g_lock);
                S.state = INFINITY_UPDATE_INSTALLED, S.error[0] = 0;
                infp_os_unlock(&g_lock);
            } else {
                snprintf(error, sizeof error, "%s", value[0] ? value : tr("update.install_failed", "The update could not be installed."));
                failed(error, sizeof error, latest);
            }
            say("update: the updater ended (code %s)%s%s", code, value[0] ? ": " : "", value);
        } else if (ended) {
            done = 1;
            no_answer(exit_code, i < 6, error, sizeof error);
            say("update: the updater ended after %d ms with code %ld and no result (updater %s): %s", (i + 1) * 500, exit_code,
                updater_present() ? "still there" : "gone", error);
            failed(error, sizeof error, latest);
        }
    }
    const int closing = infp_os_load(&g_closing);
    if (!done && !closing) {
        snprintf(error, sizeof error, "%s", tr("update.install_failed", "The update could not be installed."));
        failed(error, sizeof error, latest);
        say("update: the updater gave no answer in ten minutes");
    }
    infp_os_proc_close(proc);
    if (!closing) changed();
    infp_os_lock(&g_lock);
    g_proc = 0, g_watch_runs = 0;
    infp_os_unlock(&g_lock);
}

int infinity_update_install(void) {
    char exe[800], args[400], latest[48], tag[64], path[800];
    if (!infp_os_load(&g_open)) return 0;
    // Where the game can't quit, the updater installs at once and the next start loads it. Elsewhere than on Windows always
    // so, and the game is not closed: a file a running program holds may be renamed away there, so the swap does not wait
    // for the game. An updater that waited for the game to close had to outlive it, and where Steam started the game it was
    // ended with it, without a word to the player.
#ifdef _WIN32
    const int live = !C.quit;
#else
    const int live = 1;
#endif
    infp_os_lock(&g_lock);
    const int can = S.state == INFINITY_UPDATE_AVAILABLE && S.can_install && tag_ok(g_tag) && !g_watch_runs && !infp_os_load(&g_closing) &&
                    snprintf(exe, sizeof exe, "%s" SEP UPDATER_FILE, g_mod_dir) < (int)sizeof exe;
    snprintf(latest, sizeof latest, "%s", S.latest);
    snprintf(tag, sizeof tag, "%s", g_tag);
    if (can) S.state = INFINITY_UPDATE_STARTED, S.at_once = (uint32_t)live;   // this one's, before the lock goes: one at a time
    infp_os_unlock(&g_lock);
    if (!can) return 0;
    // what would stop the updater before it writes a word: said now, with the way by hand, and nothing is started
    char error[ERRORS];
    const char *problem = folder_problem();
    if (problem) {
        say("update: not started: %s", problem);
        snprintf(error, sizeof error, "%s", problem);
        failed(error, sizeof error, latest);
        changed();
        return 0;
    }
    // the last one's outcome is not this one's
    if (result_path(path, sizeof path)) infp_os_remove(path);
    if (fallback_path(path, sizeof path)) infp_os_remove(path);
    if (live) snprintf(args, sizeof args, "--version %s --tag %s --live --quiet", latest, tag);
    else snprintf(args, sizeof args, "--version %s --tag %s --wait-pid %lu --restart", latest, tag, infp_os_process_id());
    uintptr_t proc = 0;
#ifdef _WIN32
    const int started = infp_os_spawn_proc(exe, args, &proc);
#else
    const int started = spawn_script(exe, args, &proc);
#endif
    say("update: %s %s: %s", UPDATER_FILE, args, started ? "started" : "did not start");
    int watched = 0;
    if (!started) snprintf(error, sizeof error, "%s", no_start());   // (the mod's own function: with no lock held)
    infp_os_lock(&g_lock);
    if (!started) {
        S.state = INFINITY_UPDATE_AVAILABLE;
        snprintf(S.error, sizeof S.error, "%s", error);
    } else {
        S.error[0] = 0;
        if (!infp_os_load(&g_closing)) {
            infp_os_thread_join(g_watch);
            g_proc = proc;
            g_watch = infp_os_thread_new(watch_thread, NULL);   // (it waits for g_lock first)
            watched = g_watch_runs = g_watch != NULL;
        }
    }
    infp_os_unlock(&g_lock);
    if (!watched) infp_os_proc_close(proc);
    if (started && !watched) say("update: the updater's end cannot be watched: the next start shows the version");
    changed();
    if (started && !live) C.quit(C.user);
    return started;
}
