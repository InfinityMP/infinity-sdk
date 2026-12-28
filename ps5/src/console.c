/* SPDX-License-Identifier: MIT
 *
 * What the library asks of FreeBSD's libc and a PS5 title doesn't get from the console, or gets with a catch. build.py
 * renames the library's own calls to these (REDIRECT there): nothing here takes the place of a function in your title, and
 * what your title's link binds to these names doesn't reach the library. The rest of libc it shares with your title. */
#include <arpa/inet.h>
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

#ifndef INFINITY_PS5_TEST /* tests/console_test.c brings its own */
#include <pthread_np.h>
#include <sys/sysctl.h>
int _umtx_op(void *obj, int op, unsigned long val, void *uaddr, void *uaddr2);
int sceNetInit(void);
int sceNetPoolCreate(const char *name, int size, int flags);
int sceNetResolverCreate(const char *name, int memid, int flags);
int sceNetResolverStartNtoa(int rid, const char *host, struct in_addr *addr, int timeout, int retry, int flags);
int sceNetResolverDestroy(int rid);
#endif

enum { NS = 1000000000 };

/* ---- Random numbers. The library's keys come from here, so there are never weaker ones. A title's arc4random_buf may be
 * a stand-in that counts on from the clock (ps5platform's is), and the SDK's libc falls back to such a one without a word. */

static int from_kernel(unsigned char *p, size_t n) {
    while (n) {
        int mib[2] = {CTL_KERN, KERN_ARND};
        size_t got = n > 256 ? 256 : n;
        if (sysctl(mib, 2, p, &got, NULL, 0) || !got) return 0;
        p += got, n -= got;
    }
    return 1;
}

static int from_file(unsigned char *p, size_t n) {
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) return 0;
    while (n) {
        ssize_t got = read(fd, p, n);
        if (got < 0 && errno == EINTR) continue;
        if (got <= 0) break;
        p += got, n -= (size_t)got;
    }
    close(fd);
    return !n;
}

#ifndef INFINITY_PS5_TEST
/* 1, and a number of the processor's. */
static int processor_random(uint64_t *v) {
    unsigned char ok = 0;
    for (int i = 0; i < 16 && !ok; i++) __asm__ volatile("rdrand %0; setc %1" : "=r"(*v), "=qm"(ok) : : "cc");
    return ok;
}
#endif

/* Every PS5's processor has it. AMD's of that time could give the same number for ever after a sleep: that is refused. */
static int from_processor(unsigned char *p, size_t n) {
    uint64_t last = 0, v = 0;
    while (n) {
        if (!processor_random(&v) || !v || v == ~(uint64_t)0 || v == last) return 0;
        last = v;
        size_t k = n < sizeof v ? n : sizeof v;
        memcpy(p, &v, k);
        p += k, n -= k;
    }
    return 1;
}

ssize_t infinity_ps5_getrandom(void *out, size_t n, unsigned flags) {
    (void)flags;
    if (from_kernel(out, n) || from_file(out, n) || from_processor(out, n)) return (ssize_t)n;
    errno = EIO;
    return -1;
}

/* It can't say that it failed. */
void infinity_ps5_arc4random_buf(void *out, size_t n) {
    if (n && infinity_ps5_getrandom(out, n, 0) < 0) abort();
}

/* ---- Names: the console's own resolver. A title has no getaddrinfo that answers. IPv4 only, as the resolver. */

static pthread_once_t names_once = PTHREAD_ONCE_INIT;
static int names_pool = -1;

static void names_start(void) {
    sceNetInit(); /* an error only says that it runs already */
    names_pool = sceNetPoolCreate("infinity-names", 64 * 1024, 0);
}

static int look_up(const char *host, struct in_addr *to) {
    pthread_once(&names_once, names_start);
    if (names_pool < 0) return EAI_MEMORY;
    int id = sceNetResolverCreate("infinity-names", names_pool, 0);
    if (id < 0) return EAI_AGAIN;
    int r = sceNetResolverStartNtoa(id, host, to, 0, 0, 0); /* the system's own time and tries */
    sceNetResolverDestroy(id);
    /* A name server that blocks a name may say 0.0.0.0, which would be this console. */
    return r < 0 || !to->s_addr ? EAI_NONAME : 0;
}

struct found {
    struct addrinfo info;
    struct sockaddr_in at;
};

