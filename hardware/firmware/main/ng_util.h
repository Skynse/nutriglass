// Small helpers shared by the HTTP and provisioning layers: PSRAM-first
// allocation, the percent codec from docs/contracts.md and JSON escaping.
#pragma once

#include <stddef.h>

// Prefers PSRAM, falls back to internal RAM. Returns NULL on failure.
void *ng_malloc_prefer_psram(size_t size);

// Percent-encodes every byte outside A-Za-z0-9-._~ as %XX (uppercase hex),
// matching ng_core::percent_encode. Always NUL-terminates.
void ng_pct_encode(const char *src, char *dst, size_t dst_len);

// Decodes %XX; invalid escapes are kept literally (ng_core::percent_decode).
// Returns 0 on success, -1 if the decoded value does not fit in dst_len.
int ng_pct_decode(const char *src, char *dst, size_t dst_len);

// Escapes a string for inclusion in a JSON string literal. Keeps output ASCII:
// bytes >= 0x7f become '?' so the document stays valid for any input.
void ng_json_escape(const char *src, char *dst, size_t dst_len);
