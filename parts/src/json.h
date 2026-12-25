// SPDX-License-Identifier: MIT
// A small reader of JSON text for the answers of the network the mod signs in on (nested objects and arrays, which
// a flat `"key":` search cannot walk). No allocation, no tree: a value is a pointer to its first
// character inside the NUL-terminated text, NULL for "not there"; every function takes NULL and answers "no".
// What is read comes from a server: nothing here trusts it (nesting is followed 32 deep, then the text is malformed).
#ifndef INFP_JSON_H
#define INFP_JSON_H

#include <stddef.h>
#include <stdint.h>

const char *infp_json_value(const char *text);                  // the first value of a text (leading blanks skipped)
const char *infp_json_end(const char *v);                       // just past the value; NULL when it is malformed
const char *infp_json_get(const char *obj, const char *key);    // the value of key in an object; NULL when absent or no object
int infp_json_is_object(const char *v);
int infp_json_is_array(const char *v);
int infp_json_is_string(const char *v);
// A string, unescaped into UTF-8. infp_json_str: 1 only when it fits whole (else out is ""). infp_json_text: as much as fits,
// cut between two characters; 1 when v is a string.
int infp_json_str(const char *v, char *out, size_t cap);
int infp_json_text(const char *v, char *out, size_t cap);
int infp_json_int(const char *v, int64_t *out);                 // a whole number (a fraction is cut)
int infp_json_id(const char *v, int64_t *out);                  // a number, or a string of digits (ids are written both ways)
int infp_json_bool(const char *v, int *out);                    // true / false
const char *infp_json_first(const char *array);                 // the first element; NULL for an empty one or no array
const char *infp_json_next(const char *element);                // the element after it; NULL at the end

// s as the inside of a JSON string (quotes, backslashes and control characters escaped). The length written, 0 when
// cap is too small (out is "" then).
size_t infp_json_escape(const char *s, char *out, size_t cap);

#endif
