/* SPDX-License-Identifier: MIT
 *
 * infinity_load.h: infinity.h for a mod, or for a game that also starts without the library. Nothing is linked: the
 * library is infinity.dll or libinfinity.so in a file beside you, and is looked for while the game runs.
 *
 *     #include "infinity_load.h"                     in place of infinity.h, in one source file
 *     void *library = dlopen(path, RTLD_NOW);        on Windows, LoadLibraryA(path)
 *     if (infinity_load(library, find)) ...          and from here on every function is there, by its usual name
 *
 * find is dlsym itself; on Windows, a function of yours around GetProcAddress:
 *     void *find(void *library, const char *name) { return (void *)GetProcAddress((HMODULE)library, name); }
 *
 * A mod that is loaded again while the game runs can keep its Infinity * and the library, and load them here again.
 *
 * Where a program can load nothing, as on the PS5 (ps5/README.md), the library is linked into it: define INFINITY_LINKED,
 * and the same code works. infinity_load then says 1, whatever it is given. */
#ifndef INFINITY_LOAD_H
#define INFINITY_LOAD_H

#include "infinity.h"

#ifdef INFINITY_LINKED
static inline int infinity_load(void *library, void *(*find)(void *library, const char *name)) {
    (void)library, (void)find;
    return 1;
}
#else

#define INFINITY_FUNCTIONS(F) \
    F(open) F(close) F(version) F(poll) \
    F(account) F(sign_in) F(sign_in_name) F(sign_in_cancel) F(sign_out) F(own_sign_in) \
    F(friends) F(friend_add) F(friend_remove) F(invite) F(invites) F(invite_dismiss) \
    F(activity_detail) F(call_friends) F(discord) \
    F(browse) F(listings) F(host) F(join) F(leave) F(room) F(peers) F(kick) F(let_back) \
    F(send) F(receive) F(use_socket) F(inbound) F(outbound) F(next) \
    F(server_pass) F(playing_on) F(report) F(scores_ask) F(scores)

#ifdef __cplusplus
#define INFINITY_TYPE(name) decltype(&infinity_##name)
#else
#define INFINITY_TYPE(name) __typeof__(&infinity_##name)
#endif

static struct {
#define INFINITY_FUNCTION(name) INFINITY_TYPE(name) name;
    INFINITY_FUNCTIONS(INFINITY_FUNCTION)
#undef INFINITY_FUNCTION
} infinity_loaded;

/* 1, or 0 when there is no library, or one that is older than this header. Then call none of its functions. */
static int infinity_load(void *library, void *(*find)(void *library, const char *name)) {
    void *at;
    if (!library) return 0;
#define INFINITY_FUNCTION(name) \
    if (!(at = find(library, "infinity_" #name))) return 0; \
    infinity_loaded.name = (INFINITY_TYPE(name))at;
    INFINITY_FUNCTIONS(INFINITY_FUNCTION)
#undef INFINITY_FUNCTION
    return 1;
}

#define infinity_open infinity_loaded.open
#define infinity_close infinity_loaded.close
#define infinity_version infinity_loaded.version
#define infinity_poll infinity_loaded.poll
#define infinity_account infinity_loaded.account
#define infinity_sign_in infinity_loaded.sign_in
#define infinity_sign_in_name infinity_loaded.sign_in_name
#define infinity_sign_in_cancel infinity_loaded.sign_in_cancel
#define infinity_sign_out infinity_loaded.sign_out
#define infinity_own_sign_in infinity_loaded.own_sign_in
#define infinity_friends infinity_loaded.friends
#define infinity_friend_add infinity_loaded.friend_add
#define infinity_friend_remove infinity_loaded.friend_remove
#define infinity_invite infinity_loaded.invite
#define infinity_activity_detail infinity_loaded.activity_detail
#define infinity_call_friends infinity_loaded.call_friends
#define infinity_discord infinity_loaded.discord
#define infinity_invites infinity_loaded.invites
#define infinity_invite_dismiss infinity_loaded.invite_dismiss
#define infinity_browse infinity_loaded.browse
#define infinity_listings infinity_loaded.listings
#define infinity_host infinity_loaded.host
#define infinity_join infinity_loaded.join
#define infinity_leave infinity_loaded.leave
#define infinity_room infinity_loaded.room
#define infinity_peers infinity_loaded.peers
#define infinity_kick infinity_loaded.kick
#define infinity_let_back infinity_loaded.let_back
#define infinity_send infinity_loaded.send
#define infinity_receive infinity_loaded.receive
#define infinity_use_socket infinity_loaded.use_socket
#define infinity_inbound infinity_loaded.inbound
#define infinity_outbound infinity_loaded.outbound
#define infinity_next infinity_loaded.next
#define infinity_server_pass infinity_loaded.server_pass
#define infinity_playing_on infinity_loaded.playing_on
#define infinity_report infinity_loaded.report
#define infinity_scores_ask infinity_loaded.scores_ask
#define infinity_scores infinity_loaded.scores

#endif /* INFINITY_LINKED */
#endif
