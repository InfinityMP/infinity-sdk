// SPDX-License-Identifier: MIT
// What runs inside the game: it signs in to Infinity as the player who signed in to the Infinity app, and leads the game to
// the server that this player chose there, or to an official one, as long as Infinity's directory lists it. The same for every
// game. What differs is in inf_config.h, which build.py makes from the game's patch.toml and facts.toml, and in its game.h if
// it has one (infinity_switch.h). No address of a game's server is ever built in.
//
// The console's linker looks for each function that the game needs in the game, then in modules such as this one, then in the
// system's library. This one has functions with the system's own names, so the game calls these, and they reach the system's
// through second names that it has for the same thing. build.py leaves out those that the game doesn't call.
//
// It asks Infinity's servers itself, over HTTPS (https.h). In any build of the game that facts.toml doesn't know it fails
// closed: no pass, no names, no connections. It can't simply step aside, because the account functions have no second name
// to pass a call on to.
#include "inf_config.h"

// How the server learns who the player is, INF_SIGN_IN
#define BY_PASS 0   // it takes Infinity's pass as it is
#define BY_TOKEN 1  // it takes a token with the pass inside, which game.h makes
#define BY_SEAT 2   // it has a seat server (npln-protocol's): that takes the pass, and gives a ticket for as long as the player is there

#ifdef INF_GAME_FILE
#include INF_GAME_FILE
#endif
#if !INF_OWN_RULES
#include "routes.h"
#endif
#include "choice.h"
#include "dns.h"
#include "listing.h"
#include "numbers.h"
#if INF_RELAY
#include "relay.h"
#endif
#define EXPORT __attribute__((visibility("default"), used))
#define NAME(symbol) __asm__(symbol)

#if INF_SIGN_IN == BY_SEAT  // told by the seat server, before the game gets its ticket (get_server). Until then the game reaches nobody.
static _Alignas(8) Endpoint server;
static char authority[16 * 1024 + 1];  // PEM
static u32 authority_size;
#else
static _Alignas(8) Endpoint server = {INF_HOME_IP, INF_HOME_PORT};  // {0, 0} until the directory has been asked (find_server). Only a build with --home begins with one
static const char authority[] = INF_AUTHORITY;
static const u32 authority_size = sizeof authority - 1;
#endif

// The builds of the game that this module knows. Five functions that nearly every game has itself, and where they lie in
// each build. Weak: a game without one of them is just another build.
typedef struct { const char *version; u32 places[5], id_at, id_size; u8 id[32]; } Build;  // place 0: not in this build. `id`: the build ID
static const Build builds[] = {INF_BUILDS};
extern const char game_main[] NAME("nnMain") __attribute__((weak));
extern const char game_malloc[] NAME("malloc") __attribute__((weak));
extern const char game_free[] NAME("free") __attribute__((weak));
extern const char game_new[] NAME("_Znwm") __attribute__((weak));
extern const char game_startup[] NAME("nninitStartup") __attribute__((weak));
static _Bool active;  // set once, before the game starts

// The functions' distances are compared first, so nothing is read from a game that is laid out differently.
static const Build *known_game(const char *const at[5]) {
    for (u32 b = 0; b < sizeof builds / sizeof *builds; b++) {
        const Build *build = &builds[b];
        const u64 start = (u64)at[0] - build->places[0];
        _Bool same = at[0] != 0;
        for (u32 i = 1; same && i < 5; i++) same = !build->places[i] || (u64)at[i] == start + build->places[i];
        const u8 *id = (const u8 *)(start + build->id_at);
        for (u32 i = 0; same && i < build->id_size; i++) same = id[i] == build->id[i];
        if (same) return build;
    }
    return 0;
}
#define CANCELLED 0x27C  // 2124-0001, "cancelled by the player": the game checks for it after asking for an account

// The compiler may turn loops into calls to these. They stay private to the module.
typedef __SIZE_TYPE__ Size;
__attribute__((used, no_builtin)) void *memset(void *to, int value, Size size) {
    for (u64 i = 0; i < size; i++) ((volatile u8 *)to)[i] = (u8)value;
    return to;
}
__attribute__((used, no_builtin)) void *memcpy(void *to, const void *from, Size size) {
    for (u64 i = 0; i < size; i++) ((volatile u8 *)to)[i] = ((const u8 *)from)[i];
    return to;
}
__attribute__((used, no_builtin)) void *memmove(void *to, const void *from, Size size) {
    if ((u64)to <= (u64)from) return memcpy(to, from, size);
    while (size--) ((volatile u8 *)to)[size] = ((const u8 *)from)[size];
    return to;
}
__attribute__((used, no_builtin)) int memcmp(const void *a, const void *b, Size size) {
    for (u64 i = 0; i < size; i++) if (((const volatile u8 *)a)[i] != ((const u8 *)b)[i]) return ((const u8 *)a)[i] < ((const u8 *)b)[i] ? -1 : 1;
    return 0;
}
__attribute__((used, no_builtin)) Size strlen(const char *s) {
    Size n = 0;
    while (((const volatile char *)s)[n]) n++;
    return n;
}

// ---- The system's library, under names that this module does not replace ----
// Not every second name is safe: nnsocketSendTo calls nn::socket::SendTo by name, which is ours, and would never
// return. tools/link.py follows the library's own calls and fails the build on such a loop.

int sdk_socket(int domain, int type, int protocol) NAME("nnsocketSocket");
int sdk_connect(int fd, const void *to, u32 size) NAME("_ZN2nn6socket6detail7ConnectEiPK8sockaddrj");
i64 sdk_send_to(int fd, const void *data, u64 size, int flags, const void *to, u32 to_size)
    NAME("_ZN2nn6socket6detail6SendToEiPKvmiPK8sockaddrj");
i64 sdk_receive_from(int fd, void *data, u64 size, int flags, void *from, u32 *from_size)
    NAME("_ZN2nn6socket6detail8RecvFromEiPvmiP8sockaddrPj");
// A message in parts. `name`: the address, if it has one.
typedef struct { void *base; u64 size; } Part;
typedef struct { u8 *name; u32 name_size; Part *parts; int count; void *control; u32 control_size; int flags; } Message;
i64 sdk_send_message(int fd, const Message *m, int flags) NAME("_ZN2nn6socket7SendMsgEiPK6msghdri");
i64 sdk_receive_message(int fd, Message *m, int flags) NAME("_ZN2nn6socket7RecvMsgEiP6msghdri");
int sdk_get_option(int fd, int level, int name, void *value, u32 *size) NAME("nnsocketGetSockOpt");
int sdk_get_error(void) NAME("nnsocketGetLastErrno");
void sdk_set_error(int error) NAME("nnsocketSetLastErrno");
int sdk_address_info(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count)
    NAME("_ZN2nn6socket11GetAddrInfoEPKcS2_PK8addrinfoPPS3_PKNS0_14ResolverOptionEm");
int sdk_address_info_typed(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count)
    NAME("_ZN2nn6socket6detail11GetAddrInfoEPKcS3_PKNS0_8AddrInfoEPPS4_PKNS0_14ResolverOptionEm");
void *sdk_host_by_name_with(const char *name, const void *options, u64 count)
    NAME("_ZN2nn6socket13GetHostByNameEPKcPKNS0_14ResolverOptionEm");
void sdk_connection_construct(void *connection) NAME("_ZN2nn3ssl10ConnectionC1Ev");
u32 sdk_connection_create(void *connection, void *context) NAME("_ZN2nn3ssl10Connection6CreateEPNS0_7ContextE");
u32 sdk_connection_host(void *connection, const char *name, u32 size) NAME("_ZN2nn3ssl10Connection11SetHostNameEPKcj");
// Uses the buffer that the connection already has. The variant with a buffer of its own is another C function.
u32 sdk_connection_handshake(void *connection, u32 *size, u32 *count) NAME("_ZN2nn3ssl10Connection11DoHandshakeEPjS2_");
u32 sdk_context_trust(void *context, u64 *id, const char *data, u32 size, int format)
    NAME("_ZN2nn3ssl7Context15ImportServerPkiEPmPKcjNS0_17CertificateFormatE");
void sdk_event_create(void *event, int clear_mode, _Bool between_processes)
    NAME("_ZN2nn2os17CreateSystemEventEPNS0_15SystemEventTypeENS0_14EventClearModeEb");
