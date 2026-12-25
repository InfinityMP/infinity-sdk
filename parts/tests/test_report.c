// SPDX-License-Identifier: MIT
// infinity_report.h: a whole report of a made-up game's folder, read back with the updater's zip reader: its files, the
// secrets gone from every one of them, what had no room, and the form's address.
//     test_report <an empty folder>
#undef NDEBUG
#include "../include/infinity_report.h"
#include "../src/os.h"
#include "../updater/upd_zip.h"

#include <assert.h>
#include <stdlib.h>
#include <string.h>

static const char *root;

static void put(const char *name, const void *data, size_t n) {
    char path[900];
    snprintf(path, sizeof path, "%s/%s", root, name);
    FILE *f = infp_os_fopen(path, "wb");
    assert(f && fwrite(data, 1, n, f) == n);
    fclose(f);
}
static void put_text(const char *name, const char *text) { put(name, text, strlen(text)); }
static int has(const void *hay, size_t n, const void *needle, size_t k) {
    for (size_t i = 0; i + k <= n; i++)
        if (!memcmp((const char *)hay + i, needle, k)) return 1;
    return 0;
}
static const char *at(const char *name) {
    static char out[8][900];
    static int i;
    char *p = out[i++ % 8];
    snprintf(p, 900, "%s/%s", root, name);
    return p;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    root = argv[1];
    // the account this computer's folders name
#ifdef _WIN32
    _putenv("USERNAME=Player");
    SetEnvironmentVariableA("USERNAME", "Player");
#else
    setenv("USER", "Player", 1);
#endif
    char dir[900];
    snprintf(dir, sizeof dir, "%s/perf", root);
    assert(infp_os_mkdirs(dir));
    put_text("mod.log", "seat: pin=482913 ticket: a1b2c3d4e5 token was refreshed Bearer eyJhbGciOiJIUzI1NiJ9.abc\n"
                        "game = C:\\Users\\Player\\Downloads\\game.bin; ping 12 ms; my pin 482913; /home/player/x; password=\"hunter22\"\n");
    // each with a value that must go; and what is said beside them, which stays
    put_text("names.log.1", "{\"refreshToken\": \"GONE-a\", \"accessToken\":\"GONE \\\" GONE\", \"n\":1, \"pin\":4711GONE,\"kept\":\"kept-1\"}\n"
                            "SESSIONTOKEN=GONEb sessionTicket : 'GONE c' api_key=GONEd x-apikey: GONE1\n"
                            "Authorization: Basic GONEpwYXNz\r\nCookie: theme=GONE; session=GONE; GONE\r\nkept-2\n"
                            "password=GONE!correct#GONE kept-3\npasswd: GONE\nclient_secret:  GONE\n\"token\"  =  \"GONE\"\n"
                            "body {\\\"token\\\": \\\"GONE\\\", \\\"kept-4\\\": 1}\nticket: refused, kept-5\ncookie expired kept-6\nspin 12 kept-7\n"
                            "[\"token\", \"kept-8\"]\n");
    put_text("state.json", "{\"game\": \"C:\\\\Users\\\\Player\\\\game.bin\", \"note\": \"the-longest-secret-of-them-all-which-has-more-than-sixty-characters-in-it\"}\n");
    uint8_t dump[4096] = {0};
    memcpy(dump + 100, "482913", 6);
    for (int i = 0; i < 6; i++) dump[301 + 2 * i] = (uint8_t)"482913"[i];   // UTF-16, at an odd place
    memcpy(dump + 500, "C:\\Users\\Player\\x", 17);
    for (int i = 0; i < 6; i++) dump[700 + 2 * i] = (uint8_t)"Player"[i];
    put("crash-1.dmp", dump, sizeof dump);
    put_text("crash-2.dmp", "x");
    put_text("other.txt", "not named: not in the report");
    size_t big = 30u << 20;   // noise: it doesn't get smaller
    uint8_t *noise = malloc(big);
    uint32_t seed = 7;
    assert(noise);
    for (size_t i = 0; i < big; i++) noise[i] = (uint8_t)((seed = seed * 1103515245u + 12345u) >> 16);
    put("perf/slow-1", noise, big);
    free(noise);
    put_text("perf/slow-2", "stack 1\n");

    const char *secrets[] = {"482913", NULL, "the-longest-secret-of-them-all-which-has-more-than-sixty-characters-in-it"};
    const InfinityReportFile files[] = {{at("mod.log"), "mod.log", 0},   {at("state.json"), "state.json", 0}, {at("crash-*"), "crash/", 0},
                                        {at("perf/slow-*"), "perf/", INFINITY_REPORT_IF_ROOM}, {at("gone.log"), "gone.log", 0}, {at("names.log.1"), "names.log.1", 0}};
    InfinityReportConfig c = {.size = sizeof c, .id = "examplemp", .name = "Example MP", .version = "1.7.3",
                              .issues = "https://github.com/example/examplemp/issues/new?template=bug_report.yml", .facts = "Network: Infinity\nPIN: 482913",
                              .secrets = secrets, .secret_count = 3, .files = files, .file_count = 6, .folder = at("out"), .to_folder = 1};
    InfinityReport r = {.size = sizeof r};
    assert(infinity_report_make(&c, &r) && !r.error[0] && !r.on_desktop && strstr(r.zip, "examplemp-bug-"));
    assert(r.left_out == 1 && r.bytes < INFINITY_REPORT_MOST && r.files == 8);
    assert(!strncmp(r.url, "https://github.com/example/examplemp/issues/new?template=bug_report.yml&version=Example%20MP%201.7.3&platform=", 108));
    assert(strstr(r.url, "&time=") && strstr(r.url, "&logs=Drag%20%60examplemp-bug-") && !strstr(r.url, "482913"));

    InfpUpdZip z;
    char why[200];
    FILE *f = infp_os_fopen(r.zip, "rb");
    assert(f && infp_upd_zip_open(&z, f, why, sizeof why));
    static const char *const want[] = {"report.txt", "mod.log", "state.json", "crash/crash-1.dmp", "crash/crash-2.dmp", "perf/slow-2", "names.log.1", "index.txt"};
    for (size_t i = 0; i < sizeof want / sizeof want[0]; i++) {
        const InfpUpdZipEntry *e = infp_upd_zip_find(&z, want[i]);
        if (!e) fprintf(stderr, "missing %s\n", want[i]);
        assert(e);
        uint8_t *data = infp_upd_zip_read(&z, e, why, sizeof why);
        assert(data);
        const size_t n = (size_t)e->usize;
        assert(!has(data, n, "482913", 6) && !has(data, n, "4\0" "8\0" "2\0" "9\0" "1\0" "3", 11));
        assert(!has(data, n, "Player", 6) && !has(data, n, "player", 6) && !has(data, n, "P\0l\0a\0y\0e\0r", 11));
        assert(!has(data, n, "a1b2c3d4e5", 10) && !has(data, n, "eyJhbGci", 8) && !has(data, n, "hunter22", 8) && !has(data, n, "longest-secret", 14));
        if (!strcmp(want[i], "mod.log")) assert(has(data, n, "token was refreshed", 19) && has(data, n, "ping 12 ms", 10));   // words, not values
        if (!strcmp(want[i], "names.log.1")) {
            char kept[] = "kept-1";
            for (; kept[5] < '9'; kept[5]++) {
                if (!has(data, n, kept, 6)) fprintf(stderr, "%s went:\n%.*s\n", kept, (int)n, (const char *)data);
                assert(has(data, n, kept, 6));
            }
            if (has(data, n, "GONE", 4)) fprintf(stderr, "a secret stayed:\n%.*s\n", (int)n, (const char *)data);
            assert(!has(data, n, "GONE", 4) && has(data, n, "refused", 7));
        }
        if (!strcmp(want[i], "report.txt")) assert(has(data, n, "Network: Infinity", 17));
        if (!strcmp(want[i], "index.txt")) assert(has(data, n, "perf/slow-1", 11) && has(data, n, "left out", 8));
        free(data);
    }
    assert(!infp_upd_zip_find(&z, "perf/slow-1") && !infp_upd_zip_find(&z, "other.txt"));
    infp_upd_zip_close(&z);

    // no folder for it: why, and a form without the zip's name
    c.folder = NULL;
    assert(!infinity_report_make(&c, &r) && r.error[0] && !r.zip[0] && strstr(r.url, "&time=") && !strstr(r.url, "&logs="));
    // no form
    c.folder = at("out"), c.issues = NULL;
    assert(infinity_report_make(&c, &r) && !r.url[0] && !infinity_report_open(&(InfinityReport){.size = sizeof r}));
    printf("test_report: OK\n");
    return 0;
}
