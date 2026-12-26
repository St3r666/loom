/*
 * Loom M5.2 scalar/data C11 runtime: f64 helpers, Bytes, String extensions.
 *
 * Emission contract (m5-a-wire):
 *   This file is concatenated AFTER ryu_d2s.c.inc (which provides
 *   loom_ryu_d2s) and AFTER the standard loomc runtime prelude that already
 *   defines, when the M5 features are enabled in codegen.rs:
 *     typedef struct { char *ptr; int64_t len; uint64_t id; } loom_string;
 *     typedef struct { loom_string *data; int64_t len; int64_t cap;
 *                      uint64_t id; } loom_vec_string;
 *     static loom_string loom_string_new(const char *src, int64_t len);
 *     static uint64_t loom_trace_alloc(int64_t val);
 *     static void loom_trace_drop(uint64_t id, int64_t val);
 *   (#include <stdbool.h> <stdint.h> <stdio.h> <stdlib.h> <string.h> are
 *   already emitted by codegen.rs.)
 *
 *   This file itself defines:
 *     typedef struct { uint8_t *data; int64_t len; int64_t cap;
 *                      uint64_t id; } loom_bytes;
 *   which is the C representation of Loom `Bytes`.
 *
 *   All functions are `static`; codegen.rs must reference every function in
 *   M5_RUNTIME_FUNCTIONS (stdlib_m5_spec.rs) with `(void)name;` to keep
 *   GCC/MSVC `-Wunused-function /W4 /WX` quiet.
 *
 * Result-returning helpers follow the codegen Result[T, String] layout by
 * returning bool and writing either the ok value (`out`) or a static error
 * string (`err_out`). Callers wrap them into the Result struct.
 */

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

typedef struct {
    uint8_t *data;
    int64_t len;
    int64_t cap;
    uint64_t id;
} loom_bytes;

static void loom_m5_trap(const char *msg) {
    fprintf(stderr, "%s\n", msg);
    exit(102);
}

/* ------------------------------------------------------------------ f64 */

static bool loom_f64_is_nan(double x) {
    uint64_t u;
    memcpy(&u, &x, sizeof(u));
    return (u & 0x7FF0000000000000ULL) == 0x7FF0000000000000ULL
        && (u & 0x000FFFFFFFFFFFFFULL) != 0;
}

static bool loom_f64_is_inf(double x) {
    uint64_t u;
    memcpy(&u, &x, sizeof(u));
    return (u & 0x7FFFFFFFFFFFFFFFULL) == 0x7FF0000000000000ULL;
}

static bool loom_f64_is_finite(double x) {
    uint64_t u;
    memcpy(&u, &x, sizeof(u));
    return (u & 0x7FF0000000000000ULL) != 0x7FF0000000000000ULL;
}

static double loom_f64_from_int(int64_t n) {
    return (double)n;
}

static int64_t loom_f64_to_int(double x) {
    if (loom_f64_is_nan(x) || loom_f64_is_inf(x)
        || x < -9223372036854775808.0 || x >= 9223372036854775808.0) {
        loom_m5_trap("loom: float out of range");
    }
    return (int64_t)x;
}

static bool loom_parse_f64(const loom_string *s, double *out, const char **err_out) {
    const char *p;
    int64_t len;
    int64_t i = 0;
    int64_t int_digits = 0;
    int64_t frac_digits = 0;
    int64_t exp_digits = 0;
    bool saw_nonzero = false;
    char *copy;
    char *endp = NULL;
    double v;

    if (s == NULL || s->len <= 0 || s->ptr == NULL) {
        *err_out = "invalid float";
        return false;
    }
    len = s->len;
    p = s->ptr;
    if (p[i] == '+' || p[i] == '-') { i += 1; }
    while (i < len && p[i] >= '0' && p[i] <= '9') {
        if (p[i] != '0') { saw_nonzero = true; }
        i += 1;
        int_digits += 1;
    }
    if (i < len && p[i] == '.') {
        i += 1;
        while (i < len && p[i] >= '0' && p[i] <= '9') {
            if (p[i] != '0') { saw_nonzero = true; }
            i += 1;
            frac_digits += 1;
        }
    }
    if (int_digits == 0 && frac_digits == 0) {
        *err_out = "invalid float";
        return false;
    }
    if (i < len && (p[i] == 'e' || p[i] == 'E')) {
        i += 1;
        if (i < len && (p[i] == '+' || p[i] == '-')) { i += 1; }
        while (i < len && p[i] >= '0' && p[i] <= '9') {
            i += 1;
            exp_digits += 1;
        }
        if (exp_digits == 0) {
            *err_out = "invalid float";
            return false;
        }
    }
    if (i != len) {
        *err_out = "invalid float";
        return false;
    }

    copy = (char *)malloc((size_t)len + 1);
    if (copy == NULL) { loom_m5_trap("loom: out of memory"); }
    memcpy(copy, p, (size_t)len);
    copy[len] = '\0';
    v = strtod(copy, &endp);
    if (endp != copy + len) {
        free(copy);
        *err_out = "invalid float";
        return false;
    }
    free(copy);
    if (loom_f64_is_inf(v)) {
        *err_out = "float out of range";
        return false;
    }
    if (v == 0.0 && saw_nonzero) {
        *err_out = "float out of range";
        return false;
    }
    *out = v;
    return true;
}

