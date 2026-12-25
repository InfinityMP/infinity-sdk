// SPDX-License-Identifier: MIT
// The game of test_updater.py: a program where a runtime's would be (<game>/runtime/bin/), which does with infinity_update.h
// what a mod does: asks the fake release list (<ENV>_UPDATE_API), then installs what it found.
//
//   update-game <mod folder> <report file> [anything]   one run, a line or more appended to the report
//   update-game <mod folder> <report file> --stay N     a game that just runs for N seconds
//   update-game <mod folder> <report file> --live       one that can't end itself: installed at once, and how it went is
//                                                       reported. Elsewhere than on Windows every run's update is so
//   update-game <mod folder> <report file> --stubborn   Windows: one that is asked to quit and stays until it is told how
//                                                       it went; started again, it says so and ends
//   update-game --version ...                           stands in for an updater that is stopped at once: exit 77, no word
//
// Its version is the one in <mod folder>/mod.json, as a mod's is the one it was built with: started again after an update,
// it is the new version and finds nothing newer.
#include "../include/infinity_update.h"
#include "../src/os.h"

#include <stdlib.h>
#include <string.h>

static int32_t g_quit, g_changes;
static void on_quit(void *user) { (void)user, infp_os_store(&g_quit, 1); }
static void on_change(void *user) { (void)user, __atomic_add_fetch(&g_changes, 1, __ATOMIC_SEQ_CST); }
static void on_log(void *user, const char *line) { (void)user, fprintf(stderr, "update-game: %s\n", line); }

static int mod_version(const char *mod, char *out, size_t cap) {
    char path[900], text[2000];
    snprintf(path, sizeof path, "%s/mod.json", mod);
    long n = infp_os_read_file(path, text, sizeof text - 1);
    if (n <= 0) return 0;
    text[n] = 0;
    const char *p = strstr(text, "\"version\"");
    if (!p || !(p = strchr(p + 9, ':')) || !(p = strchr(p, '"'))) return 0;
    const char *end = strchr(++p, '"');
    if (!end || (size_t)(end - p) >= cap) return 0;
    memcpy(out, p, (size_t)(end - p));
    out[end - p] = 0;
    return 1;
}

int main(int argc, char **argv) {
    static const char *const kStates[] = {"none", "dev", "current", "available", "failed", "started", "installed"};
    InfinityUpdate u = {.size = sizeof u};
    char version[48] = "";
    if (argc < 3) return 2;
    if (!strcmp(argv[1], "--version")) return 77;
    const int cannot_quit = argc == 4 && !strcmp(argv[3], "--live");
#ifdef _WIN32
    const int live = cannot_quit;
#else
    const int live = 1;
#endif
    if (argc == 5 && !strcmp(argv[3], "--stay")) {
        infp_os_sleep_ms((uint32_t)atoi(argv[4]) * 1000);
        return 0;
    }
    FILE *report = fopen(argv[2], "ab");
    if (!report || !mod_version(argv[1], version, sizeof version)) return 3;
    setvbuf(report, NULL, _IONBF, 0);
    const int stubborn = !live && argc == 4 && !strcmp(argv[3], "--stubborn");
    if (stubborn && !fseek(report, 0, SEEK_END) && ftell(report) > 0) return fprintf(report, "started again\n"), fclose(report), 0;

    // opened, and closed again at once with a check on its way: nothing of it is left behind
    InfinityUpdateConfig c = {.size = sizeof c, .version = version, .mod_folder = argv[1], .data_folder = getenv("UPDATE_GAME_DATA"),
                              .changed = on_change, .log = on_log, .quit = cannot_quit ? NULL : on_quit};
    if (!infinity_update_open(&c) || infinity_update_open(&c) || !infinity_update_check()) return 4;
    infinity_update_close();
    if (infinity_update_check() || infinity_update_state(&u) || infinity_update_install()) return 5;

    if (!infinity_update_open(&c)) return 6;
    infinity_update_check();
    for (int i = 0; i < 600; i++) {
        infp_os_sleep_ms(50);
        infinity_update_state(&u);
        if (!u.checking && u.state != INFINITY_UPDATE_NONE) break;
    }
    fprintf(report, "run version=%s state=%s latest=%s can_install=%u error=%s args=", version, u.state < 7 ? kStates[u.state] : "?", u.latest,
            u.can_install, u.error);
    for (int i = 3; i < argc; i++) fprintf(report, "[%s]", argv[i]);
    fprintf(report, "\n");
    if (live && u.state == INFINITY_UPDATE_AVAILABLE && u.can_install) {
        const int started = infinity_update_install();
        const uint64_t from = infp_os_ms();
        do {
            infp_os_sleep_ms(50);
            infinity_update_state(&u);
        } while (u.state == INFINITY_UPDATE_STARTED && infp_os_ms() - from < 60000);
        fprintf(report, "live started=%d state=%s quick=%d error=%s\n", started, kStates[u.state], infp_os_ms() - from < 10000, u.error);
        if (infp_os_load(&g_quit)) fprintf(report, "quit asked\n");   // an update at once never closes the game
    } else if (stubborn && u.state == INFINITY_UPDATE_AVAILABLE && u.can_install) {
        infinity_update_install();
        for (int i = 0; i < 1200; i++) {
            infp_os_sleep_ms(50);
            infinity_update_state(&u);
            if (u.state != INFINITY_UPDATE_STARTED) break;
        }
        fprintf(report, "stayed quit=%d state=%s error=%s\n", (int)infp_os_load(&g_quit), kStates[u.state], u.error);
        infp_os_sleep_ms(1500);
        fprintf(report, "leaving\n");
    } else if (u.state == INFINITY_UPDATE_AVAILABLE && u.can_install) {
        const int started = infinity_update_install();
        infinity_update_state(&u);
        fprintf(report, "install started=%d quit=%d state=%s\n", started, (int)infp_os_load(&g_quit), kStates[u.state]);
        // a game takes a moment to close: the updater must not have touched a file by then
        infp_os_sleep_ms(1500);
        mod_version(argv[1], version, sizeof version);
        fprintf(report, "closing version=%s\n", version);
    }
    fclose(report);
    infinity_update_close();
    return infp_os_load(&g_changes) ? 0 : 7;
}
