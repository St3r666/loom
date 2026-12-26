/*
 * loom_webview_win32.c - Loom M5 native Win32 WebView2 transport (strict C11).
 *
 * Hand-written C11 COM vtables from loom_webview2_c_abi.h (mirrors WebView2
 * SDK 1.0.4443.33). No C++ headers and no WebView2.h include.
 *
 * Threading model:
 *   - The runtime-owned UI thread owns every COM interface, the HWND and the
 *     WebView2 controller (STA).
 *   - Loom code never calls COM; it only calls loom_desktop_* from common.c.
 *   - Replies flow Loom thread -> reply ring -> PostMessage -> UI thread
 *     PostWebMessageAsJson.
 *   - Incoming window.chrome.webview messages are validated on the UI thread
 *     and appended to the shared bounded queue in common.c.
 */
#ifndef _CRT_SECURE_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#include <windows.h>
#include <objbase.h>
#include <wchar.h>

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define LOOM_WEBVIEW_INTERNAL 1
#include "loom_webview_common.h"
#include "loom_webview2_c_abi.h"

#define LOOM_WIN32_REPLY_CAP 64
#define LOOM_MAX_PIDS 256
#define LOOM_MAX_HANDLERS 16
#define LOOM_WINDOW_CLASS L"LoomDesktopWebView2WindowClass"
#define LOOM_APP_ORIGIN L"https://app.loom.test"
#define LOOM_APP_URL_PREFIX L"https://app.loom.test/"
#define LOOM_BOOTSTRAP_NATIVE_BODY "/* native token injected */\n"

#define LOOM_WM_APP_REPLY (WM_APP + 1)
#define LOOM_WM_APP_CLOSE (WM_APP + 2)

/* ------------------------------------------------------------------------- */
/* Pinned COM IIDs (from vendored WebView2.h / WebView2.idl 1.0.4443.33)     */
/* ------------------------------------------------------------------------- */

static const LoomWvGuid LOOM_IID_IUnknown = {
    0x00000000u, 0x0000u, 0x0000u, { 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46 }
};
static const LoomWvGuid LOOM_IID_EnvOptions = LOOM_WV_IID_ICoreWebView2EnvironmentOptions;
static const LoomWvGuid LOOM_IID_Environment7 = LOOM_WV_IID_ICoreWebView2Environment7;
static const LoomWvGuid LOOM_IID_WebView2_22 = LOOM_WV_IID_ICoreWebView2_22;
static const LoomWvGuid LOOM_IID_WebResourceRequestedHandler = LOOM_WV_IID_ICoreWebView2WebResourceRequestedEventHandler;
static const LoomWvGuid LOOM_IID_NavigationStartingHandler = LOOM_WV_IID_ICoreWebView2NavigationStartingEventHandler;
static const LoomWvGuid LOOM_IID_NewWindowRequestedHandler = LOOM_WV_IID_ICoreWebView2NewWindowRequestedEventHandler;
static const LoomWvGuid LOOM_IID_WebMessageReceivedHandler = LOOM_WV_IID_ICoreWebView2WebMessageReceivedEventHandler;
static const LoomWvGuid LOOM_IID_NavigationCompletedHandler = LOOM_WV_IID_ICoreWebView2NavigationCompletedEventHandler;
static const LoomWvGuid LOOM_IID_DocumentTitleChangedHandler = LOOM_WV_IID_ICoreWebView2DocumentTitleChangedEventHandler;
static const LoomWvGuid LOOM_IID_WindowCloseRequestedHandler = LOOM_WV_IID_ICoreWebView2WindowCloseRequestedEventHandler;
static const LoomWvGuid LOOM_IID_AddScriptCompletedHandler = LOOM_WV_IID_ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler;
static const LoomWvGuid LOOM_IID_CreateEnvCompletedHandler = LOOM_WV_IID_ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler;
static const LoomWvGuid LOOM_IID_CreateControllerCompletedHandler = LOOM_WV_IID_ICoreWebView2CreateCoreWebView2ControllerCompletedHandler;

/* ------------------------------------------------------------------------- */
/* Small helpers                                                             */
/* ------------------------------------------------------------------------- */

static int guid_eq(const LoomWvGuid *a, const LoomWvGuid *b)
{
    return a->Data1 == b->Data1 && a->Data2 == b->Data2 && a->Data3 == b->Data3
           && memcmp(a->Data4, b->Data4, sizeof(a->Data4)) == 0;
}

static void com_release(void *obj)
{
    const LoomWvIUnknownVtbl *vt;
    if (!obj) return;
    vt = *(const LoomWvIUnknownVtbl *const *)obj;
    if (vt && vt->Release) (void)vt->Release(obj);
}

static wchar_t *wcs_dup_alloc(const wchar_t *s)
{
    size_t n;
    wchar_t *p;
    if (!s) return NULL;
    n = wcslen(s);
    p = (wchar_t *)malloc((n + 1) * sizeof(wchar_t));
    if (!p) return NULL;
    memcpy(p, s, (n + 1) * sizeof(wchar_t));
    return p;
}

static int wchar_ieq_char(wchar_t a, wchar_t b)
{
    if (a >= L'A' && a <= L'Z') a = (wchar_t)(a - L'A' + L'a');
    if (b >= L'A' && b <= L'Z') b = (wchar_t)(b - L'A' + L'a');
    return a == b;
}

static int wchar_ieq_n(const wchar_t *a, const wchar_t *b, size_t n)
{
    size_t i;
    for (i = 0; i < n; i++) {
        if (a[i] != b[i] && !wchar_ieq_char(a[i], b[i])) return 0;
        if (a[i] == L'\0' || b[i] == L'\0') return a[i] == b[i];
    }
    return 1;
}

static void win_log_line(const char *msg)
{
    fprintf(stderr, "[loom-desktop] %s\n", msg);
    fflush(stderr);
}

/* Recognizes exactly the trusted origin https://app.loom.test[:443].
 * Returns 1 and stores the index where the path/query/fragment starts.
 * Rejects userinfo, non-default ports, backslashes, controls/whitespace. */
static int url_trusted_prefix_len(const wchar_t *url, size_t *out_len)
{
    size_t i;
    size_t host_off = 8;
    static const wchar_t scheme[] = L"https://";
    static const wchar_t host[] = L"app.loom.test";
    if (!url || !out_len) return 0;
    for (i = 0; url[i] != L'\0'; i++) {
        wchar_t c = url[i];
        if (c <= 0x20 || c == 0x7f || c == L'\\') return 0;
    }
    if (!wchar_ieq_n(url, scheme, 8)) return 0;
    if (!wchar_ieq_n(url + host_off, host, 13)) return 0;
    i = host_off + 13;
    if (url[i] == L':') {
        if (!wchar_ieq_n(url + i, L":443", 4)) return 0;
        i += 4;
    }
    if (url[i] != L'\0' && url[i] != L'/' && url[i] != L'?' && url[i] != L'#') return 0;
    *out_len = i;
    return 1;
}

static int wide_url_is_trusted_origin(const wchar_t *url)
{
    size_t n = 0;
    return url_trusted_prefix_len(url, &n);
}

/* ------------------------------------------------------------------------- */
/* State structure                                                           */
/* ------------------------------------------------------------------------- */

typedef struct LoomPidEntry {
    DWORD pid;
    uint64_t create_time;
    int logged;
    int done;
} LoomPidEntry;

typedef struct LoomReply {
    char *json;
    size_t len;
} LoomReply;

typedef struct LoomHandler LoomHandler;
typedef struct LoomWin32State LoomWin32State;

struct LoomWin32State {
    LoomRuntime *rt;
    LoomThread ui_thread;
    DWORD ui_thread_id;
    HANDLE init_event;
    LONG init_result; /* 0 pending, 1 ok, -1 failed */

    HMODULE loader;
    LoomWvGetAvailableBrowserVersionStringFn fn_get_version;
    LoomWvCreateEnvWithOptionsFn fn_create_env;

