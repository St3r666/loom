/*
 * loom_webview_common.c - shared Loom M5 desktop runtime (strict C11).
 *
 * Owns the sole exported Loom runtime symbols, the bounded request queue,
 * RPC envelope parser/validator, constant-time token check, asset path
 * canonicalization, MIME mapping, and transport vtable dispatch.
 */
#ifdef _WIN32
#ifndef _CRT_SECURE_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <winsock2.h>
#include <windows.h>
#include <bcrypt.h>
#else
#define _POSIX_C_SOURCE 200809L
#define _XOPEN_SOURCE 700
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOOM_WEBVIEW_INTERNAL 1
#include "loom_webview_common.h"

#define LOOM_MAX_ASSET_BYTES ((size_t)256 * 1024 * 1024)
#define LOOM_MAX_PATH_BYTES 4096u
#define LOOM_MAX_JSON_DEPTH 128

/* ------------------------------------------------------------------------- */
/* Small utilities                                                           */
/* ------------------------------------------------------------------------- */

static char *loom_dup_str(const char *s)
{
    size_t n;
    char *p;
    if (!s) return NULL;
    n = strlen(s);
    p = (char *)malloc(n + 1);
    if (!p) return NULL;
    memcpy(p, s, n + 1);
    return p;
}

void loom_buf_init(LoomBuf *b)
{
    b->p = NULL;
    b->len = 0;
    b->cap = 0;
}

void loom_buf_free(LoomBuf *b)
{
    free(b->p);
    b->p = NULL;
    b->len = 0;
    b->cap = 0;
}

static int buf_reserve(LoomBuf *b, size_t extra)
{
    size_t need;
    size_t ncap;
    char *np;
    if (extra > (size_t)-1 - b->len - 1) return 0;
    need = b->len + extra + 1;
    if (need <= b->cap) return 1;
    ncap = b->cap ? b->cap : 64;
    while (ncap < need) {
        if (ncap > (size_t)-1 / 2) return 0;
        ncap *= 2;
    }
    np = (char *)realloc(b->p, ncap);
    if (!np) return 0;
    b->p = np;
    b->cap = ncap;
    return 1;
}

int loom_buf_put(LoomBuf *b, const char *s, size_t n)
{
    if (!buf_reserve(b, n)) return 0;
    if (n) memcpy(b->p + b->len, s, n);
    b->len += n;
    b->p[b->len] = '\0';
    return 1;
}

int loom_buf_puts(LoomBuf *b, const char *s)
{
    return loom_buf_put(b, s, strlen(s));
}

int loom_buf_putc(LoomBuf *b, char c)
{
    return loom_buf_put(b, &c, 1);
}

void loom_buf_reset(LoomBuf *b)
{
    b->len = 0;
    if (b->p) b->p[0] = '\0';
}

static uint64_t now_mono_ms(void)
{
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000u + (uint64_t)(ts.tv_nsec / 1000000L);
#endif
}

/* ------------------------------------------------------------------------- */
/* Queue lock / condition variable abstraction                               */
/* ------------------------------------------------------------------------- */

static void rt_lock(LoomRuntime *rt)
{
#ifdef _WIN32
    AcquireSRWLockExclusive(&rt->mu);
#else
    (void)pthread_mutex_lock(&rt->mu);
#endif
}

static void rt_unlock(LoomRuntime *rt)
{
#ifdef _WIN32
    ReleaseSRWLockExclusive(&rt->mu);
#else
    (void)pthread_mutex_unlock(&rt->mu);
#endif
}

static void rt_broadcast(LoomRuntime *rt)
{
#ifdef _WIN32
    WakeAllConditionVariable(&rt->cv);
#else
    (void)pthread_cond_broadcast(&rt->cv);
#endif
}

/* Waits up to timeout_ms (0xFFFFFFFFu = infinite). Caller holds rt->mu.
 * Returns 1 if signaled, 0 on timeout. */
