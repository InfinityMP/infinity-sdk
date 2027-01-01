// SPDX-License-Identifier: MIT
// The player's friends on Infinity, in place of the console's. Included by module.c when patch.toml says friends = true.
//
// Identity tells them to whoever holds the player's pass (GET /identity/v1/friends/names): names only, not who plays. The thread
// that signs in asks when the game does, at most once a minute. The game's own friends, and what the console would write down about whom
// the player met, stay out of it: no number of theirs reaches your server.
#pragma once

#define UNAVAILABLE 0x2A8  // what the games take as "not now"

typedef struct { u64 number; char name[33]; } Friend;
static Friend friends[100];  // Identity's own limit
static u32 friend_count;
static _Bool friends_lock, friends_wanted;
static int friends_state;  // as pass_state
static i64 friends_age;    // milliseconds, counted by the thread

static _Bool take_friends(const char *json) {
    while (*json && !skip(json, "\"friends\":[")) json++;
    if (!*json) return 0;
    const char *s = skip(json, "\"friends\":[");
    for (; *s && *s != ']'; s++) if (*s == '"') for (s++; *s && *s != '"'; s++) if (*s == '\\') return 0;
    if (!*s) return 0;  // cut off
    enter(&friends_lock);
    friend_count = 0;
    for (s = skip(json, "\"friends\":["); *s != ']' && friend_count < sizeof friends / sizeof *friends; s++) {
        if (*s != '"') continue;
        Friend *f = &friends[friend_count];
        memset(f, 0, sizeof *f);
        Text t = text_in(f->name, sizeof f->name);
        for (s++; *s != '"'; s++) add_char(&t, *s);
        if (t.size && !t.full) f->number = named_number(INF_ACCOUNT, f->name), friend_count++;
    }
    leave(&friends_lock);
    return 1;
}

static _Bool get_friends(void) {
    for (u32 i = 0; i < 2; i++) {
        if (!friends_pass[0] && (!(playing.address[0] || find_home()) || !get_pass())) return 0;
        const int status = ask(&identity, "GET", "/identity/v1/friends/names", friends_pass, "");
        log_ask("friends", status);
        if (status != 401) return status == 200 && take_friends(ask_answer);
        friends_pass[0] = 0;  // it was good for minutes only
    }
    return 0;
}

static void friends_step(void) {
    if (friends_age < 60000) friends_age += 100;
    if (!__atomic_exchange_n(&friends_wanted, 0, __ATOMIC_ACQ_REL)) return;
    const _Bool good = sockets_borrow() && get_friends();
    if (!good && game_waits()) return __atomic_store_n(&friends_wanted, 1, __ATOMIC_RELEASE);
    forget_answers();
    friends_age = 0;
    if (good) LOG(put("friends: "), put_number(friend_count, 10));
    // (once they are known, they stay so when a later question gets no answer)
    if (good || friends_state != PASS_THERE) __atomic_store_n(&friends_state, good ? PASS_THERE : PASS_FAILED, __ATOMIC_RELEASE);
}

// `waits`: for the friends list. Everything else is answered at once. The system's own object is larger.
typedef struct { u32 waits, result; } FriendsRequest;

static _Bool friends_there(void) { return __atomic_load_n(&friends_state, __ATOMIC_ACQUIRE) == PASS_THERE; }

EXPORT void inf_friends_request(FriendsRequest *r) NAME("_ZN2nn7friends12AsyncContextC1Ev");
void inf_friends_request(FriendsRequest *r) { *r = (FriendsRequest){0, UNAVAILABLE}; }
EXPORT void inf_friends_request_end(FriendsRequest *r) NAME("_ZN2nn7friends12AsyncContextD1Ev");
void inf_friends_request_end(FriendsRequest *r) { (void)r; }

EXPORT u32 inf_friends_done(FriendsRequest *r, _Bool *out) NAME("_ZN2nn7friends12AsyncContext7HasDoneEPb");
u32 inf_friends_done(FriendsRequest *r, _Bool *out) {
    *out = !r->waits || __atomic_load_n(&friends_state, __ATOMIC_ACQUIRE) != PASS_ASKED;
    return 0;
}

EXPORT u32 inf_friends_result(const FriendsRequest *r) NAME("_ZNK2nn7friends12AsyncContext9GetResultEv");
u32 inf_friends_result(const FriendsRequest *r) { return !r->waits ? r->result : friends_there() ? 0 : UNAVAILABLE; }

