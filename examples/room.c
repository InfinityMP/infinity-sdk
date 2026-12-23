/* A whole online game in one file: sign in, host or join by code, and tell each other things.
 *     room host            opens a room and prints its code
 *     room join <code>     joins it. "f.Ann" in place of the code joins the friend Ann, wherever she plays */
#define _DEFAULT_SOURCE /* usleep, on Linux with -std=c11 */
#include "infinity.h"

#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#define nap() Sleep(16)
#else
#include <unistd.h>
#define nap() usleep(16000)
#endif

int main(int argc, char **argv) {
    /* The id is enough for infinity-dev. On a real network a game has its app key here: "app_examplegame_..." */
    InfinityConfig config = {.size = sizeof config, .app_key = "examplegame", .version = "1.0.0", .data_folder = "."};
    Infinity *inf;
    int started = 0;
    setvbuf(stdout, NULL, _IONBF, 0);
    if (argc < 2 || infinity_open(&config, &inf) != INFINITY_OK) return 1;
    for (;;) {
        InfinityEvent e = {.size = sizeof e};
        while (infinity_poll(inf, &e)) {
            if (e.kind == INFINITY_EV_ACCOUNT) {
                InfinityAccount me = {.size = sizeof me};
                infinity_account(inf, &me);
                if (me.message[0]) return printf("%s\n", me.message);
                if (me.state == INFINITY_SIGNED_OUT) infinity_sign_in(inf);
                if (me.state == INFINITY_SIGN_IN_OPEN) printf("Open %s and check it shows %s\n", me.url, me.code);
                if (me.state == INFINITY_CHOOSE_NAME) infinity_sign_in_name(inf, me.name);
                if (me.state == INFINITY_SIGNED_IN && !started++) {
                    InfinityRoomInfo room = {.size = sizeof room, .max_players = 4, .name = me.name};
                    if (argc > 2) infinity_join(inf, argv[2]);
                    else infinity_host(inf, &room);
                }
            }
            if (e.kind == INFINITY_EV_ROOM) {
                InfinityRoom room = {.size = sizeof room};
                infinity_room(inf, &room);
                if (room.state == INFINITY_ROOM_HOSTING) printf("Room open. Code: %s\n", room.code);
                if (e.error) printf("%s\n", e.text);
            }
            if (e.kind == INFINITY_EV_PEER_JOINED) {
                printf("%s is here\n", e.name);
                infinity_send(inf, e.peer, "hello", 5);
            }
        }
        char text[INFINITY_MAX_PACKET + 1];
        uint32_t from;
        for (int n; (n = infinity_receive(inf, &from, text, INFINITY_MAX_PACKET)) > 0;)
            printf("player %u: %.*s\n", (unsigned)from, n, text);
        nap();
    }
}