static int rt_wait(LoomRuntime *rt, unsigned int timeout_ms, int infinite)
{
#ifdef _WIN32
    DWORD ms = infinite ? INFINITE : (DWORD)timeout_ms;
    return SleepConditionVariableSRW(&rt->cv, &rt->mu, ms, 0) ? 1 : 0;
#else
    if (infinite) {
        return pthread_cond_wait(&rt->cv, &rt->mu) == 0 ? 1 : 0;
    } else {
        struct timespec ts;
        uint64_t total_ns;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        total_ns = (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec
                   + (uint64_t)timeout_ms * 1000000ull;
        ts.tv_sec = (time_t)(total_ns / 1000000000ull);
        ts.tv_nsec = (long)(total_ns % 1000000000ull);
        return pthread_cond_timedwait(&rt->cv, &rt->mu, &ts) == 0 ? 1 : 0;
    }
#endif
}

static void rt_mutex_init(LoomRuntime *rt)
{
#ifdef _WIN32
    InitializeSRWLock(&rt->mu);
    InitializeConditionVariable(&rt->cv);
#else
    pthread_condattr_t attr;
    (void)pthread_mutex_init(&rt->mu, NULL);
    (void)pthread_condattr_init(&attr);
    (void)pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    (void)pthread_cond_init(&rt->cv, &attr);
    (void)pthread_condattr_destroy(&attr);
#endif
}

static void rt_mutex_destroy(LoomRuntime *rt)
{
#ifndef _WIN32
    (void)pthread_cond_destroy(&rt->cv);
    (void)pthread_mutex_destroy(&rt->mu);
#else
    (void)rt;
#endif
}

/* ------------------------------------------------------------------------- */
/* Token helpers                                                             */
/* ------------------------------------------------------------------------- */

static int hex_nibble(char c)
{
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    return -1;
}

int loom_common_token_is_valid(const char *s)
{
    size_t i;
    if (!s) return 0;
    for (i = 0; i < LOOM_TOKEN_LEN; i++) {
        if (hex_nibble(s[i]) < 0) return 0;
    }
    return s[LOOM_TOKEN_LEN] == '\0';
}

int loom_common_token_equal(const char *a, const char *b)
{
    unsigned int diff = 0;
    size_t i;
    if (!a || !b) return 0;
    /* Both buffers are at least 33 bytes: caller validated length 32 first. */
    for (i = 0; i < LOOM_TOKEN_LEN; i++) {
        diff |= (unsigned int)((unsigned char)a[i] ^ (unsigned char)b[i]);
    }
    diff |= (unsigned int)((unsigned char)a[LOOM_TOKEN_LEN]
                           | (unsigned char)b[LOOM_TOKEN_LEN]);
    return diff == 0;
}

int loom_common_generate_token(char out[LOOM_TOKEN_LEN + 1])
{
    static const char hexdigits[] = "0123456789abcdef";
    unsigned char raw[16];
    size_t i;
    int ok = 0;
#ifdef _WIN32
    {
        NTSTATUS st = BCryptGenRandom(NULL, (PUCHAR)raw, (ULONG)sizeof(raw),
                                      BCRYPT_USE_SYSTEM_PREFERRED_RNG);
        ok = BCRYPT_SUCCESS(st) ? 1 : 0;
    }
#else
    {
        int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
        if (fd >= 0) {
            size_t got = 0;
            while (got < sizeof(raw)) {
                ssize_t r = read(fd, raw + got, sizeof(raw) - got);
                if (r < 0) {
                    if (errno == EINTR) continue;
                    break;
                }
                if (r == 0) break;
                got += (size_t)r;
            }
            ok = (got == sizeof(raw)) ? 1 : 0;
            (void)close(fd);
        }
    }
#endif
    if (!ok) return 0;
    for (i = 0; i < sizeof(raw); i++) {
        out[i * 2] = hexdigits[raw[i] >> 4];
        out[i * 2 + 1] = hexdigits[raw[i] & 0x0F];
    }
    out[LOOM_TOKEN_LEN] = '\0';
    return 1;
}

/* ------------------------------------------------------------------------- */
/* UTF-8 and JSON helpers                                                    */
/* ------------------------------------------------------------------------- */

static int utf8_valid(const char *s, size_t n)
{
    size_t i = 0;
    while (i < n) {
        unsigned char c = (unsigned char)s[i];
        if (c < 0x80) {
            i++;
        } else if (c >= 0xC2 && c <= 0xDF) {
            if (i + 1 >= n || ((unsigned char)s[i + 1] & 0xC0) != 0x80) return 0;
            i += 2;
        } else if (c == 0xE0) {
            unsigned char c1;
            if (i + 2 >= n) return 0;
            c1 = (unsigned char)s[i + 1];
            if (c1 < 0xA0 || c1 > 0xBF || ((unsigned char)s[i + 2] & 0xC0) != 0x80) return 0;
            i += 3;
        } else if ((c >= 0xE1 && c <= 0xEC) || c == 0xEE || c == 0xEF) {
            if (i + 2 >= n || ((unsigned char)s[i + 1] & 0xC0) != 0x80
                || ((unsigned char)s[i + 2] & 0xC0) != 0x80) return 0;
            i += 3;
        } else if (c == 0xED) {
            unsigned char c1;
            if (i + 2 >= n) return 0;
            c1 = (unsigned char)s[i + 1];
            if (c1 < 0x80 || c1 > 0x9F || ((unsigned char)s[i + 2] & 0xC0) != 0x80) return 0;
            i += 3;
        } else if (c == 0xF0) {
            unsigned char c1;
            if (i + 3 >= n) return 0;
            c1 = (unsigned char)s[i + 1];
            if (c1 < 0x90 || c1 > 0xBF || ((unsigned char)s[i + 2] & 0xC0) != 0x80
                || ((unsigned char)s[i + 3] & 0xC0) != 0x80) return 0;
            i += 4;
        } else if (c >= 0xF1 && c <= 0xF3) {
            if (i + 3 >= n || ((unsigned char)s[i + 1] & 0xC0) != 0x80
                || ((unsigned char)s[i + 2] & 0xC0) != 0x80
                || ((unsigned char)s[i + 3] & 0xC0) != 0x80) return 0;
            i += 4;
        } else if (c == 0xF4) {
            unsigned char c1;
            if (i + 3 >= n) return 0;
            c1 = (unsigned char)s[i + 1];
            if (c1 < 0x80 || c1 > 0x8F || ((unsigned char)s[i + 2] & 0xC0) != 0x80
                || ((unsigned char)s[i + 3] & 0xC0) != 0x80) return 0;
            i += 4;
        } else {
            return 0;
        }
    }
    return 1;
}

static int is_ws(char c)
{
    return c == ' ' || c == '\t' || c == '\n' || c == '\r';
}

static int is_digit(char c)
{
    return c >= '0' && c <= '9';
}

typedef struct JsonScan {
    const char *s;
    size_t len;
    size_t pos;
    int depth;
} JsonScan;

static void js_ws(JsonScan *j)
{
    while (j->pos < j->len && is_ws(j->s[j->pos])) j->pos++;
}

static int js_hex4(JsonScan *j, unsigned int *out)
{
    unsigned int v = 0;
    int k;
    if (j->pos + 4 > j->len) return 0;
    for (k = 0; k < 4; k++) {
        int h = hex_nibble(j->s[j->pos + (size_t)k]);
        if (h < 0) return 0;
        v = (v << 4) | (unsigned int)h;
    }
    j->pos += 4;
    *out = v;
    return 1;
}

/* Parses a JSON string. When out is NULL the decoded bytes are validated
 * (including UTF-8) and discarded. Embedded NUL escapes are rejected. */
static int js_string(JsonScan *j, LoomBuf *out)
{
    LoomBuf tmp;
    LoomBuf *dst;
    int own = (out == NULL);
    if (j->pos >= j->len || j->s[j->pos] != '"') return 0;
    if (own) loom_buf_init(&tmp);
    dst = own ? &tmp : out;
    j->pos++;
    for (;;) {
        unsigned char c;
        if (j->pos >= j->len) goto fail;
        c = (unsigned char)j->s[j->pos++];
        if (c == '"') break;
        if (c < 0x20) goto fail;
        if (c == '\\') {
            char e;
            char outb[4];
            size_t outn = 0;
            unsigned int cp;
            if (j->pos >= j->len) goto fail;
            e = j->s[j->pos++];
            switch (e) {
            case '"': outb[0] = '"'; outn = 1; break;
            case '\\': outb[0] = '\\'; outn = 1; break;
            case '/': outb[0] = '/'; outn = 1; break;
            case 'b': outb[0] = '\b'; outn = 1; break;
            case 'f': outb[0] = '\f'; outn = 1; break;
            case 'n': outb[0] = '\n'; outn = 1; break;
            case 'r': outb[0] = '\r'; outn = 1; break;
            case 't': outb[0] = '\t'; outn = 1; break;
            case 'u':
                if (!js_hex4(j, &cp)) goto fail;
                if (cp == 0) goto fail;
                if (cp >= 0xD800u && cp <= 0xDBFFu) {
                    unsigned int lo;
                    if (j->pos + 1 >= j->len || j->s[j->pos] != '\\'
                        || j->s[j->pos + 1] != 'u') goto fail;
                    j->pos += 2;
                    if (!js_hex4(j, &lo)) goto fail;
                    if (lo < 0xDC00u || lo > 0xDFFFu) goto fail;
                    cp = 0x10000u + ((cp - 0xD800u) << 10) + (lo - 0xDC00u);
                } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                    goto fail;
                }
                if (cp < 0x80u) {
                    outb[0] = (char)cp;
                    outn = 1;
                } else if (cp < 0x800u) {
                    outb[0] = (char)(0xC0u | (cp >> 6));
                    outb[1] = (char)(0x80u | (cp & 0x3Fu));
                    outn = 2;
                } else if (cp < 0x10000u) {
                    outb[0] = (char)(0xE0u | (cp >> 12));
                    outb[1] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
                    outb[2] = (char)(0x80u | (cp & 0x3Fu));
                    outn = 3;
                } else {
                    outb[0] = (char)(0xF0u | (cp >> 18));
                    outb[1] = (char)(0x80u | ((cp >> 12) & 0x3Fu));
                    outb[2] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
                    outb[3] = (char)(0x80u | (cp & 0x3Fu));
                    outn = 4;
                }
                break;
            default:
                goto fail;
            }
            if (!loom_buf_put(dst, outb, outn)) goto fail;
        } else {
            if (!loom_buf_putc(dst, (char)c)) goto fail;
        }
    }
    if (!buf_reserve(dst, 0)) goto fail;
    dst->p[dst->len] = '\0';
    if (!utf8_valid(dst->p, dst->len)) goto fail;
    if (own) loom_buf_free(&tmp);
    return 1;
fail:
    if (own) loom_buf_free(&tmp);
    return 0;
}

static int js_number(JsonScan *j)
{
    size_t p = j->pos;
    if (p < j->len && j->s[p] == '-') p++;
    if (p >= j->len) return 0;
    if (j->s[p] == '0') {
        p++;
    } else if (j->s[p] >= '1' && j->s[p] <= '9') {
        while (p < j->len && is_digit(j->s[p])) p++;
    } else {
        return 0;
    }
    if (p < j->len && j->s[p] == '.') {
        p++;
        if (p >= j->len || !is_digit(j->s[p])) return 0;
        while (p < j->len && is_digit(j->s[p])) p++;
    }
    if (p < j->len && (j->s[p] == 'e' || j->s[p] == 'E')) {
        p++;
        if (p < j->len && (j->s[p] == '+' || j->s[p] == '-')) p++;
        if (p >= j->len || !is_digit(j->s[p])) return 0;
        while (p < j->len && is_digit(j->s[p])) p++;
    }
    j->pos = p;
    return 1;
}

