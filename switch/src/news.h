// SPDX-License-Identifier: MIT
// The news that the console gets for a game from Nintendo, replaced by folders with one file that says there are none. Included by
// module.c when patch.toml has `news`. For games that don't go online without any: a console that can't reach Nintendo has none.
#pragma once

#define NEWS_NONE (122 | 80 << 9)  // 2122-0080, "not found"
#define NEWS_FILE "none.txt"

static const char *const news_folders[] = {INF_NEWS};
static const char news_text[] = INF_NEWS_TEXT;
static const u8 news_digest[16] = {INF_NEWS_DIGEST};
static _Bool news_mounted;

typedef struct { char name[32]; i64 size; u8 digest[16]; } NewsEntry;
_Static_assert(sizeof(NewsEntry) == 0x38, "as the system has it");
typedef struct { u32 result; int status; i64 size; } NewsProgress;  // the system's own object is larger

// What follows the name of one of the folders at the start of `s`. NULL: it is none of them.
static const char *news_folder(const char *s) {
    for (u32 i = 0; active && i < INF_NEWS_COUNT; i++) {
        const char *after = skip(s, news_folders[i]);
        if (after && (!*after || *after == '/')) return after;
    }
    return 0;
}

EXPORT void inf_news_start(void) NAME("_ZN2nn4bcat10InitializeEv");
void inf_news_start(void) {}
EXPORT u32 inf_news_mount(void) NAME("_ZN2nn4bcat25MountDeliveryCacheStorageEv");
u32 inf_news_mount(void) { return (news_mounted = active) ? 0 : NEWS_NONE; }
EXPORT void inf_news_unmount(void) NAME("_ZN2nn4bcat27UnmountDeliveryCacheStorageEv");
void inf_news_unmount(void) { news_mounted = 0; }

EXPORT u32 inf_news_list(int *count, char (*out)[32], int room) NAME("_ZN2nn4bcat31EnumerateDeliveryCacheDirectoryEPiPNS0_13DirectoryNameEi");
u32 inf_news_list(int *count, char (*out)[32], int room) {
    *count = 0;
    if (!news_mounted) return NEWS_NONE;
    for (; *count < room && *count < INF_NEWS_COUNT; ++*count) {
        memset(out[*count], 0, 32);
        Text t = text_in(out[*count], 32);
        add(&t, news_folders[*count]);
    }
    return 0;
}

// A folder that the game has open. 0: closed. 1: nothing read of it. 2: read.
EXPORT void inf_news_folder(u64 *self) NAME("_ZN2nn4bcat22DeliveryCacheDirectoryC1Ev");
void inf_news_folder(u64 *self) { *self = 0; }
EXPORT void inf_news_folder_end(u64 *self) NAME("_ZN2nn4bcat22DeliveryCacheDirectoryD1Ev");
void inf_news_folder_end(u64 *self) { *self = 0; }
EXPORT void inf_news_folder_close(u64 *self) NAME("_ZN2nn4bcat22DeliveryCacheDirectory5CloseEv");
void inf_news_folder_close(u64 *self) { *self = 0; }
EXPORT u32 inf_news_folder_open(u64 *self, const char *name) NAME("_ZN2nn4bcat22DeliveryCacheDirectory4OpenEPKc");
u32 inf_news_folder_open(u64 *self, const char *name) {
    const char *after = news_folder(name);
    if (!news_mounted || !after || *after) return NEWS_NONE;
    *self = 1;
    return 0;
}
EXPORT u32 inf_news_folder_read(u64 *self, int *count, NewsEntry *out, int room)
    NAME("_ZN2nn4bcat22DeliveryCacheDirectory4ReadEPiPNS0_27DeliveryCacheDirectoryEntryEi");
u32 inf_news_folder_read(u64 *self, int *count, NewsEntry *out, int room) {
    *count = 0;
    if (!*self) return NEWS_NONE;
    if (*self != 1 || room < 1) return 0;
    *self = 2, *count = 1;
    memset(out, 0, sizeof *out);
    memcpy(out->name, NEWS_FILE, sizeof NEWS_FILE), memcpy(out->digest, news_digest, 16);
    out->size = sizeof news_text - 1;
    return 0;
}