    wchar_t *user_data_dir; /* canonical, no \\?\ prefix */
    wchar_t *title;
    wchar_t *entry_url;
    wchar_t *additional_args;

    LoomMutex ui_mu;
    HWND hwnd;
    int closing;
    int thread_done;

    /* UI-thread-owned COM interfaces */
    LoomWvICoreWebView2Environment *env;
    LoomWvICoreWebView2Environment7 *env7;
    LoomWvICoreWebView2Controller *controller;
    LoomWvICoreWebView2 *webview;
    LoomWvICoreWebView2_22 *webview22;
    LoomWvICoreWebView2Settings *settings;
    int controller_closed;
    int window_destroyed;
    int navigated;
    int nav_done;
    int script_registered;

    LoomHandler *handlers[LOOM_MAX_HANDLERS];
    int handler_count;

    /* Loom thread -> UI thread replies */
    LoomMutex reply_mu;
    LoomReply replies[LOOM_WIN32_REPLY_CAP];
    size_t reply_head;
    size_t reply_count;

    /* Tracked WebView2 child processes */
    LoomMutex pid_mu;
    LoomPidEntry pids[LOOM_MAX_PIDS];
    size_t pid_count;
    DWORD browser_pid;
    HANDLE pid_log;
};

/* Forward declarations */
static void win32_ui_begin_shutdown(LoomWin32State *st);
static void win32_fail_init(LoomWin32State *st);

/* ------------------------------------------------------------------------- */
/* Job Object (crash backstop, never closed while running)                   */
/* ------------------------------------------------------------------------- */

static HANDLE g_loom_job = NULL;

static int ensure_job(void)
{
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION eli;
    if (g_loom_job != NULL) return 1;
    g_loom_job = CreateJobObjectW(NULL, NULL);
    if (!g_loom_job) return 0;
    memset(&eli, 0, sizeof(eli));
    eli.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if (!SetInformationJobObject(g_loom_job, JobObjectExtendedLimitInformation,
                                 &eli, (DWORD)sizeof(eli))) {
        CloseHandle(g_loom_job);
        g_loom_job = NULL;
        return 0;
    }
    if (!AssignProcessToJobObject(g_loom_job, GetCurrentProcess())) {
        CloseHandle(g_loom_job);
        g_loom_job = NULL;
        return 0;
    }
    return 1;
}

/* ------------------------------------------------------------------------- */
/* Process tracking and verified-handle teardown                             */
/* ------------------------------------------------------------------------- */

static uint64_t filetime_to_u64(const FILETIME *ft)
{
    return ((uint64_t)ft->dwHighDateTime << 32) | (uint64_t)ft->dwLowDateTime;
}

static int process_create_time_from_handle(HANDLE h, uint64_t *out)
{
    FILETIME c;
    FILETIME e;
    FILETIME k;
    FILETIME u;
    if (!GetProcessTimes(h, &c, &e, &k, &u)) return 0;
    *out = filetime_to_u64(&c);
    return 1;
}

static int process_create_time(DWORD pid, uint64_t *out)
{
    HANDLE h;
    int ok;
    if (pid == 0) return 0;
    h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!h) return 0;
    ok = process_create_time_from_handle(h, out);
    CloseHandle(h);
    return ok;
}

static void pid_record_locked(LoomWin32State *st, DWORD pid, uint64_t ct)
{
    size_t i;
    for (i = 0; i < st->pid_count; i++) {
        if (st->pids[i].pid == pid) {
            if (st->pids[i].create_time == ct) return;
            st->pids[i].create_time = ct;
            st->pids[i].logged = 0;
            st->pids[i].done = 0;
            break;
        }
    }
    if (i == st->pid_count) {
        if (st->pid_count >= LOOM_MAX_PIDS) return;
        st->pids[st->pid_count].pid = pid;
        st->pids[st->pid_count].create_time = ct;
        st->pids[st->pid_count].logged = 0;
        st->pids[st->pid_count].done = 0;
        st->pid_count++;
    }
    if (!st->pids[i].logged && st->pid_log != NULL) {
        char line[96];
        int n = snprintf(line, sizeof(line), "{\"pid\": %lu, \"create_time\": %llu}\n",
                         (unsigned long)pid, (unsigned long long)ct);
        if (n > 0 && (size_t)n < sizeof(line)) {
            DWORD written = 0;
            (void)WriteFile(st->pid_log, line, (DWORD)n, &written, NULL);
        }
        st->pids[i].logged = 1;
    }
}

static void track_pids(LoomWin32State *st)
{
    JOBOBJECT_BASIC_PROCESS_ID_LIST *list;
    DWORD size;
    size_t i;
    DWORD self_pid = GetCurrentProcessId();
    if (!st) return;
    size = (DWORD)(sizeof(JOBOBJECT_BASIC_PROCESS_ID_LIST) + 1023u * sizeof(ULONG_PTR));
    list = (JOBOBJECT_BASIC_PROCESS_ID_LIST *)malloc(size);
    AcquireSRWLockExclusive(&st->pid_mu);
    if (st->browser_pid != 0 && st->browser_pid != self_pid) {
        uint64_t ct = 0;
        if (process_create_time(st->browser_pid, &ct)) {
            pid_record_locked(st, st->browser_pid, ct);
        }
    }
    if (list != NULL && g_loom_job != NULL
        && QueryInformationJobObject(g_loom_job, JobObjectBasicProcessIdList,
                                     list, size, NULL)) {
        DWORD count = list->NumberOfProcessIdsInList;
        if (count > 1024u) count = 1024u;
        for (i = 0; i < (size_t)count; i++) {
            DWORD pid = (DWORD)list->ProcessIdList[i];
            uint64_t ct = 0;
            if (pid == 0 || pid == self_pid) continue;
            if (process_create_time(pid, &ct)) {
                pid_record_locked(st, pid, ct);
            }
        }
    }
    ReleaseSRWLockExclusive(&st->pid_mu);
    free(list);
}