static int js_value(JsonScan *j)
{
    char c;
    js_ws(j);
    if (j->pos >= j->len) return 0;
    c = j->s[j->pos];
    if (c == '{' || c == '[') {
        char close = (c == '{') ? '}' : ']';
        if (j->depth >= LOOM_MAX_JSON_DEPTH) return 0;
        j->depth++;
        j->pos++;
        js_ws(j);
        if (j->pos < j->len && j->s[j->pos] == close) {
            j->pos++;
            j->depth--;
            return 1;
        }
        for (;;) {
            js_ws(j);
            if (c == '{') {
                if (!js_string(j, NULL)) return 0;
                js_ws(j);
                if (j->pos >= j->len || j->s[j->pos] != ':') return 0;
                j->pos++;
            }
            if (!js_value(j)) return 0;
            js_ws(j);
            if (j->pos >= j->len) return 0;
            if (j->s[j->pos] == ',') {
                j->pos++;
                continue;
            }
            if (j->s[j->pos] == close) {
                j->pos++;
                j->depth--;
                return 1;
            }
            return 0;
        }
    }
    if (c == '"') return js_string(j, NULL);
    if (c == '-' || is_digit(c)) return js_number(j);
    if (j->len - j->pos >= 4 && memcmp(j->s + j->pos, "true", 4) == 0) {
        j->pos += 4;
        return 1;
    }
    if (j->len - j->pos >= 5 && memcmp(j->s + j->pos, "false", 5) == 0) {
        j->pos += 5;
        return 1;
    }
    if (j->len - j->pos >= 4 && memcmp(j->s + j->pos, "null", 4) == 0) {
        j->pos += 4;
        return 1;
    }
    return 0;
}

LoomFrameResult loom_common_parse_frame(const char *json, size_t len,
                                        const char *expected_token,
                                        int64_t *out_id, char **out_method,
                                        char **out_params)
{
    JsonScan j;
    LoomBuf key;
    LoomBuf method;
    char token_buf[LOOM_TOKEN_LEN + 1];
    int have_token = 0;
    int token_ok = 0;
    int have_id = 0;
    int have_method = 0;
    int have_params = 0;
    unsigned int seen = 0;
    int64_t id_val = 0;
    size_t params_start = 0;
    size_t params_end = 0;
    LoomFrameResult result = LOOM_FRAME_MALFORMED;

    if (out_id) *out_id = 0;
    if (out_method) *out_method = NULL;
    if (out_params) *out_params = NULL;
    if (!json || !expected_token || len > LOOM_MAX_FRAME_BYTES) return LOOM_FRAME_MALFORMED;

    loom_buf_init(&key);
    loom_buf_init(&method);
    token_buf[0] = '\0';
    j.s = json;
    j.len = len;
    j.pos = 0;
    j.depth = 0;

    js_ws(&j);
    if (j.pos >= j.len || j.s[j.pos] != '{') goto done;
    j.pos++;
    js_ws(&j);
    if (j.pos < j.len && j.s[j.pos] == '}') {
        j.pos++;
        goto after_object;
    }
    for (;;) {
        int kind = 0; /* 1=token 2=id 3=method 4=params */
        unsigned int bit;
        js_ws(&j);
        loom_buf_reset(&key);
        if (!js_string(&j, &key)) goto done;
        if (strcmp(key.p, "token") == 0) {
            kind = 1;
            bit = 1u;
        } else if (strcmp(key.p, "id") == 0) {
            kind = 2;
            bit = 2u;
        } else if (strcmp(key.p, "method") == 0) {
            kind = 3;
            bit = 4u;
        } else if (strcmp(key.p, "params") == 0) {
            kind = 4;
            bit = 8u;
        } else {
            bit = 0u;
        }
        if (bit && (seen & bit)) goto done;
        seen |= bit;
        js_ws(&j);
        if (j.pos >= j.len || j.s[j.pos] != ':') goto done;
        j.pos++;
        js_ws(&j);
        if (kind == 1) {
            have_token = 1;
            if (j.pos < j.len && j.s[j.pos] == '"') {
                LoomBuf tok;
                loom_buf_init(&tok);
                loom_buf_reset(&tok);
                if (!js_string(&j, &tok)) {
                    loom_buf_free(&tok);
                    goto done;
                }
                if (tok.len == LOOM_TOKEN_LEN && loom_common_token_is_valid(tok.p)) {
                    memcpy(token_buf, tok.p, LOOM_TOKEN_LEN + 1);
                    token_ok = 1;
                }
                loom_buf_free(&tok);
            } else {
                token_ok = 0;
                if (!js_value(&j)) goto done;
            }
        } else if (kind == 2) {
            size_t start = j.pos;
            size_t k;
            int64_t v = 0;
            if (start >= j.len || !(j.s[start] == '-' || is_digit(j.s[start]))) goto done;
            if (!js_number(&j)) goto done;
            for (k = start; k < j.pos; k++) {
                int d;
                if (j.s[k] == '-' || j.s[k] == '+' || j.s[k] == '.' || j.s[k] == 'e'
                    || j.s[k] == 'E') {
                    goto done;
                }
                d = j.s[k] - '0';
                if (v > (INT64_MAX - d) / 10) goto done;
                v = v * 10 + d;
            }
            if (j.s[start] == '-' || v <= 0) goto done;
            id_val = v;
            have_id = 1;
        } else if (kind == 3) {
            if (j.pos >= j.len || j.s[j.pos] != '"') goto done;
            loom_buf_reset(&method);
            if (!js_string(&j, &method)) goto done;
            have_method = 1;
        } else if (kind == 4) {
            params_start = j.pos;
            if (!js_value(&j)) goto done;
            params_end = j.pos;
            have_params = 1;
        } else {
            if (!js_value(&j)) goto done;
        }
        js_ws(&j);
        if (j.pos >= j.len) goto done;
        if (j.s[j.pos] == ',') {
            j.pos++;
            continue;
        }
        if (j.s[j.pos] == '}') {
            j.pos++;
            break;
        }
        goto done;
    }

after_object:
    js_ws(&j);
    if (j.pos != j.len) goto done;
    if (!have_id || !have_method || !have_params) goto done;
    if (!have_token || !token_ok || !loom_common_token_equal(token_buf, expected_token)) {
        result = LOOM_FRAME_BAD_TOKEN;
        goto done;
    }
    {
        LoomBuf params;
        loom_buf_init(&params);
        if (!loom_buf_put(&params, json + params_start, params_end - params_start)) {
            loom_buf_free(&params);
            goto done;
        }
        if (!method.p) {
            if (!buf_reserve(&method, 0)) {
                loom_buf_free(&params);
                goto done;
            }
            method.p[0] = '\0';
        }
        if (out_id) *out_id = id_val;
        if (out_method) *out_method = method.p; else free(method.p);
        method.p = NULL;
        if (out_params) *out_params = params.p; else free(params.p);
        result = LOOM_FRAME_OK;
    }

done:
    loom_buf_free(&key);
    loom_buf_free(&method);
    return result;
}

