/* SPDX-License-Identifier: MIT
 *
 * console.c on Linux, with a console made up here that refuses what a PS5 refuses. */
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

enum { CTL_KERN = 1, KERN_ARND = 37, F_DUP = F_DUPFD_CLOEXEC };
#ifndef SO_NOSIGPIPE
#define SO_NOSIGPIPE 0x0800
#endif

/* ---- the console: what it refuses now */
static int no_sysctl, no_urandom, stuck_rdrand, no_cloexec, no_replace, no_second_rename, no_fionbio, nbio;
static int asked_sysctl, asked_rdrand, most_sysctl, umtx_calls;
static struct timespec umtx_time;
static uintptr_t umtx_size;
static unsigned dns_answer;
static int dns_result;

static int fake_sysctl(int *mib, unsigned n, void *out, size_t *size, void *in, size_t in_size) {
    (void)in, (void)in_size;
    asked_sysctl++;
    if (no_sysctl || n != 2 || mib[0] != CTL_KERN || mib[1] != KERN_ARND) return -1;
    if ((int)*size > most_sysctl) most_sysctl = (int)*size;
    if (*size > 256) return -1;
    memset(out, 0xA5, *size);
    return 0;
}
static int fake_open(const char *path, int flags) {
    if (no_urandom && !strcmp(path, "/dev/urandom")) return errno = EPERM, -1;
    return open(path, flags);
}
static int processor_random(uint64_t *v) {
    static uint64_t n = 7;
    asked_rdrand++;
    *v = stuck_rdrand ? 42 : (n = n * 6364136223846793005u + 1442695040888963407u);
    return 1;
}
static int fake_umtx(void *at, int op, unsigned long value, void *size, void *time) {
    (void)at, (void)op, (void)value;
    umtx_calls++;
    umtx_size = (uintptr_t)size;
    if (time) umtx_time = *(struct timespec *)time;
    return 0;
}
static int fake_socket(int family, int type, int protocol) {
    if (no_cloexec && type & SOCK_CLOEXEC) return errno = EINVAL, -1;
    return socket(family, type, protocol);
}
static int fake_setsockopt(int s, int level, int what, const void *value, socklen_t size) {
    if (what == SO_NOSIGPIPE) return errno = ENOPROTOOPT, -1;
    if (what == 0x1200) return nbio = *(const int *)value, 0;
    return setsockopt(s, level, what, value, size);
}
static int fake_fcntl(int fd, int what, long arg) {
    int type;
    socklen_t n = sizeof type;
    if (!getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &n)) return errno = EACCES, -1;
    return fcntl(fd, what, arg);
}
static int fake_ioctl(int fd, unsigned long what, void *arg) {
    if (no_fionbio && what == FIONBIO) return errno = EACCES, -1;
    return ioctl(fd, what, arg);
}
/* console.c is not to call it: what it would get */
__attribute__((unused)) static int fake_lstat(const char *path, struct stat *out) { return (void)path, (void)out, errno = EPERM, -1; }
static int renames;
static int fake_rename(const char *from, const char *to) {
    renames++;
    if (no_second_rename && strstr(from, ".tmp")) return errno = EACCES, -1;
    if (no_replace && !access(to, F_OK)) return errno = EEXIST, -1;
    return rename(from, to);
}
static void pthread_set_name_np(pthread_t t, const char *name) { (void)t, (void)name; }
static int sceNetInit(void) { return -1; }
static int sceNetPoolCreate(const char *name, int size, int flags) { return (void)name, (void)size, (void)flags, 3; }
static int sceNetResolverCreate(const char *name, int pool, int flags) { return (void)name, (void)flags, pool == 3 ? 4 : -1; }
static int resolvers;
static int sceNetResolverStartNtoa(int id, const char *host, struct in_addr *to, int timeout, int retry, int flags) {
    (void)host, (void)timeout, (void)retry, (void)flags;
    resolvers++;
    to->s_addr = dns_answer;
    return id == 4 ? dns_result : -1;
}
static int sceNetResolverDestroy(int id) { return resolvers--, id == 4 ? 0 : -1; }

#define sysctl fake_sysctl
#define open fake_open
#define _umtx_op fake_umtx
#define socket fake_socket
#define setsockopt fake_setsockopt
#define fcntl fake_fcntl
#define rename fake_rename
#define ioctl fake_ioctl
#define lstat fake_lstat
#include "../src/console.c"
#undef sysctl
#undef open
#undef socket
#undef setsockopt
#undef fcntl
#undef rename
#undef ioctl
#undef lstat

