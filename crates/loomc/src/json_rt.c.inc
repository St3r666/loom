/*
 * Loom M5.2 JsonValue C11 runtime: strict RFC 8259 JSON parser (depth 64),
 * sorted-key compact stringifier, recursive clone/drop, typed accessors.
 *
 * Emission contract (m5-b-wire):
 *   Concatenate AFTER the generated prelude that defines:
 *     typedef struct { char *ptr; int64_t len; uint64_t id; } loom_string;
 *     typedef struct { loom_string *data; int64_t len; int64_t cap;
 *                      uint64_t id; } loom_vec_string;
 *     static loom_string loom_string_new(const char *src, int64_t len);
 *     static uint64_t loom_trace_alloc(int64_t val);
 *     static void loom_trace_drop(uint64_t id, int64_t val);
 *   and AFTER ryu_d2s.c.inc (LOOM_RYU_D2S_MAX, loom_ryu_d2s). The standard
 *   headers used here are included below, so include order is otherwise free.
 *
 * Types provided, in strict C11 topological order:
 *   1. typedef struct LoomJsonValue LoomJsonValue;
 *      typedef struct LoomJsonEntry LoomJsonEntry;
 *   2. LoomVec_JsonValue { LoomJsonValue *data; int64_t len; int64_t cap;
 *                          uint64_t id; }
 *      LoomVec_JsonEntry { LoomJsonEntry *data; int64_t len; int64_t cap;
 *                          uint64_t id; }
 *      (pointer-only storage; `uint64_t id` matches codegen.rs Vec layout and
 *       the `loom_vec_<T>_drop` trace convention.)
 *   3. struct LoomJsonValue:
 *        int64_t f_tag;  union { ... } f_data;
 *      f_tag values: 1 Null, 2 Bool (v2.p0 bool), 3 Int (v3.p0 int64_t),
 *      4 Float (v4.p0 double), 5 Str (v5.p0 loom_string),
 *      6 Arr (v6.p0 LoomVec_JsonValue), 7 Obj (v7.p0 LoomVec_JsonEntry).
 *      This is byte-for-byte the layout codegen.rs emits for the Loom enum
 *      `JsonValue { Null, Bool(bool), Int(int), Float(f64), Str(String),
 *      Arr(Vec[JsonValue]), Obj(Vec[JsonEntry]) }`, so codegen can reuse its
 *      normal enum field accesses (`f_tag`, `f_data.vN.p0`).
 *   4. struct LoomJsonEntry { loom_string key; LoomJsonValue value; }.
 *      NOTE: fields are named `key`/`value` (not codegen's `f_key`/`f_value`).
 *   Aliases: loom_s_JsonValue, loom_s_JsonEntry, loom_vec_JsonValue,
 *            loom_vec_JsonEntry.
 *   Vec helpers mirroring codegen.rs Vec ops and drop-trace convention:
 *     loom_vec_JsonValue_{new,push,at,at_mut,set,drop,move}
 *     loom_vec_JsonEntry_{new,push,at,at_mut,set,drop,move}
 *   Value helpers for codegen drop/clone of JsonValue/JsonEntry payloads:
 *     loom_json_value_drop, loom_json_value_clone,
 *     loom_json_entry_drop, loom_json_entry_clone
 *
 * All functions are `static`; reference every name in
 * JSON_RUNTIME_FUNCTIONS (data_m5_spec.rs) with `(void)name;`.
 */

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOOM_JSON_DEPTH_LIMIT 64

#define LOOM_JSON_TAG_NULL 1
#define LOOM_JSON_TAG_BOOL 2
#define LOOM_JSON_TAG_INT 3
#define LOOM_JSON_TAG_FLOAT 4
#define LOOM_JSON_TAG_STR 5
#define LOOM_JSON_TAG_ARR 6
#define LOOM_JSON_TAG_OBJ 7

typedef struct LoomJsonValue LoomJsonValue;
typedef struct LoomJsonEntry LoomJsonEntry;

typedef struct {
    LoomJsonValue *data;
    int64_t len;
    int64_t cap;
    uint64_t id;
} LoomVec_JsonValue;

typedef struct {
    LoomJsonEntry *data;
    int64_t len;
    int64_t cap;
    uint64_t id;
} LoomVec_JsonEntry;

struct LoomJsonValue {
    int64_t f_tag;
    union {
        unsigned char empty;
        struct { bool p0; } v2;
        struct { int64_t p0; } v3;
        struct { double p0; } v4;
        struct { loom_string p0; } v5;
        struct { LoomVec_JsonValue p0; } v6;
        struct { LoomVec_JsonEntry p0; } v7;
    } f_data;
};

struct LoomJsonEntry {
    loom_string key;
    LoomJsonValue value;
};

typedef LoomJsonValue loom_s_JsonValue;
typedef LoomJsonEntry loom_s_JsonEntry;
typedef LoomVec_JsonValue loom_vec_JsonValue;
typedef LoomVec_JsonEntry loom_vec_JsonEntry;

typedef struct {
    char *ptr;
    int64_t len;
    int64_t cap;
} loom_json_buf;

typedef struct {
    const char *p;
    const char *end;
    int depth;
    const char *err;
} loom_json_parser;

static void loom_json_trap(const char *msg) {
    fprintf(stderr, "%s\n", msg);
    exit(102);
}

static void loom_json_buf_reserve(loom_json_buf *b, int64_t extra) {
    int64_t need;
    int64_t ncap;
    char *np;
    if (extra < 0 || b->len > INT64_MAX - extra) {
        loom_json_trap("loom: out of memory");
    }
    need = b->len + extra;
    if (need <= b->cap) {
        return;
    }
    ncap = b->cap == 0 ? 32 : b->cap;
    while (ncap < need) {
        if (ncap > INT64_MAX / 2) {
            loom_json_trap("loom: out of memory");
        }
        ncap *= 2;
    }
    np = (char *)realloc(b->ptr, (size_t)ncap);
    if (np == NULL) {
        loom_json_trap("loom: out of memory");
    }
    b->ptr = np;
    b->cap = ncap;
}

