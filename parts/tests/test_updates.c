// SPDX-License-Identifier: MIT
// infinity_update.h against a release list (fake_release.py): what counts as newer, releases to try out, the notes, the kept
// answer, a list that can't be read, and asking from within its own function.
//     test_updates <an empty folder>
#undef NDEBUG
#include "../include/infinity_update.h"
#include "../src/os.h"

#include <assert.h>
#include <stdlib.h>
#include <string.h>

static int32_t g_again;
static void changed(void *user) {
    (void)user;
    InfinityUpdate u = {.size = sizeof u};
    if (infinity_update_state(&u) && !u.checking && infp_os_take(&g_again, 1, 0)) assert(infinity_update_check());   // from within
}
static const char *german(void *user, const char *key, const char *english) {
    (void)user, (void)english;
    return strcmp(key, "update.feed_http") ? NULL : "Fehler %d.";
}

static InfinityUpdate wait_for(void) {
    InfinityUpdate u = {.size = sizeof u};
    for (int i = 0; i < 400; i++) {
        assert(infinity_update_state(&u));
        if (!u.checking && u.state != INFINITY_UPDATE_NONE) return u;
        infp_os_sleep_ms(25);
    }
    assert(!"no answer");
    return u;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    InfinityUpdateConfig c = {.size = sizeof c, .version = "1.0.0", .mod_folder = argv[1], .data_folder = argv[1], .changed = changed};
    InfinityUpdate u = {.size = sizeof u};
    // a development build has nothing to compare; a version is needed
    c.version = "dev";
    assert(infinity_update_open(&c) && infinity_update_state(&u) && u.state == INFINITY_UPDATE_DEVELOPMENT && !infinity_update_check());
    infinity_update_close();
    c.version = NULL;
    assert(!infinity_update_open(&c));
    // the list has v1.1.0 and alpha-v1.2.0-rc.1
    c.version = "1.0.0";
    assert(infinity_update_open(&c) && infinity_update_check());
    u = wait_for();
    assert(u.state == INFINITY_UPDATE_AVAILABLE && !strcmp(u.latest, "1.1.0") && !strcmp(u.notes, "What is new in 1.1.0") && u.checked);
    assert(!u.can_install && !infinity_update_install());   // there is no updater in this folder
    assert(infinity_update_trials(1));
    u = wait_for();
    assert(u.trials && !strcmp(u.latest, "1.2.0-rc.1"));
    assert(infinity_update_trials(0) && infinity_update_trials(1) && infinity_update_trials(0));   // faster than the answers: the last one counts
    u = wait_for();
    assert(!u.trials && !strcmp(u.latest, "1.1.0"));
    infp_os_store(&g_again, 1);
    assert(infinity_update_check());
    for (int i = 0; i < 400 && infp_os_load(&g_again); i++) infp_os_sleep_ms(25);
    assert(!infp_os_load(&g_again) && wait_for().state == INFINITY_UPDATE_AVAILABLE);
    infinity_update_close();
    // the kept answer, for this version alone
    assert(infinity_update_open(&c) && infinity_update_state(&u) && u.state == INFINITY_UPDATE_AVAILABLE && !strcmp(u.notes, "What is new in 1.1.0"));
    infinity_update_close();
    c.version = "1.1.0";
    assert(infinity_update_open(&c) && infinity_update_state(&u) && u.state == INFINITY_UPDATE_NONE && infinity_update_check());
    assert(wait_for().state == INFINITY_UPDATE_CURRENT);
    infinity_update_close();
    // a caller built against a shorter struct gets that much of it
    struct { InfinityUpdate u; } part;
    memset(&part, 7, sizeof part);
    part.u.size = 8;
    assert(infinity_update_open(&c) && infinity_update_state(&part.u) && part.u.size == 8 && part.u.checking == 0x07070707u);
    infinity_update_close();
    // a host that answers something else
#ifdef _WIN32
    SetEnvironmentVariableA("EXAMPLE_UPDATE_API", getenv("OTHER_API"));
#else
    setenv("EXAMPLE_UPDATE_API", getenv("OTHER_API"), 1);
#endif
    c.text = german;
    assert(infinity_update_open(&c) && infinity_update_check());
    u = wait_for();
    assert(u.state == INFINITY_UPDATE_CURRENT || u.state == INFINITY_UPDATE_FAILED);
    assert(!strcmp(u.error, "Fehler 404."));
    infinity_update_close();
    printf("test_updates: OK\n");
    return 0;
}
