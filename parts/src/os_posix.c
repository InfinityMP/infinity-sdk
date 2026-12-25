// SPDX-License-Identifier: MIT
// os.h on Linux (and other POSIX systems).
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "os.h"

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

enum { PATH_CAP = 1024 };

// ---- threads
struct InfpOsThread { pthread_t t; void (*fn)(void *); void *arg; };

static void *joined_main(void *p) {
    InfpOsThread *t = p;
    t->fn(t->arg);
    return NULL;
}

InfpOsThread *infp_os_thread_new(void (*fn)(void *arg), void *arg) {
    InfpOsThread *t = malloc(sizeof *t);
    if (!t) return NULL;
    t->fn = fn, t->arg = arg;
    if (pthread_create(&t->t, NULL, joined_main, t)) { free(t); return NULL; }
    return t;
}

void infp_os_thread_join(InfpOsThread *t) {
    if (!t) return;
    pthread_join(t->t, NULL);
    free(t);
}

// ---- files
int infp_os_exe_path(char *out, size_t cap, const char *name) {
    char path[PATH_MAX];
    ssize_t n = readlink("/proc/self/exe", path, sizeof path - 1);
    if (n <= 0) return 0;
    path[n] = 0;
    char *slash = strrchr(path, '/');
    if (slash) slash[1] = 0;
    return snprintf(out, cap, "%s%s", path, name) < (int)cap;
}

long infp_os_read_file(const char *path, void *buf, size_t cap) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    size_t got = 0;
    while (got < cap) {
        ssize_t r = read(fd, (char *)buf + got, cap - got);
        if (r <= 0) break;
        got += (size_t)r;
    }
    close(fd);
    return (long)got;
}

int infp_os_mkdirs(const char *dir) {
    char path[PATH_CAP];
    if (!dir || !dir[0] || snprintf(path, sizeof path, "%s", dir) >= (int)sizeof path) return 0;
    for (char *p = path + 1; *p; p++) {
        if (*p != '/') continue;
        *p = 0;
        mkdir(path, 0700);
        *p = '/';
    }
    mkdir(path, 0700);
    struct stat st;
    return !stat(path, &st) && S_ISDIR(st.st_mode);
}

