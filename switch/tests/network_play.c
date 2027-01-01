// SPDX-License-Identifier: MIT
// Runs module.c on your computer with its real HTTPS over real connections. Only the console is made up: network_test.py makes
// the connections, tells the time and gives the random numbers, all through Io. The settings are in inf_config.h, as in a
// real module.
#include "module.c"

typedef struct {
    int (*open)(int stream);
    int (*connect)(int fd, u32 ip, int port);  // these return the console's error numbers below zero
    int (*send)(int fd, const void *data, int size);
    int (*receive)(int fd, void *data, int size);
    int (*send_to)(int fd, const void *data, int size, u32 ip, int port);
    int (*writable)(int fd);
    int (*error)(int fd);
    void (*close)(int fd);
    void (*pause)(void);
    i64 (*now)(void);
    void (*random)(void *to, int size);
    i64 (*ticks)(void);
} Io;
static Io io;
static int last_error;
static char lines[65536];
static u32 lines_size;

static int done(int result) { return result < 0 ? last_error = -result, -1 : result; }

static _Bool in_step;
u32 sdk_thread_create(void *thread, void (*run)(void *), void *with, void *stack, u64 size, int priority) {
    (void)thread, (void)run, (void)with, (void)stack, (void)size, (void)priority;
    return 0;
}
void sdk_thread_start(void *thread) { (void)thread; }
void sdk_sleep(i64 nanoseconds) {
    if (nanoseconds == WEB_PAUSE) io.pause();
    else if (!in_step && thread_made) in_step = 1, login_step(), in_step = 0;
}

int sdk_socket(int domain, int type, int protocol) {
    if (type == 2 && log_socket < 0 && log_busy) return 99;  // the log's own
    return domain == 2 && ((type == 1 && protocol == 6) || (type == 2 && protocol == 17)) ? done(io.open(type == 1)) : -1;
}
static int now_blocking = 1;
int sdk_fcntl(int fd, int command, ...) { (void)fd; return command == 4 ? now_blocking = 0 : -1; }
int sdk_connect(int fd, const void *to, u32 size) {
    Endpoint e;
    return !now_blocking && read_address(to, size, &e) ? done(io.connect(fd, e.ip, e.port)) : -1;
}
i64 sdk_send(int fd, const void *data, u64 size, int flags) { return flags == 0x80 ? done(io.send(fd, data, (int)size)) : -1; }
i64 sdk_receive(int fd, void *data, u64 size, int flags) { return flags == 0x80 ? done(io.receive(fd, data, (int)size)) : -1; }
i64 sdk_send_to(int fd, const void *data, u64 size, int flags, const void *to, u32 to_size) {
    (void)flags;
    Endpoint e;
    if (fd == 99) {
        for (u64 i = 0; i < size && lines_size < sizeof lines - 1; i++) lines[lines_size++] = ((const char *)data)[i];
        return (i64)size;
    }
    return read_address(to, to_size, &e) ? done(io.send_to(fd, data, (int)size, e.ip, e.port)) : -1;
}
i64 sdk_receive_from(int fd, void *data, u64 size, int flags, void *from, u32 *from_size) {
    make_address(from, (Endpoint){1, 53});
    return *from_size == 16 && flags == 0x80 ? done(io.receive(fd, data, (int)size)) : -1;
}
int sdk_poll(void *polls, u64 count, int milliseconds) {
    struct { int fd; short wanted, happened; } *p = polls;
    return count == 1 && !milliseconds && p->wanted == 4 ? io.writable(p->fd) : -1;
}
int sdk_get_option(int fd, int level, int name, void *value, u32 *size) {
    if (level != 0xFFFF || name != 0x1007 || *size != 4) return -1;
    *(int *)value = io.error(fd);
    return 0;
}
int sdk_set_option(int fd, int level, int name, const void *value, u32 size) { (void)fd, (void)level, (void)name, (void)value, (void)size; return 0; }
int sdk_close(int fd) { io.close(fd); return 0; }
u32 sdk_sockets_start(void *room, u64 size, u64 heap, int most) { (void)room, (void)size, (void)heap, (void)most; return 0; }
u32 sdk_sockets_start_with(const void *config) { (void)config; return 0; }
u32 sdk_sockets_end(void) { return 0; }
u32 kernel_memory(Memory *out, u64 *page, const void *at) { (void)at, *page = 0, *out = (Memory){.size = ~0ull, .permission = 3}; return 0; }
i64 sdk_tick(void) { return io.ticks(); }
int sdk_get_error(void) { return last_error; }
void sdk_set_error(int error) { last_error = error; }
void sdk_random(void *to, u64 size) { io.random(to, (int)size); }
static _Bool clock_started;
_Bool sdk_time_ready(void) { return clock_started; }
u32 sdk_time_start(void) { return clock_started = 1, 0; }
u32 sdk_time_now(i64 *seconds) { return *seconds = io.now(), !clock_started; }
u32 sdk_ip_config(u8 ip[4], u8 mask[4], u8 router[4], u8 dns[4], u8 dns2[4]) {
    (void)ip, (void)mask, (void)dns, (void)dns2;
    router[0] = 192, router[1] = 168, router[2] = 1, router[3] = 1;
    return 0;
}