void sdk_event_signal(void *event) NAME("_ZN2nn2os17SignalSystemEventEPNS0_15SystemEventTypeE");
u32 sdk_file_open(u64 *file, const char *path, int mode) NAME("_ZN2nn2fs8OpenFileEPNS0_10FileHandleEPKci");
u32 sdk_file_read(u64 *got, u64 file, i64 from, void *to, u64 size) NAME("_ZN2nn2fs8ReadFileEPmNS0_10FileHandleElPvm");
void sdk_file_close(u64 file) NAME("_ZN2nn2fs9CloseFileENS0_10FileHandleE");
int sdk_set_option(int fd, int level, int name, const void *value, u32 size) NAME("nnsocketSetSockOpt");
i64 sdk_send(int fd, const void *data, u64 size, int flags) NAME("nnsocketSend");
i64 sdk_receive(int fd, void *data, u64 size, int flags) NAME("nnsocketRecv");
int sdk_close(int fd) NAME("nnsocketClose");
// What starts and ends the game's sockets, under the public names that this module replaces.
u32 sdk_sockets_start(void *room, u64 size, u64 heap, int most) NAME("_ZN2nn6socket6detail10InitializeEPvmmi");
u32 sdk_sockets_start_with(const void *config) NAME("_ZN2nn6socket6detail10InitializeERKNS0_6ConfigE");
u32 sdk_sockets_end(void) NAME("_ZN2nn6socket6detail8FinalizeEv");
typedef struct { u64 start, size; u32 type, attributes, permission, lent, device, none; } Memory;
__attribute__((visibility("hidden"))) u32 kernel_memory(Memory *out, u64 *page, const void *at);  // start.s: what the console's kernel says of the memory there
u32 sdk_thread_create(void *thread, void (*run)(void *), void *with, void *stack, u64 size, int priority)
    NAME("_ZN2nn2os12CreateThreadEPNS0_10ThreadTypeEPFvPvES3_S3_mi");
void sdk_thread_start(void *thread) NAME("_ZN2nn2os11StartThreadEPNS0_10ThreadTypeE");
void sdk_sleep(i64 nanoseconds) NAME("_ZN2nn2os11SleepThreadENS_8TimeSpanE");

// ---- Whether the game has sockets now ----

// The game starts them itself, and the system ends a game that opens one before that or after it ended them, or that starts them twice.
// Some games want their token first and start them only then. So while the game has none, the thread that signs in starts them
// for its own requests and ends them again. INF_SOCKETS 0: facts.toml doesn't say how this game does it, so they count as there.
static _Bool sockets_up = !INF_SOCKETS, sockets_ours;
static u32 sockets_wanted;  // so many of the game's threads wait to start or end them: a request of ours that is on its way gives up, and is made again
static _Bool game_has_sockets(void) { return __atomic_load_n(&sockets_up, __ATOMIC_ACQUIRE); }
static _Bool game_waits(void) { return __atomic_load_n(&sockets_wanted, __ATOMIC_ACQUIRE); }

// ---- Log: UDP lines to your computer, in a build made with --log. Never a key, a pass or a ticket ----

static char log_text[4096];
static u32 log_size;
static int log_socket = -1;
static _Bool log_busy;
static u32 log_line;
static _Bool log_settled;  // packets reach the network. The first ones got lost on the console, so until then they are sent again

static void put(const char *s) {
    while (*s && log_size < sizeof log_text) log_text[log_size++] = *s++;
}
static void put_number(u64 value, u32 base) {
    char digits[24];
    int n = sizeof digits;
    digits[--n] = 0;
    do digits[--n] = "0123456789abcdef"[value % base]; while (value /= base);
    put(digits + n);
}
static void put_address(Endpoint e) {
    for (int shift = 24; shift >= 0; shift -= 8) put_number(e.ip >> shift & 255, 10), put(shift ? "." : ":");
    put_number(e.port, 10);
}
// A busy or full log loses a line; the game is never held up.
static _Bool log_begin(void) { return !__atomic_test_and_set(&log_busy, __ATOMIC_ACQUIRE); }
static void log_end(void) {
    put("\n");
    __atomic_clear(&log_busy, __ATOMIC_RELEASE);
}
#define LOG(...) do { if (log_begin()) { put_number(++log_line, 10), put(" "); __VA_ARGS__; log_end(); } } while (0)

static void make_address(u8 out[16], Endpoint e) {
    const u8 v[16] = {16, 2, (u8)(e.port >> 8), (u8)e.port, (u8)(e.ip >> 24), (u8)(e.ip >> 16), (u8)(e.ip >> 8), (u8)e.ip};
    memcpy(out, v, 16);
}
static _Bool read_address(const u8 *a, u32 size, Endpoint *e) {
    if (!a || size < 8 || a[1] != 2) return 0;
    e->port = (u16)(a[2] << 8 | a[3]);
    e->ip = (u32)a[4] << 24 | (u32)a[5] << 16 | (u32)a[6] << 8 | a[7];
    return 1;
}

// Another sender in an address that the system wrote.
static void put_sender(u8 *from, Endpoint sender) {
    from[2] = (u8)(sender.port >> 8), from[3] = (u8)sender.port;
    for (int i = 0; i < 4; i++) from[4 + i] = (u8)(sender.ip >> (24 - 8 * i));
}

// Lines from while there are no sockets wait for the next ones.
static void log_flush(void) {
    if (!INF_LOG_PORT || !log_size || !log_begin()) return;
    if (!game_has_sockets() && !sockets_ours) return __atomic_clear(&log_busy, __ATOMIC_RELEASE);  // (neither changes while this lock is held)
    if (log_socket < 0) log_socket = sdk_socket(2, 2, 17);
    if (log_socket >= 0) {
        u8 to[16];
        make_address(to, (Endpoint){INF_LOG_IP, INF_LOG_PORT});
        sdk_send_to(log_socket, log_text, log_size, 0, to, sizeof to);
        if (log_settled || log_size > sizeof log_text * 3 / 4) log_size = 0;
    }
    __atomic_clear(&log_busy, __ATOMIC_RELEASE);
}

// ---- What the app left: the player's own login (login.h), and the server that it got from Infinity's directory (choice.h) ----

typedef struct { const char *name; u16 port; u32 known; } Site;  // `known`: its address, as far as that is known without asking for the name, or else 0
static Login login;
static _Bool login_read;
// The server that the app left, and the one that the game goes to. Both come from the directory, but in a build with --home.
static Choice wanted, playing = {INF_HOME_ADDRESS, INF_HOME_HOST, INF_HOME_PORT, INF_HOME_IP};
static Site home = {playing.host, INF_HOME ? INF_HOME_PORT : 443, INF_HOME_IP};  // the second one again, to ask it something. Only as long as playing.address isn't ""
static _Bool pass_lock;
#define MILLISECOND 1000000ll
static void enter(_Bool *door) { while (__atomic_test_and_set(door, __ATOMIC_ACQUIRE)) sdk_sleep(MILLISECOND); }
static void leave(_Bool *door) { __atomic_clear(door, __ATOMIC_RELEASE); }
static void lock(void) { enter(&pass_lock); }
static void unlock(void) { leave(&pass_lock); }
// A small file among the game's own ones. Returns the system's error, or 0 with all of it in `text` ("" when it is too long).
static u32 read_own(const char *path, char *text, u32 room) {
    u64 file, got = 0;
    u32 result = sdk_file_open(&file, path, 1);  // 1: to read
    if (!result) {
        result = sdk_file_read(&got, file, 0, text, room - 1);
        sdk_file_close(file);
    }
    text[result || got >= room ? 0 : got] = 0;
    return result;
}