static void json_escape_append(LoomBuf *b, const char *s)
{
    static const char hexd[] = "0123456789abcdef";
    size_t i;
    if (!s) return;
    for (i = 0; s[i]; i++) {
        unsigned char c = (unsigned char)s[i];
        switch (c) {
        case '"': (void)loom_buf_puts(b, "\\\""); break;
        case '\\': (void)loom_buf_puts(b, "\\\\"); break;
        case '\b': (void)loom_buf_puts(b, "\\b"); break;
        case '\f': (void)loom_buf_puts(b, "\\f"); break;
        case '\n': (void)loom_buf_puts(b, "\\n"); break;
        case '\r': (void)loom_buf_puts(b, "\\r"); break;
        case '\t': (void)loom_buf_puts(b, "\\t"); break;
        default:
            if (c < 0x20) {
                char esc[6];
                esc[0] = '\\';
                esc[1] = 'u';
                esc[2] = '0';
                esc[3] = '0';
                esc[4] = hexd[(c >> 4) & 0x0F];
                esc[5] = hexd[c & 0x0F];
                (void)loom_buf_put(b, esc, 6);
            } else {
                (void)loom_buf_putc(b, (char)c);
            }
            break;
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Request path decoding and validation                                      */
/* ------------------------------------------------------------------------- */

/* Decodes /a/%62?query into out_rel ("a/b"), rejecting NUL, %2f/%5c, raw
 * backslash, control characters, '.', '..', empty segments, and ':'. */
static int decode_url_path(const char *raw_path, LoomBuf *out_rel, int *is_root)
{
    LoomBuf dec;
    size_t plen = 0;
    size_t i;
    int ok = 0;
    if (!raw_path || raw_path[0] != '/') return 0;
    while (raw_path[plen] && raw_path[plen] != '?' && raw_path[plen] != '#') plen++;
    if (plen > LOOM_MAX_PATH_BYTES) return 0;
    loom_buf_init(&dec);
    i = 0;
    while (i < plen) {
        unsigned char c = (unsigned char)raw_path[i];
        if (c == '%') {
            int h1, h2;
            unsigned int v;
            if (i + 2 >= plen) goto done;
            h1 = hex_nibble(raw_path[i + 1]);
            h2 = hex_nibble(raw_path[i + 2]);
            if (h1 < 0 || h2 < 0) goto done;
            v = (unsigned int)((h1 << 4) | h2);
            if (v == 0 || v == '/' || v == '\\') goto done;
            if (!loom_buf_putc(&dec, (char)v)) goto done;
            i += 3;
        } else if (c == '\\' || c < 0x20 || c == 0x7F) {
            goto done;
        } else {
            if (!loom_buf_putc(&dec, (char)c)) goto done;
            i++;
        }
    }
    if (dec.len == 0 || dec.p[0] != '/') goto done;
    if (dec.len == 1) {
        *is_root = 1;
        loom_buf_reset(out_rel);
        if (!loom_buf_put(out_rel, "", 0)) goto done;
        ok = 1;
        goto done;
    }
    {
        LoomBuf rel;
        size_t pos = 1;
        loom_buf_init(&rel);
        while (pos <= dec.len) {
            size_t start = pos;
            size_t seglen;
            while (pos < dec.len && dec.p[pos] != '/') pos++;
            seglen = pos - start;
            if (seglen == 0) goto rel_fail;
            {
                const char *seg = dec.p + start;
                size_t k;
                for (k = 0; k < seglen; k++) {
                    if (seg[k] == ':' || (unsigned char)seg[k] < 0x20
                        || (unsigned char)seg[k] == 0x7F) goto rel_fail;
                }
                if (seglen == 1 && seg[0] == '.') goto rel_fail;
                if (seglen == 2 && seg[0] == '.' && seg[1] == '.') goto rel_fail;
            }
            if (rel.len && !loom_buf_putc(&rel, '/')) goto rel_fail;
            if (!loom_buf_put(&rel, dec.p + start, seglen)) goto rel_fail;
            if (pos >= dec.len) break;
            pos++;
        }
        *is_root = 0;
        if (!loom_buf_put(&rel, "", 0)) goto rel_fail;
        loom_buf_free(out_rel);
        *out_rel = rel;
        ok = 1;
        goto done;
    rel_fail:
        loom_buf_free(&rel);
        goto done;
    }
done:
    loom_buf_free(&dec);
    return ok;
}

static int validate_entry_string(const char *entry)
{
    size_t len;
    size_t i;
    size_t seg_start;
    if (!entry || !entry[0]) return 0;
    len = strlen(entry);
    if (len > LOOM_MAX_PATH_BYTES) return 0;
    if (entry[0] == '/' || entry[0] == '\\') return 0;
    if (len >= 2 && ((entry[0] >= 'A' && entry[0] <= 'Z')
                     || (entry[0] >= 'a' && entry[0] <= 'z')) && entry[1] == ':') {
        return 0;
    }
    if (strstr(entry, "..") != NULL) return 0;
    for (i = 0; i < len; i++) {
        unsigned char c = (unsigned char)entry[i];
        if (c == '\\' || c == ':' || c < 0x20 || c == 0x7F) return 0;
    }
    seg_start = 0;
    for (i = 0; i <= len; i++) {
        if (i == len || entry[i] == '/') {
            size_t seglen = i - seg_start;
            if (seglen == 0) return 0;
            if (seglen == 1 && entry[seg_start] == '.') return 0;
            seg_start = i + 1;
        }
    }
    return 1;
}

/* ------------------------------------------------------------------------- */
/* Platform path helpers                                                     */
/* ------------------------------------------------------------------------- */

#ifdef _WIN32

static int win_seg_valid(const wchar_t *seg, size_t len)
{
    size_t i;
    size_t base_len;
    wchar_t u0, u1, u2;
    if (len == 0) return 0;
    for (i = 0; i < len; i++) {
        wchar_t c = seg[i];
        if (c < 0x20 || c == L':' || c == L'<' || c == L'>' || c == L'"'
            || c == L'|' || c == L'?' || c == L'*') return 0;
    }
    if (seg[len - 1] == L'.' || seg[len - 1] == L' ') return 0;
    if ((len == 1 && seg[0] == L'.') || (len == 2 && seg[0] == L'.' && seg[1] == L'.')) return 0;
    base_len = 0;
    while (base_len < len && seg[base_len] != L'.') base_len++;
    while (base_len > 0 && seg[base_len - 1] == L' ') base_len--;
    u0 = (base_len > 0 && seg[0] >= L'a' && seg[0] <= L'z') ? (wchar_t)(seg[0] - 32) : (base_len > 0 ? seg[0] : 0);
    u1 = (base_len > 1 && seg[1] >= L'a' && seg[1] <= L'z') ? (wchar_t)(seg[1] - 32) : (base_len > 1 ? seg[1] : 0);
    u2 = (base_len > 2 && seg[2] >= L'a' && seg[2] <= L'z') ? (wchar_t)(seg[2] - 32) : (base_len > 2 ? seg[2] : 0);
    if (base_len == 3) {
        if ((u0 == L'C' && u1 == L'O' && u2 == L'N')
            || (u0 == L'P' && u1 == L'R' && u2 == L'N')
            || (u0 == L'A' && u1 == L'U' && u2 == L'X')
            || (u0 == L'N' && u1 == L'U' && u2 == L'L')) return 0;
    }
    if (base_len == 4) {
        if ((u0 == L'C' && u1 == L'O' && u2 == L'M') || (u0 == L'L' && u1 == L'P' && u2 == L'T')) {
            wchar_t d = seg[3];
            if (d >= L'1' && d <= L'9') return 0;
        }
    }
    return 1;
}

wchar_t *loom_win_utf8_to_wide(const char *s)
{
    int n;
    wchar_t *w;
    if (!s) return NULL;
    n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, NULL, 0);
    if (n <= 0) return NULL;
    w = (wchar_t *)malloc((size_t)n * sizeof(wchar_t));
    if (!w) return NULL;
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, w, n) != n) {
        free(w);
        return NULL;
    }
    return w;
}

