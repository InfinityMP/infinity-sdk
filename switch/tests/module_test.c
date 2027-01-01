// SPDX-License-Identifier: MIT
// Runs module.c with one game's settings on your computer, in a made-up console. `build.py test` builds and starts it: for this
// kit's own games, and for yours. What it can't know of a game whose rules are its own is in game_test.h, beside that game.h:
//     #define TEST_NAME "..."                  a name that leads to the server
//     #define TEST_PORT 443                    where the game connects to it
//     static void game_tests(void)             what the rules should do with names, connections and packets
//     static void game_token_test(const char *token)    with a token of its own: what the game gets
#define INF_MADE_UP_WEB
#include "module.c"
static char report[8192];
static u32 report_size;
static void say(const char *s) { while (*s && report_size < sizeof report - 1) report[report_size++] = *s++; }
static int failures;
#define CHECK(condition) do { if (!(condition)) { failures++; say("FAILED: " #condition "\n"); } } while (0)

static _Bool same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}
static int times(const char *text, const char *part) {
    int n = 0;
    for (; *text; text++) n += !!skip(text, part);
    return n;
}
static _Bool contains(const char *text, const char *part) { return times(text, part) > 0; }

// ---- The made-up SDK: it records what reaches it ----

static char asked_name[256], sent_log[128 * 1024];
static u32 sent_log_size, trust_calls, trust_result, construct_calls, handshake_result;
static int socket_type, last_error, connect_calls, event_state;
static Endpoint reached;
static u8 incoming[1600], outgoing[1600];
static i64 outgoing_size, incoming_size = sizeof incoming, clock_ms;
static int sent_calls;
static Endpoint incoming_from;
static _Bool network_up;  // until then, log packets get lost
static _Bool unreachable;  // the game's own packets can't be sent

#define KEY "d.0123abcd.00112233445566778899aabbccddeeff"
#define UID "0123456789abcdef0123456789abcdef"
#define LOGIN "v=1\nname=TestPlayer\nkey=" KEY "\nuid=" UID "\n#end\n"
static const char *login_file, *server_file;
u32 sdk_file_open(u64 *file, const char *path, int mode) {
    const _Bool of_server = same(path, INF_FILES "infinity/server.txt");
    if ((!of_server && !same(path, INF_FILES "infinity/login.txt")) || mode != 1 || !(of_server ? server_file : login_file)) return 0x202;  // 2002-0001: not there
    *file = of_server ? 8 : 7;
    return 0;
}
u32 sdk_file_read(u64 *got, u64 file, i64 from, void *to, u64 size) {
    const char *text = file == 7 ? login_file : file == 8 ? server_file : "";
    u64 n = 0;
    for (; !from && n < size && text[n]; n++) ((char *)to)[n] = text[n];
    *got = n;
    return 0;
}
static int files_closed;
void sdk_file_close(u64 file) { files_closed += file == 7; }

// The login thread runs whenever somebody sleeps, one step at a time.
static _Bool thread_runs, thread_steps;
static i64 slept;  // milliseconds
u32 sdk_thread_create(void *thread, void (*run)(void *), void *with, void *stack, u64 size, int priority) {
    (void)thread, (void)with;
    return run == login_thread && !((u64)stack & 0xFFF) && !(size & 0xFFF) && priority == 28 ? 0 : 1;
}
void sdk_thread_start(void *thread) { (void)thread, thread_runs = 1; }
void sdk_sleep(i64 nanoseconds) {
    if (thread_steps || !thread_runs) { slept += nanoseconds / MILLISECOND; return; }
    thread_steps = 1, login_step(), thread_steps = 0;
}

// The web servers, made up here. network_test.py runs the module against real ones.
static char web_request[4096], web_answer[300 * 1024];
static u32 web_asked, web_told, web_calls, web_opened, web_answered;
static _Bool web_down, web_gone, seat_lost, seat_full;
static int seat_busy, seats_taken, seats_kept, signed_in;
#define OFFICIAL_HOST "official.test.invalid:44300"
// Infinity's directory. The first server calls itself official wherever its owner can write, and the third is a player's own too.
#define LIST_HEAD "{\"game\":\"" INF_APP "\",\"items\":["
#define IMPOSTOR "{\"capacity\":9,\"endpoint\":\"https://impostor.test.invalid\",\"meta\":{\"endpoint\":\"https://impostor.test.invalid\",\"official\":true}," \
                 "\"name\":\"x\\\",\\\"official\\\":true,\\\"y\\\":\\\"\",\"players\":9}"
#define OFFICIAL "{\"capacity\":50,\"endpoint\":\"" INF_SERVER_ADDRESS "\",\"meta\":{\"rooms\":0},\"name\":\"Infinity Official\",\"official\":true,\"players\":2}"
#define COMMUNITY "{\"endpoint\":\"https://play.test.invalid:8460\",\"meta\":{},\"name\":\"Community\",\"official\":false,\"players\":0}"
#define LIST_TAIL "],\"kind\":\"server\"}"
#define OTHER_OFFICIAL "{\"endpoint\":\"https://second.test.invalid:44300\",\"official\":true,\"players\":2}"
static const char *listed = LIST_HEAD IMPOSTOR "," OFFICIAL "," COMMUNITY LIST_TAIL, *list_status = "200 OK";
#define UNKNOWN "{\"error\":{\"code\":\"UNKNOWN_GAME\",\"message\":\"Beholder doesn't list this game\"}}"
static const char *list_raw;  // all that the directory's host sends, in place of an answer made from the two above
static _Bool list_down, list_in_pieces, list_closes;  // `list_closes`: it says goodbye after that, and doesn't just break off
static u32 web_piece = 1000;  // the most that comes at once
static int list_asked;
static const char *pass_uid = UID, *game_server = "203.0.113.20:44300", *game_authority = "-----BEGIN CERTIFICATE-----\\nAAAA\\n-----END CERTIFICATE-----\\n";
static const char *seats_host = "\r\nHost: " OFFICIAL_HOST "\r\n", *pass_for = "\r\n\r\n{\"aud\":\"" INF_SERVER_ADDRESS "\"}";
static _Bool contains(const char *text, const char *part);
static const char *nat_says = "44329", *friends_say = "[\"Bia\",\"Cid_2\"]";
static int friends_asked;
static _Bool pass_old;
static void answer(const char *status, const char *body) {
    u32 n = 0;
    while (body[n]) n++;
    Text t = text_in(web_answer, sizeof web_answer);
    if (list_in_pieces && web_site == &directory) {
        add(&t, "HTTP/1.1 "), add(&t, status), add(&t, "\r\nTransfer-Encoding: chunked\r\n\r\n");
        for (u32 at = 0, size = 1; at < n; at += size, size = size * 3 % 1777 + 1) {
            if (size > n - at) size = n - at;
            add_number(&t, size, 16, 1), add(&t, "\r\n");
            for (u32 i = 0; i < size; i++) add_char(&t, body[at + i]);
            add(&t, "\r\n");
        }
        add(&t, "0\r\n\r\n");
        web_answered = t.size;
        return;
    }
    add(&t, "HTTP/1.1 "), add(&t, status), add(&t, "\r\nContent-Type: application/json\r\nContent-Length: "), add_number(&t, n, 10, 1);
    add(&t, "\r\n\r\n"), add(&t, body);
    web_answered = t.size;
}
static void answer_request(void) {
    static char body[2048], claims[512];
    const char *r = web_request;
    const _Bool at_seats = web_site == &home;
    Text t = text_in(body, sizeof body);
    if (web_site == &directory) {
        list_asked++;
        CHECK(skip(r, "GET /v2/" INF_APP "/listings HTTP/1.1\r\nHost: list.test.invalid\r\n") && !contains(r, "Authorization") && !contains(r, "TestPlayer") && !contains(r, KEY));
        if (!list_raw) { answer(list_status, listed); return; }
        Text raw = text_in(web_answer, sizeof web_answer);
        add(&raw, list_raw), web_answered = raw.size;
    } else if (!contains(r, at_seats ? seats_host : "\r\nHost: id.test.invalid\r\n")) answer("421 Misdirected Request", "{}");
    else if (!at_seats && skip(r, "POST /identity/v1/presence HTTP/1.1\r\n")) {
        if (!contains(r, "\r\n\r\n{\"name\":\"TestPlayer\",\"pin\":\"" KEY "\"}")) { answer("401 Unauthorized", "{\"error\":{\"code\":\"PIN_WRONG\"}}"); return; }
        signed_in++;
        answer("200 OK", "{\"name\":\"TestPlayer\",\"token\":\"SECRET-PRESENCE\",\"ttlMs\":90000}");
    } else if (!at_seats && skip(r, "POST /identity/v1/tokens HTTP/1.1\r\n") && contains(r, "Authorization: Bearer SECRET-PRESENCE\r\n") &&
               contains(r, pass_for)) {
        Text c = text_in(claims, sizeof claims);
        add(&c, "{\"v\":1,\"sub\":\"testplayer\",\"uid\":\""), add(&c, pass_uid), add(&c, "\",\"name\":\"TestPlayer\",\"iat\":1700000000,\"exp\":1700000600}");
        add(&t, "{\"token\":\"nplnid1."), add_base64(&t, (const u8 *)claims, c.size), add(&t, ".SECRET-SIGNATURE\",\"name\":\"TestPlayer\"}");
        answer("200 OK", body);
    } else if (!at_seats && skip(r, "GET /identity/v1/friends/names HTTP/1.1\r\n") && contains(r, "Authorization: Bearer nplnid1.") && contains(r, ".SECRET-SIGNATURE\r\n")) {
        friends_asked++;
        if (pass_old) { pass_old = 0, answer("401 Unauthorized", "{\"error\":{\"code\":\"TOKEN_INVALID\"}}"); return; }
        add(&t, "{\"name\":\"TestPlayer\",\"uid\":\"" UID "\",\"friends\":"), add(&t, friends_say), add(&t, "}"), answer("200 OK", body);
    } else if (!at_seats && skip(r, "DELETE /identity/v1/presence HTTP/1.1\r\n") && contains(r, "Bearer SECRET-PRESENCE\r\n")) {
        signed_in--;
        answer("204 No Content", "");
    } else if (at_seats && skip(r, "GET /seat/v1/status HTTP/1.1\r\n")) {
        add(&t, "{\"lobbies\":{\"players\":{\"online\":2}},\"lobbyCa\":\""), add(&t, game_authority), add(&t, "\",\"lobbyEndpoint\":\""), add(&t, game_server);
        add(&t, "\",\"natPort\":"), add(&t, nat_says), add(&t, ",\"seated\":2}"), answer("200 OK", body);
    } else if (at_seats && skip(r, "POST /seat/v1/sessions HTTP/1.1\r\n") && contains(r, "\r\n\r\n{\"identityToken\":\"nplnid1.") && contains(r, ".SECRET-SIGNATURE\"}")) {
        if (seat_busy) { seat_busy--, answer("409 Conflict", "{\"error\":{\"code\":\"NAME_TAKEN\"}}"); return; }
        seats_taken++, seat_lost = 0;
        add(&t, "{\"bootId\":\"b\",\"sessionId\":\"abc123\",\"name\":\"TestPlayer\",\"nextPollMs\":20000,\"sessionKey\":\"SECRET-SEAT\"");
        if (!seat_full) add(&t, ",\"ticket\":{\"expiresAt\":1,\"lobby\":\"x\",\"token\":\"SECRET-TICKET-"), add_number(&t, (u64)seats_taken, 10, 1), add(&t, "\"}");
        add(&t, "}"), answer("201 Created", body);
    } else if (at_seats && skip(r, "GET /seat/v1/sessions/abc123 HTTP/1.1\r\n") && contains(r, "Bearer SECRET-SEAT\r\n") && !seat_lost) {
        seats_kept++;
        add(&t, "{\"sessionId\":\"abc123\",\"nextPollMs\":20000,\"ticket\":{\"token\":\"SECRET-TICKET-"), add_number(&t, (u64)seats_taken, 10, 1), add(&t, "\"}}");
        answer("200 OK", body);
    } else answer("404 Not Found", "{\"error\":{\"code\":\"SESSION_NOT_FOUND\"}}");
}
#if INF_SIGN_IN != BY_SEAT
static u32 found_at;
static int finds;
static u32 official_at = INF_SERVER_IP;
static u32 web_find(const Site *site) {
    CHECK(site == &home);
    const u32 at = same(site->name, "play.test.invalid") ? found_at : same(site->name, "official.test.invalid") ? official_at : same(site->name, "second.test.invalid") ? 0xCB007160u : 0;
    if (at) home.known = at;
    return finds++, home.known;
}
#endif
static i64 web_slow;  // the milliseconds that pass before anything comes
static void web_close(void) { web_site = 0; }
static _Bool sockets_now;  // the system has some, the game's or ours
static _Bool game_comes;  // it wants to start or end its sockets just then
static _Bool web_open(const Site *site) {
    CHECK(sockets_now);
    if (game_comes) return game_comes = 0, sockets_wanted++, 0;
    if (web_down || (list_down && site == &directory)) return 0;
    return web_opened++, web_site = site, web_gone = 0, web_asked = web_answered = web_told = 0, 1;
}
static _Bool web_write(const char *text, u32 size) {
    if (web_told == web_answered) web_asked = web_answered = web_told = 0;
    for (u32 i = 0; i < size && web_asked < sizeof web_request - 1; i++) web_request[web_asked++] = text[i];
    web_request[web_asked] = 0;
    return 1;  // (a connection that is gone only shows it when its answer doesn't come)
}
static int web_read(char *to, u32 room) {
    clock_ms += web_slow;
    if (web_gone || web_down || web_late()) return -1;
    if (!web_answered) web_calls++, answer_request();
    u32 n = 0;
    for (; n < web_piece && n < room && web_told < web_answered; n++) to[n] = web_answer[web_told++];
    return n ? (int)n : list_closes && web_site == &directory ? 0 : -1;
}
static void copy_name(const char *name) {
    u32 i = 0;
    for (; name && name[i] && i < sizeof asked_name - 1; i++) asked_name[i] = name[i];
    asked_name[i] = 0;
}
int sdk_socket(int domain, int type, int protocol) {
    CHECK(sockets_now);
    return domain == 2 && type == 2 && protocol == 17 ? 99 : -1;
}
// The system ends a game that starts its sockets twice, ends them without any, or opens one while there are none.
static u32 memory_asked, memory_late;  // so many times it isn't back yet
static _Bool own_now;
static u32 sockets_result, game_starts, own_starts, own_mark, socket_ends, log_closed;
int sdk_close(int fd) { log_closed += fd == 99; return 0; }
static u32 sockets_begin(_Bool game, _Bool right) {
    CHECK(!sockets_now && right && (!game || (sockets_used && !memory_late)));
    if (sockets_result) return sockets_result;
    return sockets_now = 1, own_now = !game, game_starts += game, own_starts += !game, 0;
}
u32 sdk_sockets_start(void *room, u64 size, u64 heap, int most) {
    return room == &own_mark ? sockets_begin(1, size == 2 && heap == 3 && most == 4) : sockets_begin(0, !((u64)room & 4095) && size == 0x1D8000 && heap == 0x20000 && most == 3);
}
u32 kernel_memory(Memory *out, u64 *page, const void *at) {
    memory_asked++, *page = 0;
    *out = (Memory){.start = (u64)at & ~0xFFFFFull, .size = 0x100000, .type = 4, .permission = memory_late ? 0 : 3, .attributes = memory_late & 1};
    return memory_late && memory_late-- == 3;
}
u32 sdk_sockets_start_with(const void *config) { return sockets_begin(1, config == &own_mark); }
u32 sdk_sockets_end(void) {
    CHECK(sockets_now && sockets_used && log_socket < 0 && !log_busy);
    if (own_now) memory_late = 2;  // the system gives ours back a moment later
    return sockets_now = 0, socket_ends++, 7;
}
int sdk_connect(int fd, const void *to, u32 size) {
    (void)fd;
    connect_calls++;
    read_address(to, size, &reached);
    return 0;
}
i64 sdk_send_to(int fd, const void *data, u64 size, int flags, const void *to, u32 to_size) {
    (void)flags;
    if (fd == 99) {
        last_error = 1;
        for (u64 i = 0; network_up && i < size && sent_log_size < sizeof sent_log - 1; i++) sent_log[sent_log_size++] = ((const char *)data)[i];
    } else {
        if (!read_address(to, to_size, &reached)) reached = (Endpoint){0, 0};
        memcpy(outgoing, data, size < sizeof outgoing ? size : sizeof outgoing), outgoing_size = (i64)size, sent_calls++;
    }
    if (fd != 99 && unreachable) return last_error = 65, -1;
    return (i64)size;
}
i64 sdk_receive_from(int fd, void *data, u64 size, int flags, void *from, u32 *from_size) {
    (void)fd, (void)flags;
    if (incoming_size < 0) return last_error = 11, -1;  // nothing there
    if (size > (u64)incoming_size) size = (u64)incoming_size;
    memcpy(data, incoming, size);
    if (from) make_address(from, incoming_from), *from_size = 16;
    return (i64)size;
}
int sdk_get_option(int fd, int level, int name, void *value, u32 *size) {
    (void)fd, (void)size;
    if (level != 0xFFFF || name != 0x1008) return -1;
    *(int *)value = socket_type;
    return 0;
}
i64 sdk_tick(void) { return clock_ms * 19200; }
int sdk_get_error(void) { return last_error; }
void sdk_set_error(int error) { last_error = error; }
static _Bool typed_asked;
int sdk_address_info(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count) {
    (void)service, (void)hints;
    copy_name(node), *out = asked_name, typed_asked = 0;
    return options || count;
}
int sdk_address_info_typed(const char *node, const char *service, const void *hints, void **out, const void *options, u64 count) {
    const int result = sdk_address_info(node, service, hints, out, options, count);
    typed_asked = 1;
    return result;
}
static Message message_seen;
i64 sdk_send_message(int fd, const Message *m, int flags) {
    (void)fd, (void)flags;
    message_seen = *m;
    if (!read_address(m->name, m->name_size, &reached)) reached = (Endpoint){0, 0};
    i64 size = 0;
    for (int i = 0; i < m->count; i++) size += (i64)m->parts[i].size;
    return sent_calls++, size;
}
i64 sdk_receive_message(int fd, Message *m, int flags) {
    (void)fd, (void)flags;
    memcpy(m->parts[0].base, incoming, m->parts[0].size);
    if (m->name) make_address(m->name, incoming_from), m->name_size = 16;
    return (i64)m->parts[0].size;
}
void *sdk_host_by_name_with(const char *name, const void *options, u64 count) { (void)options, (void)count; copy_name(name); return asked_name; }
void sdk_connection_construct(void *connection) { (void)connection; construct_calls++; }
u32 sdk_connection_create(void *connection, void *context) { (void)connection, (void)context; return 0; }
u32 sdk_connection_host(void *connection, const char *name, u32 size) {
    (void)connection;
    copy_name(name);
    return asked_name[size] ? 1 : 0;
}
u32 sdk_connection_handshake(void *connection, u32 *size, u32 *count) {
    (void)connection;
    *size = 1200, *count = 2;
    return handshake_result;
}
u32 sdk_context_trust(void *context, u64 *id, const char *data, u32 size, int format) {
    (void)context, (void)id;
    trust_calls++;
    return format == 1 && data[0] == '-' && size == sizeof INF_AUTHORITY - 1 ? trust_result : 1;
}
void sdk_event_create(void *event, int clear_mode, _Bool between) { (void)event; event_state = !clear_mode && !between ? 1 : -1; }
void sdk_event_signal(void *event) { (void)event; if (event_state == 1) event_state = 2; }

