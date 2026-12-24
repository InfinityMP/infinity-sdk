// SPDX-License-Identifier: MIT
// For this kit's own tests, and an example: the game's server wants a JSON Web Token. The signature of the token itself is
// empty, because what counts is the pass inside, which the server checks.
#pragma once
#include "infinity_switch.h"

static u32 game_token(const Pass *pass, char *out, u32 room) {
    static const char head[] = "{\"alg\":\"RS256\",\"typ\":\"JWT\"}";
    static const u8 no_signature[256];
    char made[24];
    if (!json_value(pass->claims, "iat", made, sizeof made)) return 0;
    Text t = text_in(pass->work, pass->work_size);
    add(&t, "{\"iss\":\"https://accounts.example-game.com\",\"sub\":\""), add_number(&t, account_number(pass->uid), 16, 16);
    add(&t, "\",\"iat\":"), add(&t, made), add(&t, ",\"exp\":"), add_number(&t, number_of(made) + 3 * 3600, 10, 1);
    add(&t, ",\"infinity\":\""), add(&t, pass->text), add(&t, "\"}");
    Text o = text_in(out, room);
    add_base64(&o, (const u8 *)head, sizeof head - 1), add_char(&o, '.');
    add_base64(&o, (const u8 *)pass->work, t.size), add_char(&o, '.');
    add_base64(&o, no_signature, sizeof no_signature);
    return t.full || o.full ? 0 : o.size;
}