static void loom_json_buf_putc(loom_json_buf *b, char c) {
    loom_json_buf_reserve(b, 1);
    b->ptr[b->len] = c;
    b->len += 1;
}

static void loom_json_buf_write(loom_json_buf *b, const char *s, int64_t n) {
    if (n <= 0) {
        return;
    }
    loom_json_buf_reserve(b, n);
    memcpy(b->ptr + b->len, s, (size_t)n);
    b->len += n;
}

static void loom_json_buf_free(loom_json_buf *b) {
    free(b->ptr);
    b->ptr = NULL;
    b->len = 0;
    b->cap = 0;
}

static void loom_json_string_free(loom_string *s) {
    if (s == NULL) {
        return;
    }
    if (s->ptr != NULL) {
        loom_trace_drop(s->id, s->len);
        free(s->ptr);
    }
    s->ptr = NULL;
    s->len = 0;
    s->id = 0;
}

static bool loom_json_string_eq(const loom_string *a, const loom_string *b) {
    if (a->len != b->len) {
        return false;
    }
    if (a->len == 0) {
        return true;
    }
    return memcmp(a->ptr, b->ptr, (size_t)a->len) == 0;
}

static void loom_json_value_drop(LoomJsonValue *v);
static LoomJsonValue loom_json_value_clone(const LoomJsonValue *v);
static void loom_json_entry_drop(LoomJsonEntry *e);
static LoomJsonEntry loom_json_entry_clone(const LoomJsonEntry *e);

/* ---------------------------------------------------- Vec[JsonValue]/Entry */

static LoomVec_JsonValue loom_vec_JsonValue_new(void) {
    LoomVec_JsonValue v;
    memset(&v, 0, sizeof(v));
    v.id = loom_trace_alloc(0);
    return v;
}

static void loom_vec_JsonValue_push(LoomVec_JsonValue *v, LoomJsonValue val) {
    if (v->len == v->cap) {
        int64_t new_cap;
        LoomJsonValue *nd;
        if (v->cap > (INT64_MAX / 2) - 1) {
            loom_json_trap("loom: out of memory");
        }
        new_cap = v->cap == 0 ? 4 : v->cap * 2;
        if (new_cap > INT64_MAX / (int64_t)sizeof(LoomJsonValue)) {
            loom_json_trap("loom: out of memory");
        }
        nd = (LoomJsonValue *)realloc(v->data, (size_t)new_cap * sizeof(LoomJsonValue));
        if (nd == NULL) {
            loom_json_trap("loom: out of memory");
        }
        v->data = nd;
        v->cap = new_cap;
    }
    v->data[v->len] = val;
    v->len += 1;
}

static const LoomJsonValue *loom_vec_JsonValue_at(const LoomVec_JsonValue *v, int64_t i) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    return &v->data[i];
}

static LoomJsonValue *loom_vec_JsonValue_at_mut(LoomVec_JsonValue *v, int64_t i) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    return &v->data[i];
}

static void loom_vec_JsonValue_set(LoomVec_JsonValue *v, int64_t i, LoomJsonValue val) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    loom_json_value_drop(&v->data[i]);
    v->data[i] = val;
}

static void loom_vec_JsonValue_drop(LoomVec_JsonValue *v) {
    if (v == NULL) {
        return;
    }
    if (v->data != NULL) {
        int64_t i;
        for (i = v->len - 1; i >= 0; i -= 1) {
            loom_json_value_drop(&v->data[i]);
        }
        free(v->data);
    }
    if (v->id != 0) {
        loom_trace_drop(v->id, v->len);
    }
    v->data = NULL;
    v->len = 0;
    v->cap = 0;
    v->id = 0;
}

static LoomVec_JsonValue loom_vec_JsonValue_move(LoomVec_JsonValue *v) {
    LoomVec_JsonValue moved = *v;
    memset(v, 0, sizeof(*v));
    return moved;
}

static LoomVec_JsonEntry loom_vec_JsonEntry_new(void) {
    LoomVec_JsonEntry v;
    memset(&v, 0, sizeof(v));
    v.id = loom_trace_alloc(0);
    return v;
}

static void loom_vec_JsonEntry_push(LoomVec_JsonEntry *v, LoomJsonEntry val) {
    if (v->len == v->cap) {
        int64_t new_cap;
        LoomJsonEntry *nd;
        if (v->cap > (INT64_MAX / 2) - 1) {
            loom_json_trap("loom: out of memory");
        }
        new_cap = v->cap == 0 ? 4 : v->cap * 2;
        if (new_cap > INT64_MAX / (int64_t)sizeof(LoomJsonEntry)) {
            loom_json_trap("loom: out of memory");
        }
        nd = (LoomJsonEntry *)realloc(v->data, (size_t)new_cap * sizeof(LoomJsonEntry));
        if (nd == NULL) {
            loom_json_trap("loom: out of memory");
        }
        v->data = nd;
        v->cap = new_cap;
    }
    v->data[v->len] = val;
    v->len += 1;
}

static const LoomJsonEntry *loom_vec_JsonEntry_at(const LoomVec_JsonEntry *v, int64_t i) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    return &v->data[i];
}

static LoomJsonEntry *loom_vec_JsonEntry_at_mut(LoomVec_JsonEntry *v, int64_t i) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    return &v->data[i];
}