const char game_main[1], game_malloc[1], game_free[1], game_new[1], game_startup[1];
static u8 image[INF_TEST_IMAGE];  // a made-up game, laid out like the real one

// A name that leads to the server, and where the game connects to it then. Port 0: it makes no connections.
static const char *lead_name;
static Endpoint lead;
// ---- Tests ----

static int try_connect(int type, u32 ip, u16 port) {
    u8 a[16];
    make_address(a, (Endpoint){ip, port});
    socket_type = type, reached = (Endpoint){0, 0};
    int first = inf_connect(5, a, sizeof a);
    Endpoint r = reached;
    CHECK(inf_connect_c(5, a, sizeof a) == first && r.ip == reached.ip && r.port == reached.port);
    return first;
}

#ifdef GAME_TEST
#include GAME_TEST
#endif

#if INF_OWN_RULES
static void find_lead(void) { lead_name = TEST_NAME, lead = (Endpoint){name_address((Endpoint){INF_SERVER_IP, INF_SERVER_PORT}, name_rule(TEST_NAME)), TEST_PORT}; }
#else
// A name that fits the pattern.
static const char *example_of(const char *pattern) {
    static char names[4][260];
    static u32 next;
    Text t = text_in(names[next++ % 4], sizeof *names);
    for (; *pattern; pattern++) add(&t, *pattern == '*' ? "x1" : (char[]){*pattern == '?' ? '0' : *pattern, 0});
    return t.at;
}
static void find_lead(void) {
    const RouteName *name = route_names;
    while (route_tcp[0].port && name->route != route_tcp[0].route) name++;
    lead_name = example_of(name->name), lead = (Endpoint){ROUTE_INSIDE + name->route, route_tcp[0].port};
}

static void patterns(void) {
    static const char *const fits[][2] = {{"a.b", "a.b"}, {"A.b", "a.b"}, {"x.b", "*.b"}, {"x.y.b", "*.b"}, {"a1.b", "a?.b"}, {"ab", "*"}, {"a.b.c.b.c", "a.*.b.c"}, {"xay", "*a*"}};
    static const char *const others[][2] = {{"a.bc", "a.b"}, {"a.b", "a.bc"}, {".b", "*.b"}, {"b", "*.b"}, {"a.b", "a?.b"}, {"", "*"}, {"x.b.evil", "*.b"}, {"", "?"}, {"a", "*a*"}};
    for (u32 i = 0; i < sizeof fits / sizeof *fits; i++) CHECK(route_fits(fits[i][0], fits[i][1]));
    for (u32 i = 0; i < sizeof others / sizeof *others; i++) CHECK(!route_fits(others[i][0], others[i][1]));
}

static void game_tests(void) {
    patterns();
    char number[24], name[300];
    void *out;
    for (u32 i = 0; i < sizeof route_names / sizeof *route_names; i++) {
        const char *one = example_of(route_names[i].name);
        Text t = text_in(number, sizeof number);
        add(&t, "198.51.100."), add_number(&t, route_names[i].route + 1u, 10, 1);
        CHECK(!inf_address_info(one, "443", 0, &out) && same(asked_name, number));
        copy_name("");
        CHECK(inf_host_by_name_with(one, 0, 0) && same(asked_name, number));
        copy_name("");
        CHECK(inf_host_by_name(one) && same(asked_name, number));
        t = text_in(name, sizeof name), add(&t, one), add(&t, ".example.com");
        CHECK(inf_address_info(name, 0, 0, &out) == 4);
    }
    for (const RoutePort *r = route_tcp; r->port; r++) {
        CHECK(!try_connect(1, ROUTE_INSIDE + r->route, r->port) && reached.ip == INF_SERVER_IP && reached.port == INF_SERVER_PORT + r->step);
        CHECK(try_connect(1, INF_SERVER_IP, r->port) == -1);  // it only knows the address that we gave it
    }
    u8 a[16], data[16];
    Endpoint seen;
    for (const RoutePort *r = route_udp; r->port; r++) {
        make_address(a, (Endpoint){ROUTE_INSIDE + r->route, r->port});
        CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && reached.ip == INF_SERVER_IP && reached.port == INF_SERVER_PORT + r->step);
        // An answer from there must look as if it came from where the game sent the question.
        for (u32 j = 0; j < 16; j++) incoming[j] = (u8)j;
        incoming_from = (Endpoint){INF_SERVER_IP, (u16)(INF_SERVER_PORT + r->step)};
        u32 size = 16;
        CHECK(inf_receive_from(5, data, 16, 0, a, &size) == 16 && read_address(a, size, &seen) && data[0] == 0 && data[15] == 15);
        CHECK(seen.ip == ROUTE_INSIDE + r->route && seen.port == r->port);
    }
}
#endif