// From here on, this is the game's server. Always over HTTPS with a seat server, also when it announces http: then its
// certificate is what is missing.
static void play_on(const Choice *c, const char *says) {
    const char *same = skip(c->address, playing.address);
    if (same && !*same) return;
    lock();
    playing = *c;
    home.port = c->port, home.known = c->ip && dns_public_address(c->ip) ? c->ip : 0;  // (never into the player's own home)
    unlock();
    LOG(put("server: "), put(c->address), put(says));
}
// The directory has none for this game: nobody signs in any more, and what was known until now doesn't count. A game that is on
// its server already is left alone: right after the directory was started again its list is empty for half a minute.
static void play_nowhere(void) {
    lock();
    playing.address[0] = 0;
    unlock();
}
static void take_choice(void) {
    char text[640];
    Choice c;
    if (INF_HOME) return;  // a test with a server at home, and no other
    const u32 result = read_own(INF_FILES "infinity/server.txt", text, sizeof text);
    if (!result && read_choice(text, &c)) wanted = c, play_on(&c, ", as the app left it");
    else LOG(put(result ? "server: the app left none, 0x" : "server: what the app left is damaged"), result ? put_number(result, 16) : (void)0);
}
// Games open their own files at their very start, long before they ask for a player.
static _Bool have_login(void) {
    static _Bool reading;
    static u32 tries;
    if (!active) return 0;
    if (__atomic_load_n(&login_read, __ATOMIC_ACQUIRE)) return 1;
    enter(&reading);
    if (login_read) return leave(&reading), 1;  // another thread was first
    char text[256];
    const u32 result = read_own(INF_FILES "infinity/login.txt", text, sizeof text);
    Login l;
    _Bool good = !result && read_login(text, &l);
    memset(text, 0, sizeof text);
    if (good) login = l, take_choice(), __atomic_store_n(&login_read, 1, __ATOMIC_RELEASE);
    if (good || tries++ < 3) LOG(put(good ? "login: read" : result ? "login: none, 0x" : "login: damaged"), result ? put_number(result, 16) : (void)0);
    leave(&reading);
    return good;
}

// One thread of our own asks the servers, from the game's first request until the game ends. The game only sees the outcome.
enum { PASS_NONE, PASS_ASKED, PASS_THERE, PASS_FAILED };
static int pass_state;
static _Bool pass_wanted, thread_made;
static char pass_token[3073];  // what the game gets. The system's own tokens are never longer
static u32 pass_size;
static _Alignas(16) u8 thread_object[1024];
static _Alignas(4096) u8 thread_stack[0x10000];

// The thread's own, too large for its stack.
static char ask_body[1600], ask_answer[48 * 1024], ask_bearer[512], ask_pass[1400], ask_claims[1024];
#if INF_FRIENDS
static char friends_pass[sizeof ask_pass];  // kept for as long as it is good, to ask for the friends again
#endif
static void forget_answers(void) {
    memset(ask_body, 0, sizeof ask_body), memset(ask_answer, 0, sizeof ask_answer), memset(ask_bearer, 0, sizeof ask_bearer);
    memset(ask_pass, 0, sizeof ask_pass), memset(ask_claims, 0, sizeof ask_claims);
}

// ---- The web: only Infinity's Identity service and directory, and the server that the game plays on ----

static const Site identity = {INF_IDENTITY_NAME, INF_IDENTITY_PORT, INF_IDENTITY_IP}, directory = {INF_DIRECTORY_NAME, INF_DIRECTORY_PORT, INF_DIRECTORY_IP};
static const Site *web_site;  // who the open connection leads to
i64 sdk_tick(void) NAME("_ZN2nn2os13GetSystemTickEv");  // 19.2 million a second
static i64 now_ms(void) { return sdk_tick() / 19200; }
// A request has 20 s in all, from looking its server up to the last byte of the answer. Else a server that sends a byte now and then, or
// never stops sending, would hold the only thread that signs in for as long as it likes.
static i64 web_until;
static void web_begin(void) { web_until = now_ms() + 20000; }
static _Bool web_late(void) { return game_waits() || now_ms() > web_until; }

#ifdef INF_MADE_UP_WEB  // tests/module_test.c has its own servers. The real thing is tested by tests/network_test.py
static _Bool web_open(const Site *site);
static void web_close(void);
static _Bool web_write(const char *text, u32 size);
static int web_read(char *to, u32 room);
#if INF_SIGN_IN != BY_SEAT
static u32 web_find(const Site *site);
#endif
#else
#include "https.h"
#endif

// Held by the thread that signs in while it may use a socket, and by the game while it starts or ends them.
static _Bool sockets_used;
static void sockets_change(_Bool game, _Bool ours) {
    enter(&log_busy);
    if (!game && !ours && log_socket >= 0) sdk_close(log_socket), log_socket = -1;
    __atomic_store_n(&sockets_up, game, __ATOMIC_RELEASE), sockets_ours = ours;
    leave(&log_busy);
}
#if INF_SOCKETS
// The system lends this memory to its network part, and has it back only a moment after the sockets have ended. Too early, and starting them
// again would end the game.
// What the system wants for its plain settings: 4 times what one connection of each kind may keep, and 128 KB for itself.
static _Alignas(4096) u8 room[4 * (2 * 0x30000 + 0x3000 + 0xB000) + 0x20000];
static _Bool memory_back(void) {
    const u64 size = sizeof room;
    for (u32 i = 0; i < 100; i++) {  // 1 s
        u64 at = (u64)room, page;
        for (Memory there; at < (u64)room + size; at = there.start + there.size)
            if (kernel_memory(&there, &page, (const void *)at) || there.permission != 3 || there.attributes & 1 || there.start + there.size <= at) break;  // 3: to read and write, 1: locked
        if (at >= (u64)room + size) return 1;
        sdk_sleep(10 * MILLISECOND);
    }
    return 0;
}
#endif
// Before a request. 0: there can't be any now.
static _Bool sockets_borrow(void) {
#if INF_SOCKETS
    if (game_has_sockets() || sockets_ours) return 1;
    if (!memory_back()) return 0;
    const u32 result = sdk_sockets_start(room, sizeof room, 0x20000, 3);
    LOG(put("sockets: our own, 0x"), put_number(result, 16));
    if (!result) sockets_change(0, 1);
    return !result;
#else
    return 1;
#endif
}
static void sockets_return(void) {
    if (!sockets_ours) return;
    web_close();
    log_flush();
    sockets_change(0, 0);
    sdk_sockets_end();
#if INF_SOCKETS
    memory_back();  // the game may start its own right after this, and the system should be done with ours by then
#endif
}

static void write_request(Text *t, const Site *site, const char *method, const char *path, const char *bearer, const char *body) {
    u32 length = 0;
    while (body[length]) length++;
    add(t, method), add(t, " "), add(t, path), add(t, " HTTP/1.1\r\nHost: "), add(t, site->name);
    if (site->port != 443) add_char(t, ':'), add_number(t, site->port, 10, 1);
    add(t, "\r\nUser-Agent: infinity-switch-game\r\nContent-Type: application/json\r\n");
    if (bearer) add(t, "Authorization: Bearer "), add(t, bearer), add(t, "\r\n");
    add(t, "Content-Length: "), add_number(t, length, 10, 1), add(t, "\r\n\r\n"), add(t, body);
}

// Reads on until the whole answer is here; `got` bytes of it are in ask_answer already. 1: its body stands there now, ending with a
// zero. Anything else: it broke off, is too long, or is no answer.
static int read_on(u32 *got, WebAnswer *a) {
    int whole = read_answer(ask_answer, *got, 0, a);
    for (int n = 1; n > 0 && !whole;) {
        n = *got < sizeof ask_answer - 1 ? web_read(ask_answer + *got, sizeof ask_answer - 1 - *got) : -1;
        if (n > 0) *got += (u32)n;
        ask_answer[*got] = 0;
        if (n >= 0) whole = read_answer(ask_answer, *got, !n, a);
    }
    return whole;
}

// One request. Returns the HTTP status, 0 without a whole answer; ask_answer gets the answer's body. `path` starts with "/".
static int ask(const Site *site, const char *method, const char *path, const char *bearer, const char *body) {
    static char request[2400];
    WebAnswer a = {.status = 0};
    Text t = text_in(request, sizeof request);
    write_request(&t, site, method, path, bearer, body);
    for (int i = 0; i < 2 && !t.full; i++) {
        const _Bool kept = web_site == site;
        u32 got = 0;
        web_begin();
        if (!kept && !web_open(site)) break;
        const int whole = web_write(request, t.size) ? read_on(&got, &a) : -1;
        if (whole != 1) a.status = 0;
        if (whole != 1 || a.close) web_close();
        if (whole == 1 || got || !kept || web_late()) break;  // a connection that was idle may be gone by now: once more on a new one
    }
    if (!a.status) ask_answer[0] = 0;
    memset(request, 0, sizeof request);
    return a.status;
}
static void log_ask(const char *what, int status) {
    LOG(put("login: "), put(what), put(" -> "), put_number((u64)status, 10));
    log_flush();
}