/* ---- */
static int failed, done;
#define CHECK(x)                                              \
    do {                                                      \
        done++;                                               \
        if (!(x)) failed++, printf("line %d: %s\n", __LINE__, #x); \
    } while (0)

static void random_numbers(void) {
    unsigned char a[1000], b[1000];
    CHECK(infinity_ps5_getrandom(a, sizeof a, 0) == sizeof a);
    CHECK(most_sysctl == 256 && asked_sysctl == 4 && a[0] == 0xA5 && a[999] == 0xA5);
    no_sysctl = 1;
    CHECK(infinity_ps5_getrandom(a, sizeof a, 0) == sizeof a && !asked_rdrand);
    CHECK(infinity_ps5_getrandom(b, sizeof b, 0) == sizeof b && memcmp(a, b, sizeof a));
    no_urandom = 1;
    CHECK(infinity_ps5_getrandom(a, 13, 0) == 13 && asked_rdrand == 2);
    stuck_rdrand = 1; /* and nothing weaker after it */
    CHECK(infinity_ps5_getrandom(a, 32, 0) == -1 && errno == EIO);
    no_sysctl = no_urandom = stuck_rdrand = 0;
}

static void names(void) {
    struct addrinfo want = {.ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM}, *got = NULL;
    dns_answer = htonl(0xC0A80107);
    CHECK(!infinity_ps5_getaddrinfo("id.example.org", "443", &want, &got) && got && !resolvers);
    struct sockaddr_in *at = got ? (struct sockaddr_in *)got->ai_addr : NULL;
    CHECK(at && at->sin_family == AF_INET && ntohs(at->sin_port) == 443 && at->sin_addr.s_addr == dns_answer);
    CHECK(got && got->ai_socktype == SOCK_STREAM && !got->ai_next && got->ai_addrlen == sizeof *at);
    infinity_ps5_freeaddrinfo(got);
    dns_result = -1;
    CHECK(infinity_ps5_getaddrinfo("nobody.example.org", NULL, &want, &got) == EAI_NONAME && !got && !resolvers);
    CHECK(!infinity_ps5_getaddrinfo("10.0.0.2", NULL, NULL, &got) && got); /* no name: nobody is asked */
    infinity_ps5_freeaddrinfo(got);
    dns_result = 0, dns_answer = 0; /* a name server that blocks it */
    CHECK(infinity_ps5_getaddrinfo("blocked.example.org", NULL, &want, &got) == EAI_NONAME);
    want.ai_family = AF_INET6;
    CHECK(infinity_ps5_getaddrinfo("id.example.org", NULL, &want, &got) == EAI_FAMILY);
    CHECK(infinity_ps5_getaddrinfo("10.0.0.2", "https", NULL, &got) == EAI_SERVICE);
    CHECK(infinity_ps5_getaddrinfo("10.0.0.2", "70000", NULL, &got) == EAI_SERVICE);
    CHECK(infinity_ps5_gai_strerror(EAI_NONAME)[0] && infinity_ps5_gai_strerror(-9999)[0]);
}

static void waiting(void) {
    uint32_t word = 0;
    struct umtx_until u = {.flags = UNTIL, .clock = CLOCK_MONOTONIC};
    void *const size = (void *)sizeof u;
    CHECK(sizeof u == 24);
    clock_gettime(CLOCK_MONOTONIC, &u.at);
    u.at.tv_sec += 5;
    CHECK(!infinity_ps5_umtx_op(&word, WAIT_UINT_PRIVATE, 0, size, &u) && umtx_calls == 1);
    CHECK(umtx_size == sizeof(struct timespec) && umtx_time.tv_sec == 4 && umtx_time.tv_nsec > 0 && umtx_time.tv_nsec < NS);
    u.at.tv_sec -= 10; /* past: nothing to wait for */
    CHECK(infinity_ps5_umtx_op(&word, WAIT_UINT_PRIVATE, 0, size, &u) == -1 && errno == ETIMEDOUT && umtx_calls == 1);
    CHECK(!infinity_ps5_umtx_op(&word, WAIT_UINT_PRIVATE, 0, NULL, NULL) && umtx_calls == 2 && !umtx_size);
    CHECK(!infinity_ps5_umtx_op(&word, 16, 1, NULL, NULL) && umtx_calls == 3);

    struct timespec a, b, w = {0, 30 * 1000000};
    clock_gettime(CLOCK_MONOTONIC, &a);
    CHECK(!infinity_ps5_clock_nanosleep(CLOCK_MONOTONIC, 0, &w, &w));
    clock_gettime(CLOCK_MONOTONIC, &b);
    CHECK((b.tv_sec - a.tv_sec) * 1000 + (b.tv_nsec - a.tv_nsec) / 1000000 >= 30);
    CHECK(!infinity_ps5_clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &a, NULL)); /* past */
}

