// SPDX-License-Identifier: MIT
// A zip writer for the bug report (report.c): each entry deflated (RFC 1951, one block of fixed Huffman codes
// over a 32 KiB window: text logs come out at a fifth to a tenth of their size), or stored when that is not smaller.
// No zip64: an archive stays under 4 GiB (the report keeps under GitHub's 25 MB anyway). Names are UTF-8 (flag bit 11).
#ifndef INFP_ZIP_WRITE_H
#define INFP_ZIP_WRITE_H

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

typedef struct InfpZip InfpZip;

InfpZip *infp_zip_new(FILE *f);   // f opened for writing in binary; the writer owns it from now on (NULL: f is closed)
// Adds name with n bytes of data, last written at mtime (Unix seconds). budget: when not 0, an entry that would take the
// archive past budget bytes is left out. 1 added, 2 left out (budget), 0 a write failed.
int infp_zip_add(InfpZip *z, const char *name, const void *data, size_t n, int64_t mtime, uint64_t budget);
uint64_t infp_zip_size(const InfpZip *z);   // bytes written so far, with what the central directory will take
int infp_zip_close(InfpZip *z);             // writes the central directory and closes the file: 1 when all of it was written

// Raw deflate of n bytes into out (cap bytes): its length, 0 when it does not fit. For infp_zip_add and the tests.
size_t infp_zip_deflate(const uint8_t *in, size_t n, uint8_t *out, size_t cap);
uint32_t infp_zip_crc32(uint32_t crc, const void *data, size_t n);   // start with 0

#endif