static bool loom_parse_int(const loom_string *s, int64_t *out, const char **err_out) {
    const char *p;
    int64_t len;
    int64_t i = 0;
    bool neg = false;
    uint64_t limit;
    uint64_t acc = 0;
    int64_t j;

    if (s == NULL || s->len <= 0 || s->ptr == NULL) {
        *err_out = "invalid integer";
        return false;
    }
    len = s->len;
    p = s->ptr;
    if (p[i] == '+' || p[i] == '-') {
        neg = (p[i] == '-');
        i += 1;
    }
    if (i >= len) {
        *err_out = "invalid integer";
        return false;
    }
    for (j = i; j < len; j += 1) {
        if (p[j] < '0' || p[j] > '9') {
            *err_out = "invalid integer";
            return false;
        }
    }
    limit = neg ? 9223372036854775808ULL : 9223372036854775807ULL;
    for (; i < len; i += 1) {
        uint64_t d = (uint64_t)(p[i] - '0');
        if (acc > (limit - d) / 10ULL) {
            *err_out = "integer out of range";
            return false;
        }
        acc = acc * 10ULL + d;
    }
    if (neg) {
        if (acc == 9223372036854775808ULL) {
            *out = INT64_MIN;
        } else {
            *out = -(int64_t)acc;
        }
    } else {
        *out = (int64_t)acc;
    }
    return true;
}

static loom_string loom_f64_to_string(double x) {
    char buf[LOOM_RYU_D2S_MAX];
    int n = loom_ryu_d2s(x, buf);
    return loom_string_new(buf, (int64_t)n);
}

/* ---------------------------------------------------------------- Bytes */

static loom_bytes loom_bytes_new(void) {
    loom_bytes b;
    memset(&b, 0, sizeof(b));
    b.id = loom_trace_alloc(0);
    return b;
}

static loom_bytes loom_bytes_from_string(const loom_string *s) {
    loom_bytes b;
    memset(&b, 0, sizeof(b));
    if (s->len > 0) {
        b.data = (uint8_t *)malloc((size_t)s->len);
        if (b.data == NULL) { loom_m5_trap("loom: out of memory"); }
        memcpy(b.data, s->ptr, (size_t)s->len);
        b.len = s->len;
        b.cap = s->len;
    }
    b.id = loom_trace_alloc(b.len);
    return b;
}

static void loom_bytes_drop(loom_bytes *b) {
    if (b == NULL) { return; }
    if (b->id != 0) {
        loom_trace_drop(b->id, b->len);
    }
    if (b->data != NULL) {
        free(b->data);
    }
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
    b->id = 0;
}

static loom_bytes loom_bytes_clone(const loom_bytes *b) {
    loom_bytes out;
    memset(&out, 0, sizeof(out));
    if (b->len > 0) {
        out.data = (uint8_t *)malloc((size_t)b->len);
        if (out.data == NULL) { loom_m5_trap("loom: out of memory"); }
        memcpy(out.data, b->data, (size_t)b->len);
        out.len = b->len;
        out.cap = b->len;
    }
    out.id = loom_trace_alloc(out.len);
    return out;
}

static int64_t loom_bytes_len(const loom_bytes *b) {
    return b->len;
}

static bool loom_bytes_is_empty(const loom_bytes *b) {
    return b->len == 0;
}

static void loom_m5_bytes_reserve(loom_bytes *b, int64_t need) {
    int64_t ncap;
    uint8_t *nd;
    if (need <= b->cap) { return; }
    if (b->cap > INT64_MAX / 2) { loom_m5_trap("loom: out of memory"); }
    ncap = b->cap == 0 ? 16 : b->cap * 2;
    while (ncap < need) {
        if (ncap > INT64_MAX / 2) { loom_m5_trap("loom: out of memory"); }
        ncap *= 2;
    }
    nd = (uint8_t *)realloc(b->data, (size_t)ncap);
    if (nd == NULL) { loom_m5_trap("loom: out of memory"); }
    b->data = nd;
    b->cap = ncap;
}