// What no game may do, whatever its rules.
static void names(void) {
    static const char *const refused[] = {"", "nintendo.net", "n.app.nintendo.net", "api-lp1.znc.srv.nintendo.net", "dauth-lp1.ndas.srv.nintendo.net", "example.com", "x"};
    void *out;
    CHECK(!inf_address_info(lead_name, 0, 0, &out));
    CHECK(!inf_address_info("10.0.0.7", 0, 0, &out) && same(asked_name, "10.0.0.7"));
    copy_name("untouched");
    for (u32 i = 0; i < sizeof refused / sizeof *refused; i++) {
        out = &out;
        CHECK(inf_address_info(refused[i], 0, 0, &out) == 4 && !out);
        CHECK(!inf_host_by_name_with(refused[i], 0, 0) && !inf_host_by_name(refused[i]));
    }
    for (u32 i = 0; i < sizeof refused / sizeof *refused; i++) {
        CHECK((out = &out, inf_address_info_c(refused[i], 0, 0, &out)) == 4 && !out && (out = &out, inf_address_info_typed(refused[i], 0, 0, &out)) == 4 && !out);
    }
    CHECK(same(asked_name, "untouched"));  // no refused name reached the system
    CHECK(!inf_address_info_c("10.0.0.8", 0, 0, &out) && same(asked_name, "10.0.0.8") && !typed_asked);
    CHECK(!inf_address_info_typed("10.0.0.9", 0, 0, &out) && same(asked_name, "10.0.0.9") && typed_asked);
    CHECK(!inf_address_info(0, "80", 0, &out) && !inf_host_by_name_with(0, 0, 0) && !inf_host_by_name(0));
    CHECK(!inf_membership(0));
}
static void sockets(void) {
    if (lead.port) CHECK(!try_connect(1, lead.ip, lead.port) && reached.ip == INF_SERVER_IP);
    const int before = connect_calls;
    last_error = 0;
    CHECK(try_connect(1, 0x08080808, 443) == -1 && last_error == 111);
    CHECK(try_connect(1, lead.ip, 80) == -1 || lead.port == 80 || reached.ip == INF_SERVER_IP);
    CHECK(inf_connect(5, 0, 0) == -1 && connect_calls <= before + 2);
    CHECK(!try_connect(2, 0x08080808, 9000) && reached.ip == 0x08080808 && reached.port == 9000);  // another player
    // Players' packets are left alone, also those of one at the server's own address.
    static const Endpoint players[] = {{0x0A000007, 10025}, {INF_SERVER_IP, 50000}, {0x0A000007, INF_SERVER_PORT}, {0x0A000007, INF_SERVER_PORT + 1}, {0x0A000007, INF_SERVER_PORT + 2}};
    u8 a[16], data[16];
    for (u32 i = 0; i < sizeof players / sizeof *players; i++) {
        make_address(a, players[i]);
        CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && reached.ip == players[i].ip && reached.port == players[i].port);
        for (u32 j = 0; j < 16; j++) incoming[j] = (u8)j;
        incoming_from = players[i];
        u32 size = 16;
        Endpoint seen;
        CHECK(inf_receive_from(5, data, 16, 0, a, &size) == 16 && read_address(a, size, &seen) && seen.ip == players[i].ip && seen.port == players[i].port && data[12] == 12);
    }
    CHECK(inf_send_to(5, "hello", 5, 0, 0, 0) == 5 && inf_receive_from(5, data, 16, 0, 0, 0) == 16);
    // The newer forms do the same.
    make_address(a, players[0]), incoming_from = players[0];
    u32 size = 16;
    CHECK(inf_send_to_typed(5, "hello", 5, 0, a, 16) == 5 && reached.ip == players[0].ip && inf_receive_from_typed(5, data, 16, 0, a, &size) == 16 && size == 16);
    // A connection's data in parts, without an address, and a player's packet.
    Part parts[2] = {{data, 7}, {data + 7, 5}};
    Message m = {.parts = parts, .count = 2};
    reached = (Endpoint){1, 1};
    CHECK(inf_send_message(5, &m, 0) == 12 && !reached.ip && message_seen.parts == parts && inf_receive_message(5, &m, 0) == 7 && !m.name);
    m.name = a, m.name_size = 16;
    CHECK(inf_send_message(5, &m, 0) == 12 && reached.ip == players[0].ip && message_seen.name == a);
    CHECK(inf_receive_message(5, &m, 0) == 7 && a[7] == 7);
}

// The server's authority, for a game with a TLS of its own.
static void authorities(void) {
    static _Alignas(8) u8 room[13000];
    static const u8 der[] = {1, 2, 3, 0xFB, 0xFF};
    static const int all = -1;
    u8 out[8];
    Certificate *c = 0;
    u32 size = 1;
    CHECK(last_certificate("x\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nAQ\nID+/8=\n-----END CERTIFICATE-----\n", out, 8) == 5);
    for (u32 i = 0; i < 5; i++) CHECK(out[i] == der[i]);
    static const char *const none[] = {"", "x", "-----BEGIN CERTIFICATE-----\nAAAA", "-----BEGIN CERTIFICATE-----\nA*AA\n-----END CERTIFICATE-----\n", "-----BEGIN CERTIFICATE-----\nAAAAAAAAAAAA\n-----END CERTIFICATE-----\n"};
    for (u32 i = 0; i < sizeof none / sizeof *none; i++) CHECK(!last_certificate(none[i], out, 8));
    if (!authority_size) return;
    CHECK(!inf_authorities_size(&size, &all, 1) && size == 0x34);
    CHECK(inf_authorities(&c, room, size - 4, &all, 1) == CANCELLED && !c);
    CHECK(!inf_authorities(&c, room, size, &all, 1) && (u8 *)c == room && c[0].id > 0 && c[0].status == 1 && c[0].size == 3 && c[0].data == room + 0x30 && !c[0].data[0]);
    CHECK(c[1].id == -1 && !c[1].size && !c[1].data);
#if INF_SIGN_IN == BY_SEAT
    // Asked before anybody signed in: that is done first. When it fails there is no certificate, and the next question tries again.
    for (int i = 0; i < 2; i++) {
        seat_path[0] = 0, authority_size = 0, pass_state = PASS_NONE, web_down = !i;
        CHECK(inf_authorities_size(&size, &all, 1) == (i ? 0 : CANCELLED) && size == (i ? 0x34 : 0));
    }
#endif
}

#if INF_FRIENDS
static void friends_test(void) {
    static u8 profiles[3 * 0x100], records[2 * 0x200];
    FriendsRequest r;
    u64 numbers[4] = {0}, size = 5;
    int count = 9;
    _Bool done = 1;
    inf_friends_request(&r);
    CHECK(inf_friends_result(&r) && inf_friends_list(&count, numbers, 0, 4, 0) == UNAVAILABLE && !count && !friends_asked);
    // The first question waits for Identity, without holding the game up.
    CHECK(!inf_friends_ensure(&r) && !inf_friends_done(&r, &done) && !done && inf_friends_result(&r) == UNAVAILABLE);
    for (int i = 0; i < 3 && !done; i++) sdk_sleep(0), inf_friends_done(&r, &done);
    CHECK(done && !inf_friends_result(&r) && friends_asked == 1);
    CHECK(!inf_friends_list(&count, numbers, 0, 4, 0) && count == 2 && numbers[0] == named_number(INF_ACCOUNT, "bia") && numbers[1] == named_number(INF_ACCOUNT, "Cid_2"));
    CHECK(!inf_friends_list(&count, numbers + 2, 1, 1, 0) && count == 1 && numbers[2] == numbers[1] && !inf_friends_list(&count, numbers, 2, 4, 0) && !count);
    numbers[2] = 77;
    CHECK(!inf_friends_profiles(&r, profiles, numbers, 3) && !inf_friends_done(&r, &done) && done && !inf_friends_result(&r));
    CHECK(profiles[0xD0] && same((char *)profiles + 8, "Bia") && profiles[0x1D0] && same((char *)profiles + 0x108, "Cid_2") && !profiles[0x2D0] && !profiles[0x208]);
    CHECK(!inf_friends_update(records, numbers + 1, 2) && *(u64 *)records == numbers[1] && *(u64 *)(records + 0x10) == numbers[1] && same((char *)records + 0x18, "Cid_2") && records[0x128] && !records[0x328]);
    CHECK(!inf_friends_picture(records, &size, 0, 0) && !size && inf_met_key(records, 1) && inf_met(0, 0, 0));
    // Asked again within a minute: what is known. After that Identity is asked again, and the game goes on with what is known.
    CHECK(!inf_friends_ensure(&r) && !inf_friends_done(&r, &done) && done);
    sdk_sleep(0);
    CHECK(friends_asked == 1);
    for (int i = 0; i < 600; i++) sdk_sleep(0);
    friends_say = "[]", pass_old = 1;
    CHECK(!inf_friends_ensure(&r) && !inf_friends_done(&r, &done) && done && !inf_friends_list(&count, numbers, 0, 4, 0) && count == 2);
    sdk_sleep(0);
    CHECK(friends_asked == 3 && !signed_in && !inf_friends_list(&count, numbers, 0, 4, 0) && !count);  // the pass had run out: a new one
    // An answer that is damaged, or none, changes nothing.
    static const char *const damaged[] = {"[\"Bia\"", "null", "[\"B\\u0069a\"]"};
    for (u32 d = 0; d < 4; d++) {
        friends_say = "[\"Bia\"]";
        CHECK(take_friends("{\"friends\":[\"Bia\"]}"));
        web_down = d == 3;
        if (d < 3) friends_say = damaged[d];
        for (int i = 0; i < 600; i++) sdk_sleep(0);
        CHECK(!inf_friends_ensure(&r));
        for (int i = 0; i < 2; i++) sdk_sleep(0);
        CHECK(!inf_friends_result(&r) && !inf_friends_list(&count, numbers, 0, 4, 0) && count == 1);
    }
    web_down = 0;
    CHECK(!take_friends("{\"friends\":[\"Bia\"") && take_friends("{\"friends\":[\"Bia\",\"ANameOfMoreThanThirtyTwoCharacters\",\"\"],\"friendAccounts\":[{\"name\":\"X\"}]}") && friend_count == 1);
}
#endif

#if INF_NEWS_COUNT
static void news_test(void) {
    static char folders[4][32];
    static const u8 digest[16] = {0x6e, 0x92, 0xa7, 0x74, 0xb9, 0xe9, 0xb3, 0xa8, 0xa0, 0xd0, 0x5e, 0xa5, 0x3f, 0xae, 0x54, 0xce};
    NewsProgress p;
    NewsEntry e[2];
    u64 folder, file, got;
    int count;
    char text[16] = "", path[64];
    Text t = text_in(path, sizeof path);
    add(&t, news_folders[0]), add(&t, "/none.txt");
    inf_news_start(), inf_news_folder(&folder), inf_news_file(&file), inf_news_progress(&p);
    CHECK(!inf_news_progress_status(&p) && inf_news_folder_open(&folder, news_folders[0]) == 0xA07A && inf_news_list(&count, folders, 4) && !count);
    CHECK(!inf_news_get(&p, news_folders[0]) && inf_news_progress_status(&p) == 9 && !inf_news_progress_result(&p) && inf_news_progress_size(&p) == 8);
    CHECK(!inf_news_get(&p, "elsewhere") && inf_news_progress_status(&p) == 9 && inf_news_progress_result(&p) == NEWS_NONE);
    CHECK(!inf_news_mount() && !inf_news_list(&count, folders, 4) && count == INF_NEWS_COUNT && same(folders[0], news_folders[0]));
    CHECK(!inf_news_list(&count, folders, 1) && count == 1);
    CHECK(inf_news_folder_open(&folder, "elsewhere") == NEWS_NONE && inf_news_folder_read(&folder, &count, e, 2) == NEWS_NONE);
    CHECK(!inf_news_folder_open(&folder, news_folders[0]) && !inf_news_folder_read(&folder, &count, e, 0) && !count && !inf_news_folder_read(&folder, &count, e, 2) && count == 1);
    CHECK(same(e[0].name, "none.txt") && e[0].size == 8 && !inf_news_folder_read(&folder, &count, e, 2) && !count);
    for (u32 i = 0; i < 16; i++) CHECK(e[0].digest[i] == digest[i]);
    CHECK(inf_news_file_open(&file, news_folders[0]) && inf_news_file_open(&file, "elsewhere/none.txt") && inf_news_file_read(&file, &got, 0, text, 16) && !inf_news_file_size(&file));
    CHECK(!inf_news_file_open(&file, path) && inf_news_file_size(&file) == 8 && !inf_news_file_read(&file, &got, 0, text, 15) && got == 8 && same(text, "no news\n"));
    CHECK(!inf_news_file_read(&file, &got, 6, text, 1) && got == 1 && text[0] == 's' && !inf_news_file_read(&file, &got, 8, text, 1) && !got);
    inf_news_file_close(&file), inf_news_folder_close(&folder), inf_news_unmount();
    CHECK(inf_news_file_open(&file, path) && !file && !folder);
    inf_news_folder_end(&folder), inf_news_file_end(&file), inf_news_progress_update(&p), inf_news_progress_end(&p);
}
#endif

