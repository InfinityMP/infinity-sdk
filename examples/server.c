/* A game's own server, whole: players come in with their pass, and what one says all of them hear.
 *
 *   server <port> [address] [own]
 *
 * The address is the one players connect to, https://play.example.net:7000 for one. Without it, this computer's. With
 * "own", players may also come in with a name and a PIN for this server alone. On a real network, the app's secret, from its page, is
 * in the environment, as SECRET_KEY: the same for all servers of the game's developer, and what makes them official.
 *
 * The game brings its own protocol. This one has a datagram for each thing: "pass <pass>", "say <text>" and "here " come
 * from players, "in <name>", "text <line>" and "out <why>" go to them. A real game sends the pass over a connection that
 * is encrypted: until it runs out, whoever reads it could come in as that player, to this server. */
#ifdef _WIN32
#define _CRT_SECURE_NO_WARNINGS
#else
#define _DEFAULT_SOURCE /* usleep, on Linux with -std=c11 */
#endif
#include "infinity_server.h"
#include "udp.h"

#include <signal.h>
#include <stdlib.h>
#include <time.h>

enum { PLAYERS = 8 };

typedef struct Player {
    Address at;
    char id[64]; /* "": nobody */
    char name[32];
    time_t heard;
    int said; /* since they came: what this server gives points for */
} Player;

static InfinityServer *net;
static int sock;
static Player players[PLAYERS];
static volatile sig_atomic_t stop;

static void on_signal(int n) { (void)n, stop = 1; }

static void on_log(void *user, const char *line) { (void)user, printf("infinity: %s\n", line); }

static void tell_all(const char *name, const char *what) {
    char line[1300];
    snprintf(line, sizeof line, "%s%s", name, what);
    printf("%s\n", line);
    for (Player *p = players; p < players + PLAYERS; p++)
        if (p->id[0]) udp_send(sock, &p->at, "text", line);
}

/* The leaderboard "ranked" takes this server's word. Every result has a text of its own, also after a restart: one that
 * is sent twice counts once. */
static void report(const Player *p) {
    static int number;
    char match[48];
    InfinityServerResult result = {.size = sizeof result, .score = p->said};
    memcpy(result.id, p->id, sizeof result.id);
    snprintf(match, sizeof match, "%lld-%d", (long long)time(NULL), ++number);
    infinity_server_report(net, "ranked", match, &result, 1);
}

static void put_out(Player *p, const char *why) {
    char name[32];
    if (p->said) report(p);
    memcpy(name, p->name, sizeof name);
    udp_send(sock, &p->at, "out", why);
    infinity_left(net, p->id);
    p->id[0] = 0;
    tell_all(name, " left");
}

static void come_in(const Address *from, const char *pass) {
    InfinityPlayer who = {.size = sizeof who};
    Player *seat = NULL;
    switch (infinity_check(net, pass, &who)) {
    case INFINITY_OK: break;
    case INFINITY_WAIT: return; /* the game asks again in a moment */
    /* Two that only an account of the server's own can have. */
    case INFINITY_E_GONE: udp_send(sock, from, "out", "there is no account of that name"); return;
    case INFINITY_E_FULL: udp_send(sock, from, "out", "too many tries: wait a minute"); return;
    default: udp_send(sock, from, "out", "that pass is not good here"); return;
    }
    for (Player *p = players; p < players + PLAYERS; p++) {
        if (!strcmp(p->id, who.id)) { /* here already: from another place now, or they did not hear it */
            seat = p;
            break;
        }
        if (!p->id[0] && !seat) seat = p;
    }
    if (!seat) {
        udp_send(sock, from, "out", "the server is full");
        return;
    }
    int is_new = !seat->id[0];
    if (is_new) seat->said = 0;
    seat->at = *from;
    seat->heard = time(NULL);
    memcpy(seat->id, who.id, sizeof seat->id);
    memcpy(seat->name, who.name, sizeof seat->name);
    udp_send(sock, from, "in", who.name);
    if (is_new) {
        infinity_entered(net, pass);
        tell_all(who.name, " is here");
    }
}

int main(int argc, char **argv) {
    char address[256];
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc < 2 || (sock = udp_open((unsigned short)atoi(argv[1]))) < 0) return 1;
    snprintf(address, sizeof address, "http://127.0.0.1:%s", argv[1]);
    int own = argc > 2 && !strcmp(argv[argc - 1], "own");
    InfinityServerConfig config = {.size = sizeof config,
                                   .flags = own ? INFINITY_OWN_ACCOUNTS : 0,
                                   .game = "examplegame",
                                   .version = "1.0.0",
                                   .address = argc - own > 2 ? argv[2] : address,
                                   .key_file = "server.key",
                                   .log = on_log,
                                   .secret_key = getenv("SECRET_KEY")};
    if (!config.secret_key) printf("SECRET_KEY is not set, so this is no official server. infinity-dev needs none.\n");
    if (infinity_server_open(&config, &net) != INFINITY_OK) return 1;
    signal(SIGINT, on_signal);
    signal(SIGTERM, on_signal);
    printf("Open at %s\n", config.address);

    while (!stop) {
        static char d[1400];
        Address from;
        while (udp_receive(sock, &from, d, sizeof d)) {
            if (!strncmp(d, "pass ", 5)) come_in(&from, d + 5);
            for (Player *p = players; p < players + PLAYERS; p++) {
                if (!p->id[0] || !same_address(&p->at, &from)) continue;
                p->heard = time(NULL);
                if (!strncmp(d, "say ", 4)) {
                    d[1204] = 0;
                    memmove(d, d + 2, strlen(d + 2) + 1);
                    d[0] = ':';
                    p->said++;
                    tell_all(p->name, d);
                }
            }
        }
        uint32_t count = 0;
        for (Player *p = players; p < players + PLAYERS; p++) {
            if (p->id[0] && time(NULL) - p->heard > 10) put_out(p, "nothing was heard from you");
            count += p->id[0] != 0;
        }
        InfinityPlayer gone = {.size = sizeof gone};
        while (infinity_gone(net, &gone))
            for (Player *p = players; p < players + PLAYERS; p++)
                if (!strcmp(p->id, gone.id)) put_out(p, "you may no longer play here");
        /* Only a public address is taken into the list: on this computer alone, this does nothing. */
        InfinityServerInfo info = {.size = sizeof info,
                                   .players = count,
                                   .max_players = PLAYERS,
                                   .name = "Example server",
                                   .region = "eu-west"};
        infinity_announce(net, &info);
        nap();
    }
    infinity_server_close(net);
    return 0;
}