int infinity_ps5_getaddrinfo(const char *host, const char *service, const struct addrinfo *want, struct addrinfo **out) {
    struct in_addr ip;
    unsigned long port = 0;
    *out = NULL;
    if (!host || !*host) return EAI_NONAME;
    if (want && want->ai_family != AF_UNSPEC && want->ai_family != AF_INET) return EAI_FAMILY;
    if (service && *service) {
        char *end;
        port = strtoul(service, &end, 10);
        if (*end || port > 65535) return EAI_SERVICE;
    }
    if (inet_pton(AF_INET, host, &ip) != 1) {
        int wrong = look_up(host, &ip);
        if (wrong) return wrong;
    }
    struct found *f = calloc(1, sizeof *f);
    if (!f) return EAI_MEMORY;
    f->at.sin_family = AF_INET;
#ifndef INFINITY_PS5_TEST
    f->at.sin_len = sizeof f->at;
#endif
    f->at.sin_port = htons((uint16_t)port);
    f->at.sin_addr = ip;
    f->info.ai_family = AF_INET;
    f->info.ai_socktype = want ? want->ai_socktype : 0;
    f->info.ai_protocol = want ? want->ai_protocol : 0;
    f->info.ai_addrlen = sizeof f->at;
    f->info.ai_addr = (struct sockaddr *)&f->at;
    *out = &f->info;
    return 0;
}

void infinity_ps5_freeaddrinfo(struct addrinfo *info) { free(info); /* the first member of what was made: always one */ }

const char *infinity_ps5_gai_strerror(int error) {
    switch (error) {
    case EAI_NONAME: return "the name was not found";
    case EAI_AGAIN: return "the console's name resolver did not start";
    case EAI_MEMORY: return "no memory to look the name up";
    default: return "the name can't be looked up";
    }
}

/* ---- Waiting. Rust's locks are built on _umtx_op and wait until a point in time, in FreeBSD's newer struct. The console's
 * kernel is known to take the older form, a time to wait: that is what it gets. */

struct umtx_until { /* FreeBSD's struct _umtx_time */
    struct timespec at;
    uint32_t flags, clock;
};
enum { UNTIL = 1 /* UMTX_ABSTIME */, WAIT_UINT_PRIVATE = 15 };

/* What is left until then on this clock: 0 when it is past. */
static struct timespec left(clockid_t clock, const struct timespec *until) {
    struct timespec now, l = {0, 0};
    clock_gettime(clock, &now);
    l.tv_sec = until->tv_sec - now.tv_sec;
    l.tv_nsec = until->tv_nsec - now.tv_nsec;
    if (l.tv_nsec < 0) l.tv_nsec += NS, l.tv_sec--;
    if (l.tv_sec < 0) l.tv_sec = 0, l.tv_nsec = 0;
    return l;
}

int infinity_ps5_umtx_op(void *at, int op, unsigned long value, void *size, void *time) {
    if (op != WAIT_UINT_PRIVATE || !time || (uintptr_t)size != sizeof(struct umtx_until)) return _umtx_op(at, op, value, size, time);
    const struct umtx_until *u = time;
    struct timespec wait = u->flags & UNTIL ? left((clockid_t)u->clock, &u->at) : u->at;
    if (!wait.tv_sec && !wait.tv_nsec) {
        errno = ETIMEDOUT;
        return -1;
    }
    return _umtx_op(at, op, value, (void *)(uintptr_t)sizeof wait, &wait);
}

/* No module of the console has clock_nanosleep. Whoever calls it here takes 0 or EINTR for an answer, and nothing else. */
int infinity_ps5_clock_nanosleep(clockid_t clock, int flags, const struct timespec *want, struct timespec *rest) {
    struct timespec wait = *want, over = {0, 0};
    if (flags) wait = left(clock, want); /* TIMER_ABSTIME */
    if (!nanosleep(&wait, &over) || errno != EINTR) return 0;
    if (rest && !flags) *rest = over;
    return EINTR;
}

int infinity_ps5_pthread_setname_np(pthread_t thread, const char *name) {
    pthread_set_name_np(thread, name);
    return 0;
}

/* ---- Sockets and files. */

/* The library starts no programs, so nobody else could take over a descriptor: a flag that isn't taken is left out. */
int infinity_ps5_socket(int family, int type, int protocol) {
    int s = socket(family, type, protocol);
    if (s < 0 && type & SOCK_CLOEXEC) s = socket(family, type & ~SOCK_CLOEXEC, protocol);
    return s;
}