static void game(void) {
    for (u32 b = 0; b < sizeof builds / sizeof *builds; b++) {
        const Build *build = &builds[b];
        const char *at[5];
        u8 *id = image + build->id_at;
        for (u32 i = 0; i < 5; i++) at[i] = build->places[i] ? (const char *)image + build->places[i] : "elsewhere";
        CHECK(!known_game(at));  // the right layout, another build
        memcpy(id, build->id, build->id_size);
        CHECK(known_game(at) == build);
        // A game laid out differently is refused before anything is read: these addresses can't be read at all.
        CHECK(!known_game((const char *const[5]){0}) && !known_game((const char *const[]){(const char *)16, (const char *)32, (const char *)48, (const char *)64, (const char *)80}));
        for (u32 i = 0; i < 5; i++) {
            if (!build->places[i]) continue;
            at[i] += 4;
            CHECK(!known_game(at));
            at[i] -= 4;
        }
        for (u32 i = 0; i < build->id_size; i++) {
            id[i] ^= 1;
            CHECK(!known_game(at));
            id[i] ^= 1;
        }
        memset(id, 0, build->id_size);
    }
}
// In any other build: nothing of ours is given away and nothing connects.
static void another_build(void) {
    Nickname name;
    _Bool yes = 1;
    u64 id = 5, size = 5, context = 42;
    char buffer[sizeof pass_token] = {1};
    void *out;
    u8 a[16], data[16];
    u32 from_size = 16;
    Endpoint seen;
    CHECK(!active && !inf_nickname(&name, 0) && same(name.text, "Wrong game version"));
    CHECK(!inf_available(&yes, 0) && !yes && inf_ensure(0) == CANCELLED && inf_account_id(&id, 0) == CANCELLED && !id);
    CHECK(inf_token_start(0, 0) == CANCELLED && inf_request_result(0) == CANCELLED && !inf_request_done(0, &yes) && yes);
    CHECK(inf_token(&size, buffer, sizeof buffer, 0) == CANCELLED && !size && !buffer[0]);
    CHECK(inf_address_info(lead_name, 0, 0, &out) == 4 && !inf_host_by_name_with("203.0.113.20", 0, 0));
    make_address(a, (Endpoint){lead.ip, lead.port});
    socket_type = 1;
    CHECK(inf_connect(5, a, 16) == -1 && inf_connect_c(5, a, 16) == -1 && !connect_calls);
    make_address(a, (Endpoint){INF_SERVER_IP, 10025});  // its own UDP, such as play on a local network, is left alone
    CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && reached.port == 10025);
    incoming_from = (Endpoint){INF_SERVER_IP, 44302};
    CHECK(inf_receive_from(5, data, 16, 0, a, &from_size) == 16 && read_address(a, 16, &seen) && seen.port == 44302);
    CHECK(inf_tls_create(a, &context) == CANCELLED && !trust_calls && !construct_calls);
    Certificate *c = 0;
    CHECK(inf_authorities_size(&from_size, 0, 0) == CANCELLED && !from_size && inf_authorities(&c, data, 16, 0, 0) == CANCELLED && !c);
#if INF_FRIENDS
    FriendsRequest r;
    CHECK(inf_friends_ensure(&r) == UNAVAILABLE && inf_friends_result(&r) == UNAVAILABLE);
#endif
#if INF_NEWS_COUNT
    CHECK(inf_news_mount() == NEWS_NONE);
#endif
}

static void login_files(void) {
    static const char *const damaged[] = {
        "", "v=1\n", "v=2\nname=TestPlayer\nkey=" KEY "\nuid=" UID "\n#end\n", "v=1\nname=TestPlayer\nkey=" KEY "\nuid=" UID "\n",
        "v=1\nname=TestPlayer\nkey=" KEY "\nuid=" UID "\n#end", LOGIN "x", "v=1\nname=\nkey=" KEY "\nuid=" UID "\n#end\n",
        "v=1\nname=Test\"Player\nkey=" KEY "\nuid=" UID "\n#end\n", "v=1\nname=TestPlayer\nkey=123456\nuid=" UID "\n#end\n",
        "v=1\nname=TestPlayer\nkey=" KEY "0\nuid=" UID "\n#end\n", "v=1\nname=TestPlayer\nkey=" KEY "\nuid=0123\n#end\n",
        "v=1\nname=TestPlayer\nkey=" KEY "\nuid=0123456789ABCDEF0123456789abcdef\n#end\n",
        "v=1\nname=ANameOfMoreThanThirtyTwoCharacters\nkey=" KEY "\nuid=" UID "\n#end\n"};
    Login l;
    for (u32 i = 0; i < sizeof damaged / sizeof *damaged; i++) CHECK(!read_login(damaged[i], &l));
    CHECK(read_login(LOGIN, &l) && same(l.name, "TestPlayer") && same(l.key, KEY) && same(l.uid, UID));
    CHECK(account_number(UID) == 0x08123456789abcd8ull);  // the PC mod's own test has the same pair

    CHECK(named_number("seattest-user/", "TestPlayer") == 0x25634efa12b95fa6ull && named_number("seattest-user/", "testplayer") == 0x25634efa12b95fa6ull);
    CHECK(named_number("a-longer-name-of-a-mod-than-anybody-has/", "ANameOfThirtyTwoCharacters-12345") == 0x7dd43e09625d5771ull);

    char v[16];
    CHECK(json_value("{\"a\":\"token\",\"token\": \"x-1\",\"n\" : 42}", "token", v, sizeof v) && same(v, "x-1"));
    CHECK(json_value("{\"a\":1,\"n\" : 42}", "n", v, sizeof v) && same(v, "42") && number_of(v) == 42);
    CHECK(!json_value("{\"a\":\"b\"}", "b", v, sizeof v) && !json_value("{\"a\":\"b", "a", v, sizeof v) && !json_value("{\"a\":null}", "a", v, sizeof v));
    CHECK(!json_value("{\"a\":\"0123456789abcdef\"}", "a", v, sizeof v) && !json_value("{\"a\":\"x\\u0041\"}", "a", v, sizeof v));
    CHECK(!read_pass("x", v, sizeof v) && !read_pass("nplnid1.e30", v, sizeof v) && !read_pass("nplnid1.e+0.x", v, sizeof v));
    CHECK(read_pass("nplnid1.e30.x", v, sizeof v) && same(v, "{}"));
}

static void choices(void) {
    static const char *const damaged[] = {
        "", "v=1\n", "v=1\n#end\n", "v=2\naddress=https://a.example\n#end\n", "v=1\naddress=https://a.example\nname=x\n", "v=1\naddress=https://a.example\n#end",
        "v=1\naddress=https://a.example\n#end\nx", "v=1\naddress=\n#end\n", "v=1\naddress=ftp://a.example\n#end\n", "v=1\naddress=a.example\n#end\n",
        "v=1\naddress=https://\n#end\n", "v=1\naddress=https://:443\n#end\n", "v=1\naddress=https://a.example/x\n#end\n", "v=1\naddress=https://a\"b.example\n#end\n",
        "v=1\naddress=https://a.example:\n#end\n", "v=1\naddress=https://a.example:0\n#end\n", "v=1\naddress=https://a.example:65533\n#end\n",
        "v=1\naddress=https://a.example:443x\n#end\n", "v=1\naddress=https://a.example:4294967739\n#end\n", "v=1\naddress=https://u@a.example\n#end\n"};
    Choice c;
    char text[700];
    for (u32 i = 0; i < sizeof damaged / sizeof *damaged; i++) CHECK(!read_choice(damaged[i], &c));
    CHECK(read_choice("v=1\naddress=https://Play.example:8460\nname=address=x\n#end\n", &c) && same(c.address, "https://Play.example:8460") && same(c.host, "Play.example") && c.port == 8460 && !c.ip);
    CHECK(read_choice("v=1\nlater=1\n\nname=\naddress=https://a.example\naddress=https://b.example\n#end\n", &c) && same(c.host, "a.example") && c.port == 443);
    CHECK(read_choice("v=1\naddress=http://203.0.113.9\n#end\n", &c) && c.ip == 0xCB007109u && c.port == 80 && same(c.host, "203.0.113.9"));
    CHECK(read_choice("v=1\naddress=https://1.2.3\n#end\n", &c) && !c.ip && read_choice("v=1\naddress=https://1.2.3.4.example\n#end\n", &c) && !c.ip);
    for (u32 size = 246; size <= 248; size++) {  // 255 letters are the most
        Text t = text_in(text, sizeof text);
        add(&t, "v=1\naddress=https://");
        for (u32 i = 0; i < size; i++) add_char(&t, 'a');
        add(&t, "\n#end\n");
        CHECK(read_choice(text, &c) == (size <= 247));
    }
}

static int pick_beside(const char *json, const char *left, const char *current, Choice *c) {
    static Listing l;
    list_begin(&l, left, current);
    while (*json) list_char(&l, *json++);
    return list_says(&l, c);
}
static int pick_server(const char *json, const char *left, Choice *c) { return pick_beside(json, left, "", c); }

// The directory's list, as it is, damaged, and as somebody would write it who wants the players of others.
static void lists(void) {
    static char big[70 * 1024];
    Choice c;
    const char *const whole = LIST_HEAD IMPOSTOR "," OFFICIAL "," COMMUNITY LIST_TAIL;
    CHECK(pick_server(whole, "", &c) == LISTED && same(c.address, INF_SERVER_ADDRESS) && same(c.host, "official.test.invalid") && c.port == INF_SERVER_PORT && !c.ip);
    CHECK(pick_server(whole, "https://play.test.invalid:8460", &c) == LISTED && same(c.host, "play.test.invalid") && c.port == 8460);
    CHECK(pick_server(whole, "https://impostor.test.invalid", &c) == LISTED && same(c.host, "impostor.test.invalid"));  // a player may pick anybody's
    static const char *const others[] = {"https://play.test.invalid", "https://play.test.invalid:84600", "https://PLAY.test.invalid:8460", "http://play.test.invalid:8460", "x", "https://"};
    for (u32 i = 0; i < sizeof others / sizeof *others; i++) CHECK(pick_server(whole, others[i], &c) == LISTED && same(c.address, INF_SERVER_ADDRESS));
    CHECK(pick_server(LIST_HEAD IMPOSTOR "," COMMUNITY LIST_TAIL, "", &c) == LISTED_NONE && pick_server(LIST_HEAD IMPOSTOR LIST_TAIL, "https://play.test.invalid:8460", &c) == LISTED_NONE);
    CHECK(pick_server(LIST_HEAD LIST_TAIL, "", &c) == LISTED_NONE && pick_server(LIST_HEAD LIST_TAIL, "https://play.test.invalid:8460", &c) == LISTED_NONE);
    // Broken off anywhere, only what is there counts, and never that something isn't.
    u32 size = 0;
    while (whole[size]) size++;
    for (u32 cut = 0; cut < size; cut++) {
        memcpy(big, whole, cut), big[cut] = 0;
        const int plain = pick_server(big, "", &c);
        CHECK(plain == (cut < sizeof LIST_HEAD IMPOSTOR "," OFFICIAL - 1 ? LISTED_UNSURE : LISTED) && (plain != LISTED || same(c.address, INF_SERVER_ADDRESS)));
        const int picked = pick_server(big, "https://play.test.invalid:8460", &c);
        CHECK(picked == (cut < sizeof LIST_HEAD IMPOSTOR "," OFFICIAL "," COMMUNITY - 1 ? LISTED_UNSURE : LISTED) && (picked != LISTED || same(c.host, "play.test.invalid")));
        CHECK(pick_server(big, "https://gone.test.invalid", &c) == (cut < size - sizeof LIST_TAIL + 2 ? LISTED_UNSURE : LISTED));
    }
    CHECK(pick_beside(LIST_HEAD OTHER_OFFICIAL ",", "", INF_SERVER_ADDRESS, &c) == LISTED_UNSURE && pick_beside(LIST_HEAD OFFICIAL ",", "", INF_SERVER_ADDRESS, &c) == LISTED);
    // The game stays where it is while that one is official, whoever has more players now. It isn't kept on anybody else's.
    CHECK(pick_beside(LIST_HEAD OTHER_OFFICIAL "," OFFICIAL LIST_TAIL, "", INF_SERVER_ADDRESS, &c) == LISTED && same(c.address, INF_SERVER_ADDRESS));
    CHECK(pick_beside(LIST_HEAD OTHER_OFFICIAL "," OFFICIAL LIST_TAIL, "", "", &c) == LISTED && same(c.host, "second.test.invalid"));
    CHECK(pick_beside(whole, "", "https://play.test.invalid:8460", &c) == LISTED && same(c.address, INF_SERVER_ADDRESS));
    CHECK(pick_beside(whole, "https://play.test.invalid:8460", INF_SERVER_ADDRESS, &c) == LISTED && same(c.host, "play.test.invalid"));
    static const char *const no_lists[] = {"", "{}", "[]", "null", "{\"items\":{}}", "{\"items\":\"x\"}", "{\"x\":[" OFFICIAL "]}", "{\"x\":{\"items\":[" OFFICIAL "]}}", "<html>", "{\"itemsx\":[" OFFICIAL "]}", "{\"x\":\"items\\\":[\"}", "]}]}"};
    for (u32 i = 0; i < sizeof no_lists / sizeof *no_lists; i++) CHECK(pick_server(no_lists[i], "", &c) == LISTED_UNSURE);
    // Entries that are no servers, or lead into the player's own home, are passed over.
    static const char *const passed_over[] = {"{}", "{\"official\":true}", "{\"endpoint\":7,\"official\":true}", "{\"endpoint\":\"\",\"official\":true}", "{\"endpoint\":\"https://a\\\"b\",\"official\":true}",
        "{\"endpoint\":\"https://192.168.1.20\",\"official\":true}", "{\"endpoint\":\"https://127.0.0.1:1\",\"official\":true}", "{\"endpoint\":\"https://a.example/x\",\"official\":true}",
        "{\"official\":\"true\",\"endpoint\":\"https://a.example\"}", "{\"x\":[{\"official\":true}],\"endpoint\":\"https://a.example\"}", "{\"OFFICIAL\":true,\"endpoint\":\"https://a.example\"}"};
    for (u32 i = 0; i < sizeof passed_over / sizeof *passed_over; i++) {
        Text t = text_in(big, sizeof big);
        add(&t, "{ \"items\" : [ "), add(&t, passed_over[i]), add(&t, " ,\n"), add(&t, OFFICIAL), add(&t, " ] }");
        CHECK(pick_server(big, "", &c) == LISTED && same(c.address, INF_SERVER_ADDRESS));
        CHECK(pick_server(big, "https://192.168.1.20", &c) == LISTED && same(c.address, INF_SERVER_ADDRESS));
    }
    CHECK(pick_server("{\"items\":[{\"official\":true,\"endpoint\":\"https://203.0.113.9:7000\"}]}", "", &c) == LISTED && c.ip == 0xCB007109u && c.port == 7000);
    // One entry larger than its room is passed over, and the next one read as ever.
    for (u32 length = 8000; length < 8400; length++) {
        Text t = text_in(big, sizeof big);
        add(&t, LIST_HEAD "{\"endpoint\":\"https://long.test.invalid\",\"official\":true,\"name\":\"");
        for (u32 i = 0; i < length; i++) add_char(&t, 'a');
        add(&t, "\"}," OFFICIAL LIST_TAIL);
        const _Bool fits = length + sizeof "{\"endpoint\":\"https://long.test.invalid\",\"official\":true,\"name\":\"\"}" - 1 < sizeof ((Listing *)0)->entry;
        CHECK(pick_server(big, "", &c) == LISTED && same(c.host, fits ? "long.test.invalid" : "official.test.invalid"));
    }
}

