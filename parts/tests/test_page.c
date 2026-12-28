// SPDX-License-Identifier: MIT
// infinity_page.h: each state of an account, drawn into a page that only remembers, and what each press asks for.
#undef NDEBUG
#include "../include/infinity_page.h"

#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

static char seen[4096];         // what the last build had, a line each
static const char *press;       // the id that is pressed in this build
static const char *typed;       // what the player leaves in the field
static int answer, opened, played;
static uint32_t squares;

static void say(const char *kind, const char *a, const char *b) {
    size_t n = strlen(seen);
    snprintf(seen + n, sizeof seen - n, "%s %s|%s\n", kind, a, b);
}
static void heading(void *u, const char *t) { (void)u, say("heading", "", t); }
static void text(void *u, uint32_t tone, const char *t) { (void)u, say("text", (const char *[]){"normal", "dim", "ok", "warn", "error"}[tone], t); }
static void busy(void *u, const char *t) { (void)u, say("busy", "", t); }
static int button(void *u, const char *id, const char *label, uint32_t style, uint32_t enabled) {
    (void)u, (void)style, say(enabled ? "button" : "grey", id, label);
    return press && !strcmp(press, id);
}
static void field(void *u, const char *id, const char *label, const char *hint, char *t, uint32_t cap) {
    (void)u, (void)label, (void)hint;
    if (typed) snprintf(t, cap, "%s", typed);
    say("field", id, t);
}
static int ask(void *u, const char *id, const char *question, const char *yes, uint32_t style) {
    (void)u, (void)yes, (void)style, say("ask", id, question);
    return answer;
}
static void player(void *u, const char *name, const char *avatar, uint32_t tone, const char *state) {
    (void)u, (void)avatar, (void)tone, say("player", name, state);
}
static void qr(void *u, const uint8_t *s, uint32_t size) {
    (void)u;
    assert(s[0] && s[6] && !s[7] && size >= 21);   // the corner's square
    squares = size, say("qr", "", "");
}
static int open_url(void *u, const char *url) { (void)u; return opened++, say("open", "", url), 1; }
static void play(void *u) { (void)u, played++; }
static const char *german(void *u, const char *key, const char *english) {
    (void)u, (void)english;
    return strcmp(key, "infinity.sign_in") ? NULL : "Anmelden";
}

static InfinityPageUi ui = {.size = sizeof ui, .heading = heading, .text = text, .busy = busy, .button = button, .field = field, .ask = ask,
                            .qr = qr, .open_url = open_url};
static char name[32];

static int draw(const InfinityAccount *a, const char *pressed) {
    seen[0] = 0, press = pressed;
    const int what = infinity_page_draw(&ui, a, name);
    press = NULL;
    return what;
}
#define HAS(what) (strstr(seen, what) != NULL)

// what infinity_page calls, in place of the library
static InfinityAccount now;
static char called[64];
int infinity_account(Infinity *inf, InfinityAccount *out) { (void)inf; return *out = now, INFINITY_OK; }
int infinity_sign_in(Infinity *inf) { (void)inf; return strcpy(called, "in"), INFINITY_WAIT; }
int infinity_sign_in_name(Infinity *inf, const char *n) { (void)inf; return snprintf(called, sizeof called, "name %s", n), INFINITY_WAIT; }
int infinity_sign_in_cancel(Infinity *inf) { (void)inf; return strcpy(called, "cancel"), INFINITY_OK; }
int infinity_sign_out(Infinity *inf) { (void)inf; return strcpy(called, "out"), INFINITY_WAIT; }