// The directory's list of this game's servers, on a connection of its own. Returns what it says (list_says).
static int ask_list(Choice *out) {
    static Listing list;
    char request[400];
    WebAnswer a = {.status = 0};
    WebBody body = {.over = 0};
    i64 head = 0;
    u32 got = 0;
    Text t = text_in(request, sizeof request);
    write_request(&t, &directory, "GET", "/v2/" INF_APP "/listings", 0, "");
    list_begin(&list, wanted.address, playing.address);
    web_begin();
    for (_Bool more = !t.full && web_open(&directory) && web_write(request, t.size); more && !list.whole && !body.over && list.rank != ENTRY_WANTED;) {
        const int n = got < sizeof ask_answer - 1 ? web_read(ask_answer + got, sizeof ask_answer - 1 - got) : -1;
        if (n <= 0) break;
        got += (u32)n;
        ask_answer[got] = 0;
        u32 at = 0;
        if (!head) {
            if (!(head = read_head(ask_answer, got, &a))) continue;
            if (head < 0 || a.status != 200) break;
            body = body_of(&a), at = (u32)head;
        }
        for (; at < got; at++) if (body_has(&body, ask_answer[at])) list_char(&list, ask_answer[at]);
        got = 0;
    }
    // Only the directory itself can say that it has no such game (any more). A 404 of anybody else, such as a proxy while the directory
    // is being replaced, is no answer.
    const _Bool unknown = a.status == 404 && read_on(&got, &a) == 1 && list_refuses(ask_answer, "UNKNOWN_GAME");
    web_close();
    log_ask("directory", a.status);
    if (a.status == 404) LOG(put(unknown ? "server: the directory doesn't know this game" : "server: that 404 isn't the directory's own, or not whole, so it is no answer"));
    return unknown ? LISTED_NONE : list_says(&list, out);
}

// Asks the directory where the game's servers are now. The one that the app left stays while it is listed, else it is an official
// one. Without a good answer it is the last one that the directory gave, to the app or to us. 0: there is none.
static _Bool find_home(void) {
    if (INF_HOME) return 1;
    Choice c;
    const int found = ask_list(&c);
    if (found == LISTED) play_on(&c, ", as the directory says");
    if (found == LISTED_NONE) play_nowhere();
    if (playing.address[0]) return 1;
    LOG(put(found == LISTED_NONE ? "server: the directory has none for this game" : "server: no answer from the directory, and none is known"));
    return 0;
}

// ask_pass: Infinity's word on who this is, for this one server. Signs in for a moment and out again.
static _Bool get_pass(void) {
    Text t = text_in(ask_body, sizeof ask_body);
    add(&t, "{\"name\":\""), add(&t, login.name), add(&t, "\",\"pin\":\""), add(&t, login.key), add(&t, "\"}");
    int status = ask(&identity, "POST", "/identity/v1/presence", 0, ask_body);
    log_ask("sign in", status);
    if (status != 200 || !json_value(ask_answer, "token", ask_bearer, sizeof ask_bearer)) return 0;
    t = text_in(ask_body, sizeof ask_body);
    add(&t, "{\"aud\":\""), add(&t, playing.address), add(&t, "\"}");
    status = ask(&identity, "POST", "/identity/v1/tokens", ask_bearer, ask_body);
    log_ask("pass", status);
    _Bool good = status == 200 && json_value(ask_answer, "token", ask_pass, sizeof ask_pass);
    ask(&identity, "DELETE", "/identity/v1/presence", ask_bearer, "");
    char uid[33];
    good = good && read_pass(ask_pass, ask_claims, sizeof ask_claims) && json_value(ask_claims, "uid", uid, sizeof uid);
    for (u32 i = 0; good && i < 32; i++) good = uid[i] == login.uid[i];  // the game was told this account's number
#if INF_FRIENDS
    if (good) memcpy(friends_pass, ask_pass, sizeof friends_pass);
#endif
    return good;
}

#if INF_SIGN_IN == BY_SEAT
static char seat_path[80], seat_key[128];  // "" without a seat
static i64 seat_wait;                      // milliseconds until the server must hear of us again

// The ticket in the server's answer. 0: only a place in line.
static _Bool read_seat(void) {
    char number[24], ticket[512];
    seat_wait = json_value(ask_answer, "nextPollMs", number, sizeof number) ? (i64)number_of(number) : 20000;
    if (seat_wait < 1000 || seat_wait > 20000) seat_wait = 20000;
    if (!json_value(ask_answer, "token", ticket, sizeof ticket)) return 0;
    lock();
    Text t = text_in(pass_token, sizeof pass_token);
    add(&t, ticket);
    pass_size = t.size;
    unlock();
    return 1;
}

// Tells the server that this player is still here. Returns its status; without the seat, seat_path is empty.
static int keep_seat(void) {
    int status = ask(&home, "GET", seat_path, seat_key, "");
    if (status == 401 || status == 404) seat_path[0] = 0;
    if (status != 200) log_ask("seat kept", status);
    if (status == 200) read_seat();
    else seat_wait = 5000;
    return status;
}

// Where the game itself has to go, and whose certificate is right there. Asked anew for every seat, so the server may move.
static _Bool get_server(void) {
    char where[32];
    Endpoint e;
    const int status = ask(&home, "GET", "/seat/v1/status", 0, "");
    log_ask("server", status);
    if (status != 200 || !json_value(ask_answer, "lobbyEndpoint", where, sizeof where) || !read_endpoint(where, &e)) return 0;
    if (!INF_HOME && !dns_public_address(e.ip)) return 0;  // never into the player's own home
    lock();
    authority_size = json_lines(ask_answer, "lobbyCa", authority, sizeof authority);
    const u64 nat = json_value(ask_answer, "natPort", where, sizeof where) ? number_of(where) : 0;
    nat_port = nat <= 65535 ? (u16)nat : 0;
    const _Bool good = skip(authority, "-----BEGIN CERTIFICATE-----") != 0;
    __atomic_store(&server, &e, __ATOMIC_RELEASE);
    unlock();
    LOG(put("login: the game server is "), put_address(e));
    return good;
}

static int take_seat(void) {
    char id[48];
    Text t = text_in(ask_body, sizeof ask_body);
    add(&t, "{\"identityToken\":\""), add(&t, ask_pass), add(&t, "\"}");
    int status = ask(&home, "POST", "/seat/v1/sessions", 0, ask_body);
    log_ask("seat", status);
    if (status != 200 && status != 201) return status;
    if (!json_value(ask_answer, "sessionId", id, sizeof id) || !json_value(ask_answer, "sessionKey", seat_key, sizeof seat_key)) return 0;
    t = text_in(seat_path, sizeof seat_path);
    add(&t, "/seat/v1/sessions/"), add(&t, id);
    if (read_seat()) return status;
    LOG(put("login: the server is full"));
    ask(&home, "DELETE", seat_path, seat_key, "");
    seat_path[0] = 0;
    return 0;
}

static _Bool renew(void) {
    if (seat_path[0] && keep_seat() == 200) return 1;
    if (game_waits()) return 0;
    seat_path[0] = 0;
    int status = find_home() && get_pass() && get_server() ? take_seat() : 0;
    // 409: the seat of the game's last run. The server gives it up 25 s after it last heard from it.
    for (u32 i = 0; status == 409 && i < 6; i++) {
        for (u32 j = 0; j < 50 && !game_waits(); j++) sdk_sleep(100 * MILLISECOND);
        status = game_waits() ? 0 : take_seat();
    }
    return seat_path[0];
}
#else
// Where the server is now, by its name. When nobody knows that, it isn't the one from before either: the directory has named another since.
static _Bool find_server(void) {
    if (INF_HOME) return 1;
    Endpoint e = {web_find(&home), home.port};
    if (!e.ip) e.port = 0;
    __atomic_store(&server, &e, __ATOMIC_RELEASE);
    return e.ip != 0;
}

#if INF_SIGN_IN == BY_PASS
static u32 game_token(const Pass *pass, char *out, u32 room) {
    Text t = text_in(out, room);
    add(&t, pass->text);
    return t.full ? 0 : t.size;
}
#endif