// The one refusal that means something: the directory's own, that it has no such game.
static void refusals(void) {
    static const char *const yes[] = {UNKNOWN, " {\r\n \"error\" : { \"message\" : \"x\", \"more\":[{}], \"code\" : \"UNKNOWN_GAME\" } , \"x\" : 1 }\n", "{\"error\":{\"code\":\"UNKNOWN_GAME\"}}"};
    static const char *const no[] = {"", " ", "{}", "[]", "null", "404", "\"UNKNOWN_GAME\"", "UNKNOWN_GAME", "<html>UNKNOWN_GAME</html>", "<html>" UNKNOWN "</html>", UNKNOWN "x", UNKNOWN UNKNOWN, "[" UNKNOWN "]",
        "{\"error\":{\"code\":\"NOT_FOUND\",\"message\":\"UNKNOWN_GAME\"}}", "{\"error\":{\"code\":\"UNKNOWN_GAMES\"}}", "{\"error\":{\"code\":\"UNKNOWN_GAM\"}}", "{\"error\":{\"code\":\"unknown_game\"}}",
        "{\"error\":{\"code\":[\"UNKNOWN_GAME\"]}}", "{\"error\":{\"x\":{\"code\":\"UNKNOWN_GAME\"}}}", "{\"error\":[{\"code\":\"UNKNOWN_GAME\"}]}", "{\"error\":\"UNKNOWN_GAME\"}", "{\"error\":null}",
        "{\"code\":\"UNKNOWN_GAME\"}", "{\"x\":" UNKNOWN "}", "{\"error\":{\"message\":\"\\\",\\\"code\\\":\\\"UNKNOWN_GAME\"}}"};
    for (u32 i = 0; i < sizeof yes / sizeof *yes; i++) CHECK(list_refuses(yes[i], "UNKNOWN_GAME"));
    for (u32 i = 0; i < sizeof no / sizeof *no; i++) CHECK(!list_refuses(no[i], "UNKNOWN_GAME"));
    char cut[sizeof UNKNOWN];
    for (u32 size = 0; size < sizeof UNKNOWN - 1; size++) {
        memcpy(cut, UNKNOWN, size), cut[size] = 0;
        CHECK(!list_refuses(cut, "UNKNOWN_GAME"));
    }
}

// Asks as the game does. Returns whether it got a token.
static char got_token[sizeof pass_token];
static _Bool ask_token(void) {
    u64 size = 0;
    _Bool done = 0;
    if (inf_token_start(0, 0)) return 0;
    CHECK(!inf_request_done(0, &done) && !done);  // the game is never held up by the start itself
    event_state = 0;
    CHECK(!inf_request_event(0, &size) && event_state == 2 && !inf_request_cancel(0));
    CHECK(!inf_request_done(0, &done) && done);
    u32 result = inf_request_result(0);
    size = 1;
    CHECK(inf_token(&size, got_token, sizeof got_token, 0) == result && !size == !!result && !signed_in);
    return !result;
}

static void answers(void) {
    static char d[512];
    WebAnswer a;
    static const struct { const char *text, *body; int status, close; } whole[] = {
        {"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi", "hi", 200, 0}, {"HTTP/1.1 204 No Content\r\nDate: x\r\n\r\n", "", 204, 0},
        {"HTTP/1.1 200 OK\r\ncontent-length:2\r\nCONNECTION: Close\r\n\r\nhi", "hi", 200, 1}, {"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n", "", 404, 1},
        {"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\nA;x=y\r\n0123456789\r\n0\r\n\r\n", "abc0123456789", 200, 0}};
    for (u32 i = 0; i < sizeof whole / sizeof *whole; i++) {
        Text t = text_in(d, sizeof d);
        add(&t, whole[i].text);
        const u32 size = t.size;
        for (u32 cut = 0; cut < size; cut++) {  // it comes in pieces, and breaks off at any place
            char kept[512];
            memcpy(kept, d, sizeof d);
            kept[cut] = 0;
            CHECK(!read_answer(kept, cut, 0, &a) && read_answer(kept, cut, 1, &a) == -1);
        }
        // The same, read as it comes.
        char body[32] = "";
        const i64 head = read_head(d, size, &a);
        WebBody b = body_of(&a);
        u32 n = 0;
        for (u32 at = (u32)head; at < size; at++) if (body_has(&b, d[at])) body[n++] = d[at];
        CHECK(head > 0 && b.over && same(body, whole[i].body) && !body_has(&b, 'x'));
        CHECK(read_answer(d, size, 0, &a) == 1 && a.status == whole[i].status && a.close == whole[i].close && same(d, whole[i].body));
    }
    static const char *const broken[] = {"HTTP/2 200\r\n\r\n", "SSH-2.0-x\r\n\r\n", "HTTP/1.1 999 x\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
                                         "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n"};
    for (u32 i = 0; i < sizeof broken / sizeof *broken; i++) {
        Text t = text_in(d, sizeof d);
        add(&t, broken[i]);
        CHECK(read_answer(d, t.size, 0, &a) == -1);
    }
    Text t = text_in(d, sizeof d);  // no length: all until the server closes
    add(&t, "HTTP/1.1 200 OK\r\n\r\nhello");
    CHECK(!read_answer(d, t.size, 0, &a) && read_answer(d, t.size, 1, &a) == 1 && a.close && same(d, "hello"));

    char v[16];
    CHECK(json_lines("{\"a\":\"x\\ny\\n\"}", "a", v, sizeof v) == 4 && same(v, "x\ny\n") && !json_lines("{\"a\":\"x\\ty\"}", "a", v, sizeof v));
    CHECK(!json_lines("{\"a\":\"0123456789abcdef\"}", "a", v, sizeof v) && !json_lines("{\"a\":7}", "a", v, sizeof v) && !json_lines("{\"a\":\"x", "a", v, sizeof v));
}

static void lookups(void) {
    static const char *const no_names[] = {"", ".", "a..b", ".a", "a.", "0123456789012345678901234567890123456789012345678901234567890123.x"};
    u8 q[300], a[300];
    for (u32 i = 0; i < sizeof no_names / sizeof *no_names; i++) CHECK(!dns_question(no_names[i], 1, q, sizeof q));
    CHECK(!dns_question("id.test.invalid", 1, q, 32) && dns_question("id.test.invalid", 0x1234, q, 33) == 33);
    static const u8 asked[] = {0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 2, 105, 100, 4, 116, 101, 115, 116, 7, 105, 110, 118, 97, 108, 105, 100, 0, 0, 1, 0, 1};
    for (u32 i = 0; i < 33; i++) CHECK(q[i] == asked[i]);
    // Another name for it, an address at home (a lie or a blocker), then the real one.
    static const u8 records[] = {0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 9, 0, 4, 1, 120, 0xC0, 15, 0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 192, 168, 1, 7,
                                 1, 120, 0xC0, 15, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 203, 0, 113, 5};
    memcpy(a, q, 33), memcpy(a + 33, records, sizeof records);
    a[2] = 0x81, a[3] = 0x80, a[7] = 3, a[13] = 73;  // (capitals may come back changed)
    const u32 size = 33 + sizeof records;
    CHECK(dns_address(q, 33, a, size) == 0xCB007105u);
    for (u32 cut = 0; cut < size; cut++) CHECK(!dns_address(q, 33, a, cut));
    static const struct { u32 at; u8 value; } wrong[] = {{0, 0}, {1, 0}, {2, 1}, {3, 3}, {5, 2}, {14, 120}, {30, 28}, {7, 2}, {33, 0x7F}};
    for (u32 i = 0; i < sizeof wrong / sizeof *wrong; i++) {
        const u8 was = a[wrong[i].at];
        a[wrong[i].at] = wrong[i].value;
        CHECK(!dns_address(q, 33, a, size));
        a[wrong[i].at] = was;
    }
}

// The game was closed and opened again, with this server in the app's file ("" for none).
static void choose(const char *address) {
    static char text[400];
    Text t = text_in(text, sizeof text);
    add(&t, "v=1\naddress="), add(&t, address), add(&t, "\nname=Chosen\n#end\n");
    server_file = address[0] ? text : 0;
    login_read = 0, wanted = playing = (Choice){.port = 0}, home.port = 443, home.known = 0, web_site = 0, list_asked = 0;
    server = (Endpoint){0, 0};
#if INF_SIGN_IN == BY_SEAT
    seat_path[0] = 0;
#else
    finds = 0, server_begun = server_wanted = server_asked = 0, server_tries = 0;
#endif
}

// What a game does before it signs in.
static void first_lookups(void) {
    void *out;
    u8 a[16];
#if INF_SIGN_IN == BY_SEAT
    CHECK(inf_address_info(lead_name, 0, 0, &out) == 4 && !thread_runs && !web_calls);  // such a game signs in first
    make_address(a, lead);
    socket_type = 1;
    CHECK(inf_connect(5, a, 16) == -1);
#else
    #define LOOK_UP (inf_address_info(lead_name, 0, 0, &out))
    #define LEAD (make_address(a, (Endpoint){name_address((Endpoint){INF_SERVER_IP, INF_SERVER_PORT}, name_rule(lead_name)), lead.port}), a)  // (the rules may give the server's real address)
    const _Bool always = name_address((Endpoint){0, 0}, name_rule(lead_name)) != 0;  // the game gets the same address whatever the server's own is
    // Nobody can be reached. The game gets its answer, waits for that only once, and its packets for the server go nowhere.
    web_down = 1;
    const int sent = sent_calls, connected = connect_calls;
    CHECK(LOOK_UP == (always ? 0 : 4) && thread_runs && server_asked && !server.ip && slept < 1000);
    const u32 tries = server_tries;
    CHECK(tries && LOOK_UP == (always ? 0 : 4) && server_tries == tries);
    socket_type = 1;
    CHECK(inf_connect(5, LEAD, 16) == -1 && connect_calls == connected);
    #if !INF_OWN_RULES
    for (const RoutePort *r = route_udp; r->port; r++) {
        make_address(a, (Endpoint){ROUTE_INSIDE + r->route, r->port});
        CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && sent_calls == sent);
        socket_type = 2;
        CHECK(inf_connect(5, a, 16) == -1 && connect_calls == connected);
    }
    #endif
    web_down = 0;
    // The console wasn't online yet. It is now, and without another lookup the server is known.
    for (int i = 0; i < 101; i++) sdk_sleep(0);
    CHECK(server.ip == INF_SERVER_IP && list_asked == 1 && !LOOK_UP && list_asked == 1);
    for (int i = 0; i < 1000; i++) sdk_sleep(0);
    CHECK(list_asked == 1);
    web_down = 1, choose("");  // never online: it gives up
    CHECK(LOOK_UP == (always ? 0 : 4));
    for (int i = 0; i < 1000; i++) sdk_sleep(0);
    CHECK(!server_tries);
    web_down = 0;
    for (int i = 0; i < 1000; i++) sdk_sleep(0);
    CHECK(!list_asked && !server.ip);
    // A server that never answers holds the game up for 20 seconds, once.
    choose(""), server_begun = 1, thread_steps = 1, slept = 0;
    CHECK(LOOK_UP == (always ? 0 : 4) && slept == 20000 && LOOK_UP == (always ? 0 : 4) && slept == 20000);
    thread_steps = 0;
    // As it should be: the first lookup asks the directory, and the game can go to the server before it has signed in.
    choose(""), official_at = 0xCB007157u;
    CHECK(!LOOK_UP && list_asked == 1 && finds == 1 && server.ip == 0xCB007157u && server.port == INF_SERVER_PORT && pass_state == PASS_NONE && !signed_in);
    CHECK(!LOOK_UP && list_asked == 1 && finds == 1);
    if (lead.port) CHECK((socket_type = 1, !inf_connect(5, (make_address(a, (Endpoint){name_address(server, name_rule(lead_name)), lead.port}), a), 16)) && reached.ip == 0xCB007157u);
    // An address in digits, left by the app, isn't gone to either before the directory has said that it is still listed.
    choose("https://203.0.113.9:7000");
    Nickname name;
    CHECK(!inf_nickname(&name, 0) && home.port == 7000 && !server.ip && !list_asked);
    CHECK(!LOOK_UP && list_asked == 1 && server.ip == 0xCB007157u);
    official_at = INF_SERVER_IP, choose("");