int infp_os_write_private(const char *path, const void *data, size_t n) {
    char tmp[PATH_CAP + 8];
    if (!path || snprintf(tmp, sizeof tmp, "%s.tmp", path) >= (int)sizeof tmp) return 0;
    unlink(tmp);   // a leftover of another mode is not reused
    int fd = open(tmp, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (fd < 0) return 0;
    int ok = !fchmod(fd, 0600);   // whatever the umask says
    for (size_t at = 0; ok && at < n;) {
        ssize_t k = write(fd, (const char *)data + at, n - at);
        if (k < 0 && errno == EINTR) continue;
        if (k <= 0) ok = 0;
        else at += (size_t)k;
    }
    ok = ok && !fsync(fd);   // on the disk before it takes the old file's place
    ok = !close(fd) && ok;
    ok = ok && !rename(tmp, path);
    if (!ok) unlink(tmp);
    return ok;
}

int infp_os_remove(const char *path) { return path && (!unlink(path) || errno == ENOENT); }

FILE *infp_os_fopen(const char *path, const char *mode) { return path && mode ? fopen(path, mode) : NULL; }

int infp_os_list_dir(const char *dir, InfpOsDirEntry *out, int cap) {
    DIR *d = opendir(dir);
    if (!d) return -1;
    int n = 0;
    struct dirent *de;
    while (n < cap && (de = readdir(d))) {
        if (!strcmp(de->d_name, ".") || !strcmp(de->d_name, "..") || strlen(de->d_name) >= sizeof out->name) continue;
        char path[4096];
        snprintf(path, sizeof path, "%s/%s", dir, de->d_name);
        struct stat st;
        if (stat(path, &st)) continue;
        InfpOsDirEntry *e = &out[n++];
        snprintf(e->name, sizeof e->name, "%s", de->d_name);
        e->dir = S_ISDIR(st.st_mode);
        e->size = e->dir ? 0 : (uint64_t)st.st_size;
        e->mtime = (int64_t)st.st_mtime;
    }
    closedir(d);
    return n;
}

static int is_dir(const char *p) {
    struct stat st;
    return !stat(p, &st) && S_ISDIR(st.st_mode);
}

int infp_os_desktop_dir(char *out, size_t cap) {
    const char *xdg = getenv("XDG_DESKTOP_DIR"), *home = getenv("HOME");
    if (xdg && *xdg && is_dir(xdg)) return snprintf(out, cap, "%s", xdg) < (int)cap;
    if (!home || !*home) return 0;
    snprintf(out, cap, "%s/Desktop", home);
    return is_dir(out);
}

int infp_os_show_file(const char *path) {
    char dir[4096];
    snprintf(dir, sizeof dir, "%s", path);
    char *slash = strrchr(dir, '/');
    if (!slash) return 0;
    *slash = 0;
    char *argv[] = {"xdg-open", dir, NULL};
    pid_t pid;
    return posix_spawnp(&pid, "xdg-open", NULL, NULL, argv, environ) == 0;
}

int infp_os_user_name(char *out, size_t cap) {
    const char *u = getenv("USER");
    return u && *u && snprintf(out, cap, "%s", u) < (int)cap;
}

int infp_os_os_text(char *out, size_t cap) {
    struct utsname u;
    if (uname(&u)) return 0;
    snprintf(out, cap, "%s %s %s", u.sysname, u.release, u.machine);
    return 1;
}

// ---- the environment
int infp_os_getenv(const char *name, char *buf, size_t cap) {
    const char *v = getenv(name);
    if (!v) return 0;
    if (buf && cap) snprintf(buf, cap, "%s", v);
    return 1;
}

int infp_os_user_data_dir(char *out, size_t cap, const char *app) {
    const char *xdg = getenv("XDG_DATA_HOME"), *home = getenv("HOME");
    if (xdg && xdg[0] == '/') return snprintf(out, cap, "%s/%s/", xdg, app) < (int)cap;
    if (home && home[0] == '/') return snprintf(out, cap, "%s/.local/share/%s/", home, app) < (int)cap;
    return 0;
}

// ---- programs
unsigned long infp_os_process_id(void) { return (unsigned long)getpid(); }

// proc: the pid of a child of this process (src/update.c starts the updater's script so). Its end is collected here:
// 1 once, with its exit code; -1 afterwards, or when it is not this process's child.
int infp_os_proc_ended(uintptr_t proc, long *code) {
    int status = 0;
    if (!proc) return -1;
    pid_t r = waitpid((pid_t)proc, &status, WNOHANG);
    if (r == 0) return 0;
    if (r != (pid_t)proc) return -1;
    if (code) *code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    return 1;
}

void infp_os_proc_close(uintptr_t proc) {
    if (proc) waitpid((pid_t)proc, NULL, WNOHANG);   // ended meanwhile: not left behind as a zombie
}

// 1 when PATH has an executable of this name.
static int on_path(const char *name) {
    const char *path = getenv("PATH");
    char full[PATH_CAP];
    for (const char *p = path ? path : ""; *p;) {
        const char *end = strchr(p, ':');
        size_t n = end ? (size_t)(end - p) : strlen(p);
        if (n && snprintf(full, sizeof full, "%.*s/%s", (int)n, p, name) < (int)sizeof full && !access(full, X_OK)) return 1;
        p += n + (end ? 1 : 0);
    }
    return 0;
}

int infp_os_open_url(const char *url) {
    if (!url || (strncmp(url, "https://", 8) && strncmp(url, "http://", 7))) return 0;   // an address, never a file or a program
    char quiet[8] = "";
    if (infp_os_getenv("INFINITY_NO_BROWSER", quiet, sizeof quiet) && quiet[0]) return 0;   // tests: never the real browser
    if (!on_path("xdg-open")) return 0;
    pid_t child = fork();
    if (child < 0) return 0;
    if (child == 0) {
        // a grandchild, so nothing is left to wait for; no shell: the address is one argument as it is
        pid_t grand = fork();
        if (grand == 0) {
            int null = open("/dev/null", O_RDWR);
            if (null >= 0) dup2(null, 0), dup2(null, 1), dup2(null, 2);
            execlp("xdg-open", "xdg-open", url, (char *)NULL);
            _exit(127);
        }
        _exit(grand < 0 ? 1 : 0);
    }
    int status = 0;
    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {}
    return WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
