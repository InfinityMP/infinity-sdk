// SPDX-License-Identifier: MIT
#define TEST_NAME "lobby.example-game.com"
#define TEST_PORT 443

static void game_tests(void) {
    void *out;
    CHECK(!inf_address_info(TEST_NAME, 0, 0, &out) && same(asked_name, "203.0.113.20"));
    CHECK(!inf_address_info("nat2.example-game.com", 0, 0, &out) && same(asked_name, "198.51.100.2"));
    CHECK(inf_address_info("nat3.example-game.com", 0, 0, &out) == 4);
    CHECK(!try_connect(1, INF_SERVER_IP, 443) && reached.port == INF_SERVER_PORT && !try_connect(1, INF_SERVER_IP, 44301) && reached.port == 44301);
    CHECK(try_connect(1, SECOND, 443) == -1);
    static const struct { Endpoint to; u16 port; } asked[] = {{{FIRST, PORT}, 44300}, {{FIRST, OTHER_PORT}, 44301}, {{SECOND, PORT}, 44302}, {{SECOND, OTHER_PORT}, 44303}};
    u8 a[16], data[16];
    for (u32 i = 0; i < 4; i++) {
        make_address(a, asked[i].to);
        CHECK(inf_send_to(5, "hello", 5, 0, a, 16) == 5 && reached.ip == INF_SERVER_IP && reached.port == asked[i].port);
        incoming_from = (Endpoint){INF_SERVER_IP, asked[i].port};
        u32 size = 16;
        Endpoint seen;
        CHECK(inf_receive_from(5, data, 16, 0, a, &size) == 16 && read_address(a, size, &seen) && seen.ip == asked[i].to.ip && seen.port == asked[i].to.port);
        CHECK(data[12] == 198 && data[13] == 51 && data[14] == 100 && data[15] == (asked[i].to.ip & 255));
    }
}