char *loom_win_wide_to_utf8(const wchar_t *w)
{
    int n;
    char *s;
    if (!w) return NULL;
    n = WideCharToMultiByte(CP_UTF8, 0, w, -1, NULL, 0, NULL, NULL);
    if (n <= 0) return NULL;
    s = (char *)malloc((size_t)n);
    if (!s) return NULL;
    if (WideCharToMultiByte(CP_UTF8, 0, w, -1, s, n, NULL, NULL) != n) {
        free(s);
        return NULL;
    }
    return s;
}

wchar_t *loom_win_strip_prefix(const wchar_t *p)
{
    const wchar_t *src = p;
    size_t len;
    wchar_t *out;
    if (!p) return NULL;
    if (wcsncmp(p, L"\\\\?\\UNC\\", 8) == 0) {
        len = wcslen(p + 8);
        out = (wchar_t *)malloc((len + 3) * sizeof(wchar_t));
        if (!out) return NULL;
        out[0] = L'\\';
        out[1] = L'\\';
        memcpy(out + 2, p + 8, (len + 1) * sizeof(wchar_t));
        return out;
    }
    if (wcsncmp(p, L"\\\\?\\", 4) == 0) src = p + 4;
    len = wcslen(src);
    out = (wchar_t *)malloc((len + 1) * sizeof(wchar_t));
    if (!out) return NULL;
    memcpy(out, src, (len + 1) * sizeof(wchar_t));
    return out;
}

int loom_win_is_abs_path(const wchar_t *p)
{
    if (!p || !p[0]) return 0;
    if (((p[0] >= L'A' && p[0] <= L'Z') || (p[0] >= L'a' && p[0] <= L'z'))
        && p[1] == L':' && (p[2] == L'\\' || p[2] == L'/')) return 1;
    if (p[0] == L'\\' && p[1] == L'\\' && p[2] != L'\0' && p[2] != L'?' && p[2] != L'.') return 1;
    return 0;
}

int loom_win_has_dotdot(const wchar_t *p)
{
    const wchar_t *s = p;
    if (!p) return 1;
    while (*s) {
        const wchar_t *start;
        size_t len;
        while (*s == L'\\' || *s == L'/') s++;
        start = s;
        while (*s && *s != L'\\' && *s != L'/') s++;
        len = (size_t)(s - start);
        if (len == 2 && start[0] == L'.' && start[1] == L'.') return 1;
    }
    return 0;
}

int loom_win_mkdir_all(const wchar_t *path)
{
    size_t len;
    size_t i;
    wchar_t *tmp;
    DWORD attr;
    if (!path || !path[0]) return 0;
    len = wcslen(path);
    tmp = (wchar_t *)malloc((len + 1) * sizeof(wchar_t));
    if (!tmp) return 0;
    memcpy(tmp, path, (len + 1) * sizeof(wchar_t));
    while (len > 3 && (tmp[len - 1] == L'\\' || tmp[len - 1] == L'/')) tmp[--len] = L'\0';
    for (i = 1; i < len; i++) {
        if (tmp[i] == L'\\' || tmp[i] == L'/') {
            wchar_t saved = tmp[i];
            tmp[i] = L'\0';
            (void)CreateDirectoryW(tmp, NULL);
            tmp[i] = saved;
        }
    }
    if (!CreateDirectoryW(tmp, NULL)) {
        attr = GetFileAttributesW(tmp);
        if (attr == INVALID_FILE_ATTRIBUTES || !(attr & FILE_ATTRIBUTE_DIRECTORY)) {
            free(tmp);
            return 0;
        }
    }
    free(tmp);
    return 1;
}