static void loom_vec_JsonEntry_set(LoomVec_JsonEntry *v, int64_t i, LoomJsonEntry val) {
    if (i < 0 || i >= v->len) {
        loom_json_trap("loom: index out of bounds");
    }
    loom_json_entry_drop(&v->data[i]);
    v->data[i] = val;
}

static void loom_vec_JsonEntry_drop(LoomVec_JsonEntry *v) {
    if (v == NULL) {
        return;
    }
    if (v->data != NULL) {
        int64_t i;
        for (i = v->len - 1; i >= 0; i -= 1) {
            loom_json_entry_drop(&v->data[i]);
        }
        free(v->data);
    }
    if (v->id != 0) {
        loom_trace_drop(v->id, v->len);
    }
    v->data = NULL;
    v->len = 0;
    v->cap = 0;
    v->id = 0;
}

static LoomVec_JsonEntry loom_vec_JsonEntry_move(LoomVec_JsonEntry *v) {
    LoomVec_JsonEntry moved = *v;
    memset(v, 0, sizeof(*v));
    return moved;
}

/* ------------------------------------------------------- drop and clone */

static void loom_json_value_drop(LoomJsonValue *v) {
    if (v == NULL) {
        return;
    }
    switch (v->f_tag) {
    case LOOM_JSON_TAG_STR:
        loom_json_string_free(&v->f_data.v5.p0);
        break;
    case LOOM_JSON_TAG_ARR:
        loom_vec_JsonValue_drop(&v->f_data.v6.p0);
        break;
    case LOOM_JSON_TAG_OBJ:
        loom_vec_JsonEntry_drop(&v->f_data.v7.p0);
        break;
    default:
        break;
    }
    memset(&v->f_data, 0, sizeof(v->f_data));
    v->f_tag = 0;
}

static void loom_json_entry_drop(LoomJsonEntry *e) {
    if (e == NULL) {
        return;
    }
    loom_json_value_drop(&e->value);
    loom_json_string_free(&e->key);
}

static LoomJsonValue loom_json_value_clone(const LoomJsonValue *v) {
    LoomJsonValue out;
    memset(&out, 0, sizeof(out));
    if (v == NULL) {
        return out;
    }
    switch (v->f_tag) {
    case LOOM_JSON_TAG_NULL:
        out.f_tag = LOOM_JSON_TAG_NULL;
        break;
    case LOOM_JSON_TAG_BOOL:
        out.f_tag = LOOM_JSON_TAG_BOOL;
        out.f_data.v2.p0 = v->f_data.v2.p0;
        break;
    case LOOM_JSON_TAG_INT:
        out.f_tag = LOOM_JSON_TAG_INT;
        out.f_data.v3.p0 = v->f_data.v3.p0;
        break;
    case LOOM_JSON_TAG_FLOAT:
        out.f_tag = LOOM_JSON_TAG_FLOAT;
        out.f_data.v4.p0 = v->f_data.v4.p0;
        break;
    case LOOM_JSON_TAG_STR:
        out.f_tag = LOOM_JSON_TAG_STR;
        out.f_data.v5.p0 = loom_string_new(
            v->f_data.v5.p0.ptr != NULL ? v->f_data.v5.p0.ptr : "",
            v->f_data.v5.p0.len);
        break;
    case LOOM_JSON_TAG_ARR: {
        const LoomVec_JsonValue *src = &v->f_data.v6.p0;
        LoomVec_JsonValue dst;
        int64_t i;
        memset(&dst, 0, sizeof(dst));
        for (i = 0; i < src->len; i += 1) {
            LoomJsonValue elem = loom_json_value_clone(&src->data[i]);
            loom_vec_JsonValue_push(&dst, elem);
        }
        dst.id = loom_trace_alloc(dst.len);
        out.f_tag = LOOM_JSON_TAG_ARR;
        out.f_data.v6.p0 = dst;
        break;
    }
    case LOOM_JSON_TAG_OBJ: {
        const LoomVec_JsonEntry *src = &v->f_data.v7.p0;
        LoomVec_JsonEntry dst;
        int64_t i;
        memset(&dst, 0, sizeof(dst));
        for (i = 0; i < src->len; i += 1) {
            LoomJsonEntry ent = loom_json_entry_clone(&src->data[i]);
            loom_vec_JsonEntry_push(&dst, ent);
        }
        dst.id = loom_trace_alloc(dst.len);
        out.f_tag = LOOM_JSON_TAG_OBJ;
        out.f_data.v7.p0 = dst;
        break;
    }
    default:
        out.f_tag = 0;
        break;
    }
    return out;
}

static LoomJsonEntry loom_json_entry_clone(const LoomJsonEntry *e) {
    LoomJsonEntry out;
    memset(&out, 0, sizeof(out));
    out.key = loom_string_new(e->key.ptr != NULL ? e->key.ptr : "", e->key.len);
    out.value = loom_json_value_clone(&e->value);
    return out;
}

/* ---------------------------------------------------------------- parser */

static bool loom_json_fail(loom_json_parser *ps, const char *msg) {
    ps->err = msg;
    return false;
}

static void loom_json_skip_ws(loom_json_parser *ps) {
    while (ps->p < ps->end) {
        char c = *ps->p;
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
            ps->p += 1;
        } else {
            break;
        }
    }
}

static bool loom_json_f64_is_finite(double x) {
    uint64_t u;
    memcpy(&u, &x, sizeof(u));
    return (u & 0x7FF0000000000000ULL) != 0x7FF0000000000000ULL;
}

