/* A game that plays on servers. server.c is the other side.
 *
 *   client [address]     without one, the player's choice in the Launcher, or the first server in the list
 *   client <address> <name> <PIN> [new]
 *                        with an account of that server's own, if it keeps any. A real game asks for these on its screen */
#ifdef _WIN32
#define _CRT_SECURE_NO_WARNINGS
#else
#define _DEFAULT_SOURCE /* usleep, on Linux with -std=c11 */
#endif
#include "infinity.h"
#include "udp.h"

#include <time.h>

/* "https://play.example.net:7000", as an address to send to. */
static int look_up(const char *address, Address *out) {
    char host[256] = "", port[8] = "";
    struct addrinfo want = {.ai_family = AF_INET, .ai_socktype = SOCK_DGRAM}, *all;
    if (sscanf(address, "%*[a-z]://%255[^:]:%7[0-9]", host, port) != 2 || getaddrinfo(host, port, &want, &all)) return 0;
    memcpy(out, all->ai_addr, sizeof *out);
    freeaddrinfo(all);
    return 1;
}

int main(int argc, char **argv) {
    InfinityConfig config = {.size = sizeof config, .app_key = "examplegame", .version = "1.0.0", .data_folder = "."};
    Infinity *inf;
    char address[256] = "";
    int own = argc > 3, in = 0, sock = udp_open(0), found = 0;
    time_t last = 0;
    Address at;
    setvbuf(stdout, NULL, _IONBF, 0);
    if (own) config.flags = INFINITY_OWN_ACCOUNTS;
    if (sock < 0 || infinity_open(&config, &inf) != INFINITY_OK) return 1;
    if (argc > 1) snprintf(address, sizeof address, "%s", argv[1]);
    else infinity_browse(inf);
    if (own && infinity_own_sign_in(inf, address, argv[2], argv[3], argc > 4) != INFINITY_WAIT) return 1;

    for (;;) {
        InfinityEvent e = {.size = sizeof e};
        while (infinity_poll(inf, &e)) {
            if (e.kind == INFINITY_EV_ACCOUNT && !own) {
                InfinityAccount me = {.size = sizeof me};
                infinity_account(inf, &me);
                if (me.state == INFINITY_SIGNED_OUT) printf("Sign in with the Infinity Launcher first.\n");
                if (me.state == INFINITY_ACCOUNT_HELD) printf("%s\n", me.message);
            }
            if (e.kind == INFINITY_EV_PLAY) snprintf(address, sizeof address, "%s", e.text);
            if (e.kind == INFINITY_EV_LISTINGS && !address[0]) {
                InfinityListing all[32] = {{.size = sizeof all[0]}};
                int n = infinity_listings(inf, all, 32);
                for (int i = 0; i < n && i < 32 && !address[0]; i++)
                    if (all[i].kind == INFINITY_LISTING_SERVER && all[i].compatible)
                        snprintf(address, sizeof address, "%s", all[i].address);
                if (!address[0]) printf("No server is open.\n");
            }
            if (e.kind == INFINITY_EV_SCORES && !e.error) {
                InfinityScore rows[3] = {{.size = sizeof rows[0]}};
                int n = infinity_scores(inf, rows, 3, NULL);
                for (int i = 0; i < n && i < 3; i++)
                    printf("%u. %s, %lld said\n", rows[i].place, rows[i].name, (long long)rows[i].score);
            }
            if (e.kind == INFINITY_EV_PASS && e.error) printf("No pass for %s: %d\n", e.text, (int)e.error);
        }
        if (address[0] && !found && !(found = look_up(address, &at))) return 1;
        if (found && time(NULL) != last) { /* once a second */
            char pass[INFINITY_MAX_PASS];
            last = time(NULL);
            if (in) udp_send(sock, &at, "here", "");
            else if (infinity_server_pass(inf, address, pass, sizeof pass) == INFINITY_OK)
                udp_send(sock, &at, "pass", pass);
        }
        static char d[1400];
        Address from;
        while (udp_receive(sock, &from, d, sizeof d)) {
            if (!found || !same_address(&from, &at)) continue;
            if (!strncmp(d, "in ", 3) && !in++) {
                printf("In, as %s\n", d + 3);
                infinity_scores_ask(inf, "ranked", INFINITY_SCORES_ALL, 1, 3);
                udp_send(sock, &at, "say", "hello");
            }
            if (!strncmp(d, "text ", 5)) printf("%s\n", d + 5);
            if (!strncmp(d, "out ", 4)) {
                printf("Out: %s\n", d + 4);
                infinity_close(inf);
                return 0;
            }
        }
        nap();
    }
}