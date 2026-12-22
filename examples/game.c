/* A tiny game with a socket and a protocol of its own. It knows netplay.h (game_netplay.c) and no network by name: with
 * a plugin it plays online, and without one on the local network, with the same code.
 *
 *   game host [plugin]              opens a room
 *   game join [plugin]              finds a room, and gets in
 *                                   (the plugin may also come from a launcher, in NETPLAY_PROVIDER)
 *   game join <address> <port>      on the local network
 */
#ifdef _WIN32
#define _CRT_SECURE_NO_WARNINGS /* sscanf */
#else
#define _DEFAULT_SOURCE /* usleep */
#endif
#include "netplay.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <winsock2.h>
#include <windows.h>
#define pause_ms(n) Sleep(n)
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <sys/socket.h>
#include <unistd.h>
#define pause_ms(n) usleep((n) * 1000)
#endif

/* What game_netplay.c adds. */
int netplay_load(const char *library, uint16_t port);
int netplay_send(const uint8_t *data, uint32_t length, NetplayAddress to);
int netplay_receive(uint8_t *out, uint32_t cap, NetplayAddress *from);
int netplay_search(uint32_t request);
void netplay_hosting(const NetplayRoom *room);
int netplay_admit(NetplayAddress from, char name[48]);
void netplay_tick(void);
void netplay_stop(void);

/* ---- The game's own network code, as it always was. ------------------------------------------------------------- */

static int sock;

static uint16_t open_socket(void) {
    struct sockaddr_in a = {.sin_family = AF_INET};
#ifdef _WIN32
    WSADATA w;
    WSAStartup(MAKEWORD(2, 2), &w);
    int size = sizeof a;
#else
    socklen_t size = sizeof a;
#endif
    sock = (int)socket(AF_INET, SOCK_DGRAM, 0);
    bind(sock, (struct sockaddr *)&a, sizeof a);
    getsockname(sock, (struct sockaddr *)&a, &size);
#ifdef _WIN32
    u_long on = 1;
    ioctlsocket(sock, FIONBIO, &on);
#else
    fcntl(sock, F_SETFL, O_NONBLOCK);
#endif
    return ntohs(a.sin_port);
}

int game_socket_send(const uint8_t *data, uint32_t length, NetplayAddress to) {
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(to.port)};
    memcpy(&a.sin_addr, to.ip, 4);
    return sendto(sock, (const char *)data, (int)length, 0, (struct sockaddr *)&a, sizeof a) >= 0;
}

int game_socket_receive(uint8_t *out, uint32_t cap, NetplayAddress *from) {
    struct sockaddr_in a;
#ifdef _WIN32
    int size = sizeof a;
#else
    socklen_t size = sizeof a;
#endif
    int n = (int)recvfrom(sock, (char *)out, (int)cap, 0, (struct sockaddr *)&a, &size);
    if (n < 0) return 0;
    memcpy(from->ip, &a.sin_addr, 4);
    from->port = ntohs(a.sin_port);
    from->zero = 0;
    return n;
}

/* ---- The game. -------------------------------------------------------------------------------------------------- */

static NetplayAddress host; /* port 0: no room yet */
static int asked, over;

void game_connect(NetplayAddress to) {
    host = to;
    asked = 0;
}
void game_show_rooms(const NetplayRoom *rooms, uint32_t count) {
    printf("%u rooms\n", count);
    if (count > 0 && host.port == 0) {
        printf("into %s's room, %u of %u players\n", rooms[0].name, rooms[0].players, rooms[0].max_players);
        game_connect(rooms[0].host);
    }
}
void game_connect_failed(uint32_t why) {
    printf("could not get in, or the room is gone (%u)\n", why);
    over = 1;
}

void game_log(const char *line) {
    printf("  [%s]\n", line);
}

int main(int argc, char **argv) {
    int hosting = argc > 1 && strcmp(argv[1], "host") == 0;
    if (argc < 2) return puts("game host|join [plugin | address port]"), 2;
    uint16_t port = open_socket();
    if (argc == 4) {
        unsigned a, b, c, d;
        if (sscanf(argv[2], "%u.%u.%u.%u", &a, &b, &c, &d) != 4) return 2;
        host = (NetplayAddress){{(uint8_t)a, (uint8_t)b, (uint8_t)c, (uint8_t)d}, (uint16_t)atoi(argv[3]), 0};
    } else if (!netplay_load(argc == 3 ? argv[2] : NULL, port)) {
        puts("no plugin: the local network only");
    }
    printf("%s, port %u\n", hosting ? "hosting" : "joining", port);
    fflush(stdout);
    for (int frame = 0; frame < 6000 && !over; frame++, pause_ms(10)) {
        uint8_t data[1024];
        NetplayAddress from;
        netplay_tick();
        if (hosting && frame == 0) {
            NetplayRoom room = {.size = sizeof room, .players = 1, .max_players = 4, .name = "example"};
            netplay_hosting(&room);
        }
        if (!hosting && host.port == 0 && frame % 100 == 0) netplay_search((uint32_t)frame);
        if (!hosting && host.port != 0 && asked++ % 50 == 0) netplay_send((const uint8_t *)"let me in", 9, host);
        for (int n; (n = netplay_receive(data, sizeof data - 1, &from)) > 0;) {
            data[n] = 0;
            printf("%d.%d.%d.%d says: %s\n", from.ip[0], from.ip[1], from.ip[2], from.ip[3], (char *)data);
            if (hosting && strcmp((char *)data, "let me in") == 0) {
                char name[48] = "stranger", hello[80];
                if (!netplay_admit(from, name)) continue;
                netplay_send((uint8_t *)hello, (uint32_t)snprintf(hello, sizeof hello, "welcome, %s", name), from);
            } else if (!hosting) {
                netplay_send((const uint8_t *)"thanks, bye", 11, from);
                over = 1;
            } else if (strcmp((char *)data, "thanks, bye") == 0) {
                over = 1;
            }
            fflush(stdout);
        }
    }
    for (int n = 0; n < 20; n++, pause_ms(10)) netplay_tick();
    netplay_stop();
    return 0;
}