#endif
}

// A build made with --home: that server and no other, whatever the directory and the app say.
static void at_home(void) {
    u8 a[16];
    void *out;
    login_file = LOGIN, server_file = "v=1\naddress=https://play.test.invalid:8460\n#end\n";
    pass_for = "\r\n\r\n{\"aud\":\"" INF_HOME_ADDRESS "\"}";
    CHECK(!inf_address_info(lead_name, 0, 0, &out) && !thread_runs);
    make_address(a, (Endpoint){name_address(server, name_rule(lead_name)), lead.port}), socket_type = 1;
    CHECK(!inf_connect(5, a, 16) && reached.ip == INF_HOME_IP);
    CHECK(ask_token() && ask_token() && !list_asked && server.ip == INF_HOME_IP && server.port == INF_HOME_PORT);
}

static void account(void) {
    Nickname name;
    _Bool yes = 1;
    u64 id = 5, size = 0;
    char small[20];
    // Nobody is signed in to the app.
    CHECK(!inf_nickname(&name, 0) && same(name.text, "Not signed in") && !inf_available(&yes, 0) && !yes);
    AccountInfo nobody = {"x", "x", "x", "x"};
    CHECK(inf_account_info(&nobody, 0, 0, 0) == CANCELLED && !nobody.birthday[0] && !nobody.country[0]);
    CHECK(inf_ensure(0) == CANCELLED && inf_account_id(&id, 0) == CANCELLED && !id && inf_token_start(0, 0) == CANCELLED && !thread_runs);
    copy_name(""), inf_host_by_name(lead_name);
    CHECK(!thread_runs && !slept);  // and nobody is asked, or waited for
    login_file = "v=1\nname=TestPlayer\n";
    CHECK(inf_ensure(0) == CANCELLED);
    login_file = LOGIN;
    CHECK(!inf_nickname(&name, 0) && same(name.text, "TestPlayer") && files_closed == 2);
    struct { AccountInfo info; u8 behind; } known = {.behind = 9};
    known.info.region[0] = 'x';
    CHECK(!inf_account_info(&known.info, 0, 0, 0) && same(known.info.birthday, "1990-01-01") && same(known.info.gender, "unknown") && same(known.info.country, "US") && !known.info.region[0] && known.behind == 9);
    _Static_assert(__builtin_offsetof(AccountInfo, gender) == 0x10 && __builtin_offsetof(AccountInfo, country) == 0x20 && sizeof(AccountInfo) == 0x28, "where the system's own functions read it");
    CHECK(!inf_available(&yes, 0) && yes && !inf_ensure(0) && !inf_account_id(&id, 0) && id == (INF_ACCOUNT[0] ? named_number(INF_ACCOUNT, "TestPlayer") : account_number(UID)) && files_closed == 2);
    CHECK(!web_calls);

    first_lookups();
    web_down = 1;
    CHECK(!ask_token());
    web_down = 0, pass_uid = "fedcba98765432100123456789abcdef";  // the name is another account's by now
    CHECK(!ask_token());
    pass_uid = UID;
    login.key[42] = '0';
    CHECK(!ask_token());
    login.key[42] = 'f';
#if INF_SIGN_IN == BY_SEAT
    // Until the seat server has said where the game server is, the game reaches nobody. And it can't send the game home.
    u8 a[16];
    u64 context = 42;
    void *out;
    static const char *const nowhere[] = {"192.168.1.20:44300", "127.0.0.1:44300", "203.0.113.20", "203.0.113.20:0", "example.com:44300", ""};
    make_address(a, (Endpoint){0, 443});
    socket_type = 1;
    CHECK(inf_address_info(lead_name, 0, 0, &out) == 4 && inf_connect(5, a, 16) == -1 && inf_tls_create(a, &context) == CANCELLED);
    for (u32 i = 0; i < sizeof nowhere / sizeof *nowhere; i++) { game_server = nowhere[i]; CHECK(!ask_token() && !server.ip && !seats_taken); }
    game_server = "203.0.113.20:44300";
    const char *right = game_authority;
    game_authority = "x";
    CHECK(!ask_token() && !seats_taken);
    game_authority = right;
#endif
    CHECK(ask_token() && ask_token());
#if INF_SIGN_IN == BY_SEAT
    CHECK(nat_port == 44329 && server.ip == INF_SERVER_IP && server.port == INF_SERVER_PORT && same(authority, INF_AUTHORITY) && authority_size == sizeof INF_AUTHORITY - 1);
    u32 opened = web_opened;
    CHECK(same(got_token, "SECRET-TICKET-1") && seats_taken == 1 && seats_kept == 1);  // asked twice, still the same seat
    for (int i = 0; i < 1000; i++) sdk_sleep(0);  // 100 seconds
    CHECK(seats_kept == 6 && seats_taken == 1 && web_opened == opened);  // all on one connection
    web_gone = 1;  // the server closed it meanwhile: a new one, and nothing is lost
    for (int i = 0; i < 200; i++) sdk_sleep(0);
    CHECK(seats_kept == 7 && seats_taken == 1 && web_opened == opened + 1);
    seat_lost = 1;  // the console slept, or the server started again
    for (int i = 0; i < 201; i++) sdk_sleep(0);
    CHECK(seats_taken == 2 && !signed_in);
    CHECK(!inf_token(&size, got_token, sizeof got_token, 0) && same(got_token, "SECRET-TICKET-2"));
    seat_lost = 1;
    CHECK(ask_token() && same(got_token, "SECRET-TICKET-3") && seats_taken == 3);  // noticed when the game asks
    seat_lost = 1, seat_busy = 3;  // the game was closed and opened again at once
    i64 before = slept;
    CHECK(ask_token() && same(got_token, "SECRET-TICKET-4") && slept - before >= 15000 && slept - before < 16000);
    seat_lost = 1, seat_full = 1;
    CHECK(!ask_token() && !seat_path[0]);
    seat_full = 0;
    CHECK(ask_token());
    web_down = 1;  // no answer to a heartbeat: the seat may still be ours
    for (int i = 0; i < 201; i++) sdk_sleep(0);
    web_down = 0;
    int kept = seats_kept, taken = seats_taken;
    for (int i = 0; i < 51; i++) sdk_sleep(0);
    CHECK(seats_kept == kept + 1 && seats_taken == taken && pass_there());
#else
#if INF_SIGN_IN == BY_PASS
    char text[1600];
    CHECK(read_pass(got_token, text, sizeof text) && contains(text, "\"iat\":1700000000") && contains(got_token, ".SECRET-SIGNATURE"));
#elif defined GAME_TEST
    game_token_test(got_token);
#endif
#endif
    CHECK(!inf_token(&size, small, sizeof small, 0) || size == 0);
    small[0] = 'x';
    CHECK(!inf_token(&size, small, 0, 0) && size == 0 && small[0] == 'x');
    CHECK(!inf_token(&size, small, 1, 0) && size == 0 && !small[0]);
}

#define AT_OFFICIAL (same(playing.address, INF_SERVER_ADDRESS) && same(home.name, "official.test.invalid") && home.port == INF_SERVER_PORT && server.ip == INF_SERVER_IP && server.port == INF_SERVER_PORT)
#define AT_PLAY (same(playing.address, "https://play.test.invalid:8460") && same(home.name, "play.test.invalid") && home.port == 8460)
static void to_official(void) { seats_host = "\r\nHost: " OFFICIAL_HOST "\r\n", pass_for = "\r\n\r\n{\"aud\":\"" INF_SERVER_ADDRESS "\"}"; }
static void to_play(void) { seats_host = "\r\nHost: play.test.invalid:8460\r\n", pass_for = "\r\n\r\n{\"aud\":\"https://play.test.invalid:8460\"}"; }

// Where the game goes: what the app left, what the directory says, and neither.
static void chosen_server(void) {
    static char large[250 * 1024];
    const char *const all = listed, *const alone = LIST_HEAD COMMUNITY LIST_TAIL, *const without = LIST_HEAD IMPOSTOR "," OFFICIAL LIST_TAIL, *const nobody = LIST_HEAD IMPOSTOR LIST_TAIL;
#if INF_SIGN_IN != BY_SEAT
    found_at = 0xCB007155u;
#endif
    // The app left none, or something damaged: an official one of the list.
    to_official(), choose("");
    CHECK(ask_token() && AT_OFFICIAL && list_asked == 1);
    choose(""), server_file = "v=1\naddress=https://play.test.invalid:8460\n";  // cut off
    CHECK(ask_token() && AT_OFFICIAL);
    // The one that the player picked, while it is listed. Nobody else gets the pass.
    choose("https://play.test.invalid:8460");
    CHECK(!ask_token() && AT_PLAY && list_asked);  // (the made-up provider gives a pass for the official one only)
    to_play(), choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY && list_asked == 1);
#if INF_SIGN_IN != BY_SEAT
    CHECK(server.ip == 0xCB007155u && server.port == 8460 && finds == 1);
#endif
    // It isn't listed any more: the official one. And back, once it is.
    to_official(), listed = without, choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_OFFICIAL && same(wanted.address, "https://play.test.invalid:8460"));
#if INF_SIGN_IN == BY_SEAT
    seat_lost = 1;
#endif
    to_play(), listed = all;
    CHECK(ask_token() && AT_PLAY);
    // No answer from the directory: the last one that it gave, to the app or to the game.
    list_down = 1, choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY && !list_asked);
    choose("");
    CHECK(!ask_token() && !playing.address[0] && !server.ip);  // it never gave one
    list_down = 0, to_official();
    CHECK(ask_token() && AT_OFFICIAL);
#if INF_SIGN_IN == BY_SEAT
    seat_lost = 1;
#endif
    list_down = 1;
    CHECK(ask_token() && AT_OFFICIAL);
    list_down = 0, listed = "<html>no list</html>", to_play(), choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY);
    listed = nobody, list_status = "503 Service Unavailable", choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY);  // it can't say at the moment
    list_status = "404 Not Found", choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY);  // so can't whoever says this
    listed = UNKNOWN, choose("https://play.test.invalid:8460");
    CHECK(!ask_token() && !playing.address[0] && !server.ip);  // it has no such game any more
    list_status = "200 OK";
    // A whole list without either: nowhere, whatever the app left. One that calls itself official is none.
    listed = nobody, choose("https://play.test.invalid:8460");
    CHECK(!ask_token());
    choose("");
    CHECK(!ask_token() && !playing.address[0] && !server.ip);
    // Also when the game was on one already. And no answer after that doesn't bring it back.
    listed = all, choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY);
#if INF_SIGN_IN == BY_SEAT
    seat_lost = 1;