static _Bool renew(void) {
    static char work[2048];
    if (!find_home() || !find_server() || !get_pass()) return 0;
    const Pass pass = {ask_pass, ask_claims, login.name, login.uid, work, sizeof work};
    lock();
    pass_size = game_token(&pass, pass_token, sizeof pass_token);
    if (pass_size >= sizeof pass_token) pass_size = 0;
    unlock();
    memset(work, 0, sizeof work);
    return pass_size;
}
// Before anybody signs in (server_wait): a lookup wants the server; it has been asked for once, or waited for long enough.
static _Bool server_wanted, server_asked;
static u32 server_tries;
static i64 server_pause;  // milliseconds until the next try
static void find_early(void) {
    if (__atomic_exchange_n(&server_wanted, 0, __ATOMIC_ACQ_REL)) server_tries = 7, server_pause = 0;
    if (!server_tries || server.ip || __atomic_load_n(&pass_wanted, __ATOMIC_ACQUIRE) || (server_pause -= 100) > 0) return;
    server_tries--, server_pause = 10000;  // the console may not be online yet: again, a few times, but nobody waits for that
    if (sockets_borrow() && find_home()) find_server();
    log_flush();
    if (!server.ip && game_waits()) { server_tries++, server_pause = 0; return; }
    __atomic_store_n(&server_asked, 1, __ATOMIC_RELEASE);
}
#endif

#if INF_FRIENDS
static void friends_step(void);
#endif

static void pass_step(void) {
#if INF_SIGN_IN != BY_SEAT
    find_early();
#endif
    _Bool asked = __atomic_exchange_n(&pass_wanted, 0, __ATOMIC_ACQ_REL);
#if INF_SIGN_IN == BY_SEAT
    // (a sleeping console says nothing, so after it the seat may be gone: then a new one is taken here, or when the game asks)
    // Without sockets the game isn't online, and the server gives the seat to somebody else after 25 s.
    static u32 alone;
    alone = asked || game_has_sockets() ? 0 : alone + 100;
    if (alone > 30000) seat_path[0] = 0;
    if (!asked && seat_path[0] && game_has_sockets() && (seat_wait -= 100) <= 0) asked = keep_seat() != 200 && !seat_path[0];
#endif
    if (!asked) return;
    _Bool good = sockets_borrow() && renew();
    if (!good && game_waits()) return __atomic_store_n(&pass_wanted, 1, __ATOMIC_RELEASE);  // once more, as soon as the game has done that
#if INF_SIGN_IN != BY_SEAT
    __atomic_store_n(&server_asked, 1, __ATOMIC_RELEASE);  // it has been, just now: a lookup that waits for that goes on
#endif
    LOG(put(good ? "login: ready, " : "login: failed, "), put_number(good ? pass_size : 0, 10));
    log_flush();
    forget_answers();
    __atomic_store_n(&pass_state, good ? PASS_THERE : PASS_FAILED, __ATOMIC_RELEASE);
}

static void login_step(void) {
    sdk_sleep(100 * MILLISECOND);
    enter(&sockets_used);
    pass_step();
#if INF_FRIENDS
    friends_step();
#endif
    sockets_return();
    leave(&sockets_used);
}

static void login_thread(void *unused) {
    (void)unused;
    for (;;) login_step();
}

static _Bool thread_start(void) {
    static _Bool making;  // two of the game's threads may come here at once
    enter(&making);
    if (!thread_made) {
        const u32 result = sdk_thread_create(thread_object, login_thread, 0, thread_stack, sizeof thread_stack, 28);  // after the game's own threads (16; 31 is the last)
        if (result) LOG(put("login: no thread, 0x"), put_number(result, 16));
        else thread_made = 1, sdk_thread_start(thread_object);
    }
    const _Bool made = thread_made;
    leave(&making);
    return made;
}

static _Bool pass_start(void) {
    if (!have_login()) return 0;
    __atomic_store_n(&pass_state, PASS_ASKED, __ATOMIC_RELEASE);
    __atomic_store_n(&pass_wanted, 1, __ATOMIC_RELEASE);
    if (thread_start()) return 1;
    __atomic_store_n(&pass_state, PASS_FAILED, __ATOMIC_RELEASE);
    return 0;
}

static _Bool pass_there(void) { return __atomic_load_n(&pass_state, __ATOMIC_ACQUIRE) == PASS_THERE; }
static _Bool pass_pending(void) { return __atomic_load_n(&pass_state, __ATOMIC_ACQUIRE) == PASS_ASKED; }
static void pass_wait(void) { for (u32 i = 0; i < 4500 && pass_pending(); i++) sdk_sleep(10 * MILLISECOND); }  // 45 s at most

// ---- The game's sockets ----

// Nobody of ours has any while the game starts or ends its own. What the thread is doing gives up first, within moments.
static void sockets_take(void) {
    __atomic_fetch_add(&sockets_wanted, 1, __ATOMIC_ACQ_REL);
    enter(&sockets_used);
}
static u32 sockets_give(u32 result) {
    __atomic_fetch_sub(&sockets_wanted, 1, __ATOMIC_ACQ_REL);
    leave(&sockets_used);
    return result;
}
static u32 sockets_started(u32 result) {
    LOG(put("sockets: the game's own, 0x"), put_number(result, 16));
    if (!result) sockets_change(1, 0);
    return sockets_give(result);
}
EXPORT u32 inf_sockets_start(void *room, u64 size, u64 heap, int most) NAME("_ZN2nn6socket10InitializeEPvmmi");
u32 inf_sockets_start(void *room, u64 size, u64 heap, int most) { return sockets_take(), sockets_started(sdk_sockets_start(room, size, heap, most)); }
EXPORT u32 inf_sockets_start_c(void *room, u64 size, u64 heap, int most) NAME("nnsocketInitialize");
u32 inf_sockets_start_c(void *room, u64 size, u64 heap, int most) { return sockets_take(), sockets_started(sdk_sockets_start(room, size, heap, most)); }
EXPORT u32 inf_sockets_start_with(const void *config) NAME("_ZN2nn6socket10InitializeERKNS0_6ConfigE");
u32 inf_sockets_start_with(const void *config) { return sockets_take(), sockets_started(sdk_sockets_start_with(config)); }

static u32 sockets_end(void) {
    sockets_take();
    LOG(put("sockets: the game ends them"));
    log_flush();
    web_close();
    sockets_change(!INF_SOCKETS, 0);
    return sockets_give(sdk_sockets_end());
}
EXPORT u32 inf_sockets_end(void) NAME("_ZN2nn6socket8FinalizeEv");
u32 inf_sockets_end(void) { return sockets_end(); }
EXPORT u32 inf_sockets_end_c(void) NAME("nnsocketFinalize");
u32 inf_sockets_end_c(void) { return sockets_end(); }

// ---- Account ----

typedef struct { char text[33]; } Nickname;

EXPORT u32 inf_nickname(Nickname *out, const void *user) NAME("_ZN2nn7account11GetNicknameEPNS0_8NicknameERKNS0_3UidE");
u32 inf_nickname(Nickname *out, const void *user) {
    (void)user;
    static const char wrong[] = "Wrong game version";
    static const char nobody[] = "Not signed in";
    _Static_assert(sizeof login.name <= sizeof *out, "the gamertag is too long");
    memset(out, 0, sizeof *out);
    if (have_login()) memcpy(out, login.name, sizeof login.name);
    else if (active) memcpy(out, nobody, sizeof nobody);
    else memcpy(out, wrong, sizeof wrong);
    return 0;
}

EXPORT u32 inf_available(_Bool *out, const void *user)
    NAME("_ZN2nn7account32IsNetworkServiceAccountAvailableEPbRKNS0_10UserHandleE");
u32 inf_available(_Bool *out, const void *user) {
    (void)user;
    *out = have_login();
    return 0;
}

EXPORT u32 inf_ensure(const void *user) NAME("_ZN2nn7account36EnsureNetworkServiceAccountAvailableERKNS0_10UserHandleE");
u32 inf_ensure(const void *user) {
    (void)user;
    _Bool in = have_login();
    LOG(put(in ? "account: ensure -> ok" : "account: ensure -> refused"));
    return in ? 0 : CANCELLED;
}

EXPORT u32 inf_account_id(u64 *out, const void *user)
    NAME("_ZN2nn7account26GetNetworkServiceAccountIdEPNS0_23NetworkServiceAccountIdERKNS0_10UserHandleE");
u32 inf_account_id(u64 *out, const void *user) {
    (void)user;
    _Bool in = have_login();
    *out = !in ? 0 : INF_ACCOUNT[0] ? named_number(INF_ACCOUNT, login.name) : account_number(login.uid);
    return in ? 0 : CANCELLED;
}

