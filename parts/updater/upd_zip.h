// SPDX-License-Identifier: MIT
// A reader of zip files for the mod's updater: the central directory, stored and deflated entries (RFC 1951,
// written here from the standard), each entry's CRC-32 checked. No zip64, no encryption, no other method: a release
// zip that needs one is refused. An entry is read whole into memory (the largest file of a release is the runtime's
// executable), so the updater can pick the few files it wants out of a large archive without unpacking the rest.
// What is read is a download: every length is checked against the file, and a name that could leave the folder it
// is unpacked into (absolute, a drive, "..", a backslash) makes the whole archive unusable.
#ifndef INFP_UPD_ZIP_H
#define INFP_UPD_ZIP_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

typedef struct {
    char *name;            // as in the archive: '/' between folders; a folder's own entry ends with '/'
    uint32_t crc, csize, usize, offset;
    uint16_t method, flags;
    uint32_t mode;         // the Unix mode when the archive was made on one (0 otherwise)
} InfpUpdZipEntry;

typedef struct {
    FILE *f;
    uint64_t size;
    InfpUpdZipEntry *e;
    int n;
    char *names;           // the entries' names, one block
} InfpUpdZip;

enum { INFP_UPD_ZIP_MAX_ENTRIES = 200000, INFP_UPD_ZIP_MAX_FILE = 1 << 30 };

// f: the archive, opened for reading in binary; the zip owns it from now on (also when 0 is returned). why gets the
// reason of a 0.
int infp_upd_zip_open(InfpUpdZip *z, FILE *f, char *why, size_t why_cap);
void infp_upd_zip_close(InfpUpdZip *z);
const InfpUpdZipEntry *infp_upd_zip_find(const InfpUpdZip *z, const char *name);
// The entry's bytes, malloc'd (free them; one byte is allocated for an empty entry), with the CRC checked. NULL and
// why otherwise.
uint8_t *infp_upd_zip_read(InfpUpdZip *z, const InfpUpdZipEntry *e, char *why, size_t why_cap);

// 1 when name is a plain relative path: no empty, "." or ".." part, no backslash, colon or control character, not
// absolute.
int infp_upd_zip_name_ok(const char *name);
uint32_t infp_upd_crc32(uint32_t crc, const void *data, size_t n);   // start with 0

// Inflates n bytes of raw deflate data into exactly out_n bytes. 1 on success.
int infp_upd_inflate(const uint8_t *in, size_t n, uint8_t *out, size_t out_n);

#endif