/* Strict RFC 3629 UTF-8 sequence length at p, or 0 when invalid. */
static int loom_json_utf8_len(const unsigned char *p, int64_t avail) {
    unsigned char b0;
    if (avail <= 0) {
        return 0;
    }
    b0 = p[0];
    if (b0 < 0x80u) {
        return 1;
    }
    if (b0 >= 0xC2u && b0 <= 0xDFu) {
        if (avail < 2 || p[1] < 0x80u || p[1] > 0xBFu) {
            return 0;
        }
        return 2;
    }
    if (b0 == 0xE0u) {
        if (avail < 3 || p[1] < 0xA0u || p[1] > 0xBFu || p[2] < 0x80u || p[2] > 0xBFu) {
            return 0;
        }
        return 3;
    }
    if ((b0 >= 0xE1u && b0 <= 0xECu) || (b0 >= 0xEEu && b0 <= 0xEFu)) {
        if (avail < 3 || p[1] < 0x80u || p[1] > 0xBFu || p[2] < 0x80u || p[2] > 0xBFu) {
            return 0;
        }
        return 3;
    }
    if (b0 == 0xEDu) {
        if (avail < 3 || p[1] < 0x80u || p[1] > 0x9Fu || p[2] < 0x80u || p[2] > 0xBFu) {
            return 0;
        }
        return 3;
    }
    if (b0 == 0xF0u) {
        if (avail < 4 || p[1] < 0x90u || p[1] > 0xBFu
            || p[2] < 0x80u || p[2] > 0xBFu || p[3] < 0x80u || p[3] > 0xBFu) {
            return 0;
        }
        return 4;
    }
    if (b0 >= 0xF1u && b0 <= 0xF3u) {
        if (avail < 4 || p[1] < 0x80u || p[1] > 0xBFu
            || p[2] < 0x80u || p[2] > 0xBFu || p[3] < 0x80u || p[3] > 0xBFu) {
            return 0;
        }
        return 4;
    }
    if (b0 == 0xF4u) {
        if (avail < 4 || p[1] < 0x80u || p[1] > 0x8Fu
            || p[2] < 0x80u || p[2] > 0xBFu || p[3] < 0x80u || p[3] > 0xBFu) {
            return 0;
        }
        return 4;
    }
    return 0;
}

static int loom_json_hex_val(char c) {
    if (c >= '0' && c <= '9') {
        return (int)(c - '0');
    }
    if (c >= 'a' && c <= 'f') {
        return (int)(c - 'a') + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return (int)(c - 'A') + 10;
    }
    return -1;
}

static bool loom_json_read_hex4(loom_json_parser *ps, uint32_t *out) {
    uint32_t v = 0;
    int k;
    for (k = 0; k < 4; k += 1) {
        int h;
        if (ps->p >= ps->end) {
            return loom_json_fail(ps, "invalid json");
        }
        h = loom_json_hex_val(*ps->p);
        if (h < 0) {
            return loom_json_fail(ps, "invalid json");
        }
        v = (v << 4) | (uint32_t)h;
        ps->p += 1;
    }
    *out = v;
    return true;
}

static void loom_json_encode_utf8(loom_json_buf *b, uint32_t cp) {
    if (cp < 0x80u) {
        loom_json_buf_putc(b, (char)cp);
    } else if (cp < 0x800u) {
        loom_json_buf_putc(b, (char)(0xC0u | (cp >> 6)));
        loom_json_buf_putc(b, (char)(0x80u | (cp & 0x3Fu)));
    } else if (cp < 0x10000u) {
        loom_json_buf_putc(b, (char)(0xE0u | (cp >> 12)));
        loom_json_buf_putc(b, (char)(0x80u | ((cp >> 6) & 0x3Fu)));
        loom_json_buf_putc(b, (char)(0x80u | (cp & 0x3Fu)));
    } else {
        loom_json_buf_putc(b, (char)(0xF0u | (cp >> 18)));
        loom_json_buf_putc(b, (char)(0x80u | ((cp >> 12) & 0x3Fu)));
        loom_json_buf_putc(b, (char)(0x80u | ((cp >> 6) & 0x3Fu)));
        loom_json_buf_putc(b, (char)(0x80u | (cp & 0x3Fu)));
    }
}

static bool loom_json_parse_string(loom_json_parser *ps, loom_string *out) {
    loom_json_buf b;
    memset(&b, 0, sizeof(b));
    if (ps->p >= ps->end || *ps->p != '"') {
        return loom_json_fail(ps, "invalid json");
    }
    ps->p += 1;
    for (;;) {
        unsigned char c;
        if (ps->p >= ps->end) {
            loom_json_buf_free(&b);
            return loom_json_fail(ps, "invalid json");
        }
        c = (unsigned char)*ps->p;
        if (c == '"') {
            ps->p += 1;
            break;
        }
        if (c < 0x20u) {
            loom_json_buf_free(&b);
            return loom_json_fail(ps, "invalid json");
        }
        if (c == '\\') {
            ps->p += 1;
            if (ps->p >= ps->end) {
                loom_json_buf_free(&b);
                return loom_json_fail(ps, "invalid json");
            }
            switch (*ps->p) {
            case '"': loom_json_buf_putc(&b, '"'); ps->p += 1; break;
            case '\\': loom_json_buf_putc(&b, '\\'); ps->p += 1; break;
            case '/': loom_json_buf_putc(&b, '/'); ps->p += 1; break;
            case 'b': loom_json_buf_putc(&b, '\b'); ps->p += 1; break;
            case 'f': loom_json_buf_putc(&b, '\f'); ps->p += 1; break;
            case 'n': loom_json_buf_putc(&b, '\n'); ps->p += 1; break;
            case 'r': loom_json_buf_putc(&b, '\r'); ps->p += 1; break;
            case 't': loom_json_buf_putc(&b, '\t'); ps->p += 1; break;
            case 'u': {
                uint32_t cp;
                ps->p += 1;
                if (!loom_json_read_hex4(ps, &cp)) {
                    loom_json_buf_free(&b);
                    return false;
                }
                if (cp >= 0xD800u && cp <= 0xDBFFu) {
                    uint32_t lo;
                    if (ps->end - ps->p < 6 || ps->p[0] != '\\' || ps->p[1] != 'u') {
                        loom_json_buf_free(&b);
                        return loom_json_fail(ps, "invalid json");
                    }
                    ps->p += 2;
                    if (!loom_json_read_hex4(ps, &lo)) {
                        loom_json_buf_free(&b);
                        return false;
                    }
                    if (lo < 0xDC00u || lo > 0xDFFFu) {
                        loom_json_buf_free(&b);
                        return loom_json_fail(ps, "invalid json");
                    }
                    cp = 0x10000u + ((cp - 0xD800u) << 10) + (lo - 0xDC00u);
                } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                    loom_json_buf_free(&b);
                    return loom_json_fail(ps, "invalid json");
                }
                loom_json_encode_utf8(&b, cp);
                break;
            }
            default:
                loom_json_buf_free(&b);
                return loom_json_fail(ps, "invalid json");
            }
            continue;
        }
        if (c < 0x80u) {
            loom_json_buf_putc(&b, (char)c);
            ps->p += 1;
            continue;
        }
        {
            int n = loom_json_utf8_len((const unsigned char *)ps->p,
                                       (int64_t)(ps->end - ps->p));
            if (n <= 0) {
                loom_json_buf_free(&b);
                return loom_json_fail(ps, "invalid utf-8");
            }
            loom_json_buf_write(&b, ps->p, n);
            ps->p += n;
        }
    }
    *out = loom_string_new(b.ptr != NULL ? b.ptr : "", b.len);
    loom_json_buf_free(&b);
    return true;
}