// What the game calls, and this test doesn't.
int sdk_address_info(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count) {
    (void)node, (void)service, (void)hints, (void)out, (void)options, (void)count;
    return 4;
}
int sdk_address_info_typed(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count) {
    return sdk_address_info(node, service, hints, out, options, count);
}
i64 sdk_send_message(int fd, const Message *m, int flags) { (void)fd, (void)m, (void)flags; return -1; }
i64 sdk_receive_message(int fd, Message *m, int flags) { (void)fd, (void)m, (void)flags; return -1; }
void *sdk_host_by_name_with(const char *name, const void *options, u64 count) { (void)name, (void)options, (void)count; return 0; }
void sdk_connection_construct(void *connection) { (void)connection; }
u32 sdk_connection_create(void *connection, void *context) { (void)connection, (void)context; return 1; }
u32 sdk_connection_host(void *connection, const char *name, u32 size) { (void)connection, (void)name, (void)size; return 1; }
u32 sdk_connection_handshake(void *connection, u32 *size, u32 *count) { (void)connection, (void)size, (void)count; return 1; }
u32 sdk_context_trust(void *context, u64 *id, const char *data, u32 size, int format) { (void)context, (void)id, (void)data, (void)size, (void)format; return 1; }
void sdk_event_create(void *event, int clear_mode, _Bool between) { (void)event, (void)clear_mode, (void)between; }
void sdk_event_signal(void *event) { (void)event; }
static const char *server_text;  // server.txt, the only file here
u32 sdk_file_open(u64 *file, const char *path, int mode) { return *file = 8, mode != 1 || !server_text || !skip(path, INF_FILES "infinity/server.txt"); }
u32 sdk_file_read(u64 *got, u64 file, i64 from, void *to, u64 size) {
    for (*got = 0; file == 8 && !from && *got < size && server_text[*got]; ++*got) ((char *)to)[*got] = server_text[*got];
    return 0;
}
void sdk_file_close(u64 file) { (void)file; }
const char game_main[1], game_malloc[1], game_free[1], game_new[1], game_startup[1];

__declspec(dllexport) void start(const Io *with) { io = *with, active = 1, inf_sockets_start(0, 0, 0, 0); }

// The token that the game would get, "" for none.
__declspec(dllexport) const char *play(const char *login_text) {
    static char token[sizeof pass_token];
    static Login l;
    u64 size;
    if (!read_login(login_text, &l)) return "damaged";
    login = l, login_read = 1;
    if (!inf_token_start(0, 0)) for (int i = 0; i < 1000 && pass_pending(); i++) sdk_sleep(0);
    return inf_token(&size, token, sizeof token, 0) ? "" : token;
}
__declspec(dllexport) void pass_seconds(int seconds) { for (int i = 0; i < seconds * 10; i++) sdk_sleep(0); }

// The game was closed and opened again, with this in the app's file, or without one (0).
__declspec(dllexport) void choose(const char *text) {
    server_text = text;
#if INF_SIGN_IN == BY_SEAT
    if (seat_path[0]) ask(&home, "DELETE", seat_path, seat_key, "");  // (in truth the server gives it up 25 s after the game ended)
    seat_path[0] = 0;
#else
    server_begun = server_wanted = server_asked = 0, server_tries = 0;
#endif
    web_close();
    wanted = playing = (Choice){.port = 0}, home.port = 443, home.known = 0, server = (Endpoint){0, 0};
    take_choice();
}

// What the game is told when it looks up a name: an address in digits, "" for nothing. A player is signed in to the app.
__declspec(dllexport) const char *look_up(const char *name) {
    static char out[16];
    login_read = 1;
    const char *at = resolve(name, out);
    return at ? at : "";
}
__declspec(dllexport) const char *ask_directory(void) { return find_home() ? playing.address : ""; }  // the server's address

// One request that needs no login, on a new connection: to Infinity's Identity service (0), to the server (1) or to the directory (2).
// Returns the HTTP status; `body` gets the answer.
__declspec(dllexport) int fetch(int who, const char *path, const char **body) {
    *body = ask_answer;
    web_close();
    return ask(who == 1 ? &home : who ? &directory : &identity, "GET", path, 0, "");
}
__declspec(dllexport) const char *game_server(u32 *ip, int *port, u32 *size) { return *ip = server.ip, *port = server.port, *size = authority_size, authority; }
__declspec(dllexport) const char *log_lines(void) { return log_flush(), lines[lines_size] = 0, lines; }