static void loom_bytes_push(loom_bytes *b, int64_t byte) {
    if (byte < 0 || byte > 255) {
        loom_m5_trap("loom: byte out of range");
    }
    if (b->len == INT64_MAX) { loom_m5_trap("loom: out of memory"); }
    loom_m5_bytes_reserve(b, b->len + 1);
    b->data[b->len] = (uint8_t)byte;
    b->len += 1;
}

static int64_t loom_bytes_get(const loom_bytes *b, int64_t i) {
    if (i < 0 || i >= b->len) {
        loom_m5_trap("loom: index out of bounds");
    }
    return (int64_t)b->data[i];
}

static void loom_bytes_set(loom_bytes *b, int64_t i, int64_t byte) {
    if (i < 0 || i >= b->len) {
        loom_m5_trap("loom: index out of bounds");
    }
    if (byte < 0 || byte > 255) {
        loom_m5_trap("loom: byte out of range");
    }
    b->data[i] = (uint8_t)byte;
}

static bool loom_m5_path_ok(const loom_string *path) {
    if (path == NULL || path->len < 0) { return false; }
    if (path->len > 0 && path->ptr == NULL) { return false; }
    if (path->len > 0 && memchr(path->ptr, 0, (size_t)path->len) != NULL) {
        return false;
    }
    return true;
}

#ifdef _WIN32
static FILE *loom_m5_open_file(const loom_string *path, bool write_mode) {
    int wlen;
    wchar_t *wpath;
    FILE *fp;
    if (path->len > 2147483646) { return NULL; }
    wlen = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path->ptr,
                               (int)path->len, NULL, 0);
    if (wlen <= 0) { return NULL; }
    wpath = (wchar_t *)malloc(((size_t)wlen + 1) * sizeof(wchar_t));
    if (wpath == NULL) { loom_m5_trap("loom: out of memory"); }
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path->ptr,
                            (int)path->len, wpath, wlen) != wlen) {
        free(wpath);
        return NULL;
    }
    wpath[wlen] = L'\0';
#ifdef _MSC_VER
    if (_wfopen_s(&fp, wpath, write_mode ? L"wb" : L"rb") != 0) {
        fp = NULL;
    }
#else
    fp = _wfopen(wpath, write_mode ? L"wb" : L"rb");
#endif
    free(wpath);
    return fp;
}
#else
static FILE *loom_m5_open_file(const loom_string *path, bool write_mode) {
    char *copy;
    FILE *fp;
    if (path->len > INT64_MAX - 1) { return NULL; }
    copy = (char *)malloc((size_t)path->len + 1);
    if (copy == NULL) { loom_m5_trap("loom: out of memory"); }
    if (path->len > 0) { memcpy(copy, path->ptr, (size_t)path->len); }
    copy[path->len] = '\0';
    fp = fopen(copy, write_mode ? "wb" : "rb");
    free(copy);
    return fp;
}
#endif

static bool loom_file_read_bytes(const loom_string *path, loom_bytes *out, const char **err_out) {
    FILE *fp;
    uint8_t *buf = NULL;
    int64_t len = 0;
    int64_t cap = 0;

    memset(out, 0, sizeof(*out));
    if (!loom_m5_path_ok(path)) {
        *err_out = "file_read failed";
        return false;
    }
    fp = loom_m5_open_file(path, false);
    if (fp == NULL) {
        *err_out = "file_read failed";
        return false;
    }
    for (;;) {
        size_t n;
        if (len == cap) {
            int64_t ncap;
            uint8_t *nb;
            if (cap > INT64_MAX / 2) {
                fclose(fp);
                free(buf);
                *err_out = "file_read failed";
                return false;
            }
            ncap = cap == 0 ? 4096 : cap * 2;
            nb = (uint8_t *)realloc(buf, (size_t)ncap);
            if (nb == NULL) {
                fclose(fp);
                free(buf);
                loom_m5_trap("loom: out of memory");
            }
            buf = nb;
            cap = ncap;
        }
        n = fread(buf + len, 1, (size_t)(cap - len), fp);
        len += (int64_t)n;
        if (n == 0) {
            if (ferror(fp)) {
                fclose(fp);
                free(buf);
                *err_out = "file_read failed";
                return false;
            }
            break;
        }
    }
    if (fclose(fp) != 0) {
        free(buf);
        *err_out = "file_read failed";
        return false;
    }
    out->data = buf;
    out->len = len;
    out->cap = cap;
    out->id = loom_trace_alloc(len);
    return true;
}