// What the console knows of the player's account beyond the games. Without one that is an error, and a game may then stop before it asks
// its server anything. Nobody's real data is in this: every player gets the same. The system's own functions read it.
typedef struct { char birthday[16], gender[16], country[4], region[4]; } AccountInfo;  // (the system's own is larger)
EXPORT u32 inf_account_info(AccountInfo *out, const void *user, void *work, u64 size)
    NAME("_ZN2nn7account29LoadCachedNintendoAccountInfoEPNS0_25CachedNintendoAccountInfoERKNS0_10UserHandleEPvm");
u32 inf_account_info(AccountInfo *out, const void *user, void *work, u64 size) {
    (void)user, (void)work, (void)size;
    static const AccountInfo same_for_all = {"1990-01-01", "unknown", "US", ""};
    const _Bool in = have_login();
    LOG(put(in ? "account: info asked" : "account: info asked -> refused"));
    memset(out, 0, sizeof *out);
    if (in) memcpy(out, &same_for_all, sizeof *out);
    return in ? 0 : CANCELLED;
}

// The request object stays as the SDK constructed it, empty. The SDK's destructor accepts that.
EXPORT u32 inf_token_start(void *request, const void *user)
    NAME("_ZN2nn7account44EnsureNetworkServiceAccountIdTokenCacheAsyncEPNS0_12AsyncContextERKNS0_10UserHandleE");
u32 inf_token_start(void *request, const void *user) {
    (void)request, (void)user;
    LOG(put("token: requested"));
    return pass_start() ? 0 : CANCELLED;
}

EXPORT u32 inf_request_event(void *request, void *event) NAME("_ZN2nn7account12AsyncContext14GetSystemEventEPNS_2os11SystemEventE");
u32 inf_request_event(void *request, void *event) {
    (void)request;
    // The game only looks at the outcome after this event. Waiting here and not signalling later: by then the event, which is
    // the game's own, could be gone.
    pass_wait();
    sdk_event_create(event, 0, 0);  // 0: stays signalled until cleared, as the SDK's own does
    sdk_event_signal(event);
    return 0;
}

EXPORT u32 inf_request_done(void *request, _Bool *out) NAME("_ZN2nn7account12AsyncContext7HasDoneEPb");
u32 inf_request_done(void *request, _Bool *out) {
    (void)request;
    *out = !pass_pending();
    return 0;
}

EXPORT u32 inf_request_result(void *request) NAME("_ZN2nn7account12AsyncContext9GetResultEv");
u32 inf_request_result(void *request) {
    (void)request;
    return pass_there() ? 0 : CANCELLED;
}

EXPORT u32 inf_request_cancel(void *request) NAME("_ZN2nn7account12AsyncContext6CancelEv");
u32 inf_request_cancel(void *request) {
    (void)request;
    return 0;
}

// The console would open its shop's page about a paid membership here. Infinity has none.
EXPORT u32 inf_membership(const void *user) NAME("_ZN2nn7account40ShowLicenseRequirementsForNetworkServiceERKNS0_10UserHandleE");
u32 inf_membership(const void *user) {
    (void)user;
    LOG(put("account: membership asked"));
    return active ? 0 : CANCELLED;
}

EXPORT u32 inf_token(u64 *size, char *buffer, u64 capacity, const void *user)
    NAME("_ZN2nn7account37LoadNetworkServiceAccountIdTokenCacheEPmPcmRKNS0_10UserHandleE");
u32 inf_token(u64 *size, char *buffer, u64 capacity, const void *user) {
    (void)user;
    pass_wait();
    _Bool in = pass_there();
    lock();
    u64 length = in ? pass_size : 0;
    if (length >= capacity) length = 0;  // no token: the game shows its own sign-in error
    if (capacity) {
        memcpy(buffer, pass_token, length);
        buffer[length] = 0;
    }
    unlock();
    *size = length;
    LOG(put("token: asked, room for "), put_number(capacity, 10), put(", gave "), put_number(length, 10));
    return in ? 0 : CANCELLED;
}

#if INF_FRIENDS
#include "friends.h"
#endif
#if INF_NEWS_COUNT
#include "news.h"
#endif

// ---- Names ----

#if INF_SIGN_IN != BY_SEAT
// Some games look up their servers as they start, long before anybody signs in, and send a packet there to learn what the
// player's router does. So the directory is asked at the first lookup, and the game waits as it would for a slow name server:
// for the first answer, or 20 s at most, all its threads together. A game with a seat server signs in first (get_server).
static _Bool server_begun;
static void server_wait(void) {
    if (server.ip || !have_login()) return;
    if (!__atomic_exchange_n(&server_begun, 1, __ATOMIC_ACQ_REL)) {
        __atomic_store_n(&server_wanted, 1, __ATOMIC_RELEASE);
        if (!thread_start()) __atomic_store_n(&server_asked, 1, __ATOMIC_RELEASE);
    }
    for (u32 i = 0; i < 2000 && !server.ip && !__atomic_load_n(&server_asked, __ATOMIC_ACQUIRE); i++) sdk_sleep(10 * MILLISECOND);
    __atomic_store_n(&server_asked, 1, __ATOMIC_RELEASE);  // whoever came later goes on too
}
#endif

// The address to look up in place of the name; NULL when the name is refused.
static const char *resolve(const char *name, char out[16]) {
    log_flush();
    const int rule = active ? name_rule(name) : NAME_REFUSED;
    LOG(put("name: "), put(name), put(rule == NAME_REFUSED ? " -> refused" : rule == NAME_NUMERIC ? " -> as is" : " -> server "),
        rule < NAME_SERVER ? (void)0 : put_number((u64)(rule - NAME_SERVER + 1), 10));
    log_flush();
    if (rule == NAME_REFUSED) return 0;
    if (rule == NAME_NUMERIC) return name;
#if INF_SIGN_IN == BY_SEAT
    if (!server.ip) return 0;
#else
    server_wait();  // (with [[route]] tables the game gets its answer all the same: that address is always good, and packets to it are lost until the server is known)
#endif
    u32 ip = name_address(server, rule);
    if (!ip) return 0;
    int n = 0;
    for (int shift = 24; shift >= 0; shift -= 8) {
        u32 part = ip >> shift & 255;
        if (part >= 100) out[n++] = (char)('0' + part / 100);
        if (part >= 10) out[n++] = (char)('0' + part / 10 % 10);
        out[n++] = (char)('0' + part % 10);
        out[n++] = shift ? '.' : 0;
    }
    return out;
}

// `typed`: the newer form, whose list has the system's own types in it. The game gives it back to the function that goes with it.
static int address_info(const char *node, const char *service, const void *hints, void **out, _Bool typed) {
    char text[16];
    if (node && !(node = resolve(node, text))) {
        *out = 0;
        return 4;  // EAI_FAIL
    }
    return typed ? sdk_address_info_typed(node, service, hints, out, 0, 0) : sdk_address_info(node, service, hints, out, 0, 0);
}

EXPORT int inf_address_info(const char *node, const char *service, const void *hints, void **out)
    NAME("_ZN2nn6socket11GetAddrInfoEPKcS2_PK8addrinfoPPS3_");
int inf_address_info(const char *node, const char *service, const void *hints, void **out) { return address_info(node, service, hints, out, 0); }

EXPORT int inf_address_info_c(const char *node, const char *service, const void *hints, void **out) NAME("nnsocketGetAddrInfo");
int inf_address_info_c(const char *node, const char *service, const void *hints, void **out) { return address_info(node, service, hints, out, 0); }

EXPORT int inf_address_info_typed(const char *node, const char *service, const void *hints, void **out)
    NAME("_ZN2nn6socket11GetAddrInfoEPKcS2_PKNS0_8AddrInfoEPPS3_");
int inf_address_info_typed(const char *node, const char *service, const void *hints, void **out) { return address_info(node, service, hints, out, 1); }

static void *host_by_name(const char *name, const void *options, u64 count) {
    char text[16];
    return name && (name = resolve(name, text)) ? sdk_host_by_name_with(name, options, count) : 0;
}

EXPORT void *inf_host_by_name_with(const char *name, const void *options, u64 count) NAME("nnsocketGetHostByNameWithOptions");
void *inf_host_by_name_with(const char *name, const void *options, u64 count) { return host_by_name(name, options, count); }

EXPORT void *inf_host_by_name(const char *name) NAME("_ZN2nn6socket13GetHostByNameEPKc");
void *inf_host_by_name(const char *name) { return host_by_name(name, 0, 0); }