#endif
    listed = nobody;
    const Endpoint before = server;
    CHECK(before.ip && !ask_token() && !playing.address[0]);
    list_down = 1;
    CHECK(!ask_token() && server.ip == before.ip && server.port == before.port);  // a game that goes on isn't cut off
    list_down = 0, listed = all;
    CHECK(ask_token() && AT_PLAY);
    // Only the player's own choice leads to one that isn't official.
    listed = alone, choose("");
    CHECK(!ask_token() && !playing.address[0]);
    choose("https://play.test.invalid:8460");
    CHECK(ask_token() && AT_PLAY);
    // Hundreds that say they are full don't hide the one that comes after them, in one piece or in many.
    Text t = text_in(large, sizeof large);
    add(&t, LIST_HEAD IMPOSTOR);
    while (t.size < 200 * 1024) add(&t, "," IMPOSTOR);
    add(&t, "," OFFICIAL "," COMMUNITY LIST_TAIL), listed = large;
    CHECK(!t.full);
    for (int i = 0; i < 2; i++) {
        list_in_pieces = i;
        to_play(), choose("https://play.test.invalid:8460");
        CHECK(ask_token() && AT_PLAY && list_asked == 1);
        to_official(), choose("");
        CHECK(ask_token() && AT_OFFICIAL && list_asked == 1);
        choose("https://gone.test.invalid");
        CHECK(ask_token() && AT_OFFICIAL && list_asked == 1);
    }
    list_in_pieces = 0;
    // Never into the player's own home, whoever says so.
    listed = LIST_HEAD "{\"endpoint\":\"https://192.168.1.20:8460\",\"official\":true}" LIST_TAIL, choose("https://192.168.1.20:8460");
    CHECK(!ask_token() && !server.ip && !home.known);
    list_down = 1, choose("https://192.168.1.20:8460");
    CHECK(!ask_token() && !server.ip && !home.known && home.port == 8460);
    list_down = 0;
    // An address in digits needs no name lookup, and http has its own port.
    listed = LIST_HEAD "{\"endpoint\":\"http://203.0.113.9\"}" LIST_TAIL, choose("http://203.0.113.9");
    seats_host = "\r\nHost: 203.0.113.9:80\r\n", pass_for = "\r\n\r\n{\"aud\":\"http://203.0.113.9\"}";
    CHECK(ask_token() && home.known == 0xCB007109u && home.port == 80);
    listed = all, to_official(), choose("");
#if INF_SIGN_IN != BY_SEAT
    official_at = 0;
    CHECK(!ask_token() && !server.ip);  // nobody knows where it is
    official_at = 0xCB007156u;  // it has moved
    CHECK(ask_token() && server.ip == 0xCB007156u && server.port == INF_SERVER_PORT);
    official_at = 0;
    CHECK(ask_token() && server.ip == 0xCB007156u);  // no name server answers now: it is where it was in this run
    // Another official one, which nobody finds: the game doesn't stay on the first, which isn't listed any more.
    listed = LIST_HEAD "{\"endpoint\":\"https://third.test.invalid\",\"official\":true}" LIST_TAIL;
    CHECK(!ask_token() && !server.ip && same(home.name, "third.test.invalid"));
    listed = all, official_at = 0xCB007156u;
    CHECK(ask_token() && server.ip == 0xCB007156u);
    // Signing in fails while a lookup still waits for the server: that one goes on at once.
    choose(""), web_down = 1, server_begun = 1;
    CHECK(!ask_token() && server_asked);
    web_down = 0;
    official_at = INF_SERVER_IP;
#endif
    CHECK(ask_token() && AT_OFFICIAL);
}

// The app left a server, and the directory's host answers with a 404 or the like. Whether the game takes that for the directory's word
// that it has no such game. If not, it signs in on that server.
static _Bool taken_for_unknown(void) {
    choose("https://play.test.invalid:8460");
    const _Bool in = ask_token();
    CHECK(list_asked == 1 && (in ? AT_PLAY : !playing.address[0] && !server.ip));
    return !in;
}
static void unknown_game(void) {
    static char text[60 * 1024];
    const char *const all = listed;
    to_play(), list_status = "404 Not Found";
    // The directory's own word, in one piece or in many, and however little of it comes at once.
    static const u32 pieces[] = {1, 2, 3, 7, 50, 1000};
    static const char *const pages[] = {"<html><head><title>404 Not Found</title></head><body>UNKNOWN_GAME</body></html>\r\n", "404 page not found", "", "{}",
                                        "{\"error\":{\"code\":\"NOT_FOUND\",\"message\":\"no such listing (it expired or was withdrawn)\"}}"};
    for (u32 i = 0; i < 2 * sizeof pieces / sizeof *pieces; i++) {
        web_piece = pieces[i / 2], list_in_pieces = i & 1;
        listed = UNKNOWN;
        CHECK(taken_for_unknown());
        for (u32 k = 0; k < sizeof pages / sizeof *pages; k++) { listed = pages[k]; CHECK(!taken_for_unknown()); }
    }
    web_piece = 1000, list_in_pieces = 0;
    // The same words with another status aren't that.
    static const char *const others[] = {"200 OK", "400 Bad Request", "403 Forbidden", "410 Gone", "429 Too Many Requests", "500 Internal Server Error", "502 Bad Gateway", "204 No Content"};
    listed = UNKNOWN;
    for (u32 i = 0; i < sizeof others / sizeof *others; i++) { list_status = others[i]; CHECK(!taken_for_unknown()); }
    list_status = "404 Not Found";
    // Broken off anywhere, also with a goodbye, it is no answer.
    static char cut[400];
    network_up = 0;  // (the log would be too long)
    for (int i = 0; i < 2; i++) {
        list_in_pieces = i, web_site = &directory, answer("404 Not Found", UNKNOWN), web_site = 0, list_in_pieces = 0;
        const u32 size = web_answered;
        CHECK(size < sizeof text);
        memcpy(text, web_answer, size), text[size] = 0;
        list_raw = text;
        CHECK(size < sizeof cut && taken_for_unknown());
        for (u32 k = 2; k < 2 * size; k++) {
            memcpy(cut, text, k / 2), cut[k / 2] = 0;
            list_raw = cut, list_closes = k & 1;
            CHECK(!taken_for_unknown());
        }
        list_closes = 0;
    }
    network_up = 1;
    // Without a length it is all that comes, if the other side says that this was all.
    list_raw = "HTTP/1.1 404 Not Found\r\n\r\n" UNKNOWN;
    CHECK(!taken_for_unknown());
    list_closes = 1;
    CHECK(taken_for_unknown());
    static const char *const damaged[] = {"HTTP/1.1 404 Not Found\r\n\r\n", "HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n" UNKNOWN, "HTTP/1.1 404 Not Found\r\nContent-Length: x\r\n\r\n" UNKNOWN,
        "HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n21\r\n{\"error\":{\"code\":\"UNKNOWN_GAME\"}}\r\nzz\r\n\r\n", "HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n21\r\n{\"error\":{\"code\":\"UNKNOWN_GAME\"}}0\r\n\r\n",
        "HTTP/1.1 404 Not Found\r\nContent-Length: 40\r\n\r\n{\"error\":{\"code\":\"UNKNOWN_GAME\"}}", UNKNOWN};
    for (u32 i = 0; i < sizeof damaged / sizeof *damaged; i++) { list_raw = damaged[i]; CHECK(!taken_for_unknown()); }
    list_raw = "HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n21\r\n{\"error\":{\"code\":\"UNKNOWN_GAME\"}}\r\n0\r\n\r\n";
    CHECK(taken_for_unknown());  // (and that one is right)
    list_raw = 0, list_closes = 0;
    // One that is too long to be read whole, by a single character, and one that just fits.
    for (u32 i = 0; i < 2; i++) {
        Text t = text_in(text, sizeof text);
        add(&t, UNKNOWN);
        while (t.size < 40000) add_char(&t, ' ');
        answer(list_status, text);
        while (web_answered < sizeof ask_answer - i) add_char(&t, ' '), web_answered++;
        listed = text;
        answer(list_status, text);
        CHECK(!t.full && web_answered == sizeof ask_answer - i && taken_for_unknown() == (int)i);
    }
    // The server that the directory gave to the game, and not to the app, stays as well. Without one there is nowhere to go, until the
    // directory is back.
    listed = all, list_status = "200 OK", to_official(), choose("");
    CHECK(ask_token() && AT_OFFICIAL);
#if INF_SIGN_IN == BY_SEAT
    seat_lost = 1;
#endif
    listed = pages[0], list_status = "404 Not Found";
    CHECK(ask_token() && AT_OFFICIAL && list_asked == 2);
    choose("");
    CHECK(!ask_token() && !playing.address[0] && !server.ip);
    listed = all, list_status = "200 OK";
    CHECK(ask_token() && AT_OFFICIAL);
}

// Each request has its own 20 seconds. network_test.py has the real thing.
static void slow_web(void) {
    const i64 before = clock_ms;
    to_play(), web_slow = 15000;
    for (int i = 0; i < 2; i++) {
        choose("https://play.test.invalid:8460");
        CHECK(ask_token() && AT_PLAY && list_asked == 1);
    }
    web_slow = 20001, choose("https://play.test.invalid:8460");
    CHECK(!ask_token() && AT_PLAY);  // nobody is there in time, and that says nothing about the server
    web_slow = 0;
    CHECK(ask_token() && AT_PLAY);
    to_official(), choose("");
    CHECK(ask_token() && AT_OFFICIAL);
    clock_ms = before;  // (the tests between players count from there)
}

static void others(void) {
    u8 a[16];
    // Another player: packets pass unchanged, and a failure keeps the error that the game will ask for.
    make_address(a, (Endpoint){0x0A000009, 50001});
    CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && inf_send_to(5, "hello", 5, 0, a, 16) == 5);
    unreachable = 1, last_error = 0;
    CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == -1 && last_error == 65);
    unreachable = 0;
    for (u16 port = 1; port <= 100; port++) {  // more than the list holds
        make_address(a, (Endpoint){0x0A000008, port});
        CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && reached.port == port);
    }
}

#if INF_RELAY
// Two players whose routers don't let them reach each other.
static i64 receive(int fd, u8 *data, u64 room, Endpoint from, const void *packet, i64 size, Endpoint *seen) {
    u8 a[16];
    u32 a_size = 16;
    memcpy(incoming, packet, (u64)(size > 0 ? size : 0));
    incoming_from = from, incoming_size = size;
    const i64 got = inf_receive_from(fd, data, room, 0, a, &a_size);
    incoming_size = sizeof incoming;
    if (got > 0) CHECK(read_address(a, a_size, seen));
    return got;
}
static i64 send_to(int fd, Endpoint to, const void *packet, u64 size) {
    u8 a[16];
    make_address(a, to);
    reached = (Endpoint){0, 0}, outgoing_size = 0;
    return inf_send_to(fd, packet, size, 0, a, 16);
}
static _Bool is(Endpoint a, u32 ip, u16 port) { return a.ip == ip && a.port == port; }