static bool loom_json_parse_number(loom_json_parser *ps, LoomJsonValue *out) {
    const char *start = ps->p;
    const char *p = ps->p;
    bool is_float = false;
    bool neg = false;

    if (p < ps->end && *p == '-') {
        neg = true;
        p += 1;
    }
    if (p >= ps->end) {
        return loom_json_fail(ps, "invalid json");
    }
    if (*p == '0') {
        p += 1;
        if (p < ps->end && *p >= '0' && *p <= '9') {
            return loom_json_fail(ps, "invalid json");
        }
    } else if (*p >= '1' && *p <= '9') {
        while (p < ps->end && *p >= '0' && *p <= '9') {
            p += 1;
        }
    } else {
        return loom_json_fail(ps, "invalid json");
    }
    if (p < ps->end && *p == '.') {
        is_float = true;
        p += 1;
        if (p >= ps->end || *p < '0' || *p > '9') {
            return loom_json_fail(ps, "invalid json");
        }
        while (p < ps->end && *p >= '0' && *p <= '9') {
            p += 1;
        }
    }
    if (p < ps->end && (*p == 'e' || *p == 'E')) {
        is_float = true;
        p += 1;
        if (p < ps->end && (*p == '+' || *p == '-')) {
            p += 1;
        }
        if (p >= ps->end || *p < '0' || *p > '9') {
            return loom_json_fail(ps, "invalid json");
        }
        while (p < ps->end && *p >= '0' && *p <= '9') {
            p += 1;
        }
    }
    ps->p = p;
    if (!is_float) {
        uint64_t limit = neg ? 9223372036854775808ULL : 9223372036854775807ULL;
        uint64_t acc = 0;
        const char *q = neg ? start + 1 : start;
        while (q < p) {
            uint64_t d = (uint64_t)(*q - '0');
            if (acc > (limit - d) / 10ULL) {
                return loom_json_fail(ps, "json integer out of range");
            }
            acc = acc * 10ULL + d;
            q += 1;
        }
        out->f_tag = LOOM_JSON_TAG_INT;
        if (neg) {
            out->f_data.v3.p0 = (acc == 9223372036854775808ULL) ? INT64_MIN : -(int64_t)acc;
        } else {
            out->f_data.v3.p0 = (int64_t)acc;
        }
    } else {
        int64_t n = (int64_t)(p - start);
        char *tmp = (char *)malloc((size_t)n + 1);
        char *endp = NULL;
        double v;
        if (tmp == NULL) {
            loom_json_trap("loom: out of memory");
        }
        memcpy(tmp, start, (size_t)n);
        tmp[n] = '\0';
        v = strtod(tmp, &endp);
        if (endp != tmp + n) {
            free(tmp);
            return loom_json_fail(ps, "invalid json");
        }
        free(tmp);
        if (!loom_json_f64_is_finite(v)) {
            return loom_json_fail(ps, "json float out of range");
        }
        out->f_tag = LOOM_JSON_TAG_FLOAT;
        out->f_data.v4.p0 = v;
    }
    return true;
}

static bool loom_json_parse_value(loom_json_parser *ps, LoomJsonValue *out);

static bool loom_json_parse_array_body(loom_json_parser *ps, LoomJsonValue *out) {
    LoomVec_JsonValue vec;
    memset(&vec, 0, sizeof(vec));
    loom_json_skip_ws(ps);
    if (ps->p < ps->end && *ps->p == ']') {
        ps->p += 1;
        vec.id = loom_trace_alloc(0);
        out->f_tag = LOOM_JSON_TAG_ARR;
        out->f_data.v6.p0 = vec;
        return true;
    }
    for (;;) {
        LoomJsonValue elem;
        memset(&elem, 0, sizeof(elem));
        if (!loom_json_parse_value(ps, &elem)) {
            loom_json_value_drop(&elem);
            loom_vec_JsonValue_drop(&vec);
            return false;
        }
        loom_vec_JsonValue_push(&vec, elem);
        loom_json_skip_ws(ps);
        if (ps->p < ps->end && *ps->p == ',') {
            ps->p += 1;
            continue;
        }
        if (ps->p < ps->end && *ps->p == ']') {
            ps->p += 1;
            break;
        }
        loom_vec_JsonValue_drop(&vec);
        return loom_json_fail(ps, "invalid json");
    }
    vec.id = loom_trace_alloc(vec.len);
    out->f_tag = LOOM_JSON_TAG_ARR;
    out->f_data.v6.p0 = vec;
    return true;
}

