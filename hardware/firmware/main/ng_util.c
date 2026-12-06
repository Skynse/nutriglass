#include "ng_util.h"

#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include "esp_heap_caps.h"

void *ng_malloc_prefer_psram(size_t size)
{
    if (size == 0) {
        return NULL;
    }
    void *p = heap_caps_malloc(size, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (p == NULL) {
        p = heap_caps_malloc(size, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    }
    return p;
}

static bool pct_unreserved(unsigned char c)
{
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') ||
           c == '-' || c == '.' || c == '_' || c == '~';
}

void ng_pct_encode(const char *src, char *dst, size_t dst_len)
{
    static const char hex[] = "0123456789ABCDEF";
    size_t o = 0;
    if (dst == NULL || dst_len == 0) {
        return;
    }
    for (const unsigned char *p = (const unsigned char *)src; p != NULL && *p != '\0'; p++) {
        if (pct_unreserved(*p)) {
            if (o + 1 >= dst_len) {
                break;
            }
            dst[o++] = (char)*p;
        } else {
            if (o + 3 >= dst_len) {
                break;
            }
            dst[o++] = '%';
            dst[o++] = hex[*p >> 4];
            dst[o++] = hex[*p & 0x0f];
        }
    }
    dst[o] = '\0';
}

static int hex_val(unsigned char c)
{
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return c - 'a' + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return c - 'A' + 10;
    }
    return -1;
}

int ng_pct_decode(const char *src, char *dst, size_t dst_len)
{
    size_t o = 0;
    if (dst == NULL || dst_len == 0) {
        return -1;
    }
    for (const unsigned char *p = (const unsigned char *)src; p != NULL && *p != '\0'; p++) {
        unsigned char out = *p;
        if (*p == '%' && p[1] != '\0' && p[2] != '\0') {
            int hi = hex_val(p[1]);
            int lo = (hi >= 0) ? hex_val(p[2]) : -1;
            if (hi >= 0 && lo >= 0) {
                out = (unsigned char)(hi * 16 + lo);
                p += 2;
            }
        }
        if (o + 1 >= dst_len) {
            dst[0] = '\0';
            return -1;
        }
        dst[o++] = (char)out;
    }
    dst[o] = '\0';
    return 0;
}

void ng_json_escape(const char *src, char *dst, size_t dst_len)
{
    size_t o = 0;
    if (dst == NULL || dst_len == 0) {
        return;
    }
    for (const unsigned char *p = (const unsigned char *)src; p != NULL && *p != '\0'; p++) {
        const char *esc = NULL;
        char unicode[7];
        switch (*p) {
        case '"':  esc = "\\\""; break;
        case '\\': esc = "\\\\"; break;
        case '\n': esc = "\\n"; break;
        case '\r': esc = "\\r"; break;
        case '\t': esc = "\\t"; break;
        case '\b': esc = "\\b"; break;
        case '\f': esc = "\\f"; break;
        default: break;
        }
        if (esc == NULL && *p < 0x20) {
            snprintf(unicode, sizeof(unicode), "\\u%04x", (unsigned)*p);
            esc = unicode;
        }
        if (esc == NULL && *p >= 0x7f) {
            esc = "?";
        }
        if (esc == NULL) {
            if (o + 1 >= dst_len) {
                break;
            }
            dst[o++] = (char)*p;
        } else {
            size_t n = strlen(esc);
            if (o + n >= dst_len) {
                break;
            }
            memcpy(dst + o, esc, n);
            o += n;
        }
    }
    dst[o] = '\0';
}
