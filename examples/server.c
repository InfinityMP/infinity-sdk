/* The parts of a game's server that touch the network. The game brings its own connections and players. */
#include "infinity_server.h"

#include <stdio.h>

static InfinityServer *net;

int server_start(void) {
    InfinityServerConfig config = {.size = sizeof config,
                                   .game = "examplegame",
                                   .version = "1.0.0",
                                   .address = "https://play.example.net:7000",
                                   .key_file = "server.key"};
    return infinity_server_open(&config, &net);
}

/* A client connected and sent the pass its game got from infinity_server_pass. Returns 1 to let it in. */
int server_client(const char *pass, InfinityPlayer *who) {
    who->size = sizeof *who;
    if (infinity_check(net, pass, who) != INFINITY_OK) return 0;
    infinity_entered(net, pass);
    printf("%s is in\n", who->name);
    return 1;
}

/* Every second or so. kick is the game's own. */
void server_tick(uint32_t players, void (*kick)(const char *id)) {
    InfinityPlayer gone = {.size = sizeof gone};
    infinity_announce(net, "Example server", "eu-west", players, 64);
    while (infinity_gone(net, &gone)) kick(gone.id);
}