// A file that the game has open. 0: closed.
EXPORT void inf_news_file(u64 *self) NAME("_ZN2nn4bcat17DeliveryCacheFileC1Ev");
void inf_news_file(u64 *self) { *self = 0; }
EXPORT void inf_news_file_end(u64 *self) NAME("_ZN2nn4bcat17DeliveryCacheFileD1Ev");
void inf_news_file_end(u64 *self) { *self = 0; }
EXPORT void inf_news_file_close(u64 *self) NAME("_ZN2nn4bcat17DeliveryCacheFile5CloseEv");
void inf_news_file_close(u64 *self) { *self = 0; }
EXPORT u32 inf_news_file_open(u64 *self, const char *path) NAME("_ZN2nn4bcat17DeliveryCacheFile4OpenEPKc");
u32 inf_news_file_open(u64 *self, const char *path) {
    const char *after = news_folder(path);
    if (!news_mounted || !after || !(after = skip(after, "/" NEWS_FILE)) || *after) return NEWS_NONE;
    *self = 1;
    return 0;
}
EXPORT i64 inf_news_file_size(const u64 *self) NAME("_ZN2nn4bcat17DeliveryCacheFile7GetSizeEv");
i64 inf_news_file_size(const u64 *self) { return *self ? (i64)sizeof news_text - 1 : 0; }
EXPORT u32 inf_news_file_read(const u64 *self, u64 *got, i64 from, void *out, u64 room) NAME("_ZN2nn4bcat17DeliveryCacheFile4ReadEPmlPvm");
u32 inf_news_file_read(const u64 *self, u64 *got, i64 from, void *out, u64 room) {
    *got = 0;
    if (!*self || from < 0) return NEWS_NONE;
    for (u64 i = (u64)from; i < sizeof news_text - 1 && *got < room; i++) ((char *)out)[(*got)++] = news_text[i];
    return 0;
}

// "Get the newest": done at once.
EXPORT void inf_news_progress(NewsProgress *p) NAME("_ZN2nn4bcat21DeliveryCacheProgressC1Ev");
void inf_news_progress(NewsProgress *p) { *p = (NewsProgress){.result = 0}; }
EXPORT void inf_news_progress_end(NewsProgress *p) NAME("_ZN2nn4bcat21DeliveryCacheProgressD1Ev");
void inf_news_progress_end(NewsProgress *p) { (void)p; }
EXPORT u32 inf_news_get(NewsProgress *p, const char *name) NAME("_ZN2nn4bcat24RequestSyncDeliveryCacheEPNS0_21DeliveryCacheProgressEPKc");
u32 inf_news_get(NewsProgress *p, const char *name) {
    const char *after = news_folder(name);
    const _Bool there = after && !*after;
    *p = (NewsProgress){there ? 0 : NEWS_NONE, 9, there ? (i64)sizeof news_text - 1 : 0};  // 9: done
    LOG(put("news: "), put(name), put(there ? " -> none new" : " -> not known"));
    return 0;
}
EXPORT void inf_news_progress_update(NewsProgress *p) NAME("_ZN2nn4bcat21DeliveryCacheProgress6UpdateEv");
void inf_news_progress_update(NewsProgress *p) { (void)p; }
EXPORT int inf_news_progress_status(const NewsProgress *p) NAME("_ZNK2nn4bcat21DeliveryCacheProgress9GetStatusEv");
int inf_news_progress_status(const NewsProgress *p) { return p->status; }
EXPORT u32 inf_news_progress_result(const NewsProgress *p) NAME("_ZNK2nn4bcat21DeliveryCacheProgress9GetResultEv");
u32 inf_news_progress_result(const NewsProgress *p) { return p->result; }
EXPORT i64 inf_news_progress_size(const NewsProgress *p) NAME("_ZNK2nn4bcat21DeliveryCacheProgress18GetWholeDownloadedEv");
i64 inf_news_progress_size(const NewsProgress *p) { return p->size; }