int main(void) {
    InfinityAccount a = {.size = sizeof a};
    // signed out: one button, and no browser before it is pressed
    assert(draw(&a, NULL) == INFINITY_PAGE_NOTHING && HAS("button infinity.sign_in|Sign in") && !opened);
    assert(draw(&a, "infinity.sign_in") == INFINITY_PAGE_SIGN_IN);
    assert(draw(&a, NULL) == INFINITY_PAGE_NOTHING && HAS("busy |Getting a code...") && !HAS("infinity.sign_in"));
    // the code: the browser opens by itself, once
    a.state = INFINITY_SIGN_IN_OPEN;
    strcpy(a.code, "K7Q2-M9XD"), strcpy(a.url, "https://id.example.net/s?code=K7Q2-M9XD");
    draw(&a, NULL);
    assert(opened == 1 && HAS("heading |K7Q2-M9XD") && HAS("Open the browser again") && HAS("qr ") && squares >= 21);
    draw(&a, NULL);
    assert(opened == 1);
    draw(&a, "infinity.open");
    assert(opened == 2);
    assert(draw(&a, "infinity.cancel") == INFINITY_PAGE_CANCEL);
    // without a QR code, the address to type; the longest address still makes one
    ui.qr = NULL;
    draw(&a, NULL);
    assert(HAS("text normal|https://id.example.net/s?code=K7Q2-M9XD"));
    ui.qr = qr;
    memset(a.url, 'a', sizeof a.url - 1), memcpy(a.url, "https://", 8);
    draw(&a, NULL);
    assert(HAS("qr ") && opened == 2 && HAS("Open in the browser"));   // a sign-in this page did not start: only when pressed
    // a console: the phone is the only way. No browser, no button for one, also for a sign-in that this page started
    ui.phone = 1, squares = 0;
    memset(&a, 0, sizeof a), a.size = sizeof a;
    assert(draw(&a, "infinity.sign_in") == INFINITY_PAGE_SIGN_IN);
    a.state = INFINITY_SIGN_IN_OPEN;
    assert(draw(&a, NULL) == INFINITY_PAGE_NOTHING && HAS("heading |Sign in with your phone") && HAS("busy |Getting a code..."));
    strcpy(a.code, "K7Q2-M9XD"), strcpy(a.url, "https://id.example.net/s?code=K7Q2-M9XD");
    draw(&a, "infinity.open");
    assert(!strcmp(seen, "heading |Sign in with your phone\n"
                         "text normal|1. Point your phone's camera at this QR code.\n"
                         "qr |\n"
                         "text normal|2. Finish signing in there. Your phone shows this code too:\n"
                         "heading |K7Q2-M9XD\n"
                         "busy |Waiting for your phone. This page goes on by itself.\n"
                         "button infinity.cancel|Cancel\n") && opened == 2 && squares >= 21);
    assert(draw(&a, "infinity.cancel") == INFINITY_PAGE_CANCEL);
    ui.qr = NULL, draw(&a, NULL), ui.qr = qr;
    assert(HAS("1. Open this address on your phone:\ntext normal|https://id.example.net/s?code=K7Q2-M9XD") && opened == 2);
    ui.phone = 0;
    // it failed: why, and the button again
    memset(&a, 0, sizeof a), a.size = sizeof a, strcpy(a.message, "The sign-in was cancelled.");
    for (int i = 0; i < 2; i++) {   // the same words again are an answer too
        draw(&a, "infinity.sign_in");
        a.message[0] = 0;   // as infinity_sign_in does
        draw(&a, NULL);
        assert(HAS("busy ") && !HAS("button infinity.sign_in"));
        strcpy(a.message, "That code ran out.");
        draw(&a, NULL);
        assert(HAS("text error|That code ran out.") && HAS("button infinity.sign_in"));
    }
    // a page that cannot ask is no page; one of an older header, without what came at its end, is
    InfinityPageUi part = ui;
    part.ask = NULL;
    seen[0] = 0;
    assert(infinity_page_draw(&part, &a, name) == INFINITY_PAGE_NOTHING && !seen[0]);
    part = ui, part.size = (uint32_t)offsetof(InfinityPageUi, translate);
    assert(infinity_page_draw(&part, &a, name) == INFINITY_PAGE_NOTHING && HAS("button infinity.sign_in"));
    // a new player's gamertag: the free one first, and only one that can be one goes on
    a.state = INFINITY_CHOOSE_NAME, a.message[0] = 0, strcpy(a.name, "Dora2");
    draw(&a, NULL);
    assert(HAS("field infinity.name|Dora2") && HAS("button infinity.continue"));
    typed = "a b";
    assert(draw(&a, "infinity.continue") == INFINITY_PAGE_NOTHING && HAS("grey infinity.continue"));
    typed = "Dora_X";
    assert(draw(&a, "infinity.continue") == INFINITY_PAGE_NAME && !strcmp(name, "Dora_X"));
    typed = NULL, strcpy(a.message, "Dora_X is taken.");
    draw(&a, NULL);
    assert(HAS("field infinity.name|Dora_X") && HAS("text error|Dora_X is taken."));   // what they typed stays
    // signed in; without a network; held
    a.state = INFINITY_SIGNED_IN, a.online = 1, a.message[0] = 0, strcpy(a.name, "Dora_X");
    draw(&a, NULL);
    assert(HAS("heading |Dora_X") && !HAS("infinity.play"));
    ui.player = player, ui.play = play;
    draw(&a, "infinity.play");
    assert(HAS("player Dora_X|") && played == 1);
    a.online = 0;
    draw(&a, NULL);
    assert(HAS("player Dora_X|The server doesn't answer. Check your connection."));
    a.state = INFINITY_ACCOUNT_HELD, strcpy(a.message, "This game is still in test.");
    draw(&a, NULL);
    assert(HAS("player Dora_X|This game is still in test.") && !HAS("infinity.play") && HAS("infinity.sign_out"));
    // signing out is asked about; leaving the page forgets the question
    a.state = INFINITY_SIGNED_IN, a.message[0] = 0, a.online = 1;
    assert(draw(&a, "infinity.sign_out") == INFINITY_PAGE_NOTHING && HAS("ask infinity.ask|Sign out of Dora_X?"));
    ui.opened = 1, draw(&a, NULL), ui.opened = 0;
    assert(!HAS("ask "));
    draw(&a, "infinity.sign_out");
    answer = -1;
    assert(draw(&a, NULL) == INFINITY_PAGE_NOTHING);
    answer = 0, draw(&a, NULL);
    assert(!HAS("ask "));
    draw(&a, "infinity.sign_out");
    answer = 1;
    assert(draw(&a, NULL) == INFINITY_PAGE_SIGN_OUT);
    answer = 0;
    // a translation, and English where there is none
    memset(&a, 0, sizeof a), a.size = sizeof a, ui.translate = german;
    draw(&a, NULL);
    assert(HAS("|Anmelden") && HAS("|Welcome to Infinity!"));
    // infinity_page: every press becomes the library's call
    now = a, press = "infinity.sign_in", infinity_page(NULL, &ui);
    assert(!strcmp(called, "in"));
    now.state = INFINITY_SIGN_IN_OPEN, press = "infinity.cancel", infinity_page(NULL, &ui);
    assert(!strcmp(called, "cancel"));
    now.state = INFINITY_CHOOSE_NAME, typed = "Eve-1", press = "infinity.continue", infinity_page(NULL, &ui);
    assert(!strcmp(called, "name Eve-1"));
    now.state = INFINITY_SIGNED_IN, answer = 1, press = "infinity.sign_out", infinity_page(NULL, &ui);
    assert(!strcmp(called, "out"));
    printf("test_page: OK\n");
    return 0;
}
