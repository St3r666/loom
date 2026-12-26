/*
 * loom_webview_common.h - Loom M5 desktop runtime C11 ABI.
 *
 * Compiled independently of generated Loom C code. Only plain C11 POD types
 * cross the public boundary:
 *
 *   const char *loom_desktop_start(const LoomDesktopConfig *cfg, LoomDesktopApp **out_app);
 *   int         loom_desktop_next_request(LoomDesktopApp *app, LoomDesktopRequest *out);
 *   int         loom_desktop_reply(LoomDesktopApp *app, int64_t id, int ok, const char *payload);
 *   void        loom_desktop_close(LoomDesktopApp *app);
 *   void        loom_desktop_drop(LoomDesktopApp *app);
 *   void        loom_desktop_free_buf(void *ptr);
 *
 * These six symbols are the sole exported Loom runtime symbols across the
 * single, headless-only, webview2-only, and dual builds; the backends in
 * loom_webview_win32.c and loom_webview_headless.c are dispatched through an
 * internal vtable and never export duplicate public names.
 *
 * Error strings returned by loom_desktop_start are static literals and never
 * contain the session token.
 */
#ifndef LOOM_WEBVIEW_COMMON_H
#define LOOM_WEBVIEW_COMMON_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct LoomDesktopConfig {
    const char *title;          /* UTF-8, optional (NULL treated as "") */
    const char *asset_root;     /* UTF-8 asset directory (required) */
    const char *entry;          /* UTF-8 relative entry file under asset_root */
    int64_t width;              /* 1..8192 */
    int64_t height;             /* 1..8192 */
    int64_t devtools_port;      /* 0 (disabled) or 1024..65535 */
    int headless_rpc;           /* 0 = native WebView2, 1 = headless loopback HTTP */
    int64_t rpc_timeout_ms;     /* >= 0; 0 means wait indefinitely */
} LoomDesktopConfig;

typedef struct LoomDesktopApp LoomDesktopApp;

typedef struct LoomDesktopRequest {
    int64_t id;
    char *method;   /* UTF-8 NUL-terminated; release with loom_desktop_free_buf */
    char *params;   /* UTF-8 NUL-terminated JSON text; release with loom_desktop_free_buf */
} LoomDesktopRequest;

/* Returns NULL and stores the handle in *out_app on success. On failure
 * returns a static error message and leaves *out_app NULL. */
const char *loom_desktop_start(const LoomDesktopConfig *cfg, LoomDesktopApp **out_app);

/* Waits for a validated RPC request (bounded by rpc_timeout_ms when > 0).
 * Returns 1 and fills *out_request when one is available, 0 on timeout or
 * after close once the queue has drained. */
int loom_desktop_next_request(LoomDesktopApp *app, LoomDesktopRequest *out_request);

/* Serializes and delivers a response. ok != 0: payload is JSON text used as
 * "result"; ok == 0: payload is a UTF-8 error message. Returns 0 on success,
 * -1 when the app is closed or the arguments are invalid. */
int loom_desktop_reply(LoomDesktopApp *app, int64_t id, int ok, const char *payload);

/* Idempotent. Stops accepting new requests, wakes waiters, and shuts down the
 * transport and tracked child processes. The handle stays valid until
 * loom_desktop_drop. */
void loom_desktop_close(LoomDesktopApp *app);

/* Calls loom_desktop_close if needed and frees the handle. */
void loom_desktop_drop(LoomDesktopApp *app);

/* Frees method/params buffers returned by loom_desktop_next_request. */
void loom_desktop_free_buf(void *ptr);

#ifdef __cplusplus
}
#endif

/* ------------------------------------------------------------------------- */
/* Internal shared runtime interface.                                        */
/*                                                                           */
/* Runtime translation units define LOOM_WEBVIEW_INTERNAL and include their  */
/* platform headers (windows.h / winsock2.h or POSIX headers + pthread.h)    */
/* BEFORE this header. Generated Loom code never sees this section.          */
/* ------------------------------------------------------------------------- */
#ifdef LOOM_WEBVIEW_INTERNAL

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOOM_QUEUE_CAP 64
#define LOOM_MAX_FRAME_BYTES (1024u * 1024u)
#define LOOM_TOKEN_LEN 32
#define LOOM_CSP_VALUE \
    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; " \
    "connect-src 'self'; frame-src 'none'; child-src 'none'; object-src 'none'; " \
    "base-uri 'none'; frame-ancestors 'none'"

#ifdef _WIN32
typedef SRWLOCK LoomMutex;
typedef CONDITION_VARIABLE LoomCond;
typedef HANDLE LoomThread;
#else
typedef pthread_mutex_t LoomMutex;
typedef pthread_cond_t LoomCond;
typedef pthread_t LoomThread;
#endif

typedef struct LoomBuf {
    char *p;
    size_t len;
    size_t cap;
} LoomBuf;