static void teardown_children(LoomWin32State *st)
{
    uint64_t deadline = GetTickCount64() + 5000ull;
    DWORD self_pid = GetCurrentProcessId();
    if (!st) return;
    /* Wait up to 5 seconds for tracked children to exit on their own. */
    for (;;) {
        int all_done = 1;
        size_t i;
        AcquireSRWLockExclusive(&st->pid_mu);
        for (i = 0; i < st->pid_count; i++) {
            LoomPidEntry *e = &st->pids[i];
            HANDLE h;
            uint64_t ct = 0;
            if (e->done) continue;
            if (e->pid == self_pid) {
                e->done = 1;
                continue;
            }
            h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, e->pid);
            if (!h) {
                if (GetLastError() == ERROR_INVALID_PARAMETER) {
                    e->done = 1;
                } else {
                    all_done = 0;
                }
                continue;
            }
            if (!process_create_time_from_handle(h, &ct) || ct != e->create_time) {
                e->done = 1;
            } else if (WaitForSingleObject(h, 0) == WAIT_OBJECT_0) {
                e->done = 1;
            } else {
                all_done = 0;
            }
            CloseHandle(h);
        }
        ReleaseSRWLockExclusive(&st->pid_mu);
        if (all_done || GetTickCount64() >= deadline) break;
        Sleep(50);
    }
    /* Force-terminate survivors: one handle, verified create_time. */
    for (;;) {
        DWORD pid = 0;
        uint64_t ct = 0;
        int have = 0;
        size_t i;
        AcquireSRWLockExclusive(&st->pid_mu);
        for (i = 0; i < st->pid_count; i++) {
            if (!st->pids[i].done) {
                st->pids[i].done = 1;
                if (st->pids[i].pid != self_pid) {
                    pid = st->pids[i].pid;
                    ct = st->pids[i].create_time;
                    have = 1;
                }
                break;
            }
        }
        ReleaseSRWLockExclusive(&st->pid_mu);
        if (!have) break;
        {
            HANDLE h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
                                   FALSE, pid);
            if (h != NULL) {
                uint64_t hct = 0;
                if (process_create_time_from_handle(h, &hct) && hct == ct) {
                    (void)TerminateProcess(h, 1);
                    (void)WaitForSingleObject(h, 5000);
                }
                CloseHandle(h);
            }
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Environment options COM object (hand-written C11 vtable)                  */
/* ------------------------------------------------------------------------- */

typedef struct LoomEnvOptions {
    LoomWvICoreWebView2EnvironmentOptions iface;
    LONG refcount;
    wchar_t *additional_args;
    wchar_t *language;
    wchar_t *target_version;
    LoomWvBool allow_sso;
} LoomEnvOptions;

static LoomWvHresult opt_get_string(const wchar_t *src, wchar_t **out)
{
    size_t n;
    wchar_t *copy;
    if (!out) return LOOM_WV_E_POINTER;
    *out = NULL;
    if (!src) return LOOM_WV_S_OK;
    n = wcslen(src) + 1;
    copy = (wchar_t *)CoTaskMemAlloc(n * sizeof(wchar_t));
    if (!copy) return LOOM_WV_E_OUTOFMEMORY;
    memcpy(copy, src, n * sizeof(wchar_t));
    *out = copy;
    return LOOM_WV_S_OK;
}

static LoomWvHresult opt_put_string(wchar_t **dst, const wchar_t *value)
{
    wchar_t *copy = NULL;
    if (value != NULL) {
        copy = wcs_dup_alloc(value);
        if (!copy) return LOOM_WV_E_OUTOFMEMORY;
    }
    free(*dst);
    *dst = copy;
    return LOOM_WV_S_OK;
}

static LoomWvHresult __stdcall opts_qi(void *self, const LoomWvGuid *riid, void **ppv)
{
    LoomEnvOptions *o = (LoomEnvOptions *)self;
    if (!ppv) return LOOM_WV_E_POINTER;
    *ppv = NULL;
    if (!riid) return LOOM_WV_E_POINTER;
    if (guid_eq(riid, &LOOM_IID_IUnknown) || guid_eq(riid, &LOOM_IID_EnvOptions)) {
        (void)InterlockedIncrement(&o->refcount);
        *ppv = o;
        return LOOM_WV_S_OK;
    }
    return LOOM_WV_E_NOINTERFACE;
}

static LoomWvUlong __stdcall opts_addref(void *self)
{
    LoomEnvOptions *o = (LoomEnvOptions *)self;
    return (LoomWvUlong)InterlockedIncrement(&o->refcount);
}

static LoomWvUlong __stdcall opts_release(void *self)
{
    LoomEnvOptions *o = (LoomEnvOptions *)self;
    LONG c = InterlockedDecrement(&o->refcount);
    if (c == 0) {
        free(o->additional_args);
        free(o->language);
        free(o->target_version);
        free(o);
    }
    return (LoomWvUlong)c;
}

static LoomWvHresult __stdcall opts_get_additional(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value)
{
    return opt_get_string(((LoomEnvOptions *)self)->additional_args, value);
}

static LoomWvHresult __stdcall opts_put_additional(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value)
{
    return opt_put_string(&((LoomEnvOptions *)self)->additional_args, value);
}

static LoomWvHresult __stdcall opts_get_language(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value)
{
    return opt_get_string(((LoomEnvOptions *)self)->language, value);
}

static LoomWvHresult __stdcall opts_put_language(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value)
{
    return opt_put_string(&((LoomEnvOptions *)self)->language, value);
}

static LoomWvHresult __stdcall opts_get_target(LoomWvICoreWebView2EnvironmentOptions *self, wchar_t **value)
{
    return opt_get_string(((LoomEnvOptions *)self)->target_version, value);
}

static LoomWvHresult __stdcall opts_put_target(LoomWvICoreWebView2EnvironmentOptions *self, const wchar_t *value)
{
    return opt_put_string(&((LoomEnvOptions *)self)->target_version, value);
}

static LoomWvHresult __stdcall opts_get_sso(LoomWvICoreWebView2EnvironmentOptions *self, LoomWvBool *allow)
{
    if (!allow) return LOOM_WV_E_POINTER;
    *allow = ((LoomEnvOptions *)self)->allow_sso;
    return LOOM_WV_S_OK;
}

static LoomWvHresult __stdcall opts_put_sso(LoomWvICoreWebView2EnvironmentOptions *self, LoomWvBool allow)
{
    ((LoomEnvOptions *)self)->allow_sso = allow;
    return LOOM_WV_S_OK;
}

static const LoomWvICoreWebView2EnvironmentOptionsVtbl loom_env_options_vtbl = {
    opts_qi,
    opts_addref,
    opts_release,
    opts_get_additional,
    opts_put_additional,
    opts_get_language,
    opts_put_language,
    opts_get_target,
    opts_put_target,
    opts_get_sso,
    opts_put_sso
};

static LoomEnvOptions *env_options_new(const wchar_t *additional_args)
{
    LoomEnvOptions *o = (LoomEnvOptions *)calloc(1, sizeof(*o));
    if (!o) return NULL;
    o->iface.lpVtbl = &loom_env_options_vtbl;
    o->refcount = 1;
    o->target_version = wcs_dup_alloc(L"160.0.4443.33");
    if (!o->target_version) {
        free(o);
        return NULL;
    }
    if (additional_args && additional_args[0]) {
        o->additional_args = wcs_dup_alloc(additional_args);
        if (!o->additional_args) {
            free(o->target_version);
            free(o);
            return NULL;
        }
    }
    return o;
}

/* ------------------------------------------------------------------------- */
/* Generic COM event/completed handler object                                */
/* ------------------------------------------------------------------------- */

typedef struct LoomHandlerVtbl {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppvObject);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
    LoomWvHresult (__stdcall *Invoke)(void *self, void *arg2, void *arg3);
} LoomHandlerVtbl;

struct LoomHandler {
    const LoomHandlerVtbl *lpVtbl;
    LONG refcount;
    int kind;
    const LoomWvGuid *iid;
    LoomWin32State *st;
};

enum LoomHandlerKind {
    HK_ENV_DONE = 1,
    HK_CTRL_DONE,
    HK_SCRIPT_DONE,
    HK_WEB_RESOURCE,
    HK_NAV_STARTING,
    HK_NAV_COMPLETED,
    HK_NEW_WINDOW,
    HK_WEB_MESSAGE,
    HK_TITLE_CHANGED,
    HK_WINDOW_CLOSE
};

static LoomWvHresult __stdcall handler_qi(void *self, const LoomWvGuid *riid, void **ppv)
{
    LoomHandler *h = (LoomHandler *)self;
    if (!ppv) return LOOM_WV_E_POINTER;
    *ppv = NULL;
    if (!riid) return LOOM_WV_E_POINTER;
    if (guid_eq(riid, &LOOM_IID_IUnknown) || (h->iid && guid_eq(riid, h->iid))) {
        (void)InterlockedIncrement(&h->refcount);
        *ppv = h;
        return LOOM_WV_S_OK;
    }
    return LOOM_WV_E_NOINTERFACE;
}

static LoomWvUlong __stdcall handler_addref(void *self)
{
    LoomHandler *h = (LoomHandler *)self;
    return (LoomWvUlong)InterlockedIncrement(&h->refcount);
}

static LoomWvUlong __stdcall handler_release(void *self)
{
    LoomHandler *h = (LoomHandler *)self;
    LONG c = InterlockedDecrement(&h->refcount);
    if (c == 0) free(h);
    return (LoomWvUlong)c;
}

static LoomWvHresult __stdcall handler_invoke(void *self, void *arg2, void *arg3);

static const LoomHandlerVtbl loom_handler_vtbl = {
    handler_qi,
    handler_addref,
    handler_release,
    handler_invoke
};

static LoomHandler *handler_new(LoomWin32State *st, int kind, const LoomWvGuid *iid)
{
    LoomHandler *h;
    if (st->handler_count >= LOOM_MAX_HANDLERS) return NULL;
    h = (LoomHandler *)calloc(1, sizeof(*h));
    if (!h) return NULL;
    h->lpVtbl = &loom_handler_vtbl;
    h->refcount = 1;
    h->kind = kind;
    h->iid = iid;
    h->st = st;
    st->handlers[st->handler_count++] = h;
    return h;
}

