// SPDX-License-Identifier: MIT
static void game_token_test(const char *token) {
    static char inside[4096], text[2000];
    const char *rest = token;
    while (*rest && *rest != '.') rest++;
    Text t = text_in(inside, sizeof inside);
    add(&t, "nplnid1"), add(&t, rest);  // (so that read_pass reads its middle)
    CHECK(times(token, ".") == 2 && read_pass(inside, text, sizeof text) && skip(text, "{\"iss\":\"https://accounts.example-game.com\",\"sub\":\"08123456789abcd8\","));
    CHECK(contains(text, "\"iat\":1700000000,\"exp\":1700010800,") && contains(text, "\"infinity\":\"nplnid1.") && contains(text, ".SECRET-SIGNATURE\"}"));
}