static void sockets(void) {
    int on = 1;
    char c;
    no_cloexec = 1;
    int s = infinity_ps5_socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    CHECK(s >= 0);
    CHECK(!infinity_ps5_setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on));
    CHECK(infinity_ps5_setsockopt(s, SOL_SOCKET, 9999, &on, sizeof on) == -1);
    CHECK(!infinity_ps5_fcntl(s, F_SETFL, O_NONBLOCK));
    CHECK(recv(s, &c, 1, 0) == -1 && (errno == EAGAIN || errno == EWOULDBLOCK));
    no_fionbio = 1;
    CHECK(!infinity_ps5_ioctl(s, FIONBIO, &on) && nbio == 1);
    CHECK(!infinity_ps5_fcntl(s, F_SETFL, 0) && nbio == 0);
    no_fionbio = 0;
    int two = infinity_ps5_fcntl(s, F_DUP, 0);
    CHECK(two >= 0 && two != s);
    CHECK(infinity_ps5_socket(-1, SOCK_DGRAM, 0) == -1);
    close(two), close(s);
    no_cloexec = 0;
}

static void put(const char *path, const char *text) {
    FILE *f = fopen(path, "w");
    if (f) fputs(text, f), fclose(f);
}
static int holds(const char *path, const char *text) {
    char got[64] = "";
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    size_t n = fread(got, 1, sizeof got - 1, f);
    fclose(f);
    return n == strlen(text) && !strcmp(got, text);
}
static void files(const char *dir) {
    char to[512], from[512], aside[512];
    snprintf(to, sizeof to, "%s/accounts.dat", dir);
    snprintf(from, sizeof from, "%s/accounts.dat.tmp", dir);
    snprintf(aside, sizeof aside, "%s/accounts.dat.old", dir);
    for (no_replace = 0; no_replace < 2; no_replace++) {
        put(to, "old"), put(from, "new");
        CHECK(!infinity_ps5_rename(from, to) && holds(to, "new") && access(from, F_OK) && access(aside, F_OK));
    }
    no_replace = 1, no_second_rename = 1; /* the new one can't take its place: the player's accounts are still there */
    put(to, "old"), put(from, "new");
    CHECK(infinity_ps5_rename(from, to) == -1 && errno == EACCES && holds(to, "old") && holds(from, "new"));
    no_replace = no_second_rename = 0;
    struct stat12 is;
    struct stat real;
    int fd = open(to, O_RDONLY);
    CHECK(!stat(to, &real) && !infinity_ps5_stat(to, &is) && is.size == 3 && (is.mode & S_IFMT) == S_IFREG);
    CHECK(is.ino == real.st_ino && is.uid == real.st_uid && is.mtim.tv_sec == real.st_mtim.tv_sec && is.blocks == real.st_blocks);
    CHECK(!infinity_ps5_lstat(to, &is) && is.size == 3 && !infinity_ps5_fstat(fd, &is) && is.size == 3);
    CHECK(infinity_ps5_stat("/nowhere/a", &is) == -1 && errno == ENOENT);
    CHECK(infinity_ps5_lstat("/nowhere/a", &is) == -1 && errno == ENOENT); /* no account yet: not "refused" */
    close(fd);
    CHECK(infinity_ps5_rename("/nowhere/a", "/nowhere/b") == -1 && errno == ENOENT);
}

int main(int argc, char **argv) {
    random_numbers();
    names();
    waiting();
    sockets();
    files(argc > 1 ? argv[1] : ".");
    char here[8];
    CHECK(!infinity_ps5_getcwd(here, sizeof here) && !infinity_ps5_realpath("/", NULL));
    CHECK(!infinity_ps5_pthread_setname_np(pthread_self(), "x"));
    printf("console: %d checks, %d failed\n", done, failed);
    return failed != 0;
}
