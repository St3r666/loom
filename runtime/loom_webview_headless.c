/*
 * loom_webview_headless.c - Loom M5 headless loopback HTTP transport (strict C11).
 *
 * Windows: Winsock2 + bcrypt (token generation lives in common.c).
 * Linux/WSL: POSIX sockets + pthreads.
 *
 * Serves assets under canonical asset_root, /__loom/bootstrap.js with a valid
 * X-Loom-Token header, and POST /rpc which blocks until the Loom thread replies.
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
#ifndef FD_SETSIZE
#define FD_SETSIZE 256
#endif
#include <winsock2.h>
#include <windows.h>
#else
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <pthread.h>
#include <signal.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
#endif

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOOM_WEBVIEW_INTERNAL 1
#include "loom_webview_common.h"

#define LOOM_HTTP_MAX_CONNS 64
#define LOOM_HTTP_MAX_HEADER 32768u
#define LOOM_HTTP_MAX_TOTAL (LOOM_HTTP_MAX_HEADER + LOOM_MAX_FRAME_BYTES + 64u)
#define LOOM_HTTP_REPLY_CAP 128

#ifdef _WIN32
typedef SOCKET loom_sock_t;
typedef int loom_ssize_t;
#define LOOM_INVALID_SOCKET INVALID_SOCKET
#define loom_close_socket closesocket
#else
typedef int loom_sock_t;
typedef ssize_t loom_ssize_t;
#define LOOM_INVALID_SOCKET (-1)
#define loom_close_socket close
#endif

typedef struct LoomPendingReply {
    int64_t id;
    char *json;
    size_t len;
} LoomPendingReply;

typedef struct LoomHttpConn {
    loom_sock_t fd;
    int state; /* 0 free, 1 reading, 2 waiting for rpc reply, 3 writing */
    int parsed;
    int checked_basic;
    int method; /* 1 GET, 2 POST, 3 other */
    int host_ok;
    int token_ok;
    int has_content_length;
    int has_transfer_encoding;
    size_t content_length;
    size_t header_len;
    char *target;
    int64_t pending_id;
    char *in;
    size_t in_len;
    size_t in_cap;
    char *out;
    size_t out_len;
    size_t out_off;
} LoomHttpConn;

typedef struct LoomHeadlessState {
    LoomRuntime *rt;
    unsigned int port;
    loom_sock_t listen_sock;
    char host_127[64];
    char host_localhost[64];
    LoomMutex mu;
    int stop;
    int thread_exited;
    LoomPendingReply replies[LOOM_HTTP_REPLY_CAP];
    size_t r_head;
    size_t r_count;
    LoomThread thread;
    int thread_started;
#ifdef _WIN32
    int wsa_started;
#endif
} LoomHeadlessState;

/* ------------------------------------------------------------------------- */
/* Socket helpers                                                            */
/* ------------------------------------------------------------------------- */

static int sock_is_wouldblock(void)
{
#ifdef _WIN32
    int e = WSAGetLastError();
    return e == WSAEWOULDBLOCK || e == WSAEINTR;
#else
    return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR;
#endif
}

static int sock_set_nonblocking(loom_sock_t s)
{
#ifdef _WIN32
    u_long nb = 1;
    return ioctlsocket(s, FIONBIO, &nb) == 0 ? 1 : 0;
#else
    int fl = fcntl(s, F_GETFL, 0);
    if (fl < 0) return 0;
    return fcntl(s, F_SETFL, fl | O_NONBLOCK) == 0 ? 1 : 0;
#endif
}

/* ------------------------------------------------------------------------- */
/* Token acquisition                                                         */
/* ------------------------------------------------------------------------- */

