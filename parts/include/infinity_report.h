/* SPDX-License-Identifier: MIT
 *
 * infinity_report.h: "Found a bug?". One zip on the player's Desktop with the logs you name, without their secrets, and the
 * address of your issue form with the versions filled in. Optional, and by itself: it needs nothing else of the SDK.
 *
 * Nothing is sent anywhere. The player sees the zip, opens the form in their own browser, and drags it there.
 *
 *     InfinityReportFile files[] = {{"C:/game/mods/examplemp/examplemp.log", "examplemp.log", 0},
 *                                   {"C:/game/crash-*", "crash/", INFINITY_REPORT_IF_ROOM}};
 *     InfinityReportConfig c = {.size = sizeof c, .id = "examplemp", .name = "ExampleMP", .version = "1.4.0",
 *                               .issues = "https://github.com/example/examplemp/issues/new?template=bug_report.yml",
 *                               .files = files, .file_count = 2};
 *     InfinityReport r = {.size = sizeof r};
 *     infinity_report_make(&c, &r);          (on a thread of yours: it reads and packs some megabytes)
 *     infinity_report_open(&r);
 *
 * Overwritten in every file: the secrets you give it. In text files also what follows "pin", "ticket", "token", "password",
 * "passwd", "secret", "api_key" or "bearer", by itself or at the end of a name (refreshToken, access_token), the rest of the line
 * after "authorization" and "cookie", and the name of the player's account on this computer in folder paths; in other files,
 * that name anywhere. It is a net under your own care, not in place of it: never log a secret.
 *
 * Of a file over 64 MB its end goes in, the newest part of a log. */
#ifndef INFINITY_REPORT_H
#define INFINITY_REPORT_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {                                  /* InfinityReportFile.flags */
    INFINITY_REPORT_IF_ROOM = 1         /* only while the zip stays under INFINITY_REPORT_MOST; the others always go in */
};
enum { INFINITY_REPORT_MOST = 24000000 };   /* GitHub takes files of up to 25 MB */

typedef struct InfinityReportFile {
    const char *path;                   /* one file, or with a * at its end every file whose name starts so, the newest
                                           first, at most 64 */
    const char *in_zip;                 /* its name there; with a * the folder, ending with a / */
    uint32_t flags;
} InfinityReportFile;

typedef struct InfinityReportConfig {
    uint32_t size;
    uint32_t file_count;
    const char *id;                     /* lowercase, for file names: <id>-bug-<time>.zip */
    const char *name;                   /* the mod, as players know it */
    const char *version;
    const char *issues;                 /* your "new issue" address, or NULL. version, platform, time and logs are added to
                                           it: the ids of the fields of a GitHub issue form */
    const char *facts;                  /* what else to say in report.txt, a line each: "Network: Infinity\nIn a race: yes".
                                           NULL: nothing */
    const char *const *secrets;         /* texts to overwrite wherever they are, 4 characters or more each */
    uint32_t secret_count;
    const InfinityReportFile *files;
    const char *folder;                 /* where the zip goes when there is no Desktop, as in Steam's Game Mode; or NULL */
    uint32_t to_folder;                 /* 1: into folder, whether there is a Desktop or not */
} InfinityReportConfig;

typedef struct InfinityReport {
    uint32_t size;
    uint32_t files;                     /* how many are in it */
    uint32_t left_out;                  /* how many had no room: index.txt in the zip names them */
    uint32_t on_desktop;
    uint64_t bytes;
    char zip[1024];                     /* its path; "": it could not be written, and error says why */
    char url[2048];                     /* the issue form, also without a zip; "" without issues */
    char error[256];                    /* in English */
} InfinityReport;

/* 1 when the zip is written. */
int infinity_report_make(const InfinityReportConfig *config, InfinityReport *out);
/* Opens the zip's folder and the form in the browser. 1 when the system took the form, which does not say that a window
 * came up: show url as well. */
int infinity_report_open(const InfinityReport *report);

#ifdef __cplusplus
}
#endif
#endif