static bool loom_json_parse_object_body(loom_json_parser *ps, LoomJsonValue *out) {
    LoomVec_JsonEntry vec;
    memset(&vec, 0, sizeof(vec));
    loom_json_skip_ws(ps);
    if (ps->p < ps->end && *ps->p == '}') {
        ps->p += 1;
        vec.id = loom_trace_alloc(0);
        out->f_tag = LOOM_JSON_TAG_OBJ;
        out->f_data.v7.p0 = vec;
        return true;
    }
    for (;;) {
        LoomJsonEntry entry;
        int64_t i;
        int64_t found = -1;
        memset(&entry, 0, sizeof(entry));
        loom_json_skip_ws(ps);
        if (ps->p >= ps->end || *ps->p != '"') {
            loom_vec_JsonEntry_drop(&vec);
            return loom_json_fail(ps, "invalid json");
        }
        if (!loom_json_parse_string(ps, &entry.key)) {
            loom_vec_JsonEntry_drop(&vec);
            return false;
        }
        loom_json_skip_ws(ps);
        if (ps->p >= ps->end || *ps->p != ':') {
            loom_json_entry_drop(&entry);
            loom_vec_JsonEntry_drop(&vec);
            return loom_json_fail(ps, "invalid json");
        }
        ps->p += 1;
        loom_json_skip_ws(ps);
        if (!loom_json_parse_value(ps, &entry.value)) {
            loom_json_entry_drop(&entry);
            loom_vec_JsonEntry_drop(&vec);
            return false;
        }
        for (i = 0; i < vec.len; i += 1) {
            if (loom_json_string_eq(&vec.data[i].key, &entry.key)) {
                found = i;
                break;
            }
        }
        if (found >= 0) {
            loom_json_string_free(&entry.key);
            loom_json_value_drop(&vec.data[found].value);
            vec.data[found].value = entry.value;
        } else {
            loom_vec_JsonEntry_push(&vec, entry);
        }
        loom_json_skip_ws(ps);
        if (ps->p < ps->end && *ps->p == ',') {
            ps->p += 1;
            continue;
        }
        if (ps->p < ps->end && *ps->p == '}') {
            ps->p += 1;
            break;
        }
        loom_vec_JsonEntry_drop(&vec);
        return loom_json_fail(ps, "invalid json");
    }
    vec.id = loom_trace_alloc(vec.len);
    out->f_tag = LOOM_JSON_TAG_OBJ;
    out->f_data.v7.p0 = vec;
    return true;
}

static bool loom_json_parse_value(loom_json_parser *ps, LoomJsonValue *out) {
    memset(out, 0, sizeof(*out));
    loom_json_skip_ws(ps);
    if (ps->p >= ps->end) {
        return loom_json_fail(ps, "invalid json");
    }
    switch (*ps->p) {
    case '{':
    case '[': {
        bool is_obj = (*ps->p == '{');
        bool ok;
        if (ps->depth >= LOOM_JSON_DEPTH_LIMIT) {
            return loom_json_fail(ps, "json depth limit exceeded");
        }
        ps->depth += 1;
        ps->p += 1;
        if (is_obj) {
            ok = loom_json_parse_object_body(ps, out);
        } else {
            ok = loom_json_parse_array_body(ps, out);
        }
        ps->depth -= 1;
        return ok;
    }
    case '"': {
        loom_string s;
        memset(&s, 0, sizeof(s));
        if (!loom_json_parse_string(ps, &s)) {
            return false;
        }
        out->f_tag = LOOM_JSON_TAG_STR;
        out->f_data.v5.p0 = s;
        return true;
    }
    case 't':
        if (ps->end - ps->p >= 4 && memcmp(ps->p, "true", 4) == 0) {
            ps->p += 4;
            out->f_tag = LOOM_JSON_TAG_BOOL;
            out->f_data.v2.p0 = true;
            return true;
        }
        return loom_json_fail(ps, "invalid json");
    case 'f':
        if (ps->end - ps->p >= 5 && memcmp(ps->p, "false", 5) == 0) {
            ps->p += 5;
            out->f_tag = LOOM_JSON_TAG_BOOL;
            out->f_data.v2.p0 = false;
            return true;
        }
        return loom_json_fail(ps, "invalid json");
    case 'n':
        if (ps->end - ps->p >= 4 && memcmp(ps->p, "null", 4) == 0) {
            ps->p += 4;
            out->f_tag = LOOM_JSON_TAG_NULL;
            return true;
        }
        return loom_json_fail(ps, "invalid json");
    default:
        if (*ps->p == '-' || (*ps->p >= '0' && *ps->p <= '9')) {
            return loom_json_parse_number(ps, out);
        }
        return loom_json_fail(ps, "invalid json");
    }
}

static bool loom_json_parse(const loom_string *text, LoomJsonValue *out, const char **err_out) {
    loom_json_parser ps;
    memset(out, 0, sizeof(*out));
    if (err_out != NULL) {
        *err_out = NULL;
    }
    if (text == NULL || text->ptr == NULL || text->len < 0) {
        if (err_out != NULL) {
            *err_out = "invalid json";
        }
        return false;
    }
    ps.p = text->ptr;
    ps.end = text->ptr + text->len;
    ps.depth = 0;
    ps.err = NULL;
    loom_json_skip_ws(&ps);
    if (!loom_json_parse_value(&ps, out)) {
        loom_json_value_drop(out);
        if (err_out != NULL) {
            *err_out = ps.err != NULL ? ps.err : "invalid json";
        }
        return false;
    }
    loom_json_skip_ws(&ps);
    if (ps.p != ps.end) {
        loom_json_value_drop(out);
        if (err_out != NULL) {
            *err_out = "invalid json";
        }
        return false;
    }
    return true;
}