// ---- Sockets ----

static _Bool is_udp(int fd) {
    int type = 0;
    u32 size = sizeof type;
    return !sdk_get_option(fd, 0xFFFF, 0x1008, &type, &size) && type == 2;  // SOL_SOCKET, SO_TYPE, SOCK_DGRAM
}

// Private, because an exported function that calls another exported one would need a lazy-binding table.
static int do_connect(int fd, const u8 *to, u32 size) {
    Endpoint asked = {0, 0}, real;
    u8 copy[16];
    _Bool known = read_address(to, size, &asked), udp = is_udp(fd);
    real = asked;
    const _Bool ours = active && known && (udp ? udp_out(server, &real) : tcp_out(server, &real));
    if (udp ? ours && !real.ip : !ours || !server.ip) {
        LOG(put("connect: "), put_address(asked), put(" -> refused"));
        log_flush();
        sdk_set_error(111);  // ECONNREFUSED
        return -1;
    }
    if (!known) return sdk_connect(fd, to, size);
    LOG(put(udp ? "connect (udp): " : "connect: "), put_address(asked), put(" -> "), put_address(real));
    log_flush();
    make_address(copy, real);
    return sdk_connect(fd, copy, sizeof copy);
}

EXPORT int inf_connect(int fd, const u8 *to, u32 size) NAME("_ZN2nn6socket7ConnectEiPK8sockaddrj");
int inf_connect(int fd, const u8 *to, u32 size) { return do_connect(fd, to, size); }

EXPORT int inf_connect_c(int fd, const u8 *to, u32 size) NAME("nnsocketConnect");
int inf_connect_c(int fd, const u8 *to, u32 size) { return do_connect(fd, to, size); }

// Each address once per direction and outcome: who the game plays with, and who can't be reached.
static void log_peer(_Bool out, Endpoint peer, i64 result) {
    static struct { Endpoint peer; u8 kind; } seen[48];
    static u32 count;
    u8 kind = (u8)(1 + out * 2 + (result < 0));
    for (u32 i = 0; i < count; i++) if (seen[i].kind == kind && seen[i].peer.ip == peer.ip && seen[i].peer.port == peer.port) return;
    if (!log_begin()) return;  // busy: the next packet tries again
    if (count < sizeof seen / sizeof *seen) {
        seen[count].peer = peer, seen[count].kind = kind, count++;
        put_number(++log_line, 10), put(out ? " udp: to " : " udp: from "), put_address(peer);
        if (result < 0) put(" failed");
        else put(", "), put_number((u64)result, 10), put(" bytes");
        put("\n");
    }
    __atomic_clear(&log_busy, __ATOMIC_RELEASE);
    log_flush();
}

#if INF_RELAY
// ---- Players that can't reach each other (relay.h) ----

static _Bool relay_lock;
static void relay_enter(void) { while (__atomic_test_and_set(&relay_lock, __ATOMIC_ACQUIRE)) sdk_sleep(10000); }
static void relay_leave(void) { __atomic_clear(&relay_lock, __ATOMIC_RELEASE); }
static Endpoint relay_server(void) { return (Endpoint){server.ip, (u16)(server.port + INF_RELAY_STEP)}; }
static _Bool is_relay(Endpoint e) { return e.ip == server.ip && e.port == server.port + INF_RELAY_STEP; }

// Room for a packet with its head. The game's own may be for exactly its largest packet, and the stack of its thread is not
// ours. A thread that waits for a packet keeps its room, so sending has rooms of its own.
typedef struct { u8 bytes[RELAY_HEAD + RELAY_LARGEST]; _Bool busy; } RelayRoom;
static RelayRoom relay_out_rooms[4], relay_in_rooms[4];
static RelayRoom *relay_room(RelayRoom rooms[4]) {
    for (u32 i = 0; i < 4; i++) if (!__atomic_test_and_set(&rooms[i].busy, __ATOMIC_ACQUIRE)) return &rooms[i];
    return 0;
}

static i64 relay_out(int fd, const void *data, u64 size, int flags) {
    u8 to[16];
    make_address(to, relay_server());
    return sdk_send_to(fd, data, size, flags, to, sizeof to);
}

// Sends the packet through the server if this player needs that. Returns whether it did; the game's own answer is in `sent`.
static _Bool relay_send(int fd, const void *data, u64 size, int flags, Endpoint to, i64 *sent) {
    if (size > RELAY_LARGEST || !server.ip) return 0;
    relay_enter();
    const int through = relay_through(fd, to, now_ms());
    relay_leave();
    if (!through) return 0;
    if (through == 2) LOG(put("relay: no answer from "), put_address(to), put(", through the server from now on"));
    RelayRoom *room = relay_room(relay_out_rooms);
    *sent = (i64)size;
    if (!room) return 1;  // lost on the way, as any packet may be
    relay_head(room->bytes, to);
    memcpy(room->bytes + RELAY_HEAD, data, size);
    const i64 result = relay_out(fd, room->bytes, size + RELAY_HEAD, flags);
    __atomic_clear(&room->busy, __ATOMIC_RELEASE);
    if (result < 0) *sent = result;
    return 1;
}

// Receives as the game would. A packet that came through the server looks as if it came from the player who sent it.
static i64 relay_receive(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size) {
    u8 keep[RELAY_HEAD];
    relay_enter();
    const _Bool silent = relay_silent(fd, now_ms());
    relay_leave();
    if (silent) relay_head(keep, (Endpoint){0, 0}), relay_out(fd, keep, sizeof keep, 0);  // (the game asks for packets all the time)
    if (!from || !from_size || flags & ~0x80) return sdk_receive_from(fd, data, size, flags, from, from_size);  // MSG_DONTWAIT changes nothing here
    // Without a room, or with more space than one has, the packet goes straight into the game's own.
    RelayRoom *room = size <= RELAY_LARGEST ? relay_room(relay_in_rooms) : 0;
    u8 *packet = room ? room->bytes : data;
    i64 got = sdk_receive_from(fd, packet, room ? size + RELAY_HEAD : size, flags, from, from_size);
    Endpoint sender, player;
    if (got > 0 && read_address(from, *from_size, &sender)) {
        const _Bool relayed = is_relay(sender) && relay_from(packet, got, &player);
        if (relayed) packet += RELAY_HEAD, got -= RELAY_HEAD, put_sender(from, player);
        Endpoint inside = sender;
        if (relayed || !udp_in(server, &inside, packet, 0)) {
            relay_enter();
            const _Bool changes = relay_heard(fd, relayed ? player : sender, relayed, now_ms());
            relay_leave();
            if (changes) LOG(put("relay: "), put_address(player), put(" sends through the server, so we do too"));
        }
    }
    if (got > (i64)size) got = (i64)size;
    if (got > 0 && packet != data) memmove(data, packet, (u64)got);
    if (room) __atomic_clear(&room->busy, __ATOMIC_RELEASE);
    return got;
}
#endif
static i64 do_send_to(int fd, const void *data, u64 size, int flags, const u8 *to, u32 to_size) {
    Endpoint real;
    if (!active || !read_address(to, to_size, &real)) return sdk_send_to(fd, data, size, flags, to, to_size);
    u8 copy[16];
    const _Bool ours = udp_out(server, &real);
    if (ours && !real.ip) return (i64)size;  // the server isn't known yet: lost on the way, as any packet may be
    if (ours) make_address(copy, real), to = copy, to_size = sizeof copy;
#if INF_RELAY
    i64 through;
    if (!ours && relay_send(fd, data, size, flags, real, &through)) return through;
    if (ours && is_relay(real)) relay_enter(), relay_talked(fd, now_ms()), relay_leave();
#endif
    i64 sent = sdk_send_to(fd, data, size, flags, to, to_size);
    if (sent < 0) {
        int error = sdk_get_error();  // logging sends a packet of its own, and the game must still see its own error
        log_peer(1, real, sent);
        sdk_set_error(error);
    } else log_peer(1, real, sent);
    return sent;
}

EXPORT i64 inf_send_to(int fd, const void *data, u64 size, int flags, const u8 *to, u32 to_size)
    NAME("_ZN2nn6socket6SendToEiPKvmiPK8sockaddrj");
i64 inf_send_to(int fd, const void *data, u64 size, int flags, const u8 *to, u32 to_size) { return do_send_to(fd, data, size, flags, to, to_size); }