static bool loom_file_write_bytes(const loom_string *path, const loom_bytes *data, const char **err_out) {
    FILE *fp;
    bool ok = true;

    if (!loom_m5_path_ok(path) || data == NULL) {
        *err_out = "file_write failed";
        return false;
    }
    fp = loom_m5_open_file(path, true);
    if (fp == NULL) {
        *err_out = "file_write failed";
        return false;
    }
    if (data->len > 0) {
        if (data->data == NULL
            || fwrite(data->data, 1, (size_t)data->len, fp) != (size_t)data->len) {
            ok = false;
        }
    }
    if (fclose(fp) != 0) { ok = false; }
    if (!ok) {
        *err_out = "file_write failed";
        return false;
    }
    return true;
}

/* Strict RFC 3629 UTF-8: no overlongs, no surrogates, max U+10FFFF. */
static bool loom_m5_validate_utf8(const uint8_t *p, int64_t len) {
    int64_t i = 0;
    while (i < len) {
        uint8_t b0 = p[i];
        if (b0 < 0x80) {
            i += 1;
        } else if (b0 >= 0xC2 && b0 <= 0xDF) {
            if (i + 1 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0xBF) { return false; }
            i += 2;
        } else if (b0 == 0xE0) {
            if (i + 2 >= len) { return false; }
            if (p[i + 1] < 0xA0 || p[i + 1] > 0xBF
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF) { return false; }
            i += 3;
        } else if (b0 >= 0xE1 && b0 <= 0xEC) {
            if (i + 2 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0xBF
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF) { return false; }
            i += 3;
        } else if (b0 == 0xED) {
            if (i + 2 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0x9F
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF) { return false; }
            i += 3;
        } else if (b0 >= 0xEE && b0 <= 0xEF) {
            if (i + 2 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0xBF
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF) { return false; }
            i += 3;
        } else if (b0 == 0xF0) {
            if (i + 3 >= len) { return false; }
            if (p[i + 1] < 0x90 || p[i + 1] > 0xBF
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF
                || p[i + 3] < 0x80 || p[i + 3] > 0xBF) { return false; }
            i += 4;
        } else if (b0 >= 0xF1 && b0 <= 0xF3) {
            if (i + 3 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0xBF
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF
                || p[i + 3] < 0x80 || p[i + 3] > 0xBF) { return false; }
            i += 4;
        } else if (b0 == 0xF4) {
            if (i + 3 >= len) { return false; }
            if (p[i + 1] < 0x80 || p[i + 1] > 0x8F
                || p[i + 2] < 0x80 || p[i + 2] > 0xBF
                || p[i + 3] < 0x80 || p[i + 3] > 0xBF) { return false; }
            i += 4;
        } else {
            return false;
        }
    }
    return true;
}

static bool loom_bytes_to_string(const loom_bytes *b, loom_string *out, const char **err_out) {
    if (!loom_m5_validate_utf8(b->data, b->len)) {
        *err_out = "invalid utf-8";
        return false;
    }
    *out = loom_string_new(b->len > 0 ? (const char *)b->data : "", b->len);
    return true;
}

/* ------------------------------------------------------- String extensions */

static bool loom_m5_is_space(char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f' || c == '\v';
}

static int64_t loom_m5_find(const char *hay, int64_t hlen, const char *needle, int64_t nlen, int64_t start) {
    int64_t i;
    int64_t last;
    if (nlen == 0) {
        return start <= hlen ? start : -1;
    }
    if (start < 0) { start = 0; }
    if (nlen > hlen || start > hlen - nlen) { return -1; }
    last = hlen - nlen;
    for (i = start; i <= last; i += 1) {
        if (hay[i] == needle[0] && memcmp(hay + i, needle, (size_t)nlen) == 0) {
            return i;
        }
    }
    return -1;
}

static void loom_m5_vec_string_push(loom_vec_string *v, loom_string val) {
    if (v->len == v->cap) {
        int64_t new_cap;
        loom_string *nd;
        if (v->cap > (INT64_MAX / 2) - 1) { loom_m5_trap("loom: out of memory"); }
        new_cap = v->cap == 0 ? 4 : v->cap * 2;
        nd = (loom_string *)realloc(v->data, (size_t)new_cap * sizeof(loom_string));
        if (nd == NULL) { loom_m5_trap("loom: out of memory"); }
        v->data = nd;
        v->cap = new_cap;
    }
    v->data[v->len] = val;
    v->len += 1;
}