/* ------------------------------------------------------------------------- */
/* Reply queue (Loom thread -> UI thread)                                    */
/* ------------------------------------------------------------------------- */

static void ui_drain_replies(LoomWin32State *st)
{
    for (;;) {
        LoomReply r;
        int have = 0;
        r.json = NULL;
        r.len = 0;
        AcquireSRWLockExclusive(&st->reply_mu);
        if (st->reply_count > 0) {
            r = st->replies[st->reply_head];
            st->reply_head = (st->reply_head + 1) % LOOM_WIN32_REPLY_CAP;
            st->reply_count--;
            have = 1;
        }
        ReleaseSRWLockExclusive(&st->reply_mu);
        if (!have) break;
        if (st->webview != NULL && r.json != NULL) {
            wchar_t *w = loom_win_utf8_to_wide(r.json);
            if (w != NULL) {
                (void)st->webview->lpVtbl->PostWebMessageAsJson(st->webview, w);
                free(w);
            }
        }
        free(r.json);
    }
}

/* ------------------------------------------------------------------------- */
/* Asset / response helpers                                                  */
/* ------------------------------------------------------------------------- */

typedef struct LoomIStreamVtblPrefix {
    LoomWvHresult (__stdcall *QueryInterface)(void *self, const LoomWvGuid *riid, void **ppv);
    LoomWvUlong (__stdcall *AddRef)(void *self);
    LoomWvUlong (__stdcall *Release)(void *self);
} LoomIStreamVtblPrefix;

static void stream_release(LoomWvIStream *stream)
{
    const LoomIStreamVtblPrefix *vt;
    void *obj = (void *)stream;
    if (!stream) return;
    vt = *(const LoomIStreamVtblPrefix *const *)obj;
    if (vt && vt->Release) (void)vt->Release(obj);
}

static LoomWvIStream *stream_from_bytes(const char *data, size_t len)
{
    HGLOBAL g;
    void *mem;
    IStream *tmp = NULL;
    HRESULT hr;
    if (len == 0) {
        hr = CreateStreamOnHGlobal(NULL, TRUE, &tmp);
        return (hr == S_OK) ? (LoomWvIStream *)tmp : NULL;
    }
    g = GlobalAlloc(GMEM_MOVEABLE, len);
    if (!g) return NULL;
    mem = GlobalLock(g);
    if (!mem) {
        GlobalFree(g);
        return NULL;
    }
    memcpy(mem, data, len);
    GlobalUnlock(g);
    hr = CreateStreamOnHGlobal(g, TRUE, &tmp);
    if (hr != S_OK) {
        GlobalFree(g);
        return NULL;
    }
    return (LoomWvIStream *)tmp;
}

static void ui_update_bounds(LoomWin32State *st)
{
    RECT rc;
    LoomWvRect b;
    if (!st || !st->controller || !st->hwnd) return;
    if (!GetClientRect(st->hwnd, &rc)) return;
    b.left = (long)rc.left;
    b.top = (long)rc.top;
    b.right = (long)rc.right;
    b.bottom = (long)rc.bottom;
    (void)st->controller->lpVtbl->put_Bounds(st->controller, b);
}

static void respond_resource(LoomWin32State *st,
                             LoomWvICoreWebView2WebResourceRequestedEventArgs *args,
                             int status, const wchar_t *reason, const char *ctype,
                             const char *extra, const char *body, size_t blen)
{
    LoomBuf h;
    wchar_t *wh = NULL;
    LoomWvIStream *stream = NULL;
    LoomWvICoreWebView2WebResourceResponse *resp = NULL;
    if (!st || !args || !st->env) return;
    loom_buf_init(&h);
    (void)loom_buf_puts(&h, "Content-Type: ");
    (void)loom_buf_puts(&h, ctype ? ctype : "application/octet-stream");
    (void)loom_buf_puts(&h, "\r\n");
    (void)loom_buf_puts(&h, "Content-Security-Policy: " LOOM_CSP_VALUE "\r\n");
    (void)loom_buf_puts(&h, "X-Content-Type-Options: nosniff\r\n");
    (void)loom_buf_puts(&h, "Referrer-Policy: no-referrer\r\n");
    if (extra) (void)loom_buf_puts(&h, extra);
    if (h.p == NULL) {
        loom_buf_free(&h);
        return;
    }
    wh = loom_win_utf8_to_wide(h.p);
    loom_buf_free(&h);
    if (wh == NULL) return;
    stream = stream_from_bytes(body, blen);
    if (stream == NULL) {
        free(wh);
        return;
    }
    if (st->env->lpVtbl->CreateWebResourceResponse(st->env, stream, status, reason, wh, &resp)
            == LOOM_WV_S_OK && resp != NULL) {
        (void)args->lpVtbl->put_Response(args, resp);
        (void)resp->lpVtbl->Release(resp);
    }
    stream_release(stream);
    free(wh);
}

/* ------------------------------------------------------------------------- */
/* UI-thread event handlers                                                  */
/* ------------------------------------------------------------------------- */

static void log_blocked_navigation(const LoomWin32State *st, const wchar_t *uri)
{
    wchar_t tmp[257];
    size_t n = 0;
    char *u8;
    char *q;
    if (!uri) return;
    while (uri[n] != L'\0' && n < 256 && uri[n] != L'?' && uri[n] != L'#') {
        tmp[n] = uri[n];
        n++;
    }
    tmp[n] = L'\0';
    u8 = loom_win_wide_to_utf8(tmp);
    if (!u8) return;
    for (q = u8; *q != '\0'; q++) {
        unsigned char c = (unsigned char)*q;
        if (c < 0x20 || c == 0x7f) *q = '?';
    }
    if (st && st->rt && st->rt->token[0] != '\0' && strstr(u8, st->rt->token) != NULL) {
        win_log_line("blocked navigation: [redacted]");
    } else {
        fprintf(stderr, "[loom-desktop] blocked navigation: %s\n", u8);
        fflush(stderr);
    }
    free(u8);
}

static void on_env_done(LoomWin32State *st, LoomWvHresult hr, LoomWvICoreWebView2Environment *env)
{
    LoomWvICoreWebView2Environment7 *env7 = NULL;
    wchar_t *folder = NULL;
    wchar_t *canon = NULL;
    LoomHandler *h;
    LoomWvHresult r;
    if (FAILED(hr) || env == NULL) {
        win32_fail_init(st);
        return;
    }
    (void)env->lpVtbl->AddRef(env);
    st->env = env;
    if (env->lpVtbl->QueryInterface(env, &LOOM_IID_Environment7, (void **)&env7) != LOOM_WV_S_OK
        || env7 == NULL) {
        win32_fail_init(st);
        return;
    }
    st->env7 = env7;
    if (env7->lpVtbl->get_UserDataFolder(env7, &folder) != LOOM_WV_S_OK || folder == NULL) {
        win32_fail_init(st);
        return;
    }
    canon = loom_win_canonical_dir(folder);
    CoTaskMemFree(folder);
    if (canon == NULL
        || CompareStringOrdinal(canon, -1, st->user_data_dir, -1, TRUE) != CSTR_EQUAL) {
        free(canon);
        win32_fail_init(st);
        return;
    }
    free(canon);
    h = handler_new(st, HK_CTRL_DONE, &LOOM_IID_CreateControllerCompletedHandler);
    if (!h) {
        win32_fail_init(st);
        return;
    }
    (void)handler_addref(h);
    r = env->lpVtbl->CreateCoreWebView2Controller(
        env, (void *)st->hwnd,
        (LoomWvICoreWebView2CreateCoreWebView2ControllerCompletedHandler *)h);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) {
        win32_fail_init(st);
        return;
    }
}