void loom_buf_init(LoomBuf *b);
void loom_buf_free(LoomBuf *b);
int loom_buf_put(LoomBuf *b, const char *s, size_t n);
int loom_buf_puts(LoomBuf *b, const char *s);
int loom_buf_putc(LoomBuf *b, char c);
void loom_buf_reset(LoomBuf *b);

typedef struct LoomQueueEntry {
    int64_t id;
    char *method;
    char *params;
} LoomQueueEntry;

typedef struct LoomTransportVtable {
    /* Returns NULL on success or a static error string. */
    const char *(*start)(LoomDesktopApp *rt);
    void (*reply)(LoomDesktopApp *rt, int64_t id, const char *json, size_t len);
    void (*close)(LoomDesktopApp *rt);
} LoomTransportVtable;

struct LoomDesktopApp {
    char *title;
    char *asset_root;       /* canonical UTF-8 directory */
    char *entry;            /* normalized relative path, '/' separators */
    int64_t width;
    int64_t height;
    int64_t devtools_port;
    int64_t rpc_timeout_ms;
    int headless_rpc;
    char token[LOOM_TOKEN_LEN + 1];

    LoomMutex mu;
    LoomCond cv;
    LoomQueueEntry queue[LOOM_QUEUE_CAP];
    size_t q_head;
    size_t q_count;
    int closing;            /* close()/window close: no new requests accepted */
    int closed;             /* transport shut down */

    const LoomTransportVtable *transport;
    void *transport_state;

#ifdef _WIN32
    wchar_t *asset_root_w;  /* canonical wide root, no \\?\ prefix */
#endif
};

typedef struct LoomDesktopApp LoomRuntime;

/* --- common.c services used by both transports --- */

void loom_common_mark_closing(LoomRuntime *rt);
int loom_common_is_closing(LoomRuntime *rt);

/* Takes ownership of frame->method and frame->params in all cases. Returns 0
 * when queued, -1 when the bounded queue is full (or closing). */
int loom_common_enqueue_frame(LoomRuntime *rt, int64_t id, char *method, char *params);

typedef enum LoomFrameResult {
    LOOM_FRAME_OK = 0,
    LOOM_FRAME_MALFORMED = 1,
    LOOM_FRAME_BAD_TOKEN = 2
} LoomFrameResult;

/* Validates and parses a request envelope
 * {"token":"<32 hex>","id":<positive int>,"method":"<string>","params":<json>}.
 * Performs the constant-time token comparison against expected_token. */
LoomFrameResult loom_common_parse_frame(const char *json, size_t len,
                                        const char *expected_token,
                                        int64_t *out_id, char **out_method,
                                        char **out_params);

int loom_common_token_is_valid(const char *s);
int loom_common_token_equal(const char *a, const char *b);
int loom_common_generate_token(char out[LOOM_TOKEN_LEN + 1]);

/* Asset fetch result statuses. */
#define LOOM_ASSET_OK 200
#define LOOM_ASSET_BOOTSTRAP 201 /* reserved /__loom/bootstrap.js, never disk */
#define LOOM_ASSET_FORBIDDEN 403
#define LOOM_ASSET_NOT_FOUND 404

typedef struct LoomAsset {
    int status;
    char *data;         /* malloc'd bytes when status == LOOM_ASSET_OK */
    size_t len;
    const char *mime;   /* static MIME string (NULL for bootstrap) */
} LoomAsset;

/* raw_path is the URL path component ("/", "/index.html?x=1", ...). */
int loom_common_is_bootstrap_path(const char *raw_path);
void loom_common_fetch_asset(LoomRuntime *rt, const char *raw_path, LoomAsset *out);
void loom_common_free_asset(LoomAsset *asset);

/* --- platform path helpers (used by backends) --- */
#ifdef _WIN32
wchar_t *loom_win_utf8_to_wide(const char *s);       /* NULL on failure */
char *loom_win_wide_to_utf8(const wchar_t *w);       /* NULL on failure */
wchar_t *loom_win_strip_prefix(const wchar_t *p);    /* strips \\?\ ; allocates */
int loom_win_is_abs_path(const wchar_t *p);
int loom_win_has_dotdot(const wchar_t *p);
int loom_win_mkdir_all(const wchar_t *path);
wchar_t *loom_win_canonical_dir(const wchar_t *path); /* NULL if missing/not dir */
#else
int loom_posix_is_abs_no_dotdot(const char *p);
int loom_posix_mkdir_if_missing(const char *path);
char *loom_posix_canonical_dir(const char *path);     /* NULL if missing/not dir */
#endif

/* --- backend vtables --- */
#ifdef LOOM_HAS_WEBVIEW2
extern const LoomTransportVtable loom_win32_transport;
#endif
#ifdef LOOM_HAS_HEADLESS_RPC
extern const LoomTransportVtable loom_headless_transport;
#endif

#endif /* LOOM_WEBVIEW_INTERNAL */

#endif /* LOOM_WEBVIEW_COMMON_H */