static loom_string loom_str_trim(const loom_string *s) {
    int64_t start = 0;
    int64_t end = s->len;
    if (s->len <= 0) {
        return loom_string_new("", 0);
    }
    while (start < end && loom_m5_is_space(s->ptr[start])) {
        start += 1;
    }
    while (end > start && loom_m5_is_space(s->ptr[end - 1])) {
        end -= 1;
    }
    return loom_string_new(s->ptr + start, end - start);
}

static bool loom_str_contains(const loom_string *s, const loom_string *needle) {
    if (needle->len == 0) { return true; }
    if (needle->len > s->len) { return false; }
    return loom_m5_find(s->ptr, s->len, needle->ptr, needle->len, 0) >= 0;
}

static bool loom_str_starts_with(const loom_string *s, const loom_string *prefix) {
    if (prefix->len == 0) { return true; }
    if (prefix->len > s->len) { return false; }
    return memcmp(s->ptr, prefix->ptr, (size_t)prefix->len) == 0;
}

static bool loom_str_ends_with(const loom_string *s, const loom_string *suffix) {
    if (suffix->len == 0) { return true; }
    if (suffix->len > s->len) { return false; }
    return memcmp(s->ptr + (s->len - suffix->len), suffix->ptr,
                  (size_t)suffix->len) == 0;
}

static loom_string loom_str_replace(const loom_string *s, const loom_string *from, const loom_string *to) {
    int64_t count = 0;
    int64_t i = 0;
    int64_t out_len;
    int64_t per;
    int64_t pos = 0;
    char *buf;
    loom_string res;

    if (from->len == 0) {
        return loom_string_new(s->len > 0 ? s->ptr : "", s->len);
    }
    while (i <= s->len - from->len) {
        int64_t idx = loom_m5_find(s->ptr, s->len, from->ptr, from->len, i);
        if (idx < 0) { break; }
        count += 1;
        i = idx + from->len;
    }
    per = to->len - from->len;
    if (per > 0) {
        if (count > (INT64_MAX - s->len) / per) {
            loom_m5_trap("loom: out of memory");
        }
        out_len = s->len + count * per;
    } else {
        out_len = s->len + count * per;
    }
    buf = (char *)malloc((size_t)out_len + 1);
    if (buf == NULL) { loom_m5_trap("loom: out of memory"); }
    i = 0;
    for (;;) {
        int64_t idx = loom_m5_find(s->ptr, s->len, from->ptr, from->len, i);
        if (idx < 0) { break; }
        if (idx > i) {
            memcpy(buf + pos, s->ptr + i, (size_t)(idx - i));
            pos += idx - i;
        }
        if (to->len > 0) {
            memcpy(buf + pos, to->ptr, (size_t)to->len);
            pos += to->len;
        }
        i = idx + from->len;
    }
    if (s->len > i) {
        memcpy(buf + pos, s->ptr + i, (size_t)(s->len - i));
        pos += s->len - i;
    }
    buf[pos] = '\0';
    res = loom_string_new(buf, out_len);
    free(buf);
    return res;
}

static loom_vec_string loom_str_split(const loom_string *s, const loom_string *sep) {
    loom_vec_string v;
    int64_t start = 0;

    memset(&v, 0, sizeof(v));
    if (sep->len == 0) {
        loom_m5_trap("loom: empty separator");
    }
    v.id = loom_trace_alloc(0);
    if (s->len == 0) {
        loom_m5_vec_string_push(&v, loom_string_new("", 0));
        return v;
    }
    for (;;) {
        int64_t idx = loom_m5_find(s->ptr, s->len, sep->ptr, sep->len, start);
        if (idx < 0) {
            loom_m5_vec_string_push(&v, loom_string_new(s->ptr + start, s->len - start));
            break;
        }
        loom_m5_vec_string_push(&v, loom_string_new(s->ptr + start, idx - start));
        start = idx + sep->len;
        if (start == s->len) {
            loom_m5_vec_string_push(&v, loom_string_new("", 0));
            break;
        }
    }
    return v;
}

static loom_string loom_str_slice(const loom_string *s, int64_t start, int64_t end) {
    if (start < 0 || end < start || end > s->len) {
        loom_m5_trap("loom: string index out of bounds");
    }
    if ((start < s->len && (((unsigned char)s->ptr[start]) & 0xC0u) == 0x80u)
        || (end < s->len && (((unsigned char)s->ptr[end]) & 0xC0u) == 0x80u)) {
        loom_m5_trap("loom: invalid utf-8 boundary");
    }
    if (start == end) {
        return loom_string_new("", 0);
    }
    return loom_string_new(s->ptr + start, end - start);
}