/* Rust asks for SO_NOSIGPIPE and gives a socket up without it. Everything it sends says MSG_NOSIGNAL as well. */
int infinity_ps5_setsockopt(int s, int level, int what, const void *value, socklen_t size) {
    int saved = errno, r = setsockopt(s, level, what, value, size);
    if (r && level == SOL_SOCKET && what == SO_NOSIGPIPE) errno = saved, r = 0;
    return r;
}

/* Whether calls on a socket wait: FIONBIO, or else the console's own SO_NBIO. */
int infinity_ps5_ioctl(int fd, unsigned long what, ...) {
    va_list ap;
    va_start(ap, what);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    int r = ioctl(fd, what, arg);
    if (r < 0 && what == FIONBIO) r = setsockopt(fd, SOL_SOCKET, 0x1200 /* SO_NBIO */, arg, sizeof(int));
    return r;
}

/* On a socket fcntl is refused here: a second descriptor comes from dup, and FIONBIO turns waiting on and off. */
int infinity_ps5_fcntl(int fd, int what, ...) {
    va_list ap;
    va_start(ap, what);
    long arg = va_arg(ap, long);
    va_end(ap);
    int r = fcntl(fd, what, arg);
    if (r >= 0) return r;
    if (what == F_DUPFD_CLOEXEC) return dup(fd);
    if (what == F_SETFL) {
        int on = !!(arg & O_NONBLOCK);
        return infinity_ps5_ioctl(fd, FIONBIO, &on);
    }
    return r;
}

/* The game's data may be on an exFAT drive, where a rename may not replace a file. The old one steps aside then, and comes
 * back when the new one can't take its place: it may hold the player's accounts. */
int infinity_ps5_rename(const char *from, const char *to) {
    char aside[1024];
    if (!rename(from, to)) return 0;
    int why = errno;
    if (why != EEXIST && why != EPERM && why != EACCES) return -1;
    if (snprintf(aside, sizeof aside, "%s.old", to) < (int)sizeof aside) {
        unlink(aside);
        if (!rename(to, aside)) {
            if (!rename(from, to)) {
                unlink(aside);
                return 0;
            }
            rename(aside, to);
        }
    }
    errno = why;
    return -1;
}

/* The console has the struct stat of FreeBSD 11, and Rust reads the one of FreeBSD 12, whatever it is told. */
struct stat12 {
    uint64_t dev, ino, nlink;
    uint16_t mode, pad0;
    uint32_t uid, gid, pad1;
    uint64_t rdev;
    struct timespec atim, mtim, ctim, birthtim;
    int64_t size, blocks;
    int32_t blksize;
    uint32_t flags;
    uint64_t gen, spare[10];
};
_Static_assert(sizeof(struct stat12) == 224 && __builtin_offsetof(struct stat12, size) == 112, "FreeBSD 12's struct stat");

static int to12(int r, const struct stat *s, struct stat12 *out) {
    if (r) return r;
    memset(out, 0, sizeof *out);
    out->dev = (uint64_t)s->st_dev, out->ino = s->st_ino, out->nlink = s->st_nlink;
    out->mode = (uint16_t)s->st_mode, out->uid = s->st_uid, out->gid = s->st_gid, out->rdev = (uint64_t)s->st_rdev;
    out->atim = s->st_atim, out->mtim = s->st_mtim, out->ctim = s->st_ctim;
#ifndef INFINITY_PS5_TEST
    out->birthtim = s->st_birthtim, out->flags = s->st_flags, out->gen = s->st_gen;
#endif
    out->size = s->st_size, out->blocks = s->st_blocks, out->blksize = (int32_t)s->st_blksize;
    return 0;
}
int infinity_ps5_stat(const char *path, struct stat12 *out) {
    struct stat s;
    return to12(stat(path, &s), &s, out);
}
/* A title is refused lstat (EPERM, whether the file is there or not), and may call stat. It can make no symbolic links, so
 * there is none that stat would follow unnoticed. */
int infinity_ps5_lstat(const char *path, struct stat12 *out) { return infinity_ps5_stat(path, out); }
int infinity_ps5_fstat(int fd, struct stat12 *out) {
    struct stat s;
    return to12(fstat(fd, &s), &s, out);
}

/* Both fault or are refused in a title. The library asks for neither. */
char *infinity_ps5_getcwd(char *out, size_t size) {
    (void)out, (void)size;
    errno = ENOSYS;
    return NULL;
}
char *infinity_ps5_realpath(const char *path, char *out) {
    (void)path, (void)out;
    errno = ENOSYS;
    return NULL;
}