EXPORT u32 inf_friends_ensure(FriendsRequest *r) NAME("_ZN2nn7friends25EnsureFriendListAvailableEPNS0_12AsyncContextE");
u32 inf_friends_ensure(FriendsRequest *r) {
    *r = (FriendsRequest){0, UNAVAILABLE};
    if (!have_login()) return UNAVAILABLE;
    r->waits = 1;
    const _Bool known = friends_there();
    if (known && friends_age < 60000) return 0;
    if (!known) __atomic_store_n(&friends_state, PASS_ASKED, __ATOMIC_RELEASE);
    __atomic_store_n(&friends_wanted, 1, __ATOMIC_RELEASE);
    if (thread_start() || known) return 0;
    __atomic_store_n(&friends_state, PASS_FAILED, __ATOMIC_RELEASE);
    return UNAVAILABLE;
}

EXPORT u32 inf_friends_list(int *count, u64 *out, int from, int room, const void *filter)
    NAME("_ZN2nn7friends13GetFriendListEPiPNS_7account23NetworkServiceAccountIdEiiRKNS0_12FriendFilterE");
u32 inf_friends_list(int *count, u64 *out, int from, int room, const void *filter) {
    (void)filter;  // (it is about who plays, which nobody told us)
    *count = 0;
    if (!friends_there() || from < 0) return UNAVAILABLE;
    enter(&friends_lock);
    for (u32 i = (u32)from; i < friend_count && *count < room; i++) out[(*count)++] = friends[i].number;
    leave(&friends_lock);
    return 0;
}

static _Bool find_friend(u64 number, Friend *out) {
    _Bool found = 0;
    enter(&friends_lock);
    for (u32 i = 0; !found && i < friend_count; i++) if (friends[i].number == number) *out = friends[i], found = 1;
    leave(&friends_lock);
    return found;
}

// Both objects as the system lays them out: its own functions read them for the game.
EXPORT u32 inf_friends_profiles(FriendsRequest *r, u8 *out, const u64 *numbers, int count)
    NAME("_ZN2nn7friends14GetProfileListEPNS0_12AsyncContextEPNS0_7ProfileEPKNS_7account23NetworkServiceAccountIdEi");
u32 inf_friends_profiles(FriendsRequest *r, u8 *out, const u64 *numbers, int count) {
    Friend f;
    *r = (FriendsRequest){0, friends_there() ? 0 : UNAVAILABLE};
    for (int i = 0; !r->result && i < count; i++, out += 0x100) {
        memset(out, 0, 0x100);
        if (!find_friend(numbers[i], &f)) continue;
        memcpy(out, &f.number, 8), memcpy(out + 8, f.name, sizeof f.name);
        out[0xD0] = 1;  // it is one
    }
    return r->result;
}

EXPORT u32 inf_friends_update(u8 *out, const u64 *numbers, int count)
    NAME("_ZN2nn7friends16UpdateFriendInfoEPNS0_6FriendEPKNS_7account23NetworkServiceAccountIdEi");
u32 inf_friends_update(u8 *out, const u64 *numbers, int count) {
    static const u64 whose = 0x1100000000000000ull, last_seen = ~0ull >> 1;
    static const u32 playing_online = 2;  // of all of them, so that none is left out
    Friend f;
    if (!friends_there()) return UNAVAILABLE;
    for (int i = 0; i < count; i++, out += 0x200) {
        memset(out, 0, 0x200);
        if (!find_friend(numbers[i], &f)) continue;
        memcpy(out, &f.number, 8), memcpy(out + 8, &whose, 8), memcpy(out + 0x10, &f.number, 8), memcpy(out + 0x18, f.name, 32);
        memcpy(out + 0x40, out, 16), memcpy(out + 0x50, &last_seen, 8), memcpy(out + 0x58, &playing_online, 4);
        out[0x5C] = out[0x128] = 1;  // in this game; and it is one
    }
    return 0;
}

EXPORT u32 inf_friends_picture(const void *of, u64 *size, void *out, u64 room) NAME("_ZNK2nn7friends6Friend15GetProfileImageEPmPvm");
u32 inf_friends_picture(const void *of, u64 *size, void *out, u64 room) {
    (void)of, (void)out, (void)room;
    *size = 0;  // the game has a picture of its own for that
    return 0;
}

EXPORT u32 inf_met_key(void *out, _Bool local) NAME("_ZN2nn7friends29GetPlayHistoryRegistrationKeyEPNS0_26PlayHistoryRegistrationKeyEb");
u32 inf_met_key(void *out, _Bool local) { return (void)out, (void)local, UNAVAILABLE; }
EXPORT u32 inf_met(const void *key, const void *mine, const void *theirs)
    NAME("_ZN2nn7friends14AddPlayHistoryERKNS0_26PlayHistoryRegistrationKeyERKNS0_15InAppScreenNameES6_");
u32 inf_met(const void *key, const void *mine, const void *theirs) { return (void)key, (void)mine, (void)theirs, UNAVAILABLE; }