static void relays(void) {
    static const u8 wrapped[] = {INF_RELAY_MARK, 203, 0, 113, 9, 0x02, 0x0C, 'g', 'a', 'm', 'e'};
    static u8 large[1400], back[1400], both[1500];
    const Endpoint player = {0xCB007109u, 3074}, other = {0xCB00710Au, 40000}, at_server = {INF_SERVER_IP, INF_SERVER_PORT + INF_RELAY_STEP};
    Endpoint seen, inside = at_server;  // where the game thinks that this port of the server is
    CHECK(udp_in(server, &inside, 0, 0));
    u8 data[32];
    clock_ms = 100000;
    // Directly at first, and for as long as the player answers.
    CHECK(send_to(6, player, "game", 4) == 4 && is(reached, player.ip, player.port) && outgoing_size == 4);
    clock_ms += 2999;
    CHECK(send_to(6, player, "game", 4) == 4 && is(reached, player.ip, player.port));
    CHECK(send_to(6, other, "game", 4) == 4 && receive(6, data, 32, other, "hello", 5, &seen) == 5 && is(seen, other.ip, other.port) && data[4] == 'o');
    clock_ms += 1;  // 3 seconds without an answer
    CHECK(send_to(6, player, "game", 4) == 4 && is(reached, at_server.ip, at_server.port) && outgoing_size == 14);
    for (u32 i = 0; i < sizeof wrapped; i++) CHECK(outgoing[i] == wrapped[i]);
    clock_ms += 5000;
    CHECK(send_to(6, other, "game", 4) == 4 && is(reached, other.ip, other.port));       // this one answered
    CHECK(send_to(7, player, "game", 4) == 4 && is(reached, player.ip, player.port));    // another socket begins anew
    // What comes through the server is from the player, to the game. The server's own packets stay the server's.
    CHECK(receive(6, data, 32, at_server, wrapped, sizeof wrapped, &seen) == 4 && is(seen, player.ip, player.port) && data[0] == 'g' && data[3] == 'e');
    CHECK(receive(6, data, 32, at_server, "\x1f\x02\x00", 3, &seen) == 3 && is(seen, inside.ip, inside.port) && data[0] == 0x1f);
    CHECK(receive(6, data, 32, at_server, wrapped, 10, &seen) == 10 && is(seen, inside.ip, inside.port));     // nothing in it
    CHECK(receive(6, data, 32, player, wrapped, sizeof wrapped, &seen) == 14 && is(seen, player.ip, player.port));  // only the server may say so
    CHECK(receive(6, data, 32, player, wrapped, -1, &seen) == -1 && last_error == 11);
    // A player who sends through the server is answered the same way at once.
    const u8 theirs[] = {INF_RELAY_MARK, 203, 0, 113, 30, 0x02, 0x0C, 'x'};
    CHECK(receive(6, data, 32, at_server, theirs, sizeof theirs, &seen) == 1 && is(seen, 0xCB00711Eu, 3074));
    CHECK(send_to(6, seen, "y", 1) == 1 && is(reached, at_server.ip, at_server.port) && outgoing_size == 11 && outgoing[10] == 'y');
    // The game's largest packet fits both ways, into a room of exactly its size.
    for (u32 i = 0; i < sizeof large; i++) large[i] = (u8)(i * 7);
    CHECK(send_to(6, player, large, 1288) == 1288 && outgoing_size == 1298 && outgoing[1297] == large[1287]);
    memcpy(both, wrapped, 10), memcpy(both + 10, large, 1288);
    CHECK(receive(6, back, 1288, at_server, both, 1298, &seen) == 1288 && is(seen, player.ip, player.port));
    for (u32 i = 0; i < 1288; i++) CHECK(back[i] == large[i]);
    CHECK(receive(6, back, 4, player, large, 1288, &seen) == 4 && back[3] == large[3]);  // cut off, as the system does
    // A failure is the game's to see, and no room stays taken.
    unreachable = 1, last_error = 0;
    for (int i = 0; i < 10; i++) CHECK(send_to(6, player, "game", 4) == -1 && last_error == 65);
    unreachable = 0;
    CHECK(send_to(6, player, "game", 4) == 4 && outgoing_size == 14);
    for (u32 i = 0; i < 4; i++) { CHECK(!relay_out_rooms[i].busy && !relay_in_rooms[i].busy); relay_out_rooms[i].busy = relay_in_rooms[i].busy = 1; }
    int before = sent_calls;
    CHECK(send_to(6, player, "game", 4) == 4 && sent_calls == before);  // none left: that packet is lost, and nobody waits
    // Packets still come in, straight into the game's own space, from either way.
    CHECK(receive(6, data, 32, player, "hello", 5, &seen) == 5 && data[0] == 'h');
    CHECK(receive(6, data, 32, at_server, wrapped, sizeof wrapped, &seen) == 4 && is(seen, player.ip, player.port) && data[0] == 'g' && data[3] == 'e');
    for (u32 i = 0; i < 4; i++) relay_out_rooms[i].busy = relay_in_rooms[i].busy = 0;
    static u8 roomy[4096];
    CHECK(receive(6, roomy, sizeof roomy, at_server, wrapped, sizeof wrapped, &seen) == 4 && is(seen, player.ip, player.port) && roomy[0] == 'g' && roomy[3] == 'e');
    // To a whole network: a search for the router, never for the server.
    CHECK(send_to(6, (Endpoint){0xEFFFFFFAu, 1900}, "?", 1) == 1);
    clock_ms += 9000;
    CHECK(send_to(6, (Endpoint){0xEFFFFFFAu, 1900}, "?", 1) == 1 && is(reached, 0xEFFFFFFAu, 1900));
    CHECK(send_to(6, player, large, 1400) == 1400 && send_to(6, player, both, 1500) == 1500 && outgoing_size == 1510);
    // Half a minute without a word: directly again.
    clock_ms += 30000;
    CHECK(send_to(6, player, "game", 4) == 4 && is(reached, player.ip, player.port));
    // The server hears from the game's socket every 15 seconds, once it has talked to it.
    CHECK(send_to(9, inside, "\x1e\x03\x00", 3) == 3 && is(reached, at_server.ip, at_server.port) && outgoing_size == 3);
    before = sent_calls;
    clock_ms += 14999;
    CHECK(receive(9, data, 32, player, wrapped, -1, &seen) == -1 && sent_calls == before);
    clock_ms += 1;
    CHECK(receive(9, data, 32, player, wrapped, -1, &seen) == -1 && last_error == 11 && sent_calls == before + 1 && is(reached, at_server.ip, at_server.port));
    CHECK(outgoing_size == 10 && outgoing[0] == wrapped[0] && outgoing[3] == wrapped[3] && !outgoing[4] && !outgoing[9]);
    CHECK(receive(9, data, 32, player, wrapped, -1, &seen) == -1 && receive(8, data, 32, player, wrapped, -1, &seen) == -1 && sent_calls == before + 1);
    // More players than the list holds, one after the other: the one that was silent the longest is forgotten.
    for (u16 port = 1; port <= 200; port++) { clock_ms++; CHECK(send_to(6, (Endpoint){player.ip, port}, "game", 4) == 4 && is(reached, player.ip, port)); }
}
#else
static void relays(void) {}
#endif

static void tls(void) {
    u64 context = 42, other = 43, connection[2];
    u32 size = 0, count = 0;
    trust_result = 5, log_settled = 0;
    CHECK(inf_tls_create(connection, &context) == 5 && !construct_calls && log_settled);  // no trust, no connection
    trust_result = 0;
    CHECK(!inf_tls_create(connection, &context) && construct_calls == 1 && trust_calls == 2);
    CHECK(!inf_tls_create(connection, &context) && trust_calls == 3);  // imported again: the ID may be a new context
    trust_result = 5;
    CHECK(!inf_tls_create(connection, &context) && inf_tls_create(connection, &other) == 5);
    CHECK(!inf_tls_host(connection, "203.0.113.20", 12) && same(asked_name, INF_CERTIFICATE_NAME[0] ? INF_CERTIFICATE_NAME : "official.test.invalid"));
    handshake_result = 0x1987B;
    CHECK(inf_tls_handshake(connection, &size, &count) == 0x1987B && size == 1200 && count == 2);
    handshake_result = 0;
    CHECK(!inf_tls_handshake(connection, &size, &count));
}

static void logs(void) {
    log_flush();
    sent_log[sent_log_size] = 0;
    CHECK(contains(sent_log, "module: loaded, but this build of the game is not known: staying offline\n"));
    CHECK(contains(sent_log, "login: read\n") && contains(sent_log, "login: ready, ") && contains(sent_log, "login: failed, 0\n"));
    CHECK(contains(sent_log, "connect: 8.8.8.8:443 -> refused\n") && contains(sent_log, "tls: handshake ok 0x0\n"));
    CHECK(!contains(sent_log, "0x1987b") && !contains(sent_log, "SECRET") && !contains(sent_log, "d.0123") && !contains(sent_log, "nplnid1") && !contains(sent_log, "abc123"));
    CHECK(times(sent_log, " udp: to 10.0.0.9:50001, 5 bytes\n") == 1 && times(sent_log, " udp: to 10.0.0.9:50001 failed\n") == 1);
    CHECK(contains(sent_log, " udp: to 10.0.0.8:1, 5 bytes\n") && times(sent_log, " udp: ") == 48);
    CHECK(contains(sent_log, "server: the app left none, 0x202\n") && contains(sent_log, "server: what the app left is damaged\n") && contains(sent_log, "server: https://play.test.invalid:8460, as the app left it\n"));
    CHECK(contains(sent_log, "server: " INF_SERVER_ADDRESS ", as the directory says\n") && contains(sent_log, "server: the directory has none for this game\n") &&
          contains(sent_log, "server: no answer from the directory, and none is known\n") && !contains(sent_log, "impostor"));
    CHECK(contains(sent_log, "login: directory -> 404\n") && contains(sent_log, "server: the directory doesn't know this game\n") &&
          contains(sent_log, "server: that 404 isn't the directory's own, or not whole, so it is no answer\n"));
    CHECK(contains(sent_log, "name: n.app.nintendo.net -> refused\n") && contains(sent_log, "name: 10.0.0.7 -> as is\n") && contains(sent_log, " -> server 1\n"));
#if INF_RELAY
    CHECK(times(sent_log, "relay: no answer from 203.0.113.9:3074, through the server from now on\n") == 1);
    CHECK(times(sent_log, "relay: 203.0.113.30:3074 sends through the server, so we do too\n") == 1);
#endif
    for (int i = 0; i < 1000; i++) LOG(put("a line that nobody collects"));
    CHECK(log_size == sizeof log_text);  // full, not overrun
}

#if INF_SOCKETS
static void sockets_start(void) {
    CHECK(!inf_sockets_start(&own_mark, 2, 3, 4) && sockets_now && game_has_sockets() && !sockets_used && !sockets_wanted);
}
// A game that wants its token before it starts its sockets, and ends them whenever it isn't online.
static void sockets_test(void) {
    static const int all = -1;
    static _Alignas(8) char event[64];
    u32 size = 1;
    _Bool yes = 1;
    log_flush();
    CHECK(log_socket == 99);
    log_closed = socket_ends = own_starts = 0;
    CHECK(inf_sockets_end() == 7 && !sockets_now && log_closed == 1 && !game_has_sockets() && !sockets_used && !sockets_wanted);
    LOG(put("a line without sockets"));
    log_flush();
    CHECK(log_socket < 0 && log_size);
    // The certificate: nobody waits for it while the game has no sockets, but it is asked for, and there for the next question.
    seat_path[0] = 0, authority_size = 0, pass_state = PASS_NONE;
    i64 before = slept;
    CHECK(inf_authorities_size(&size, &all, 1) == CANCELLED && !size && slept == before && pass_pending() && !own_starts);
    sdk_sleep(0);
    CHECK(pass_there() && own_starts == 1 && socket_ends == 2 && !sockets_now && !sockets_ours && log_socket < 0 && !sockets_used && !memory_late);
    CHECK(!inf_authorities_size(&size, &all, 1) && size == 0x34);
    // The token, with sockets of our own. Nothing is asked between the questions, so the seat is left to run out.
    CHECK(!inf_token_start(0, 0) && !inf_request_done(0, &yes) && !yes && !inf_request_event(0, event) && !inf_request_result(0) && own_starts == 2 && !sockets_now);
    u32 calls = web_calls;
    for (int i = 0; i < 400; i++) sdk_sleep(0);
    CHECK(web_calls == calls && own_starts == 2 && !seat_path[0]);
    // The memory of the last time isn't back yet: a moment later it is. When it never comes back, there is no token.
    seat_path[0] = 0, memory_late = 4, before = slept;
    CHECK(!inf_token_start(0, 0) && !inf_request_event(0, event) && !inf_request_result(0) && own_starts == 3 && !memory_late && slept >= before + 40);
    for (int i = 0; i < 200; i++) sdk_sleep(0);
    CHECK(seat_path[0]);  // just taken: it has its 30 s, however long the game had no sockets before
    for (int i = 0; i < 200; i++) sdk_sleep(0);
    CHECK(!seat_path[0]);
    memory_late = 1000, calls = web_calls;
    CHECK(!inf_token_start(0, 0) && !inf_request_event(0, event) && inf_request_result(0) == CANCELLED && own_starts == 3 && web_calls == calls && !sockets_now);
    memory_late = 0;
    // The system refuses: no token, and no socket either.
    sockets_result = 5;
    CHECK(!inf_token_start(0, 0) && !inf_request_event(0, event) && inf_request_result(0) == CANCELLED && web_calls == calls && !sockets_ours);
    CHECK(inf_sockets_start(&own_mark, 2, 3, 4) == 5 && !game_has_sockets() && !sockets_used && !sockets_wanted);
    sockets_result = 0;
    // The game starts its own in the middle of a request: that gives up, and is made again with the game's.
    seat_path[0] = 0;
    CHECK(!inf_token_start(0, 0));
    game_comes = 1;
    sdk_sleep(0);
    CHECK(!game_comes && sockets_wanted && pass_pending() && pass_wanted && !sockets_now && own_starts == 4);
    sockets_wanted--;  // (sockets_start counts itself)
    sockets_start();
    CHECK(!inf_request_event(0, event) && !inf_request_result(0) && own_starts == 4 && seat_path[0]);
    // The seat is kept again, as long as the game has sockets.
    calls = web_calls;
    for (int i = 0; i < 400; i++) sdk_sleep(0);
    CHECK(web_calls > calls && game_has_sockets());
    const u32 starts = game_starts;
    CHECK(inf_sockets_end_c() == 7 && !inf_sockets_start_with(&own_mark) && game_has_sockets() && inf_sockets_end() == 7 && !inf_sockets_start_c(&own_mark, 2, 3, 4) && game_starts == starts + 2);
}
#endif
__declspec(dllexport) const char *run_tests(int *failed) {
    find_lead();
    _init();
#if INF_SOCKETS
    log_flush();
    CHECK(log_socket < 0 && log_size);  // it waits for the game's sockets
    sockets_start();
#else
    sockets_now = 1;
#endif
    if (INF_HOME) {
        network_up = log_settled = active = 1;
        at_home();
        return report[report_size] = 0, *failed = failures, report;
    }
    another_build(), game();
    CHECK(log_socket == 99 && log_size && !sent_log_size);  // sent, lost, and kept
    network_up = 1;
    log_flush();
    CHECK(log_size && sent_log_size == log_size);
    log_settled = 1, active = 1;
    login_files(), choices(), lists(), refusals(), answers(), lookups(), account(), chosen_server(), unknown_game(), slow_web(), names(), sockets(), authorities(),
#if INF_SOCKETS
    sockets_test(),
#endif
    game_tests(), others(), relays(), tls(), logs();
#if INF_FRIENDS
    friends_test();
#endif
#if INF_NEWS_COUNT
    news_test();
#endif
    report[report_size] = 0;
    *failed = failures;
    return report;
}