static const char *headless_acquire_token(LoomRuntime *rt)
{
#ifdef _WIN32
    {
        const wchar_t *env_w = _wgetenv(L"LOOM_RPC_TOKEN");
        char *env_u8 = NULL;
        if (env_w != NULL) {
            env_u8 = loom_win_wide_to_utf8(env_w);
            if (!env_u8) return "invalid LOOM_RPC_TOKEN";
            if (!loom_common_token_is_valid(env_u8)) {
                free(env_u8);
                return "invalid LOOM_RPC_TOKEN";
            }
            memcpy(rt->token, env_u8, LOOM_TOKEN_LEN + 1);
            free(env_u8);
            return NULL;
        }
        {
            const wchar_t *dir = _wgetenv(L"LOOM_WEBVIEW_USER_DATA_DIR");
            size_t dlen;
            wchar_t *path;
            HMODULE adv;
            typedef BOOL (WINAPI *LoomConvertSddlFn)(LPCWSTR, DWORD, PSECURITY_DESCRIPTOR *, PULONG);
            LoomConvertSddlFn fn_convert;
            PSECURITY_DESCRIPTOR sd = NULL;
            SECURITY_ATTRIBUTES sa;
            HANDLE h;
            char buf[LOOM_TOKEN_LEN];
            DWORD written = 0;
            int ok = 0;
            if (!dir || !dir[0]) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (!loom_win_is_abs_path(dir) || loom_win_has_dotdot(dir)) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (!loom_win_mkdir_all(dir)) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (!loom_common_generate_token(rt->token)) {
                return "headless rpc bind failed";
            }
            dlen = wcslen(dir);
            path = (wchar_t *)malloc((dlen + 32) * sizeof(wchar_t));
            if (!path) return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            memcpy(path, dir, (dlen + 1) * sizeof(wchar_t));
            if (dlen > 0 && (path[dlen - 1] == L'\\' || path[dlen - 1] == L'/')) {
                memcpy(path + dlen, L"rpc_token", 10 * sizeof(wchar_t));
            } else {
                path[dlen] = L'\\';
                memcpy(path + dlen + 1, L"rpc_token", 10 * sizeof(wchar_t));
            }
            adv = LoadLibraryW(L"advapi32.dll");
            if (!adv) {
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            fn_convert = (LoomConvertSddlFn)GetProcAddress(adv, "ConvertStringSecurityDescriptorToSecurityDescriptorW");
            if (!fn_convert
                || !fn_convert(L"D:P(A;;FA;;;OW)", 1, &sd, NULL)) {
                FreeLibrary(adv);
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            sa.nLength = (DWORD)sizeof(sa);
            sa.lpSecurityDescriptor = sd;
            sa.bInheritHandle = FALSE;
            h = CreateFileW(path, GENERIC_WRITE, 0, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
            LocalFree(sd);
            FreeLibrary(adv);
            if (h == INVALID_HANDLE_VALUE) {
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            memcpy(buf, rt->token, LOOM_TOKEN_LEN);
            if (WriteFile(h, buf, (DWORD)LOOM_TOKEN_LEN, &written, NULL)
                && written == (DWORD)LOOM_TOKEN_LEN && FlushFileBuffers(h)) {
                ok = 1;
            }
            CloseHandle(h);
            if (!ok) {
                (void)DeleteFileW(path);
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            free(path);
            return NULL;
        }
    }
#else
    {
        const char *env_tok = getenv("LOOM_RPC_TOKEN");
        if (env_tok != NULL) {
            if (!loom_common_token_is_valid(env_tok)) return "invalid LOOM_RPC_TOKEN";
            memcpy(rt->token, env_tok, LOOM_TOKEN_LEN + 1);
            return NULL;
        }
        {
            const char *dir = getenv("LOOM_WEBVIEW_USER_DATA_DIR");
            struct stat st;
            size_t dlen;
            char *path;
            char buf[LOOM_TOKEN_LEN];
            int fd;
            size_t written = 0;
            int ok = 0;
            if (!dir || !dir[0] || !loom_posix_is_abs_no_dotdot(dir)) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (!loom_posix_mkdir_if_missing(dir)) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (lstat(dir, &st) != 0 || !S_ISDIR(st.st_mode)
                || st.st_uid != geteuid()
                || (st.st_mode & (S_IWGRP | S_IWOTH)) != 0) {
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (!loom_common_generate_token(rt->token)) {
                return "headless rpc bind failed";
            }
            dlen = strlen(dir);
            path = (char *)malloc(dlen + 32);
            if (!path) return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            memcpy(path, dir, dlen);
            if (dlen > 0 && path[dlen - 1] == '/') {
                memcpy(path + dlen, "rpc_token", 10);
            } else {
                path[dlen] = '/';
                memcpy(path + dlen + 1, "rpc_token", 10);
            }
            fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
            if (fd < 0) {
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            if (fchmod(fd, 0600) != 0) {
                (void)close(fd);
                (void)unlink(path);
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            memcpy(buf, rt->token, LOOM_TOKEN_LEN);
            while (written < LOOM_TOKEN_LEN) {
                ssize_t w = write(fd, buf + written, LOOM_TOKEN_LEN - written);
                if (w < 0) {
                    if (errno == EINTR) continue;
                    break;
                }
                if (w == 0) break;
                written += (size_t)w;
            }
            ok = (written == LOOM_TOKEN_LEN) && (fsync(fd) == 0 || errno == EINVAL);
            if (close(fd) != 0) ok = 0;
            if (!ok) {
                (void)unlink(path);
                free(path);
                return "LOOM_RPC_TOKEN or LOOM_WEBVIEW_USER_DATA_DIR is required";
            }
            free(path);
            return NULL;
        }
    }
#endif
}

/* ------------------------------------------------------------------------- */
/* HTTP connection helpers                                                   */
/* ------------------------------------------------------------------------- */

static void conn_init(LoomHttpConn *c)
{
    memset(c, 0, sizeof(*c));
    c->fd = LOOM_INVALID_SOCKET;
}

static void conn_release(LoomHttpConn *c)
{
    if (c->fd != LOOM_INVALID_SOCKET) {
        (void)loom_close_socket(c->fd);
    }
    free(c->target);
    free(c->in);
    free(c->out);
    conn_init(c);
}

static int conn_append(LoomHttpConn *c, const char *data, size_t n)
{
    size_t need;
    size_t ncap;
    char *np;
    if (n > LOOM_HTTP_MAX_TOTAL - c->in_len) return 0;
    need = c->in_len + n + 1;
    if (need > c->in_cap) {
        ncap = c->in_cap ? c->in_cap : 4096;
        while (ncap < need) ncap *= 2;
        if (ncap > LOOM_HTTP_MAX_TOTAL + 1) ncap = LOOM_HTTP_MAX_TOTAL + 1;
        np = (char *)realloc(c->in, ncap);
        if (!np) return 0;
        c->in = np;
        c->in_cap = ncap;
    }
    memcpy(c->in + c->in_len, data, n);
    c->in_len += n;
    c->in[c->in_len] = '\0';
    return 1;
}

static const char *reason_for_status(int status)
{
    switch (status) {
    case 200: return "OK";
    case 400: return "Bad Request";
    case 403: return "Forbidden";
    case 404: return "Not Found";
    case 405: return "Method Not Allowed";
    case 413: return "Payload Too Large";
    default: return "Error";
    }
}

static void conn_queue_response(LoomHttpConn *c, int status, const char *ctype,
                                const char *extra, const char *body, size_t blen)
{
    LoomBuf b;
    char line[128];
    int n;
    loom_buf_init(&b);
    n = snprintf(line, sizeof(line), "HTTP/1.1 %d %s\r\n", status, reason_for_status(status));
    (void)loom_buf_put(&b, line, n > 0 ? (size_t)n : 0);
    (void)loom_buf_puts(&b, "Content-Type: ");
    (void)loom_buf_puts(&b, ctype ? ctype : "application/octet-stream");
    (void)loom_buf_puts(&b, "\r\n");
    n = snprintf(line, sizeof(line), "Content-Length: %llu\r\n", (unsigned long long)blen);
    (void)loom_buf_put(&b, line, n > 0 ? (size_t)n : 0);
    (void)loom_buf_puts(&b, "Content-Security-Policy: " LOOM_CSP_VALUE "\r\n");
    (void)loom_buf_puts(&b, "X-Content-Type-Options: nosniff\r\n");
    (void)loom_buf_puts(&b, "Referrer-Policy: no-referrer\r\n");
    (void)loom_buf_puts(&b, "Connection: close\r\n");
    if (extra) (void)loom_buf_puts(&b, extra);
    (void)loom_buf_puts(&b, "\r\n");
    if (blen) (void)loom_buf_put(&b, body, blen);
    free(c->out);
    c->out = b.p;
    c->out_len = b.len;
    c->out_off = 0;
    c->state = 3;
}

/* Returns 1 when the response is fully sent or the socket failed, 0 when the
 * write would block. */
static int conn_flush_out(LoomHttpConn *c)
{
    while (c->out_off < c->out_len) {
        int len = (int)(c->out_len - c->out_off);
        loom_ssize_t n = send(c->fd, c->out + c->out_off, len, 0);
        if (n > 0) {
            c->out_off += (size_t)n;
        } else if (sock_is_wouldblock()) {
            return 0;
        } else {
            return 1;
        }
    }
    return 1;
}

static void conn_kick_write(LoomHttpConn *c)
{
    int r;
    if (c->state != 3) return;
    r = conn_flush_out(c);
    if (r != 0) conn_release(c);
}

static int ascii_ieq_n(const char *a, size_t alen, const char *b)
{
    size_t i;
    size_t blen = strlen(b);
    if (alen != blen) return 0;
    for (i = 0; i < alen; i++) {
        char ca = a[i];
        char cb = b[i];
        if (ca >= 'A' && ca <= 'Z') ca = (char)(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z') cb = (char)(cb - 'A' + 'a');
        if (ca != cb) return 0;
    }
    return 1;
}

static size_t find_header_end(const char *s, size_t len)
{
    size_t i;
    if (len < 4) return (size_t)-1;
    for (i = 0; i + 3 < len; i++) {
        if (s[i] == '\r' && s[i + 1] == '\n' && s[i + 2] == '\r' && s[i + 3] == '\n') {
            return i + 4;
        }
    }
    return (size_t)-1;
}

/* Parses the request line and headers. Returns 1 on success, 0 on error after
 * queueing a 400/403 response. */
static int parse_headers(LoomHeadlessState *st, LoomHttpConn *c, size_t header_end)
{
    size_t line_end = 0;
    size_t pos;
    size_t tlen;
    int host_count = 0;
    int cl_count = 0;
    while (line_end + 1 < header_end - 2 && !(c->in[line_end] == '\r' && c->in[line_end + 1] == '\n')) {
        line_end++;
    }
    if (line_end + 1 >= header_end) {
        conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
        return 0;
    }
    /* request line: METHOD SP TARGET SP VERSION */
    {
        size_t sp1 = 0;
        size_t sp2 = 0;
        size_t i;
        const char *line = c->in;
        for (i = 0; i < line_end; i++) {
            if (line[i] == ' ') {
                if (sp1 == 0) {
                    sp1 = i;
                } else if (sp2 == 0) {
                    sp2 = i;
                } else {
                    conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
                    return 0;
                }
            }
        }
        if (sp1 == 0 || sp2 == 0 || sp1 > 16 || sp2 <= sp1 + 1) {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
        tlen = sp2 - sp1 - 1;
        if (tlen > 4096) {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
        if (sp1 == 3 && memcmp(line, "GET", 3) == 0) {
            c->method = 1;
        } else if (sp1 == 4 && memcmp(line, "POST", 4) == 0) {
            c->method = 2;
        } else {
            c->method = 3;
        }
        if (!(ascii_ieq_n(line + sp2 + 1, line_end - sp2 - 1, "HTTP/1.1")
              || ascii_ieq_n(line + sp2 + 1, line_end - sp2 - 1, "HTTP/1.0"))) {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
        c->target = (char *)malloc(tlen + 1);
        if (!c->target) {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
        memcpy(c->target, line + sp1 + 1, tlen);
        c->target[tlen] = '\0';
        if (c->target[0] != '/') {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
    }
    pos = line_end + 2;
    while (pos + 1 < header_end - 2) {
        size_t eol = pos;
        size_t colon = 0;
        size_t name_end;
        size_t val_start;
        size_t val_end;
        size_t k;
        while (eol + 1 < header_end - 2 && !(c->in[eol] == '\r' && c->in[eol + 1] == '\n')) eol++;
        if (eol == pos) break;
        for (k = pos; k < eol; k++) {
            if (c->in[k] == ':') {
                colon = k;
                break;
            }
        }
        if (colon == 0 || colon == pos) {
            conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            return 0;
        }
        name_end = colon;
        while (name_end > pos && (c->in[name_end - 1] == ' ' || c->in[name_end - 1] == '\t')) name_end--;
        val_start = colon + 1;
        while (val_start < eol && (c->in[val_start] == ' ' || c->in[val_start] == '\t')) val_start++;
        val_end = eol;
        while (val_end > val_start && (c->in[val_end - 1] == ' ' || c->in[val_end - 1] == '\t')) val_end--;
        {
            const char *name = c->in + pos;
            size_t nlen = name_end - pos;
            const char *val = c->in + val_start;
            size_t vlen = val_end - val_start;
            if (ascii_ieq_n(name, nlen, "host")) {
                host_count++;
                c->host_ok = (ascii_ieq_n(val, vlen, st->host_127)
                              || ascii_ieq_n(val, vlen, st->host_localhost)) ? 1 : 0;
            } else if (ascii_ieq_n(name, nlen, "x-loom-token")) {
                char tok[LOOM_TOKEN_LEN + 1];
                c->token_ok = 0;
                if (vlen == LOOM_TOKEN_LEN) {
                    memcpy(tok, val, LOOM_TOKEN_LEN);
                    tok[LOOM_TOKEN_LEN] = '\0';
                    if (loom_common_token_is_valid(tok)
                        && loom_common_token_equal(tok, st->rt->token)) {
                        c->token_ok = 1;
                    }
                }
            } else if (ascii_ieq_n(name, nlen, "content-length")) {
                size_t v = 0;
                size_t j;
                if (vlen == 0) {
                    conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
                    return 0;
                }
                for (j = 0; j < vlen; j++) {
                    if (val[j] < '0' || val[j] > '9') {
                        conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
                        return 0;
                    }
                    if (v > (LOOM_HTTP_MAX_TOTAL - (size_t)(val[j] - '0')) / 10) {
                        v = LOOM_HTTP_MAX_TOTAL;
                    } else {
                        v = v * 10 + (size_t)(val[j] - '0');
                    }
                }
                if (cl_count > 0 && c->content_length != v) {
                    conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
                    return 0;
                }
                cl_count++;
                c->content_length = v;
                c->has_content_length = 1;
            } else if (ascii_ieq_n(name, nlen, "transfer-encoding")) {
                c->has_transfer_encoding = 1;
            }
        }
        pos = eol + 2;
    }
    if (host_count == 0) c->host_ok = 0;
    c->header_len = header_end;
    c->parsed = 1;
    return 1;
}

static void handle_get(LoomHeadlessState *st, LoomHttpConn *c)
{
    if (loom_common_is_bootstrap_path(c->target)) {
        char body[64 + LOOM_TOKEN_LEN];
        int n;
        if (!c->token_ok) {
            conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
            return;
        }
        n = snprintf(body, sizeof(body), "window.__LOOM_TOKEN = \"%s\";\n", st->rt->token);
        if (n <= 0 || (size_t)n >= sizeof(body)) {
            conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
            return;
        }
        conn_queue_response(c, 200, "text/javascript; charset=utf-8",
                            "Cache-Control: no-store\r\n", body, (size_t)n);
        return;
    }
    {
        LoomAsset asset;
        loom_common_fetch_asset(st->rt, c->target, &asset);
        if (asset.status == LOOM_ASSET_OK) {
            conn_queue_response(c, 200, asset.mime ? asset.mime : "application/octet-stream",
                                NULL, asset.data, asset.len);
            loom_common_free_asset(&asset);
        } else if (asset.status == LOOM_ASSET_BOOTSTRAP) {
            char body[64 + LOOM_TOKEN_LEN];
            int n;
            if (!c->token_ok) {
                conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
                return;
            }
            n = snprintf(body, sizeof(body), "window.__LOOM_TOKEN = \"%s\";\n", st->rt->token);
            if (n <= 0 || (size_t)n >= sizeof(body)) {
                conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
                return;
            }
            conn_queue_response(c, 200, "text/javascript; charset=utf-8",
                                "Cache-Control: no-store\r\n", body, (size_t)n);
        } else if (asset.status == LOOM_ASSET_FORBIDDEN) {
            conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
        } else {
            conn_queue_response(c, 404, "text/plain; charset=utf-8", NULL, "not found\n", 10);
        }
    }
}

static void handle_post(LoomHeadlessState *st, LoomHttpConn *c)
{
    const char *body = c->in + c->header_len;
    size_t blen = c->content_length;
    int64_t id = 0;
    char *method = NULL;
    char *params = NULL;
    LoomFrameResult fr;
    if (blen > LOOM_MAX_FRAME_BYTES) {
        conn_queue_response(c, 413, "text/plain; charset=utf-8", NULL, "payload too large\n", 18);
        return;
    }
    fr = loom_common_parse_frame(body, blen, st->rt->token, &id, &method, &params);
    if (fr == LOOM_FRAME_BAD_TOKEN) {
        conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
        return;
    }
    if (fr != LOOM_FRAME_OK) {
        conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
        return;
    }
    if (loom_common_enqueue_frame(st->rt, id, method, params) != 0) {
        char qf[160];
        int n = snprintf(qf, sizeof(qf),
                         "{\"id\": %lld, \"ok\": false, \"error\": \"queue full\"}",
                         (long long)id);
        conn_queue_response(c, 200, "application/json", NULL, qf, (size_t)n);
        return;
    }
    c->pending_id = id;
    c->state = 2;
    free(c->in);
    c->in = NULL;
    c->in_len = 0;
    c->in_cap = 0;
}

static void http_process(LoomHeadlessState *st, LoomHttpConn *c)
{
    if (!c->parsed) {
        size_t hend = find_header_end(c->in, c->in_len);
        if (hend == (size_t)-1) {
            if (c->in_len > LOOM_HTTP_MAX_HEADER) {
                conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
            }
            return;
        }
        if (!parse_headers(st, c, hend)) return;
    }
    if (!c->checked_basic) {
        c->checked_basic = 1;
        if (!c->host_ok) {
            conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
            return;
        }
        if (c->method == 2) {
            if (strcmp(c->target, "/rpc") != 0) {
                conn_queue_response(c, 404, "text/plain; charset=utf-8", NULL, "not found\n", 10);
                return;
            }
            if (!c->token_ok) {
                conn_queue_response(c, 403, "text/plain; charset=utf-8", NULL, "forbidden\n", 10);
                return;
            }
            if (c->has_transfer_encoding || !c->has_content_length) {
                conn_queue_response(c, 400, "text/plain; charset=utf-8", NULL, "bad request\n", 12);
                return;
            }
            if (c->content_length > LOOM_MAX_FRAME_BYTES) {
                conn_queue_response(c, 413, "text/plain; charset=utf-8", NULL, "payload too large\n", 18);
                return;
            }
        }
    }
    if (c->method == 1) {
        handle_get(st, c);
        return;
    }
    if (c->method == 2) {
        if (c->in_len < c->header_len + c->content_length) return;
        handle_post(st, c);
        return;
    }
    conn_queue_response(c, 405, "text/plain; charset=utf-8", NULL, "method not allowed\n", 19);
}

static void conn_on_readable(LoomHeadlessState *st, LoomHttpConn *c)
{
    for (;;) {
        char buf[16384];
        loom_ssize_t n;
        if (c->state == 2) {
            /* Waiting for an RPC reply: only watch for peer disconnect. */
            n = recv(c->fd, buf, (int)sizeof(buf), 0);
            if (n == 0) {
                conn_release(c);
                return;
            }
            if (n > 0) continue;
            if (sock_is_wouldblock()) return;
            conn_release(c);
            return;
        }
        n = recv(c->fd, buf, (int)sizeof(buf), 0);
        if (n > 0) {
            if (!conn_append(c, buf, (size_t)n)) {
                conn_queue_response(c, 413, "text/plain; charset=utf-8", NULL, "payload too large\n", 18);
                conn_kick_write(c);
                return;
            }
            http_process(st, c);
            if (c->state == 1) continue;
            if (c->state == 3) conn_kick_write(c);
            return;
        }
        if (n == 0) {
            conn_release(c);
            return;
        }
        if (sock_is_wouldblock()) return;
        conn_release(c);
        return;
    }
}

/* ------------------------------------------------------------------------- */
/* Reply delivery and server loop                                            */
/* ------------------------------------------------------------------------- */

static void state_lock(LoomHeadlessState *st)
{
#ifdef _WIN32
    AcquireSRWLockExclusive(&st->mu);
#else
    (void)pthread_mutex_lock(&st->mu);
#endif
}

static void state_unlock(LoomHeadlessState *st)
{
#ifdef _WIN32
    ReleaseSRWLockExclusive(&st->mu);
#else
    (void)pthread_mutex_unlock(&st->mu);
#endif
}

static int state_stop_requested(LoomHeadlessState *st)
{
    int v;
    state_lock(st);
    v = st->stop;
    state_unlock(st);
    return v;
}

static void deliver_replies(LoomHeadlessState *st, LoomHttpConn *conns)
{
    size_t i;
    for (i = 0; i < LOOM_HTTP_MAX_CONNS; i++) {
        LoomHttpConn *c = &conns[i];
        char *json = NULL;
        size_t jlen = 0;
        int found = 0;
        size_t j;
        if (c->state != 2) continue;
        state_lock(st);
        for (j = 0; j < st->r_count; j++) {
            size_t idx = (st->r_head + j) % LOOM_HTTP_REPLY_CAP;
            if (st->replies[idx].id == c->pending_id) {
                size_t m;
                json = st->replies[idx].json;
                jlen = st->replies[idx].len;
                found = 1;
                for (m = j; m + 1 < st->r_count; m++) {
                    size_t a = (st->r_head + m) % LOOM_HTTP_REPLY_CAP;
                    size_t b = (st->r_head + m + 1) % LOOM_HTTP_REPLY_CAP;
                    st->replies[a] = st->replies[b];
                }
                st->r_count--;
                break;
            }
        }
        state_unlock(st);
        if (found) {
            conn_queue_response(c, 200, "application/json", NULL, json, jlen);
            free(json);
            conn_kick_write(c);
        }
    }
}

static void headless_loop(LoomHeadlessState *st)
{
    LoomHttpConn *conns;
    int i;
    conns = (LoomHttpConn *)calloc(LOOM_HTTP_MAX_CONNS, sizeof(LoomHttpConn));
    if (!conns) return;
    for (i = 0; i < LOOM_HTTP_MAX_CONNS; i++) conn_init(&conns[i]);
    for (;;) {
        fd_set rfds;
        fd_set wfds;
        struct timeval tv;
        loom_sock_t maxfd = st->listen_sock;
        int nready;
        int idx;
        if (state_stop_requested(st)) break;
        FD_ZERO(&rfds);
        FD_ZERO(&wfds);
        FD_SET(st->listen_sock, &rfds);
        for (i = 0; i < LOOM_HTTP_MAX_CONNS; i++) {
            LoomHttpConn *c = &conns[i];
            if (c->state == 1 || c->state == 2) {
                FD_SET(c->fd, &rfds);
                if (c->fd > maxfd) maxfd = c->fd;
            } else if (c->state == 3) {
                FD_SET(c->fd, &wfds);
                if (c->fd > maxfd) maxfd = c->fd;
            }
        }
        tv.tv_sec = 0;
        tv.tv_usec = 2000;
#ifdef _WIN32
        (void)maxfd;
        nready = select(0, &rfds, &wfds, NULL, &tv);
#else
        nready = select(maxfd + 1, &rfds, &wfds, NULL, &tv);
#endif
        if (nready > 0) {
            if (FD_ISSET(st->listen_sock, &rfds)) {
                for (;;) {
                    loom_sock_t nfd = accept(st->listen_sock, NULL, NULL);
                    int slot = -1;
                    if (nfd == LOOM_INVALID_SOCKET) break;
                    (void)sock_set_nonblocking(nfd);
                    for (idx = 0; idx < LOOM_HTTP_MAX_CONNS; idx++) {
                        if (conns[idx].state == 0) {
                            slot = idx;
                            break;
                        }
                    }
                    if (slot < 0) {
                        (void)loom_close_socket(nfd);
                        continue;
                    }
                    conn_init(&conns[slot]);
                    conns[slot].fd = nfd;
                    conns[slot].state = 1;
                }
            }
            for (i = 0; i < LOOM_HTTP_MAX_CONNS; i++) {
                LoomHttpConn *c = &conns[i];
                if (c->state == 0) continue;
                if ((c->state == 1 || c->state == 2) && FD_ISSET(c->fd, &rfds)) {
                    conn_on_readable(st, c);
                } else if (c->state == 3 && FD_ISSET(c->fd, &wfds)) {
                    conn_kick_write(c);
                }
            }
        }
        deliver_replies(st, conns);
    }
    for (i = 0; i < LOOM_HTTP_MAX_CONNS; i++) conn_release(&conns[i]);
    free(conns);
    if (st->listen_sock != LOOM_INVALID_SOCKET) {
        (void)loom_close_socket(st->listen_sock);
        st->listen_sock = LOOM_INVALID_SOCKET;
    }
    state_lock(st);
    st->thread_exited = 1;
    state_unlock(st);
}

#ifdef _WIN32
static DWORD WINAPI headless_thread_entry(LPVOID arg)
{
    headless_loop((LoomHeadlessState *)arg);
    return 0;
}
#else
static void *headless_thread_entry(void *arg)
{
    headless_loop((LoomHeadlessState *)arg);
    return NULL;
}
#endif

/* ------------------------------------------------------------------------- */
/* Transport vtable                                                          */
/* ------------------------------------------------------------------------- */

static const char *headless_start(LoomRuntime *rt)
{
    LoomHeadlessState *st;
    const char *err;
    struct sockaddr_in addr;
#ifdef _WIN32
    WSADATA wsa;
    int alen = (int)sizeof(addr);
#else
    int opt = 1;
    socklen_t alen = (socklen_t)sizeof(addr);
#endif

    err = headless_acquire_token(rt);
    if (err) return err;

    st = (LoomHeadlessState *)calloc(1, sizeof(LoomHeadlessState));
    if (!st) return "headless rpc bind failed";
    st->rt = rt;
    st->listen_sock = LOOM_INVALID_SOCKET;
#ifdef _WIN32
    InitializeSRWLock(&st->mu);
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) {
        free(st);
        return "headless rpc bind failed";
    }
    st->wsa_started = 1;
#else
    (void)pthread_mutex_init(&st->mu, NULL);
    (void)signal(SIGPIPE, SIG_IGN);
#endif

    st->listen_sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (st->listen_sock == LOOM_INVALID_SOCKET) {
        err = "headless rpc bind failed";
        goto fail;
    }
#ifdef _WIN32
    {
        BOOL excl = TRUE;
        (void)setsockopt(st->listen_sock, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, (const char *)&excl, sizeof(excl));
    }
#else
    (void)setsockopt(st->listen_sock, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));
#endif
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(0);
    if (bind(st->listen_sock, (struct sockaddr *)&addr, (int)sizeof(addr)) != 0) {
        err = "headless rpc bind failed";
        goto fail;
    }
    if (listen(st->listen_sock, 32) != 0) {
        err = "headless rpc bind failed";
        goto fail;
    }
    if (getsockname(st->listen_sock, (struct sockaddr *)&addr, &alen) != 0) {
        err = "headless rpc bind failed";
        goto fail;
    }
    st->port = (unsigned int)ntohs(addr.sin_port);
    (void)snprintf(st->host_127, sizeof(st->host_127), "127.0.0.1:%u", st->port);
    (void)snprintf(st->host_localhost, sizeof(st->host_localhost), "localhost:%u", st->port);
    if (!sock_set_nonblocking(st->listen_sock)) {
        err = "headless rpc bind failed";
        goto fail;
    }
#ifdef _WIN32
    {
        HANDLE th = CreateThread(NULL, 0, headless_thread_entry, st, 0, NULL);
        if (!th) {
            err = "headless rpc bind failed";
            goto fail;
        }
        st->thread = th;
    }
#else
    if (pthread_create(&st->thread, NULL, headless_thread_entry, st) != 0) {
        err = "headless rpc bind failed";
        goto fail;
    }
#endif
    st->thread_started = 1;
    rt->transport_state = st;
    printf("LOOM_RPC_READY port=%u\n", st->port);
    fflush(stdout);
    return NULL;

fail:
    if (st->listen_sock != LOOM_INVALID_SOCKET) {
        (void)loom_close_socket(st->listen_sock);
        st->listen_sock = LOOM_INVALID_SOCKET;
    }
#ifdef _WIN32
    if (st->wsa_started) WSACleanup();
#else
    (void)pthread_mutex_destroy(&st->mu);
#endif
    free(st);
    return err;
}

static void headless_reply_cb(LoomRuntime *rt, int64_t id, const char *json, size_t len)
{
    LoomHeadlessState *st = (LoomHeadlessState *)rt->transport_state;
    LoomPendingReply *slot;
    char *copy;
    if (!st || !json) return;
    copy = (char *)malloc(len + 1);
    if (!copy) return;
    memcpy(copy, json, len);
    copy[len] = '\0';
    state_lock(st);
    if (st->stop || st->r_count >= LOOM_HTTP_REPLY_CAP) {
        state_unlock(st);
        free(copy);
        return;
    }
    slot = &st->replies[(st->r_head + st->r_count) % LOOM_HTTP_REPLY_CAP];
    slot->id = id;
    slot->json = copy;
    slot->len = len;
    st->r_count++;
    state_unlock(st);
}

static void headless_close_cb(LoomRuntime *rt)
{
    LoomHeadlessState *st = (LoomHeadlessState *)rt->transport_state;
    size_t i;
    int exited = 0;
    if (!st) return;
    state_lock(st);
    st->stop = 1;
    state_unlock(st);
    if (st->thread_started) {
#ifdef _WIN32
        DWORD w = WaitForSingleObject(st->thread, 5000);
        if (w == WAIT_OBJECT_0) exited = 1;
        CloseHandle(st->thread);
#else
        (void)pthread_join(st->thread, NULL);
        exited = 1;
#endif
    } else {
        exited = 1;
    }
    if (!exited) {
        /* Thread did not exit in time: keep state allocated to avoid UAF. */
        rt->transport_state = NULL;
        return;
    }
    for (i = 0; i < st->r_count; i++) {
        size_t idx = (st->r_head + i) % LOOM_HTTP_REPLY_CAP;
        free(st->replies[idx].json);
        st->replies[idx].json = NULL;
    }
    st->r_count = 0;
#ifdef _WIN32
    if (st->wsa_started) WSACleanup();
#else
    (void)pthread_mutex_destroy(&st->mu);
#endif
    free(st);
    rt->transport_state = NULL;
}

const LoomTransportVtable loom_headless_transport = {
    headless_start,
    headless_reply_cb,
    headless_close_cb
};