wchar_t *loom_win_canonical_dir(const wchar_t *path)
{
    HANDLE h;
    DWORD attr;
    wchar_t *buf;
    wchar_t *res;
    DWORD n;
    if (!path || !path[0]) return NULL;
    attr = GetFileAttributesW(path);
    if (attr == INVALID_FILE_ATTRIBUTES || !(attr & FILE_ATTRIBUTE_DIRECTORY)) return NULL;
    h = CreateFileW(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, NULL);
    if (h == INVALID_HANDLE_VALUE) return NULL;
    buf = (wchar_t *)malloc(32768u * sizeof(wchar_t));
    if (!buf) {
        CloseHandle(h);
        return NULL;
    }
    n = GetFinalPathNameByHandleW(h, buf, 32768u, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    CloseHandle(h);
    if (n == 0 || n >= 32768u) {
        free(buf);
        return NULL;
    }
    res = loom_win_strip_prefix(buf);
    free(buf);
    return res;
}

typedef struct WinResolved {
    int status;
    HANDLE handle;
    wchar_t *full;
} WinResolved;

static void win_resolve_file(const wchar_t *root_w, const wchar_t *rel_w, WinResolved *out)
{
    size_t root_len;
    size_t rel_len;
    size_t cap;
    wchar_t *cur;
    const wchar_t *s;
    size_t cur_len;
    out->status = LOOM_ASSET_NOT_FOUND;
    out->handle = INVALID_HANDLE_VALUE;
    out->full = NULL;
    if (!root_w || !rel_w || !rel_w[0]) return;
    root_len = wcslen(root_w);
    rel_len = wcslen(rel_w);
    cap = root_len + rel_len + 4;
    cur = (wchar_t *)malloc(cap * sizeof(wchar_t));
    if (!cur) return;
    memcpy(cur, root_w, (root_len + 1) * sizeof(wchar_t));
    /* strip trailing separators from root copy */
    cur_len = root_len;
    while (cur_len > 3 && (cur[cur_len - 1] == L'\\' || cur[cur_len - 1] == L'/')) {
        cur[--cur_len] = L'\0';
    }
    s = rel_w;
    while (*s == L'/' || *s == L'\\') s++;
    if (!*s) {
        free(cur);
        return;
    }
    for (;;) {
        const wchar_t *seg_start = s;
        size_t seg_len;
        int last;
        HANDLE h;
        BY_HANDLE_FILE_INFORMATION info;
        DWORD flags;
        DWORD access;
        while (*s && *s != L'/' && *s != L'\\') s++;
        seg_len = (size_t)(s - seg_start);
        last = (*s == L'\0');
        if (!win_seg_valid(seg_start, seg_len)) {
            out->status = LOOM_ASSET_FORBIDDEN;
            free(cur);
            return;
        }
        if (cur_len + 1 + seg_len + 1 > cap) {
            out->status = LOOM_ASSET_NOT_FOUND;
            free(cur);
            return;
        }
        cur[cur_len++] = L'\\';
        memcpy(cur + cur_len, seg_start, seg_len * sizeof(wchar_t));
        cur_len += seg_len;
        cur[cur_len] = L'\0';
        flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        access = last ? GENERIC_READ : 0;
        h = CreateFileW(cur, access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        NULL, OPEN_EXISTING, flags, NULL);
        if (h == INVALID_HANDLE_VALUE) {
            DWORD e = GetLastError();
            if (e == ERROR_ACCESS_DENIED || e == ERROR_SHARING_VIOLATION
                || e == ERROR_CANT_ACCESS_FILE) {
                out->status = LOOM_ASSET_FORBIDDEN;
            } else {
                out->status = LOOM_ASSET_NOT_FOUND;
            }
            free(cur);
            return;
        }
        if (!GetFileInformationByHandle(h, &info)) {
            CloseHandle(h);
            out->status = LOOM_ASSET_NOT_FOUND;
            free(cur);
            return;
        }
        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) {
            CloseHandle(h);
            out->status = LOOM_ASSET_FORBIDDEN;
            free(cur);
            return;
        }
        if (!last) {
            if (!(info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)) {
                CloseHandle(h);
                out->status = LOOM_ASSET_NOT_FOUND;
                free(cur);
                return;
            }
            CloseHandle(h);
            while (*s == L'/' || *s == L'\\') s++;
            continue;
        }
        if ((info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)
            || (info.dwFileAttributes & FILE_ATTRIBUTE_DEVICE)
            || GetFileType(h) != FILE_TYPE_DISK) {
            CloseHandle(h);
            out->status = LOOM_ASSET_NOT_FOUND;
            free(cur);
            return;
        }
        {
            wchar_t *fbuf = (wchar_t *)malloc(32768u * sizeof(wchar_t));
            DWORD fn;
            wchar_t *cfinal;
            int contained = 0;
            if (!fbuf) {
                CloseHandle(h);
                out->status = LOOM_ASSET_NOT_FOUND;
                free(cur);
                return;
            }
            fn = GetFinalPathNameByHandleW(h, fbuf, 32768u, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
            if (fn == 0 || fn >= 32768u) {
                free(fbuf);
                CloseHandle(h);
                out->status = LOOM_ASSET_FORBIDDEN;
                free(cur);
                return;
            }
            cfinal = loom_win_strip_prefix(fbuf);
            free(fbuf);
            if (cfinal) {
                size_t clen = wcslen(cfinal);
                size_t rlen = wcslen(root_w);
                while (rlen > 0 && root_w[rlen - 1] == L'\\') rlen--;
                if (clen > rlen && cfinal[rlen] == L'\\'
                    && rlen > 0
                    && CompareStringOrdinal(cfinal, (int)rlen, root_w, (int)rlen, TRUE) == CSTR_EQUAL) {
                    contained = 1;
                }
                free(cfinal);
            }
            if (!contained) {
                CloseHandle(h);
                out->status = LOOM_ASSET_FORBIDDEN;
                free(cur);
                return;
            }
        }
        out->status = LOOM_ASSET_OK;
        out->handle = h;
        out->full = cur;
        return;
    }
}

static int win_read_handle(HANDLE h, char **out_data, size_t *out_len)
{
    LARGE_INTEGER size;
    size_t len;
    char *data;
    size_t got = 0;
    if (!GetFileSizeEx(h, &size)) return 0;
    if (size.QuadPart < 0 || (unsigned long long)size.QuadPart > (unsigned long long)LOOM_MAX_ASSET_BYTES) {
        return 0;
    }
    len = (size_t)size.QuadPart;
    data = (char *)malloc(len ? len + 1 : 1);
    if (!data) return 0;
    while (got < len) {
        DWORD chunk = (DWORD)((len - got) > 0x01000000u ? 0x01000000u : (len - got));
        DWORD nread = 0;
        if (!ReadFile(h, data + got, chunk, &nread, NULL) || nread == 0) {
            free(data);
            return 0;
        }
        got += (size_t)nread;
    }
    data[len] = '\0';
    *out_data = data;
    *out_len = len;
    return 1;
}

#else /* POSIX */

int loom_posix_is_abs_no_dotdot(const char *p)
{
    size_t len;
    size_t i;
    if (!p || !p[0] || p[0] != '/') return 0;
    len = strlen(p);
    i = 0;
    while (i < len) {
        size_t start;
        size_t seglen;
        while (i < len && p[i] == '/') i++;
        start = i;
        while (i < len && p[i] != '/') i++;
        seglen = i - start;
        if (seglen == 2 && p[start] == '.' && p[start + 1] == '.') return 0;
    }
    return 1;
}

int loom_posix_mkdir_if_missing(const char *path)
{
    struct stat st;
    size_t len;
    size_t i;
    char *tmp;
    if (!path || !path[0]) return 0;
    if (lstat(path, &st) == 0) {
        return S_ISDIR(st.st_mode) ? 1 : 0;
    }
    if (errno != ENOENT) return 0;
    len = strlen(path);
    tmp = (char *)malloc(len + 1);
    if (!tmp) return 0;
    memcpy(tmp, path, len + 1);
    while (len > 1 && tmp[len - 1] == '/') tmp[--len] = '\0';
    for (i = 1; i < len; i++) {
        if (tmp[i] == '/') {
            tmp[i] = '\0';
            if (mkdir(tmp, 0700) != 0 && errno != EEXIST) {
                free(tmp);
                return 0;
            }
            tmp[i] = '/';
        }
    }
    if (mkdir(tmp, 0700) != 0 && errno != EEXIST) {
        free(tmp);
        return 0;
    }
    free(tmp);
    return 1;
}

char *loom_posix_canonical_dir(const char *path)
{
    char *rp;
    struct stat st;
    if (!path || !path[0]) return NULL;
    if (stat(path, &st) != 0 || !S_ISDIR(st.st_mode)) return NULL;
    rp = realpath(path, NULL);
    if (!rp) return NULL;
    if (stat(rp, &st) != 0 || !S_ISDIR(st.st_mode)) {
        free(rp);
        return NULL;
    }
    return rp;
}

static int posix_seg_valid(const char *s, size_t len)
{
    size_t i;
    if (len == 0) return 0;
    for (i = 0; i < len; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c < 0x20 || c == 0x7F) return 0;
    }
    if (len == 1 && s[0] == '.') return 0;
    if (len == 2 && s[0] == '.' && s[1] == '.') return 0;
    return 1;
}

/* Opens "root/rel" without following any symlink component. Returns fd on
 * success (status OK), -1 otherwise with status FORBIDDEN/NOT_FOUND. */
static int posix_open_regular(const char *root, const char *rel, int *status)
{
    size_t root_len;
    size_t rel_len;
    size_t cap;
    char *cur;
    const char *s;
    size_t cur_len;
    *status = LOOM_ASSET_NOT_FOUND;
    if (!root || !rel || !rel[0]) return -1;
    root_len = strlen(root);
    rel_len = strlen(rel);
    cap = root_len + rel_len + 4;
    cur = (char *)malloc(cap);
    if (!cur) return -1;
    memcpy(cur, root, root_len + 1);
    cur_len = root_len;
    while (cur_len > 1 && cur[cur_len - 1] == '/') cur[--cur_len] = '\0';
    s = rel;
    while (*s == '/') s++;
    if (!*s) {
        free(cur);
        return -1;
    }
    for (;;) {
        const char *seg_start = s;
        size_t seg_len;
        int last;
        int fd;
        int flags;
        while (*s && *s != '/') s++;
        seg_len = (size_t)(s - seg_start);
        last = (*s == '\0');
        if (!posix_seg_valid(seg_start, seg_len)) {
            *status = LOOM_ASSET_FORBIDDEN;
            free(cur);
            return -1;
        }
        if (cur_len + 1 + seg_len + 1 > cap) {
            *status = LOOM_ASSET_NOT_FOUND;
            free(cur);
            return -1;
        }
        cur[cur_len++] = '/';
        memcpy(cur + cur_len, seg_start, seg_len);
        cur_len += seg_len;
        cur[cur_len] = '\0';
        flags = O_RDONLY | O_NOFOLLOW | O_CLOEXEC;
        if (!last) flags |= O_DIRECTORY;
        fd = open(cur, flags);
        if (fd < 0) {
            int e = errno;
            if (e == ELOOP || e == EMLINK || e == EACCES) {
                *status = LOOM_ASSET_FORBIDDEN;
            } else {
                *status = LOOM_ASSET_NOT_FOUND;
            }
            free(cur);
            return -1;
        }
        if (!last) {
            struct stat st;
            if (fstat(fd, &st) != 0 || !S_ISDIR(st.st_mode)) {
                (void)close(fd);
                *status = LOOM_ASSET_FORBIDDEN;
                free(cur);
                return -1;
            }
            (void)close(fd);
            while (*s == '/') s++;
            continue;
        }
        {
            struct stat st;
            if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
                (void)close(fd);
                *status = LOOM_ASSET_NOT_FOUND;
                free(cur);
                return -1;
            }
        }
        free(cur);
        *status = LOOM_ASSET_OK;
        return fd;
    }
}