// (the newer form: an address with the system's own types is the same bytes)
EXPORT i64 inf_send_to_typed(int fd, const void *data, u64 size, int flags, const u8 *to, u32 to_size)
    NAME("_ZN2nn6socket6SendToEiPKvmNS0_7MsgFlagEPKNS0_8SockAddrEj");
i64 inf_send_to_typed(int fd, const void *data, u64 size, int flags, const u8 *to, u32 to_size) { return do_send_to(fd, data, size, flags, to, to_size); }

static i64 do_receive_from(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size) {
#if INF_RELAY
    i64 got = active ? relay_receive(fd, data, size, flags, from, from_size) : sdk_receive_from(fd, data, size, flags, from, from_size);
#else
    i64 got = sdk_receive_from(fd, data, size, flags, from, from_size);
#endif
    Endpoint sender;
    if (!active || got <= 0 || !from || !from_size || !read_address(from, *from_size, &sender)) return got;
    log_peer(0, sender, got);
    if (udp_in(server, &sender, data, got)) put_sender(from, sender);
    return got;
}

EXPORT i64 inf_receive_from(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size)
    NAME("_ZN2nn6socket8RecvFromEiPvmiP8sockaddrPj");
i64 inf_receive_from(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size) { return do_receive_from(fd, data, size, flags, from, from_size); }

EXPORT i64 inf_receive_from_typed(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size)
    NAME("_ZN2nn6socket8RecvFromEiPvmNS0_7MsgFlagEPNS0_8SockAddrEPj");
i64 inf_receive_from_typed(int fd, void *data, u64 size, int flags, u8 *from, u32 *from_size) { return do_receive_from(fd, data, size, flags, from, from_size); }

// Messages in parts: mostly of connections, which have no address in them and pass as they are. The relay has no part in these.
EXPORT i64 inf_send_message(int fd, const Message *m, int flags) NAME("nnsocketSendMsg");
i64 inf_send_message(int fd, const Message *m, int flags) {
    Endpoint real;
    if (!active || !read_address(m->name, m->name_size, &real) || !udp_out(server, &real)) return sdk_send_message(fd, m, flags);
    i64 size = 0;
    for (int i = 0; i < m->count; i++) size += (i64)m->parts[i].size;
    if (!real.ip) return size;  // lost on the way, as in do_send_to
    u8 copy[16];
    Message to = *m;
    make_address(copy, real), to.name = copy, to.name_size = sizeof copy;
    return sdk_send_message(fd, &to, flags);
}

EXPORT i64 inf_receive_message(int fd, Message *m, int flags) NAME("nnsocketRecvMsg");
i64 inf_receive_message(int fd, Message *m, int flags) {
    const i64 got = sdk_receive_message(fd, m, flags);
    Endpoint sender;
    if (!active || got <= 0 || !read_address(m->name, m->name_size, &sender)) return got;
    const _Bool whole = m->count > 0 && m->parts[0].size >= (u64)got;
    if (udp_in(server, &sender, whole ? m->parts[0].base : 0, whole ? got : 0)) put_sender(m->name, sender);
    return got;
}

// ---- TLS: the server's own certificate authority and name, for the game's connections only ----

EXPORT u32 inf_tls_create(void *connection, void *context) NAME("nnsslConnectionCreate");
u32 inf_tls_create(void *connection, void *context) {
    // Imported for every connection: an ID can come back for a new context after the old one is destroyed, so "seen
    // before" proves nothing. A context takes 71 imports at most; a refusal is fine if this ID took one earlier.
    static u64 trusted[8];
    static u32 next;
    if (!active || !authority_size) return CANCELLED;
    log_settled = 1;  // the game has a TCP connection by now
    u64 context_id = *(const u64 *)context, id;
    _Bool seen = 0;
    for (int i = 0; i < 8; i++) seen |= context_id && trusted[i] == context_id;
    lock();
    u32 result = sdk_context_trust(context, &id, authority, authority_size, 1);  // 1: PEM
    unlock();
    LOG(put("tls: trust the server's authority -> 0x"), put_number(result, 16));
    log_flush();
    if (result && !seen) return result;
    if (!seen) trusted[next++ % 8] = context_id;
    sdk_connection_construct(connection);
    return sdk_connection_create(connection, context);
}

EXPORT u32 inf_tls_host(void *connection, const char *name, u32 size) NAME("nnsslConnectionSetHostName");
u32 inf_tls_host(void *connection, const char *name, u32 size) {
    (void)name, (void)size;
    char own[sizeof playing.host];  // the name that the certificate must have: the one in patch.toml, or that of the server itself
    lock();
    memcpy(own, playing.host, sizeof own);
    unlock();
    const char *right = INF_CERTIFICATE_NAME[0] ? INF_CERTIFICATE_NAME : own;
    u32 result = sdk_connection_host(connection, right, (u32)strlen(right));
    if (result) LOG(put("tls: name failed 0x"), put_number(result, 16));
    return result;
}

EXPORT u32 inf_tls_handshake(void *connection, u32 *size, u32 *count)
    NAME("nnsslConnectionDoHandshakeWithCertBuffer");
u32 inf_tls_handshake(void *connection, u32 *size, u32 *count) {
    u32 result = sdk_connection_handshake(connection, size, count);
    if (result != 0x1987B) {  // 2123-0204: not finished yet
        LOG(put("tls: handshake "), put(result ? "failed 0x" : "ok 0x"), put_number(result, 16));
        log_flush();
    }
    return result;
}

// A game with a TLS of its own asks the console for the authorities that it knows, by their numbers. Whichever it asks for, it gets the
// server's own and no other. As the system does it: one buffer with a row for each, one more row that ends them, then the certificates.
typedef struct { int id, status; u64 size; const u8 *data; } Certificate;
#define CERTIFICATE_ROWS (2 * sizeof(Certificate))
#define CERTIFICATE_ID 0x7E000000  // nobody else's

// 0: none is known. The game is told that it can't have any now, and asks again for its next connection.
static u32 own_authority(u8 *out, u32 room) {
#if INF_SIGN_IN == BY_SEAT
    // Only the seat server knows it, and the game may ask before it signs in. It waits, as it would for its token, but not while it starts.
    if (active && !authority_size && (pass_pending() || pass_start()) && game_has_sockets()) pass_wait();
#endif
    lock();
    const u32 size = active && authority_size ? last_certificate(authority, out, room) : 0;
    unlock();
    return size;
}

EXPORT u32 inf_authorities_size(u32 *out, const int *ids, u32 count)
    NAME("_ZN2nn3ssl14BuiltInManager28GetBuiltInCertificateBufSizeEPjPNS0_15CaCertificateIdEj");
u32 inf_authorities_size(u32 *out, const int *ids, u32 count) {
    (void)ids, (void)count;
    static u8 room[12 * 1024];  // (only its size counts, and two threads write the same)
    const u32 size = own_authority(room, sizeof room);
    *out = size ? (u32)CERTIFICATE_ROWS + ((size + 3) & ~3u) : 0;
    return size ? 0 : CANCELLED;
}

EXPORT u32 inf_authorities(Certificate **out, u8 *buffer, u32 room, const int *ids, u32 count)
    NAME("_ZN2nn3ssl14BuiltInManager22GetBuiltInCertificatesEPPNS0_26BuiltInCertificateInfoBaseEPhjPNS0_15CaCertificateIdEj");
u32 inf_authorities(Certificate **out, u8 *buffer, u32 room, const int *ids, u32 count) {
    (void)ids, (void)count;
    const u32 size = room > CERTIFICATE_ROWS ? own_authority(buffer + CERTIFICATE_ROWS, room - (u32)CERTIFICATE_ROWS) : 0;
    LOG(put("tls: the game asks for authorities, gets "), put_number(size, 10), put(" bytes"));
    if (!size) return CANCELLED;
    const Certificate rows[2] = {{CERTIFICATE_ID, 1, size, buffer + CERTIFICATE_ROWS}, {-1, -1, 0, 0}};  // 1: to be trusted
    memcpy(buffer, rows, sizeof rows);
    *out = (Certificate *)(void *)buffer;
    return 0;
}

__attribute__((used)) void _init(void) {
    const Build *build = known_game((const char *const[]){game_main, game_malloc, game_free, game_new, game_startup});
    active = build != 0;
    LOG(put("module: loaded, "), put(active ? "game version " : "but this build of the game is not known: staying offline"), put(active ? build->version : ""));
}
__attribute__((used)) void _fini(void) {}
