/* SPDX-License-Identifier: MIT
 *
 * infinity_update.h: a mod that updates itself from its releases on GitHub. Optional, and by itself: it needs neither
 * infinity.h nor an account. When infinity.h says INFINITY_E_UPDATE (this game must be updated to play online), this is what to offer.
 *
 * It is for a mod that lives in a folder of its own, <game>/mods/<id>, with a mod.json that has its "version". A file that
 * the new version no longer has is taken away only in <game>/mods/<id>/plugin/, the folder for what gets loaded.
 *
 *     InfinityUpdateConfig c = {.size = sizeof c, .version = "1.4.0", .mod_folder = folder, .changed = redraw, .quit = quit};
 *     infinity_update_open(&c);
 *     ... each time you draw:  infinity_update_state(&u); if (u.state == INFINITY_UPDATE_AVAILABLE) ... a button that calls
 *     infinity_update_install();
 *     ... at the end:          infinity_update_close();
 *
 * Finding: the release list of INFINITY_PRODUCT_REPO (infinity_product.h). A release is tagged v1.5.0, one to try out
 * alpha-v1.5.0-rc.1. Its files: <id>-mod-<version>.zip with everything under <id>/, SHA256SUMS, and for a mod with a
 * release key SHA256SUMS.sig (signing.py makes both).
 *
 * Installing: the mod never touches its own files. It starts the updater, a small program that ships in the mod's folder
 * (<id>-updater.exe; on Linux <id>-updater with <id>-updater.sh). That one downloads the release, checks it before anything
 * else, waits for the game to be gone, swaps the files one by one, puts them all back if one fails, and starts the game
 * again. Where the game can't end itself, and on Linux always, it swaps them at once, and the next start is the new version.
 *
 * A game that doesn't quit after all is told so: the updater waits 15 minutes for it, and changes nothing while it runs.
 *
 * There is one of these per process. No call waits on the network, but for infinity_update_close. Every function may be
 * called from any thread. */
#ifndef INFINITY_UPDATE_H
#define INFINITY_UPDATE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {                                  /* InfinityUpdate.state */
    INFINITY_UPDATE_NONE = 0,           /* not asked yet */
    INFINITY_UPDATE_DEVELOPMENT = 1,    /* this is no release's version ("dev"): there is nothing to compare */
    INFINITY_UPDATE_CURRENT = 2,        /* no release is newer */
    INFINITY_UPDATE_AVAILABLE = 3,      /* latest is newer */
    INFINITY_UPDATE_FAILED = 4,         /* the list could not be read: error */
    INFINITY_UPDATE_STARTED = 5,        /* the updater is at work */
    INFINITY_UPDATE_INSTALLED = 6       /* latest is installed, and the next start of the game runs it */
};

enum {                                  /* InfinityUpdateConfig.flags */
    INFINITY_UPDATE_ASK = 1,            /* ask by itself when it opens, at most every six hours. Not for a development
                                           build, nor for a mod_folder without a mod.json */
    INFINITY_UPDATE_TRIALS = 2          /* releases to try out count too: the player's choice, which you keep */
};

typedef struct InfinityUpdateConfig {
    uint32_t size;
    uint32_t flags;
    const char *version;                /* the running one: "1.4.0" */
    const char *mod_folder;             /* <game>/mods/<id>, the whole path from the root on */
    const char *data_folder;            /* where it keeps the last answer. NULL: a folder <id> in the user's own data */
    /* All of these may be NULL, and changed and log may come from any thread. */
    void (*changed)(void *user);        /* infinity_update_state has something new */
    void (*log)(void *user, const char *line);
    void (*quit)(void *user);           /* ends the game, so that the updater can go on: called by infinity_update_install,
                                           on its thread. NULL: this process can't end itself (Windows) */
    int (*restart)(void *user);         /* Windows, with quit NULL: the new version is in, and the updater waits up to a minute to start
                                           this program again. Ask it to close, and return 1; 0: it stays open after all.
                                           Any thread */
    const char *(*text)(void *user, const char *key, const char *english); /* your translation of key, or english: the
                                           keys are in src/update.c, and in no catalogue: these are your own to translate. It
                                           has the same % parts, in the same order. Any thread */
    void *user;
} InfinityUpdateConfig;

typedef struct InfinityUpdate {
    uint32_t size;
    uint32_t state;                     /* INFINITY_UPDATE_* */
    uint32_t checking;                  /* the list is being read */
    uint32_t trials;                    /* releases to try out count too */
    uint32_t can_install;               /* infinity_update_install can do it: the release has its package, and the updater is here */
    uint32_t at_once;                   /* started or installed without closing the game */
    int64_t checked;                    /* the last answer, in Unix seconds; 0: never */
    char current[48];
    char latest[48];                    /* available, started, installed */
    char notes[1500];                   /* what the release says of itself, up to its first rule (---) */
    char error[1000];                   /* why the list or the update failed, for the player, with the way to do it by hand */
} InfinityUpdate;

/* 1, or 0: it is open already, or version, mod_folder or size is missing. */
int infinity_update_open(const InfinityUpdateConfig *config);
/* Nothing of it runs once it returned: it waits for a request on its way (a moment; on a network that
 * says nothing at most a minute). An updater at work goes on. Not from
 * within one of your functions above, and not while another thread is in a call. */
void infinity_update_close(void);
/* 1; 0 while it is not open. */
int infinity_update_state(InfinityUpdate *out);
/* Reads the list now. 0: it is being read already, or there is nothing to compare. */
int infinity_update_check(void);
/* Whether releases to try out count: what was found is forgotten, and the list read again. */
int infinity_update_trials(int on);
/* Starts the updater for latest, and calls quit. 0: error says why. */
int infinity_update_install(void);

#ifdef __cplusplus
}
#endif
#endif