static int posix_read_fd(int fd, char **out_data, size_t *out_len)
{
    LoomBuf b;
    char chunk[16384];
    loom_buf_init(&b);
    for (;;) {
        ssize_t r = read(fd, chunk, sizeof(chunk));
        if (r < 0) {
            if (errno == EINTR) continue;
            loom_buf_free(&b);
            return 0;
        }
        if (r == 0) break;
        if (b.len + (size_t)r > LOOM_MAX_ASSET_BYTES) {
            loom_buf_free(&b);
            return 0;
        }
        if (!loom_buf_put(&b, chunk, (size_t)r)) {
            loom_buf_free(&b);
            return 0;
        }
    }
    if (!b.p) {
        if (!buf_reserve(&b, 0)) return 0;
        b.p[0] = '\0';
    }
    *out_data = b.p;
    *out_len = b.len;
    return 1;
}

#endif

/* ------------------------------------------------------------------------- */
/* MIME mapping                                                              */
/* ------------------------------------------------------------------------- */

static int ascii_ieq(const char *a, const char *b)
{
    size_t i;
    for (i = 0; a[i] || b[i]; i++) {
        char ca = a[i];
        char cb = b[i];
        if (ca >= 'A' && ca <= 'Z') ca = (char)(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z') cb = (char)(cb - 'A' + 'a');
        if (ca != cb) return 0;
    }
    return 1;
}

static const char *mime_for_path(const char *path)
{
    const char *base;
    const char *dot;
    base = strrchr(path, '/');
    base = base ? base + 1 : path;
    dot = strrchr(base, '.');
    if (!dot || !dot[1]) return "application/octet-stream";
    dot++;
    if (ascii_ieq(dot, "html") || ascii_ieq(dot, "htm")) return "text/html; charset=utf-8";
    if (ascii_ieq(dot, "js") || ascii_ieq(dot, "mjs")) return "text/javascript; charset=utf-8";
    if (ascii_ieq(dot, "css")) return "text/css; charset=utf-8";
    if (ascii_ieq(dot, "json")) return "application/json";
    if (ascii_ieq(dot, "png")) return "image/png";
    if (ascii_ieq(dot, "jpg") || ascii_ieq(dot, "jpeg")) return "image/jpeg";
    if (ascii_ieq(dot, "gif")) return "image/gif";
    if (ascii_ieq(dot, "svg")) return "image/svg+xml";
    if (ascii_ieq(dot, "ico")) return "image/x-icon";
    if (ascii_ieq(dot, "wasm")) return "application/wasm";
    if (ascii_ieq(dot, "txt")) return "text/plain; charset=utf-8";
    if (ascii_ieq(dot, "woff2")) return "font/woff2";
    if (ascii_ieq(dot, "woff")) return "font/woff";
    return "application/octet-stream";
}

/* ------------------------------------------------------------------------- */
/* Asset fetch                                                               */
/* ------------------------------------------------------------------------- */

int loom_common_is_bootstrap_path(const char *raw_path)
{
    LoomBuf rel;
    int is_root = 0;
    int res = 0;
    loom_buf_init(&rel);
    if (decode_url_path(raw_path, &rel, &is_root)) {
        if (!is_root && strcmp(rel.p, "__loom/bootstrap.js") == 0) res = 1;
    }
    loom_buf_free(&rel);
    return res;
}

void loom_common_free_asset(LoomAsset *asset)
{
    if (!asset) return;
    free(asset->data);
    asset->data = NULL;
    asset->len = 0;
}

void loom_common_fetch_asset(LoomRuntime *rt, const char *raw_path, LoomAsset *out)
{
    LoomBuf rel;
    int is_root = 0;
    const char *rel_utf8;
    out->status = LOOM_ASSET_NOT_FOUND;
    out->data = NULL;
    out->len = 0;
    out->mime = NULL;
    if (!rt || !raw_path) return;
    loom_buf_init(&rel);
    if (!decode_url_path(raw_path, &rel, &is_root)) {
        out->status = LOOM_ASSET_FORBIDDEN;
        loom_buf_free(&rel);
        return;
    }
    if (!is_root && strcmp(rel.p, "__loom/bootstrap.js") == 0) {
        out->status = LOOM_ASSET_BOOTSTRAP;
        loom_buf_free(&rel);
        return;
    }
    rel_utf8 = is_root ? rt->entry : rel.p;
    if (!rel_utf8 || !rel_utf8[0]) {
        out->status = LOOM_ASSET_NOT_FOUND;
        loom_buf_free(&rel);
        return;
    }
    out->mime = mime_for_path(rel_utf8);
#ifdef _WIN32
    {
        wchar_t *rel_w = loom_win_utf8_to_wide(rel_utf8);
        WinResolved rr;
        if (!rel_w) {
            out->status = LOOM_ASSET_FORBIDDEN;
            loom_buf_free(&rel);
            return;
        }
        win_resolve_file(rt->asset_root_w, rel_w, &rr);
        free(rel_w);
        if (rr.status == LOOM_ASSET_OK) {
            if (win_read_handle(rr.handle, &out->data, &out->len)) {
                out->status = LOOM_ASSET_OK;
            } else {
                out->status = LOOM_ASSET_FORBIDDEN;
            }
            CloseHandle(rr.handle);
            free(rr.full);
        } else {
            out->status = rr.status;
        }
    }
#else
    {
        int st = LOOM_ASSET_NOT_FOUND;
        int fd = posix_open_regular(rt->asset_root, rel_utf8, &st);
        if (fd >= 0) {
            if (posix_read_fd(fd, &out->data, &out->len)) {
                out->status = LOOM_ASSET_OK;
            } else {
                out->status = LOOM_ASSET_FORBIDDEN;
            }
            (void)close(fd);
        } else {
            out->status = st;
        }
    }
#endif
    loom_buf_free(&rel);
}

/* ------------------------------------------------------------------------- */
/* Queue                                                                     */
/* ------------------------------------------------------------------------- */

void loom_common_mark_closing(LoomRuntime *rt)
{
    if (!rt) return;
    rt_lock(rt);
    rt->closing = 1;
    rt_broadcast(rt);
    rt_unlock(rt);
}

int loom_common_is_closing(LoomRuntime *rt)
{
    int c;
    if (!rt) return 1;
    rt_lock(rt);
    c = rt->closing || rt->closed;
    rt_unlock(rt);
    return c;
}

int loom_common_enqueue_frame(LoomRuntime *rt, int64_t id, char *method, char *params)
{
    int ok = -1;
    if (!rt) {
        free(method);
        free(params);
        return -1;
    }
    rt_lock(rt);
    if (!rt->closing && !rt->closed && rt->q_count < LOOM_QUEUE_CAP) {
        size_t idx = (rt->q_head + rt->q_count) % LOOM_QUEUE_CAP;
        rt->queue[idx].id = id;
        rt->queue[idx].method = method;
        rt->queue[idx].params = params;
        rt->q_count++;
        rt_broadcast(rt);
        ok = 0;
    }
    rt_unlock(rt);
    if (ok != 0) {
        free(method);
        free(params);
    }
    return ok;
}

/* ------------------------------------------------------------------------- */
/* Public C11 ABI                                                            */
/* ------------------------------------------------------------------------- */

static void rt_free_strings(LoomRuntime *rt)
{
    if (!rt) return;
    free(rt->title);
    free(rt->asset_root);
    free(rt->entry);
    rt->title = NULL;
    rt->asset_root = NULL;
    rt->entry = NULL;
#ifdef _WIN32
    free(rt->asset_root_w);
    rt->asset_root_w = NULL;
#endif
}

static void rt_destroy(LoomRuntime *rt)
{
    if (!rt) return;
    rt_free_strings(rt);
    rt_mutex_destroy(rt);
    free(rt);
}

static int validate_entry_platform(LoomRuntime *rt, const char *entry)
{
#ifdef _WIN32
    wchar_t *ew = loom_win_utf8_to_wide(entry);
    WinResolved rr;
    if (!ew) return 0;
    win_resolve_file(rt->asset_root_w, ew, &rr);
    free(ew);
    if (rr.status != LOOM_ASSET_OK) return 0;
    CloseHandle(rr.handle);
    free(rr.full);
    return 1;
#else
    int st = LOOM_ASSET_NOT_FOUND;
    int fd = posix_open_regular(rt->asset_root, entry, &st);
    if (fd < 0) return 0;
    (void)close(fd);
    return 1;
#endif
}

const char *loom_desktop_start(const LoomDesktopConfig *cfg, LoomDesktopApp **out_app)
{
    LoomRuntime *rt;
    const char *err = NULL;
    char *root_utf8 = NULL;
#ifdef _WIN32
    wchar_t *root_w = NULL;
#endif

    if (!out_app) return "invalid window size";
    *out_app = NULL;
    if (!cfg) return "invalid window size";
    if (cfg->width < 1 || cfg->width > 8192 || cfg->height < 1 || cfg->height > 8192) {
        return "invalid window size";
    }
    if (!cfg->asset_root || !cfg->asset_root[0]) return "invalid asset root";
#ifdef _WIN32
    {
        wchar_t *in = loom_win_utf8_to_wide(cfg->asset_root);
        if (!in) return "invalid asset root";
        root_w = loom_win_canonical_dir(in);
        free(in);
        if (!root_w) return "invalid asset root";
        root_utf8 = loom_win_wide_to_utf8(root_w);
        if (!root_utf8) {
            free(root_w);
            return "invalid asset root";
        }
    }
#else
    root_utf8 = loom_posix_canonical_dir(cfg->asset_root);
    if (!root_utf8) return "invalid asset root";
#endif

    rt = (LoomRuntime *)calloc(1, sizeof(LoomRuntime));
    if (!rt) {
        free(root_utf8);
#ifdef _WIN32
        free(root_w);
#endif
        return "out of memory";
    }
    rt_mutex_init(rt);
    rt->asset_root = root_utf8;
#ifdef _WIN32
    rt->asset_root_w = root_w;
#endif
    rt->width = cfg->width;
    rt->height = cfg->height;
    rt->devtools_port = cfg->devtools_port;
    rt->rpc_timeout_ms = cfg->rpc_timeout_ms;
    rt->headless_rpc = cfg->headless_rpc ? 1 : 0;
    rt->title = loom_dup_str(cfg->title ? cfg->title : "");
    rt->entry = loom_dup_str(cfg->entry ? cfg->entry : "");
    if (!rt->title || !rt->entry) {
        err = "out of memory";
        goto fail;
    }

    if (!validate_entry_string(rt->entry) || !validate_entry_platform(rt, rt->entry)) {
        err = "invalid entry";
        goto fail;
    }
    if (rt->rpc_timeout_ms < 0) {
        err = "invalid rpc timeout";
        goto fail;
    }
    if (rt->devtools_port != 0
        && (rt->devtools_port < 1024 || rt->devtools_port > 65535)) {
        err = "devtools port out of range";
        goto fail;
    }

    if (rt->headless_rpc) {
#ifdef LOOM_HAS_HEADLESS_RPC
        rt->transport = &loom_headless_transport;
#else
        err = "headless rpc not available";
        goto fail;
#endif
    } else {
#ifdef LOOM_HAS_WEBVIEW2
        rt->transport = &loom_win32_transport;
#else
        err = "webview2 startup failed";
        goto fail;
#endif
    }
    err = rt->transport->start(rt);
    if (err) {
        goto fail;
    }
    *out_app = rt;
    return NULL;

fail:
    rt_destroy(rt);
    return err;
}

int loom_desktop_next_request(LoomDesktopApp *app, LoomDesktopRequest *out_request)
{
    uint64_t deadline = 0;
    int timed = 0;
    if (!app || !out_request) return 0;
    memset(out_request, 0, sizeof(*out_request));
    rt_lock(app);
    if (app->rpc_timeout_ms > 0) {
        deadline = now_mono_ms() + (uint64_t)app->rpc_timeout_ms;
        timed = 1;
    }
    while (app->q_count == 0 && !app->closing) {
        if (!timed) {
            (void)rt_wait(app, 0, 1);
        } else {
            uint64_t now = now_mono_ms();
            uint64_t rem_ticks;
            unsigned int rem;
            if (now >= deadline) break;
            rem_ticks = deadline - now;
            rem = (rem_ticks > 0xFFFFFFFEull) ? 0xFFFFFFFEu : (unsigned int)rem_ticks;
            if (!rt_wait(app, rem, 0)) break;
        }
    }
    if (app->q_count == 0) {
        rt_unlock(app);
        return 0;
    }
    {
        LoomQueueEntry e = app->queue[app->q_head];
        app->q_head = (app->q_head + 1) % LOOM_QUEUE_CAP;
        app->q_count--;
        out_request->id = e.id;
        out_request->method = e.method;
        out_request->params = e.params;
    }
    rt_unlock(app);
    return 1;
}

int loom_desktop_reply(LoomDesktopApp *app, int64_t id, int ok, const char *payload)
{
    LoomBuf b;
    int active;
    if (!app || id <= 0) return -1;
    if (!payload) payload = ok ? "null" : "";
    loom_buf_init(&b);
    {
        char prefix[80];
        int n = snprintf(prefix, sizeof(prefix), "{\"id\":%lld,\"ok\":", (long long)id);
        if (n <= 0 || (size_t)n >= sizeof(prefix)) return -1;
        if (!loom_buf_puts(&b, prefix)) {
            loom_buf_free(&b);
            return -1;
        }
    }
    if (ok) {
        if (!loom_buf_puts(&b, "true,\"result\":")
            || !loom_buf_puts(&b, payload)
            || !loom_buf_putc(&b, '}')) {
            loom_buf_free(&b);
            return -1;
        }
    } else {
        if (!loom_buf_puts(&b, "false,\"error\":\"")) {
            loom_buf_free(&b);
            return -1;
        }
        json_escape_append(&b, payload);
        if (!loom_buf_puts(&b, "\"}")) {
            loom_buf_free(&b);
            return -1;
        }
    }
    rt_lock(app);
    active = (!app->closing && !app->closed && app->transport != NULL);
    rt_unlock(app);
    if (active) app->transport->reply(app, id, b.p, b.len);
    loom_buf_free(&b);
    return 0;
}

void loom_desktop_close(LoomDesktopApp *app)
{
    int do_close;
    if (!app) return;
    loom_common_mark_closing(app);
    rt_lock(app);
    do_close = (!app->closed && app->transport != NULL);
    app->closing = 1;
    app->closed = 1;
    rt_broadcast(app);
    rt_unlock(app);
    if (do_close) app->transport->close(app);
}

void loom_desktop_drop(LoomDesktopApp *app)
{
    if (!app) return;
    loom_desktop_close(app);
    rt_lock(app);
    while (app->q_count > 0) {
        LoomQueueEntry e = app->queue[app->q_head];
        app->q_head = (app->q_head + 1) % LOOM_QUEUE_CAP;
        app->q_count--;
        free(e.method);
        free(e.params);
    }
    rt_unlock(app);
    rt_destroy(app);
}

void loom_desktop_free_buf(void *ptr)
{
    free(ptr);
}
