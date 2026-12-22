/* What a game adds to accept a network from a plugin, with netplay.h alone: it looks for one, and passes its datagrams
 * by it. Without a plugin nothing changes. The game_* functions are what the game already has: here, those of game.c. */
#include "netplay.h"

#ifdef _WIN32
#define _CRT_SECURE_NO_WARNINGS /* getenv */
#endif
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <dlfcn.h>
#endif

extern int game_socket_send(const uint8_t *data, uint32_t length, NetplayAddress to);
extern int game_socket_receive(uint8_t *out, uint32_t cap, NetplayAddress *from);
extern void game_show_rooms(const NetplayRoom *rooms, uint32_t count);
extern void game_connect(NetplayAddress host);
extern void game_connect_failed(uint32_t why);
extern void game_log(const char *line);

static const NetplayProvider *net;

static int raw_send(void *ctx, const uint8_t *data, uint32_t length, NetplayAddress to) {
    (void)ctx;
    return game_socket_send(data, length, to);
}
static void write_log(void *ctx, const char *line) {
    (void)ctx;
    game_log(line);
}
static void rooms_found(void *ctx, uint32_t request, const NetplayRoom *rooms, uint32_t count) {
    (void)ctx, (void)request;
    game_show_rooms(rooms, count);
}
static void join_room(void *ctx, const NetplayRoom *room) {
    (void)ctx;
    game_connect(room->host);
}
static void join_failed(void *ctx, NetplayAddress host, uint32_t why) {
    (void)ctx, (void)host;
    game_connect_failed(why);
}

static const NetplayGame game = {.size = sizeof game,
                                 .version = NETPLAY_VERSION,
                                 .id = "examplegame",
                                 .build = "1.4.0",
                                 .shape = NETPLAY_ROOMS,
                                 .max_players = 4,
                                 .data_folder = "netplay",
                                 .log = write_log,
                                 .rooms_found = rooms_found,
                                 .join_room = join_room,
                                 .join_failed = join_failed,
                                 .send = raw_send};

/* library NULL: the one a launcher names, if one does. */
int netplay_load(const char *library, uint16_t port) {
    NetplayProviderFn get = NULL;
    if (!library) library = getenv(NETPLAY_PROVIDER_VARIABLE);
    if (!library || !*library) return 0;
#ifdef _WIN32
    HMODULE lib = LoadLibraryA(library);
    if (lib) get = (NetplayProviderFn)(void (*)(void))GetProcAddress(lib, NETPLAY_PROVIDER_SYMBOL);
#else
    void *lib = dlopen(library, RTLD_NOW | RTLD_LOCAL);
    if (lib) *(void **)&get = dlsym(lib, NETPLAY_PROVIDER_SYMBOL);
#endif
    net = get ? get(&game) : NULL;
    if (net && net->start) net->start(net->user, port);
    return net != NULL;
}

/* In place of the game's own send. */
int netplay_send(const uint8_t *data, uint32_t length, NetplayAddress to) {
    if (net && net->outbound && net->outbound(net->user, data, length, to)) return 1;
    return game_socket_send(data, length, to);
}

/* In place of the game's own receive: the length, or 0. */
int netplay_receive(uint8_t *out, uint32_t cap, NetplayAddress *from) {
    uint8_t raw[2048];
    for (int n; (n = game_socket_receive(raw, sizeof raw, from)) > 0;) {
        uint32_t length = 0;
        int what = net && net->inbound ? net->inbound(net->user, raw, (uint32_t)n, from, out, cap, &length) : NETPLAY_PASS;
        if (what == NETPLAY_REPLACED) return (int)length;
        if (what == NETPLAY_PASS) {
            if ((uint32_t)n > cap) continue;
            memcpy(out, raw, (size_t)n);
            return n;
        }
    }
    return 0;
}

int netplay_search(uint32_t request) { return net && net->search && net->search(net->user, request); }
void netplay_hosting(const NetplayRoom *room) {
    if (net && net->hosting) net->hosting(net->user, room);
}
/* Whether the one at from may come in; their name, when it is certain. */
int netplay_admit(NetplayAddress from, char name[48]) {
    NetplayPlayer who = {.size = sizeof who};
    if (!net || !net->admit) return 1;
    if (!net->admit(net->user, from, &who)) return 0;
    if (who.proven) memcpy(name, who.name, sizeof who.name);
    return 1;
}
void netplay_tick(void) {
    if (net && net->tick) net->tick(net->user);
}
void netplay_stop(void) {
    if (net && net->stop) net->stop(net->user);
    net = NULL;
}