static void on_ctrl_done(LoomWin32State *st, LoomWvHresult hr, LoomWvICoreWebView2Controller *ctrl)
{
    LoomWvICoreWebView2 *wv = NULL;
    LoomWvICoreWebView2Settings *settings = NULL;
    LoomWvEventToken tok;
    LoomHandler *h;
    LoomWvHresult r;
    LoomWvBool devtools_enabled = FALSE;
    LoomWvUint32 bpid = 0;
    wchar_t script[96];
    wchar_t tokw[LOOM_TOKEN_LEN + 1];
    size_t i;
#ifndef LOOM_RELEASE_LOCKDOWN
    if (st->rt->devtools_port > 0) devtools_enabled = TRUE;
#endif
    if (FAILED(hr) || ctrl == NULL) {
        win32_fail_init(st);
        return;
    }
    (void)ctrl->lpVtbl->AddRef(ctrl);
    st->controller = ctrl;
    /* The top-level window starts hidden; without explicit TRUE the WebView2 page stays hidden/throttled. */
    (void)ctrl->lpVtbl->put_IsVisible(ctrl, TRUE);
    if (ctrl->lpVtbl->get_CoreWebView2(ctrl, &wv) != LOOM_WV_S_OK || wv == NULL) {
        win32_fail_init(st);
        return;
    }
    st->webview = wv;
    (void)wv->lpVtbl->QueryInterface(wv, &LOOM_IID_WebView2_22, (void **)&st->webview22);
    if (wv->lpVtbl->get_Settings(wv, &settings) != LOOM_WV_S_OK || settings == NULL) {
        win32_fail_init(st);
        return;
    }
    st->settings = settings;
    (void)settings->lpVtbl->put_AreDefaultContextMenusEnabled(settings, FALSE);
    (void)settings->lpVtbl->put_IsStatusBarEnabled(settings, FALSE);
    (void)settings->lpVtbl->put_IsBuiltInErrorPageEnabled(settings, FALSE);
    (void)settings->lpVtbl->put_AreDevToolsEnabled(settings, devtools_enabled);

    h = handler_new(st, HK_WEB_RESOURCE, &LOOM_IID_WebResourceRequestedHandler);
    if (!h) {
        win32_fail_init(st);
        return;
    }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_WebResourceRequested(
        wv, (LoomWvICoreWebView2WebResourceRequestedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) {
        win32_fail_init(st);
        return;
    }
    if (st->webview22 != NULL) {
        r = st->webview22->lpVtbl->AddWebResourceRequestedFilterWithRequestSourceKinds(
            st->webview22, L"https://app.loom.test/*",
            LOOM_WV_WEB_RESOURCE_CONTEXT_ALL,
            LOOM_WV_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL);
    } else {
        r = wv->lpVtbl->AddWebResourceRequestedFilter(
            wv, L"https://app.loom.test/*", LOOM_WV_WEB_RESOURCE_CONTEXT_ALL);
    }
    if (r != LOOM_WV_S_OK) {
        win32_fail_init(st);
        return;
    }

    h = handler_new(st, HK_NAV_STARTING, &LOOM_IID_NavigationStartingHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_NavigationStarting(
        wv, (LoomWvICoreWebView2NavigationStartingEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    h = handler_new(st, HK_NEW_WINDOW, &LOOM_IID_NewWindowRequestedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_NewWindowRequested(
        wv, (LoomWvICoreWebView2NewWindowRequestedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    h = handler_new(st, HK_WEB_MESSAGE, &LOOM_IID_WebMessageReceivedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_WebMessageReceived(
        wv, (LoomWvICoreWebView2WebMessageReceivedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    h = handler_new(st, HK_NAV_COMPLETED, &LOOM_IID_NavigationCompletedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_NavigationCompleted(
        wv, (LoomWvICoreWebView2NavigationCompletedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    h = handler_new(st, HK_TITLE_CHANGED, &LOOM_IID_DocumentTitleChangedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_DocumentTitleChanged(
        wv, (LoomWvICoreWebView2DocumentTitleChangedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    h = handler_new(st, HK_WINDOW_CLOSE, &LOOM_IID_WindowCloseRequestedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->add_WindowCloseRequested(
        wv, (LoomWvICoreWebView2WindowCloseRequestedEventHandler *)h, &tok);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) { win32_fail_init(st); return; }

    if (wv->lpVtbl->get_BrowserProcessId(wv, &bpid) == LOOM_WV_S_OK) {
        st->browser_pid = (DWORD)bpid;
    }

    for (i = 0; i < LOOM_TOKEN_LEN; i++) tokw[i] = (wchar_t)st->rt->token[i];
    tokw[LOOM_TOKEN_LEN] = L'\0';
    (void)swprintf(script, 96u, L"window.__LOOM_TOKEN = \"%s\";", tokw);

    h = handler_new(st, HK_SCRIPT_DONE, &LOOM_IID_AddScriptCompletedHandler);
    if (!h) { win32_fail_init(st); return; }
    (void)handler_addref(h);
    r = wv->lpVtbl->AddScriptToExecuteOnDocumentCreated(
        wv, script,
        (LoomWvICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler *)h);
    (void)handler_release(h);
    if (r != LOOM_WV_S_OK) {
        win32_fail_init(st);
        return;
    }
    st->script_registered = 1;
    ui_update_bounds(st);
}

static void on_script_done(LoomWin32State *st, LoomWvHresult hr, const wchar_t *result_id)
{
    LoomWvHresult r;
    (void)result_id;
    if (FAILED(hr)) {
        win32_fail_init(st);
        return;
    }
    if (st->navigated) return;
    st->navigated = 1;
    r = st->webview->lpVtbl->Navigate(st->webview, st->entry_url);
    if (r != LOOM_WV_S_OK) {
        win32_fail_init(st);
    }
}

static void on_nav_starting(LoomWin32State *st, LoomWvICoreWebView2NavigationStartingEventArgs *args)
{
    wchar_t *uri = NULL;
    if (!args) return;
    if (args->lpVtbl->get_Uri(args, &uri) != LOOM_WV_S_OK || uri == NULL) {
        if (uri) CoTaskMemFree(uri);
        (void)args->lpVtbl->put_Cancel(args, TRUE);
        win_log_line("blocked navigation (missing uri)");
        return;
    }
    if (!wide_url_is_trusted_origin(uri)) {
        log_blocked_navigation(st, uri);
        (void)args->lpVtbl->put_Cancel(args, TRUE);
    }
    CoTaskMemFree(uri);
}

static void on_new_window(LoomWin32State *st,
                          LoomWvICoreWebView2NewWindowRequestedEventArgs *args)
{
    (void)st;
    if (args) (void)args->lpVtbl->put_Handled(args, TRUE);
}

static void on_title_changed(LoomWin32State *st, void *args)
{
    (void)st;
    (void)args;
}

static void on_window_close(LoomWin32State *st)
{
    if (st->rt) loom_common_mark_closing(st->rt);
    win32_ui_begin_shutdown(st);
}

static void on_nav_completed(LoomWin32State *st, LoomWvICoreWebView2NavigationCompletedEventArgs *args)
{
    LoomWvBool ok = FALSE;
    if (!st->navigated || st->nav_done) return;
    if (!args || args->lpVtbl->get_IsSuccess(args, &ok) != LOOM_WV_S_OK) ok = FALSE;
    if (ok) {
        st->nav_done = 1;
        track_pids(st);
        if (st->hwnd) ShowWindow(st->hwnd, SW_SHOW);
        if (InterlockedCompareExchange(&st->init_result, 1, 0) == 0) {
            (void)SetEvent(st->init_event);
        }
    } else {
        win32_fail_init(st);
    }
}

static void on_web_resource(LoomWin32State *st,
                            LoomWvICoreWebView2WebResourceRequestedEventArgs *args)
{
    LoomWvICoreWebView2WebResourceRequest *req = NULL;
    wchar_t *uri = NULL;
    const wchar_t *pw = NULL;
    char *path_u8 = NULL;
    size_t prefix_len = 0;
    LoomAsset asset;
    if (!args) return;
    if (args->lpVtbl->get_Request(args, &req) != LOOM_WV_S_OK || req == NULL) {
        respond_resource(st, args, 403, L"Forbidden", "text/plain; charset=utf-8",
                         NULL, "Forbidden", 9);
        return;
    }
    if (req->lpVtbl->get_Uri(req, &uri) == LOOM_WV_S_OK && uri != NULL) {
        if (url_trusted_prefix_len(uri, &prefix_len)) {
            pw = uri + prefix_len;
            if (pw[0] == L'\0' || pw[0] == L'?' || pw[0] == L'#') pw = L"/";
            path_u8 = loom_win_wide_to_utf8(pw);
        }
        CoTaskMemFree(uri);
    }
    (void)req->lpVtbl->Release(req);
    if (path_u8 == NULL) {
        respond_resource(st, args, 403, L"Forbidden", "text/plain; charset=utf-8",
                         NULL, "Forbidden", 9);
        return;
    }
    loom_common_fetch_asset(st->rt, path_u8, &asset);
    free(path_u8);
    switch (asset.status) {
    case LOOM_ASSET_OK:
        respond_resource(st, args, 200, L"OK", asset.mime, NULL, asset.data, asset.len);
        break;
    case LOOM_ASSET_BOOTSTRAP:
        respond_resource(st, args, 200, L"OK", "text/javascript; charset=utf-8",
                         "Cache-Control: no-store\r\n",
                         LOOM_BOOTSTRAP_NATIVE_BODY,
                         sizeof(LOOM_BOOTSTRAP_NATIVE_BODY) - 1);
        break;
    case LOOM_ASSET_FORBIDDEN:
        respond_resource(st, args, 403, L"Forbidden", "text/plain; charset=utf-8",
                         NULL, "Forbidden", 9);
        break;
    default:
        respond_resource(st, args, 404, L"Not Found", "text/plain; charset=utf-8",
                         NULL, "Not Found", 9);
        break;
    }
    loom_common_free_asset(&asset);
}

static void on_web_message(LoomWin32State *st,
                           LoomWvICoreWebView2WebMessageReceivedEventArgs *args)
{
    wchar_t *src = NULL;
    wchar_t *raw = NULL;
    char *utf8 = NULL;
    size_t len;
    LoomFrameResult fr;
    int64_t id = 0;
    char *method = NULL;
    char *params = NULL;
    if (!args) return;
    if (args->lpVtbl->get_Source(args, &src) != LOOM_WV_S_OK || src == NULL) {
        win_log_line("dropped web message: missing source");
        return;
    }
    if (!wide_url_is_trusted_origin(src)) {
        CoTaskMemFree(src);
        win_log_line("dropped web message: untrusted source");
        return;
    }
    CoTaskMemFree(src);
    if (args->lpVtbl->TryGetWebMessageAsString(args, &raw) != LOOM_WV_S_OK || raw == NULL) {
        win_log_line("dropped web message: not a string frame");
        return;
    }
    utf8 = loom_win_wide_to_utf8(raw);
    CoTaskMemFree(raw);
    if (utf8 == NULL) {
        win_log_line("dropped web message: invalid text");
        return;
    }
    len = strlen(utf8);
    if (len > (size_t)LOOM_MAX_FRAME_BYTES) {
        free(utf8);
        win_log_line("dropped web message: frame too large");
        return;
    }
    fr = loom_common_parse_frame(utf8, len, st->rt->token, &id, &method, &params);
    free(utf8);
    if (fr == LOOM_FRAME_BAD_TOKEN) {
        win_log_line("dropped rpc frame: bad token");
        return;
    }
    if (fr != LOOM_FRAME_OK) {
        win_log_line("dropped rpc frame: malformed json");
        return;
    }
    if (loom_common_is_closing(st->rt)) {
        free(method);
        free(params);
        return;
    }
    if (loom_common_enqueue_frame(st->rt, id, method, params) != 0) {
        if (!loom_common_is_closing(st->rt) && st->webview != NULL) {
            wchar_t buf[128];
            (void)swprintf(buf, 128u,
                           L"{\"id\": %lld, \"ok\": false, \"error\": \"queue full\"}",
                           (long long)id);
            (void)st->webview->lpVtbl->PostWebMessageAsJson(st->webview, buf);
        }
    }
}

static LoomWvHresult __stdcall handler_invoke(void *self, void *arg2, void *arg3)
{
    LoomHandler *h = (LoomHandler *)self;
    LoomWin32State *st = h->st;
    LoomWvHresult hr = (LoomWvHresult)(intptr_t)arg2;
    switch (h->kind) {
    case HK_ENV_DONE:
        on_env_done(st, hr, (LoomWvICoreWebView2Environment *)arg3);
        break;
    case HK_CTRL_DONE:
        on_ctrl_done(st, hr, (LoomWvICoreWebView2Controller *)arg3);
        break;
    case HK_SCRIPT_DONE:
        on_script_done(st, hr, (const wchar_t *)arg3);
        break;
    case HK_WEB_RESOURCE:
        on_web_resource(st, (LoomWvICoreWebView2WebResourceRequestedEventArgs *)arg3);
        break;
    case HK_NAV_STARTING:
        on_nav_starting(st, (LoomWvICoreWebView2NavigationStartingEventArgs *)arg3);
        break;
    case HK_NAV_COMPLETED:
        on_nav_completed(st, (LoomWvICoreWebView2NavigationCompletedEventArgs *)arg3);
        break;
    case HK_NEW_WINDOW:
        on_new_window(st, (LoomWvICoreWebView2NewWindowRequestedEventArgs *)arg3);
        break;
    case HK_WEB_MESSAGE:
        on_web_message(st, (LoomWvICoreWebView2WebMessageReceivedEventArgs *)arg3);
        break;
    case HK_TITLE_CHANGED:
        on_title_changed(st, arg3);
        break;
    case HK_WINDOW_CLOSE:
        on_window_close(st);
        break;
    default:
        break;
    }
    return LOOM_WV_S_OK;
}

/* ------------------------------------------------------------------------- */
/* Window and UI thread lifecycle                                            */
/* ------------------------------------------------------------------------- */

static LRESULT CALLBACK loom_wnd_proc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam)
{
    LoomWin32State *st = (LoomWin32State *)GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    switch (msg) {
    case WM_NCCREATE: {
        CREATESTRUCTW *cs = (CREATESTRUCTW *)lParam;
        st = (LoomWin32State *)cs->lpCreateParams;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (LONG_PTR)st);
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }
    case WM_SIZE:
        if (st) ui_update_bounds(st);
        return 0;
    case LOOM_WM_APP_REPLY:
        if (st) ui_drain_replies(st);
        return 0;
    case LOOM_WM_APP_CLOSE:
        if (st) win32_ui_begin_shutdown(st);
        return 0;
    case WM_CLOSE:
        if (st) {
            if (st->rt) loom_common_mark_closing(st->rt);
            win32_ui_begin_shutdown(st);
        }
        return 0;
    case WM_DESTROY:
        if (st) {
            AcquireSRWLockExclusive(&st->ui_mu);
            st->hwnd = NULL;
            ReleaseSRWLockExclusive(&st->ui_mu);
        }
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }
}

static void win32_ui_begin_shutdown(LoomWin32State *st)
{
    if (!st) return;
    if (!st->controller_closed) {
        st->controller_closed = 1;
        if (st->webview != NULL) track_pids(st);
        if (st->controller != NULL) {
            (void)st->controller->lpVtbl->Close(st->controller);
        }
    }
    if (!st->window_destroyed) {
        HWND h;
        st->window_destroyed = 1;
        AcquireSRWLockExclusive(&st->ui_mu);
        h = st->hwnd;
        ReleaseSRWLockExclusive(&st->ui_mu);
        if (h != NULL) {
            (void)DestroyWindow(h);
        } else {
            PostQuitMessage(0);
        }
    }
}

static void win32_fail_init(LoomWin32State *st)
{
    if (!st) return;
    if (st->rt) loom_common_mark_closing(st->rt);
    if (InterlockedCompareExchange(&st->init_result, -1, 0) == 0) {
        (void)SetEvent(st->init_event);
    }
    win32_ui_begin_shutdown(st);
}

static void ui_release_com(LoomWin32State *st)
{
    if (st->settings != NULL) {
        (void)st->settings->lpVtbl->Release(st->settings);
        st->settings = NULL;
    }
    if (st->webview22 != NULL) {
        com_release(st->webview22);
        st->webview22 = NULL;
    }
    if (st->webview != NULL) {
        com_release(st->webview);
        st->webview = NULL;
    }
    if (st->controller != NULL) {
        com_release(st->controller);
        st->controller = NULL;
    }
    if (st->env7 != NULL) {
        com_release(st->env7);
        st->env7 = NULL;
    }
    if (st->env != NULL) {
        com_release(st->env);
        st->env = NULL;
    }
}

static void ui_release_handlers(LoomWin32State *st)
{
    int i;
    for (i = 0; i < st->handler_count; i++) {
        LoomHandler *h = st->handlers[i];
        if (h != NULL) {
            (void)handler_release(h);
            st->handlers[i] = NULL;
        }
    }
    st->handler_count = 0;
}

static int ui_create_window(LoomWin32State *st)
{
    HINSTANCE inst = GetModuleHandleW(NULL);
    WNDCLASSEXW wc;
    HWND hwnd;
    memset(&wc, 0, sizeof(wc));
    wc.cbSize = (UINT)sizeof(wc);
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = loom_wnd_proc;
    wc.hInstance = inst;
    wc.hCursor = LoadCursorW(NULL, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)(COLOR_WINDOW + 1);
    wc.lpszClassName = LOOM_WINDOW_CLASS;
    if (RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
        return 0;
    }
    hwnd = CreateWindowExW(0, LOOM_WINDOW_CLASS, st->title, WS_OVERLAPPEDWINDOW,
                           CW_USEDEFAULT, CW_USEDEFAULT,
                           (int)st->rt->width, (int)st->rt->height,
                           NULL, NULL, inst, (LPVOID)st);
    if (hwnd == NULL) return 0;
    AcquireSRWLockExclusive(&st->ui_mu);
    st->hwnd = hwnd;
    ReleaseSRWLockExclusive(&st->ui_mu);
    ui_update_bounds(st);
    return 1;
}

static int ui_start_environment(LoomWin32State *st)
{
    LoomEnvOptions *opts = env_options_new(st->additional_args);
    LoomHandler *h;
    LoomWvHresult r;
    if (!opts) return 0;
    h = handler_new(st, HK_ENV_DONE, &LOOM_IID_CreateEnvCompletedHandler);
    if (!h) {
        (void)opts->iface.lpVtbl->Release(&opts->iface);
        return 0;
    }
    (void)handler_addref(h);
    r = st->fn_create_env(NULL, st->user_data_dir, &opts->iface,
                          (LoomWvICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler *)h);
    (void)handler_release(h);
    (void)opts->iface.lpVtbl->Release(&opts->iface);
    return (r == LOOM_WV_S_OK) ? 1 : 0;
}

static DWORD WINAPI win32_ui_thread_main(LPVOID param)
{
    LoomWin32State *st = (LoomWin32State *)param;
    HRESULT hr;
    int com_ok = 0;
    MSG msg;

    hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    if (SUCCEEDED(hr)) {
        com_ok = 1;
    } else {
        win32_fail_init(st);
    }
    if (com_ok) {
        if (!ui_create_window(st) || !ui_start_environment(st)) {
            win32_fail_init(st);
        } else {
            while (GetMessageW(&msg, NULL, 0, 0) > 0) {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        win32_ui_begin_shutdown(st);
        {
            MSG pending;
            while (PeekMessageW(&pending, NULL, 0, 0, PM_REMOVE)) {
                TranslateMessage(&pending);
                DispatchMessageW(&pending);
            }
        }
        ui_release_com(st);
        ui_release_handlers(st);
        CoUninitialize();
    }
    AcquireSRWLockExclusive(&st->ui_mu);
    st->hwnd = NULL;
    st->thread_done = 1;
    ReleaseSRWLockExclusive(&st->ui_mu);
    return 0;
}

/* ------------------------------------------------------------------------- */
/* State / transport lifecycle                                               */
/* ------------------------------------------------------------------------- */

static void state_free(LoomWin32State *st)
{
    if (!st) return;
    while (st->reply_count > 0) {
        free(st->replies[st->reply_head].json);
        st->reply_head = (st->reply_head + 1) % LOOM_WIN32_REPLY_CAP;
        st->reply_count--;
    }
    if (st->init_event != NULL) CloseHandle(st->init_event);
    if (st->pid_log != NULL) CloseHandle(st->pid_log);
    if (st->ui_thread != NULL) CloseHandle(st->ui_thread);
    free(st->user_data_dir);
    free(st->title);
    free(st->entry_url);
    free(st->additional_args);
    free(st);
}

static void shutdown_and_join(LoomWin32State *st)
{
    HWND h = NULL;
    int joined = 0;
    if (!st) return;
    AcquireSRWLockExclusive(&st->ui_mu);
    st->closing = 1;
    h = st->hwnd;
    ReleaseSRWLockExclusive(&st->ui_mu);
    if (h != NULL) (void)PostMessageW(h, LOOM_WM_APP_CLOSE, 0, 0);
    if (st->ui_thread != NULL) {
        if (WaitForSingleObject(st->ui_thread, 5000) == WAIT_OBJECT_0) {
            CloseHandle(st->ui_thread);
            st->ui_thread = NULL;
            joined = 1;
        }
    } else {
        joined = 1;
    }
    track_pids(st);
    teardown_children(st);
    if (joined) {
        if (st->loader != NULL) {
            FreeLibrary(st->loader);
            st->loader = NULL;
        }
        state_free(st);
    }
}

static int has_webview2_env_override(void)
{
    wchar_t *env = GetEnvironmentStringsW();
    const wchar_t *p;
    int found = 0;
    if (!env) return 1; /* fail closed */
    p = env;
    while (*p != L'\0') {
        if (*p == L'=') {
            p += wcslen(p) + 1;
            continue;
        }
        {
            const wchar_t *eq = wcschr(p, L'=');
            size_t nlen = eq ? (size_t)(eq - p) : wcslen(p);
            if (nlen >= 9 && CompareStringOrdinal(p, 9, L"WEBVIEW2_", 9, TRUE) == CSTR_EQUAL) {
                found = 1;
                break;
            }
        }
        p += wcslen(p) + 1;
    }
    FreeEnvironmentStringsW(env);
    return found;
}

static wchar_t *default_loader_path(void)
{
    DWORD cap = 512;
    wchar_t *buf = NULL;
    wchar_t *out;
    const wchar_t *slash;
    size_t dir_len;
    static const wchar_t dll_name[] = L"WebView2Loader.dll";
    for (;;) {
        DWORD n;
        buf = (wchar_t *)malloc((size_t)cap * sizeof(wchar_t));
        if (!buf) return NULL;
        n = GetModuleFileNameW(NULL, buf, cap);
        if (n == 0) {
            free(buf);
            return NULL;
        }
        if (n < cap - 1) break;
        free(buf);
        buf = NULL;
        if (cap >= 32768u) return NULL;
        cap *= 2;
    }
    slash = wcsrchr(buf, L'\\');
    dir_len = slash ? (size_t)(slash - buf + 1) : 0;
    out = (wchar_t *)malloc((dir_len + (sizeof(dll_name) / sizeof(wchar_t))) * sizeof(wchar_t));
    if (!out) {
        free(buf);
        return NULL;
    }
    if (dir_len > 0) memcpy(out, buf, dir_len * sizeof(wchar_t));
    memcpy(out + dir_len, dll_name, sizeof(dll_name));
    free(buf);
    return out;
}

static wchar_t *build_entry_url(const char *entry)
{
    LoomBuf b;
    size_t i;
    wchar_t *w;
    loom_buf_init(&b);
    if (!loom_buf_puts(&b, "https://app.loom.test/")) {
        loom_buf_free(&b);
        return NULL;
    }
    for (i = 0; entry && entry[i] != '\0'; i++) {
        unsigned char c = (unsigned char)entry[i];
        int plain = (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')
                    || (c >= '0' && c <= '9') || c == '-' || c == '.' || c == '_'
                    || c == '~' || c == '/';
        if (plain) {
            if (!loom_buf_putc(&b, (char)c)) { loom_buf_free(&b); return NULL; }
        } else {
            char esc[4];
            (void)snprintf(esc, sizeof(esc), "%%%02X", (unsigned int)c);
            if (!loom_buf_puts(&b, esc)) { loom_buf_free(&b); return NULL; }
        }
    }
    if (b.p == NULL) {
        loom_buf_free(&b);
        return NULL;
    }
    w = loom_win_utf8_to_wide(b.p);
    loom_buf_free(&b);
    return w;
}

static const char *win32_start(LoomRuntime *rt)
{
    LoomWin32State *st = NULL;
    const wchar_t *udd_env;
    wchar_t *udd_canon = NULL;
    wchar_t *loader_path = NULL;
    HMODULE loader = NULL;
    LoomWvGetAvailableBrowserVersionStringFn fn_version = NULL;
    LoomWvCreateEnvWithOptionsFn fn_create = NULL;
    wchar_t *version = NULL;
    wchar_t args_buf[256];
    DWORD wr;

    if (has_webview2_env_override()) {
        return "forbidden WEBVIEW2_* environment override";
    }
    udd_env = _wgetenv(L"LOOM_WEBVIEW_USER_DATA_DIR");
    if (!udd_env || !udd_env[0] || !loom_win_is_abs_path(udd_env)
        || loom_win_has_dotdot(udd_env)) {
        return "LOOM_WEBVIEW_USER_DATA_DIR is required";
    }
    if (!loom_win_mkdir_all(udd_env)) {
        return "LOOM_WEBVIEW_USER_DATA_DIR is required";
    }
    udd_canon = loom_win_canonical_dir(udd_env);
    if (!udd_canon) {
        return "LOOM_WEBVIEW_USER_DATA_DIR is required";
    }

    {
        const wchar_t *ov = _wgetenv(L"LOOM_WEBVIEW2_LOADER");
        if (ov && ov[0]) {
            if (!loom_win_is_abs_path(ov)) {
                free(udd_canon);
                return "WebView2Loader.dll not found next to executable";
            }
            loader_path = wcs_dup_alloc(ov);
        } else {
            loader_path = default_loader_path();
        }
    }
    if (!loader_path) {
        free(udd_canon);
        return "WebView2Loader.dll not found next to executable";
    }
    loader = LoadLibraryW(loader_path);
    free(loader_path);
    if (!loader) {
        free(udd_canon);
        return "WebView2Loader.dll not found next to executable";
    }
    fn_version = (LoomWvGetAvailableBrowserVersionStringFn)GetProcAddress(
        loader, "GetAvailableCoreWebView2BrowserVersionString");
    fn_create = (LoomWvCreateEnvWithOptionsFn)GetProcAddress(
        loader, "CreateCoreWebView2EnvironmentWithOptions");
    if (!fn_version || !fn_create) {
        FreeLibrary(loader);
        free(udd_canon);
        return "WebView2Loader.dll not found next to executable";
    }
    if (fn_version(NULL, &version) != LOOM_WV_S_OK || !version || !version[0]) {
        if (version) CoTaskMemFree(version);
        FreeLibrary(loader);
        free(udd_canon);
        return "Microsoft Edge WebView2 Runtime not installed";
    }
    CoTaskMemFree(version);
    if (!ensure_job()) {
        FreeLibrary(loader);
        free(udd_canon);
        return "webview2 startup failed";
    }
    if (!loom_common_generate_token(rt->token)) {
        FreeLibrary(loader);
        free(udd_canon);
        return "webview2 startup failed";
    }

    st = (LoomWin32State *)calloc(1, sizeof(*st));
    if (!st) {
        FreeLibrary(loader);
        free(udd_canon);
        return "webview2 startup failed";
    }
    st->rt = rt;
    st->loader = loader;
    st->fn_get_version = fn_version;
    st->fn_create_env = fn_create;
    st->user_data_dir = udd_canon;
    st->init_event = CreateEventW(NULL, TRUE, FALSE, NULL);
    st->title = loom_win_utf8_to_wide((rt->title && rt->title[0]) ? rt->title : "Loom");
    st->entry_url = build_entry_url(rt->entry);

    args_buf[0] = L'\0';
#ifndef LOOM_RELEASE_LOCKDOWN
    if (rt->devtools_port >= 1024 && rt->devtools_port <= 65535) {
        (void)swprintf(args_buf, 256u,
                       L"--remote-debugging-port=%lu --remote-debugging-address=127.0.0.1 "
                       L"--remote-allow-origins=http://127.0.0.1:%lu",
                       (unsigned long)rt->devtools_port, (unsigned long)rt->devtools_port);
    }
#endif
    if (args_buf[0] != L'\0') {
        st->additional_args = wcs_dup_alloc(args_buf);
    }
    {
        const wchar_t *plog = _wgetenv(L"LOOM_DESKTOP_PID_LOG");
        if (plog && plog[0] && loom_win_is_abs_path(plog) && !loom_win_has_dotdot(plog)) {
            HANDLE h = CreateFileW(plog, FILE_APPEND_DATA,
                                   FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                   NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
            if (h != INVALID_HANDLE_VALUE) st->pid_log = h;
        }
    }
    if (st->init_event == NULL || st->title == NULL || st->entry_url == NULL
        || (args_buf[0] != L'\0' && st->additional_args == NULL)) {
        state_free(st);
        if (loader) FreeLibrary(loader);
        return "webview2 startup failed";
    }
    st->ui_thread = CreateThread(NULL, 0, win32_ui_thread_main, st, 0, &st->ui_thread_id);
    if (st->ui_thread == NULL) {
        state_free(st);
        FreeLibrary(loader);
        return "webview2 startup failed";
    }
    wr = WaitForSingleObject(st->init_event, 10000);
    if (wr != WAIT_OBJECT_0 || InterlockedCompareExchange(&st->init_result, 1, 1) != 1) {
        shutdown_and_join(st);
        return "webview2 startup failed";
    }
    rt->transport_state = st;
    return NULL;
}

static void win32_reply(LoomRuntime *rt, int64_t id, const char *json, size_t len)
{
    LoomWin32State *st;
    char *copy;
    size_t idx;
    HWND h = NULL;
    (void)id;
    if (!rt || !json) return;
    st = (LoomWin32State *)rt->transport_state;
    if (!st) return;
    copy = (char *)malloc(len + 1);
    if (!copy) return;
    memcpy(copy, json, len);
    copy[len] = '\0';
    AcquireSRWLockExclusive(&st->reply_mu);
    if (st->reply_count >= LOOM_WIN32_REPLY_CAP) {
        ReleaseSRWLockExclusive(&st->reply_mu);
        free(copy);
        return;
    }
    idx = (st->reply_head + st->reply_count) % LOOM_WIN32_REPLY_CAP;
    st->replies[idx].json = copy;
    st->replies[idx].len = len;
    st->reply_count++;
    ReleaseSRWLockExclusive(&st->reply_mu);
    AcquireSRWLockExclusive(&st->ui_mu);
    h = st->hwnd;
    ReleaseSRWLockExclusive(&st->ui_mu);
    if (h != NULL) (void)PostMessageW(h, LOOM_WM_APP_REPLY, 0, 0);
}

static void win32_close(LoomRuntime *rt)
{
    LoomWin32State *st;
    if (!rt) return;
    st = (LoomWin32State *)rt->transport_state;
    if (!st) return;
    rt->transport_state = NULL;
    shutdown_and_join(st);
}

const LoomTransportVtable loom_win32_transport = {
    win32_start,
    win32_reply,
    win32_close
};