/* ------------------------------------------------------------ stringify */

static void loom_json_write_string(loom_json_buf *b, const loom_string *s) {
    const char *hex = "0123456789abcdef";
    int64_t i;
    loom_json_buf_putc(b, '"');
    for (i = 0; i < s->len; i += 1) {
        unsigned char c = (unsigned char)s->ptr[i];
        switch (c) {
        case '"': loom_json_buf_write(b, "\\\"", 2); break;
        case '\\': loom_json_buf_write(b, "\\\\", 2); break;
        case '\b': loom_json_buf_write(b, "\\b", 2); break;
        case '\f': loom_json_buf_write(b, "\\f", 2); break;
        case '\n': loom_json_buf_write(b, "\\n", 2); break;
        case '\r': loom_json_buf_write(b, "\\r", 2); break;
        case '\t': loom_json_buf_write(b, "\\t", 2); break;
        default:
            if (c < 0x20u) {
                char esc[6];
                esc[0] = '\\';
                esc[1] = 'u';
                esc[2] = '0';
                esc[3] = '0';
                esc[4] = hex[(c >> 4) & 0x0Fu];
                esc[5] = hex[c & 0x0Fu];
                loom_json_buf_write(b, esc, 6);
            } else {
                loom_json_buf_putc(b, (char)c);
            }
            break;
        }
    }
    loom_json_buf_putc(b, '"');
}

static void loom_json_write_int(loom_json_buf *b, int64_t v) {
    char tmp[24];
    int n = 0;
    uint64_t mag;
    if (v < 0) {
        loom_json_buf_putc(b, '-');
        mag = (uint64_t)(-(v + 1)) + 1ULL;
    } else {
        mag = (uint64_t)v;
    }
    do {
        tmp[n] = (char)('0' + (int)(mag % 10ULL));
        n += 1;
        mag /= 10ULL;
    } while (mag != 0);
    while (n > 0) {
        n -= 1;
        loom_json_buf_putc(b, tmp[n]);
    }
}

static bool loom_json_entry_key_less(const LoomJsonEntry *a, const LoomJsonEntry *b) {
    int64_t n = a->key.len < b->key.len ? a->key.len : b->key.len;
    int c = n > 0 ? memcmp(a->key.ptr, b->key.ptr, (size_t)n) : 0;
    if (c != 0) {
        return c < 0;
    }
    return a->key.len < b->key.len;
}

static void loom_json_sort_indices(int64_t *idx, int64_t n, const LoomJsonEntry *entries) {
    int64_t *tmp;
    int64_t width;
    int64_t i;
    if (n <= 1) {
        return;
    }
    tmp = (int64_t *)malloc((size_t)n * sizeof(int64_t));
    if (tmp == NULL) {
        loom_json_trap("loom: out of memory");
    }
    for (i = 0; i < n; i += 1) {
        idx[i] = i;
    }
    for (width = 1; width < n; width *= 2) {
        int64_t left;
        for (left = 0; left < n; left += 2 * width) {
            int64_t mid = left + width;
            int64_t right = left + 2 * width;
            int64_t a;
            int64_t b;
            int64_t a_end;
            int64_t b_end;
            int64_t out_i;
            if (mid > n) {
                mid = n;
            }
            if (right > n) {
                right = n;
            }
            a = left;
            a_end = mid;
            b = mid;
            b_end = right;
            out_i = left;
            while (a < a_end && b < b_end) {
                if (loom_json_entry_key_less(&entries[idx[b]], &entries[idx[a]])) {
                    tmp[out_i] = idx[b];
                    b += 1;
                } else {
                    tmp[out_i] = idx[a];
                    a += 1;
                }
                out_i += 1;
            }
            while (a < a_end) {
                tmp[out_i] = idx[a];
                a += 1;
                out_i += 1;
            }
            while (b < b_end) {
                tmp[out_i] = idx[b];
                b += 1;
                out_i += 1;
            }
        }
        for (i = 0; i < n; i += 1) {
            idx[i] = tmp[i];
        }
    }
    free(tmp);
}

