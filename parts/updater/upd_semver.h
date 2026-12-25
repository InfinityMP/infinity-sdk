// SPDX-License-Identifier: MIT
// A semantic version (1.4.0, 1.5.1-rc.2) with the semver order: a release is
// newer than its own pre-releases, numeric identifiers compare as numbers and sort below the others. Used by the mod
// (src/update.c: is a release newer than what runs) and by its updater (never an older version over a newer one).
// Pure.
#ifndef INFP_UPD_SEMVER_H
#define INFP_UPD_SEMVER_H

#include <stdint.h>

enum { INFP_UPD_SEMVER_TEXT = 48 };   // a version's text with the NUL: longer ones are not versions of ours

typedef struct {
    uint32_t major, minor, patch;
    char pre[INFP_UPD_SEMVER_TEXT];    // "rc.1"; "" for a release
} InfpUpdSemVer;

// 1 when text is MAJOR.MINOR.PATCH[-pre][+build] by the semver rules (no leading zeros, identifiers of
// [0-9A-Za-z-]; numbers of at most 9 digits). The build part is checked and dropped.
int infp_upd_semver_parse(const char *text, InfpUpdSemVer *out);
int infp_upd_semver_cmp(const InfpUpdSemVer *a, const InfpUpdSemVer *b);   // < 0, 0, > 0
// Exactly X.Y.Z-rc.N: the only pre-release the alpha channel takes.
int infp_upd_semver_is_rc(const InfpUpdSemVer *v);
// Both texts are versions and a is older than b.
int infp_upd_semver_older(const char *a, const char *b);

// The version a release tag names, into out: "v1.5.0", "v1.5.1-rc.1", or "alpha-v1.5.1-rc.1" (that prefix only on a
// release candidate). 0 for any other tag.
int infp_upd_tag_version(const char *tag, InfpUpdSemVer *out, char text[INFP_UPD_SEMVER_TEXT]);

#endif