static void loom_json_write_value(loom_json_buf *b, const LoomJsonValue *v) {
    if (v == NULL) {
        loom_json_buf_write(b, "null", 4);
        return;
    }
    switch (v->f_tag) {
    case LOOM_JSON_TAG_NULL:
        loom_json_buf_write(b, "null", 4);
        break;
    case LOOM_JSON_TAG_BOOL:
        if (v->f_data.v2.p0) {
            loom_json_buf_write(b, "true", 4);
        } else {
            loom_json_buf_write(b, "false", 5);
        }
        break;
    case LOOM_JSON_TAG_INT:
        loom_json_write_int(b, v->f_data.v3.p0);
        break;
    case LOOM_JSON_TAG_FLOAT: {
        double x = v->f_data.v4.p0;
        if (loom_json_f64_is_finite(x)) {
            char buf[LOOM_RYU_D2S_MAX];
            int n = loom_ryu_d2s(x, buf);
            loom_json_buf_write(b, buf, (int64_t)n);
        } else {
            loom_json_buf_write(b, "null", 4);
        }
        break;
    }
    case LOOM_JSON_TAG_STR:
        loom_json_write_string(b, &v->f_data.v5.p0);
        break;
    case LOOM_JSON_TAG_ARR: {
        const LoomVec_JsonValue *a = &v->f_data.v6.p0;
        int64_t i;
        loom_json_buf_putc(b, '[');
        for (i = 0; i < a->len; i += 1) {
            if (i > 0) {
                loom_json_buf_putc(b, ',');
            }
            loom_json_write_value(b, &a->data[i]);
        }
        loom_json_buf_putc(b, ']');
        break;
    }
    case LOOM_JSON_TAG_OBJ: {
        const LoomVec_JsonEntry *o = &v->f_data.v7.p0;
        int64_t *order = NULL;
        int64_t i;
        if (o->len > 1) {
            order = (int64_t *)malloc((size_t)o->len * sizeof(int64_t));
            if (order == NULL) {
                loom_json_trap("loom: out of memory");
            }
            loom_json_sort_indices(order, o->len, o->data);
        } else if (o->len == 1) {
            order = (int64_t *)malloc(sizeof(int64_t));
            if (order == NULL) {
                loom_json_trap("loom: out of memory");
            }
            order[0] = 0;
        }
        loom_json_buf_putc(b, '{');
        for (i = 0; i < o->len; i += 1) {
            const LoomJsonEntry *e = &o->data[order[i]];
            if (i > 0) {
                loom_json_buf_putc(b, ',');
            }
            loom_json_write_string(b, &e->key);
            loom_json_buf_putc(b, ':');
            loom_json_write_value(b, &e->value);
        }
        loom_json_buf_putc(b, '}');
        free(order);
        break;
    }
    default:
        loom_json_buf_write(b, "null", 4);
        break;
    }
}

static loom_string loom_json_stringify(const LoomJsonValue *v) {
    loom_json_buf b;
    loom_string res;
    memset(&b, 0, sizeof(b));
    loom_json_write_value(&b, v);
    res = loom_string_new(b.ptr != NULL ? b.ptr : "", b.len);
    loom_json_buf_free(&b);
    return res;
}

/* ------------------------------------------------------------- accessors */

static bool loom_json_get(const LoomJsonValue *v, const loom_string *key, LoomJsonValue *out) {
    int64_t i;
    memset(out, 0, sizeof(*out));
    if (v == NULL || key == NULL || v->f_tag != LOOM_JSON_TAG_OBJ) {
        return false;
    }
    for (i = 0; i < v->f_data.v7.p0.len; i += 1) {
        const LoomJsonEntry *e = &v->f_data.v7.p0.data[i];
        if (loom_json_string_eq(&e->key, key)) {
            *out = loom_json_value_clone(&e->value);
            return true;
        }
    }
    return false;
}

static bool loom_json_at(const LoomJsonValue *v, int64_t index, LoomJsonValue *out) {
    memset(out, 0, sizeof(*out));
    if (v == NULL || v->f_tag != LOOM_JSON_TAG_ARR) {
        return false;
    }
    if (index < 0 || index >= v->f_data.v6.p0.len) {
        return false;
    }
    *out = loom_json_value_clone(&v->f_data.v6.p0.data[index]);
    return true;
}

static bool loom_json_as_int(const LoomJsonValue *v, int64_t *out) {
    if (v == NULL || v->f_tag != LOOM_JSON_TAG_INT) {
        return false;
    }
    *out = v->f_data.v3.p0;
    return true;
}

static bool loom_json_as_f64(const LoomJsonValue *v, double *out) {
    if (v == NULL) {
        return false;
    }
    if (v->f_tag == LOOM_JSON_TAG_FLOAT) {
        *out = v->f_data.v4.p0;
        return true;
    }
    if (v->f_tag == LOOM_JSON_TAG_INT) {
        *out = (double)v->f_data.v3.p0;
        return true;
    }
    return false;
}

static bool loom_json_as_bool(const LoomJsonValue *v, bool *out) {
    if (v == NULL || v->f_tag != LOOM_JSON_TAG_BOOL) {
        return false;
    }
    *out = v->f_data.v2.p0;
    return true;
}

static bool loom_json_as_string(const LoomJsonValue *v, loom_string *out) {
    memset(out, 0, sizeof(*out));
    if (v == NULL || v->f_tag != LOOM_JSON_TAG_STR) {
        return false;
    }
    *out = loom_string_new(
        v->f_data.v5.p0.ptr != NULL ? v->f_data.v5.p0.ptr : "",
        v->f_data.v5.p0.len);
    return true;
}

static bool loom_json_as_array(const LoomJsonValue *v, LoomVec_JsonValue *out) {
    LoomVec_JsonValue dst;
    int64_t i;
    memset(out, 0, sizeof(*out));
    if (v == NULL || v->f_tag != LOOM_JSON_TAG_ARR) {
        return false;
    }
    memset(&dst, 0, sizeof(dst));
    for (i = 0; i < v->f_data.v6.p0.len; i += 1) {
        LoomJsonValue elem = loom_json_value_clone(&v->f_data.v6.p0.data[i]);
        loom_vec_JsonValue_push(&dst, elem);
    }
    dst.id = loom_trace_alloc(dst.len);
    *out = dst;
    return true;
}

static loom_string loom_json_type_name(const LoomJsonValue *v) {
    const char *name = "null";
    if (v != NULL) {
        switch (v->f_tag) {
        case LOOM_JSON_TAG_BOOL: name = "bool"; break;
        case LOOM_JSON_TAG_INT: name = "int"; break;
        case LOOM_JSON_TAG_FLOAT: name = "float"; break;
        case LOOM_JSON_TAG_STR: name = "string"; break;
        case LOOM_JSON_TAG_ARR: name = "array"; break;
        case LOOM_JSON_TAG_OBJ: name = "object"; break;
        default: name = "null"; break;
        }
    }
    return loom_string_new(name, (int64_t)strlen(name));
}
