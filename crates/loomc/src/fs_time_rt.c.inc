/*
 * Loom M5.2 fs / time C11 runtime: portable Windows (UTF-8 -> UTF-16 wide
 * Win32) and POSIX (Linux / WSL) implementations.
 *
 * Emission contract (m5-b-wire):
 *   Concatenate AFTER the generated prelude that defines:
 *     typedef struct { char *ptr; int64_t len; uint64_t id; } loom_string;
 *     typedef struct { loom_string *data; int64_t len; int64_t cap;
 *                      uint64_t id; } loom_vec_string;
 *     static loom_string loom_string_new(const char *src, int64_t len);
 *     static uint64_t loom_trace_alloc(int64_t val);
 *     static void loom_trace_drop(uint64_t id, int64_t val);
 *
 *   POSIX FEATURE MACRO: on non-Windows targets the generated translation
 *   unit MUST contain `#define _POSIX_C_SOURCE 200809L` BEFORE ANY system
 *   header is included (otherwise `lstat`, `clock_gettime`, `nanosleep`,
 *   `readdir` are not declared under strict `-std=c11`). The guarded define
 *   below only takes effect when this file is the first to include system
 *   headers. On Windows no extra libraries are needed beyond the CRT.
 *
 *   All functions are `static`. Reference every name in
 *   FS_TIME_RUNTIME_FUNCTIONS (data_m5_spec.rs) with `(void)name;`.
 *   Platform helpers listed in FS_TIME_WIN32_FUNCTIONS /
 *   FS_TIME_POSIX_FUNCTIONS are referenced from the portable functions, so
 *   they become used transitively; do NOT reference them unconditionally
 *   because the other platform does not define them.
 *
 * Result-returning helpers follow the codegen Result[T, String] layout:
 * return bool and write either the ok value (`out`) or a static error
 * string (`err_out`). `fs_list_dir` writes an owned `loom_vec_string` with
 * its own `loom_trace_alloc` id and `loom_string_new` elements on success.
 */

#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <dirent.h>
#include <errno.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>
#endif

static void loom_fs_time_trap(const char *msg) {
    fprintf(stderr, "%s\n", msg);
    exit(102);
}

static bool loom_fs_path_valid(const loom_string *path) {
    if (path == NULL || path->len < 0) {
        return false;
    }
    if (path->len > 0 && path->ptr == NULL) {
        return false;
    }
    if (path->len > 0 && memchr(path->ptr, '\0', (size_t)path->len) != NULL) {
        return false;
    }
    return true;
}

static void loom_fs_string_free(loom_string *s) {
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

static void loom_fs_vec_string_free(loom_vec_string *v) {
    int64_t i;
    if (v == NULL) {
        return;
    }
    if (v->data != NULL) {
        for (i = 0; i < v->len; i += 1) {
            loom_fs_string_free(&v->data[i]);
        }
        free(v->data);
    }
    v->data = NULL;
    v->len = 0;
    v->cap = 0;
}

static int loom_fs_str_cmp(const void *pa, const void *pb) {
    const loom_string *a = (const loom_string *)pa;
    const loom_string *b = (const loom_string *)pb;
    int64_t n = a->len < b->len ? a->len : b->len;
    int c = 0;
    if (n > 0) {
        c = memcmp(a->ptr, b->ptr, (size_t)n);
    }
    if (c != 0) {
        return c < 0 ? -1 : 1;
    }
    if (a->len < b->len) {
        return -1;
    }
    if (a->len > b->len) {
        return 1;
    }
    return 0;
}

static void loom_fs_vec_string_push_raw(loom_vec_string *v, loom_string val) {
    if (v->len == v->cap) {
        int64_t new_cap;
        loom_string *nd;
        if (v->cap > (INT64_MAX / 2) - 1) {
            loom_fs_time_trap("loom: out of memory");
        }
        new_cap = v->cap == 0 ? 8 : v->cap * 2;
        if (new_cap > INT64_MAX / (int64_t)sizeof(loom_string)) {
            loom_fs_time_trap("loom: out of memory");
        }
        nd = (loom_string *)realloc(v->data, (size_t)new_cap * sizeof(loom_string));
        if (nd == NULL) {
            loom_fs_time_trap("loom: out of memory");
        }
        v->data = nd;
        v->cap = new_cap;
    }
    v->data[v->len] = val;
    v->len += 1;
}

#ifdef _WIN32

static bool loom_fs_win_is_sep(wchar_t c) {
    return c == L'\\' || c == L'/';
}

static wchar_t *loom_fs_to_wide(const loom_string *path, int *out_len) {
    int wlen;
    wchar_t *w;
    *out_len = 0;
    if (!loom_fs_path_valid(path) || path->len <= 0 || path->len > 2147483646) {
        return NULL;
    }
    wlen = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path->ptr,
                               (int)path->len, NULL, 0);
    if (wlen <= 0) {
        return NULL;
    }
    w = (wchar_t *)malloc(((size_t)wlen + 1) * sizeof(wchar_t));
    if (w == NULL) {
        loom_fs_time_trap("loom: out of memory");
    }
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path->ptr,
                            (int)path->len, w, wlen) != wlen) {
        free(w);
        return NULL;
    }
    w[wlen] = L'\0';
    *out_len = wlen;
    return w;
}

/* Refuse empty, ".", "..", drive/UNC/device roots and trailing "."/"..". */
static bool loom_fs_win_refuse(const wchar_t *w, int wlen) {
    int end = wlen;
    int drv = 0;
    int start;
    if (wlen <= 0) {
        return true;
    }
    while (end > 0 && loom_fs_win_is_sep(w[end - 1])) {
        end -= 1;
    }
    if (end == 0) {
        return true;
    }
    if (end >= 2 && loom_fs_win_is_sep(w[0]) && loom_fs_win_is_sep(w[1])) {
        int comps = 0;
        int i = 2;
        while (i < end) {
            while (i < end && loom_fs_win_is_sep(w[i])) {
                i += 1;
            }
            if (i >= end) {
                break;
            }
            comps += 1;
            while (i < end && !loom_fs_win_is_sep(w[i])) {
                i += 1;
            }
        }
        if (comps <= 2) {
            return true;
        }
    } else if (end >= 2 && w[1] == L':'
               && ((w[0] >= L'A' && w[0] <= L'Z') || (w[0] >= L'a' && w[0] <= L'z'))) {
        drv = 2;
        if (end == 2) {
            return true;
        }
        if (end == 3 && w[2] == L'.') {
            return true;
        }
        if (end == 4 && w[2] == L'.' && w[3] == L'.') {
            return true;
        }
    }
    start = end;
    while (start > drv && !loom_fs_win_is_sep(w[start - 1])) {
        start -= 1;
    }
    if (end - start == 1 && w[start] == L'.') {
        return true;
    }
    if (end - start == 2 && w[start] == L'.' && w[start + 1] == L'.') {
        return true;
    }
    return false;
}

static bool loom_fs_win_ensure_dir(const wchar_t *w) {
    DWORD attrs;
    if (CreateDirectoryW(w, NULL)) {
        return true;
    }
    if (GetLastError() == ERROR_ALREADY_EXISTS) {
        attrs = GetFileAttributesW(w);
        return attrs != INVALID_FILE_ATTRIBUTES
            && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
    }
    attrs = GetFileAttributesW(w);
    return attrs != INVALID_FILE_ATTRIBUTES
        && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
}

static bool loom_fs_win_remove_tree(wchar_t *dir, int dlen) {
    wchar_t *pat;
    WIN32_FIND_DATAW fd;
    HANDLE h;
    bool ok = true;
    wchar_t **names = NULL;
    int count = 0;
    int cap = 0;
    int i;

    pat = (wchar_t *)malloc(((size_t)dlen + 3) * sizeof(wchar_t));
    if (pat == NULL) {
        loom_fs_time_trap("loom: out of memory");
    }
    memcpy(pat, dir, (size_t)dlen * sizeof(wchar_t));
    pat[dlen] = L'\\';
    pat[dlen + 1] = L'*';
    pat[dlen + 2] = L'\0';
    h = FindFirstFileW(pat, &fd);
    free(pat);
    if (h == INVALID_HANDLE_VALUE) {
        /* FindFirstFileW does not list "."/".."; an empty dir is FILE_NOT_FOUND. */
        if (GetLastError() == ERROR_FILE_NOT_FOUND) {
            return RemoveDirectoryW(dir) != 0;
        }
        return false;
    }
    /* Snapshot names first: deleting entries during FindNextFileW can skip them. */
    for (;;) {
        const wchar_t *nm = fd.cFileName;
        bool is_dot = (nm[0] == L'.' && nm[1] == L'\0');
        bool is_dotdot = (nm[0] == L'.' && nm[1] == L'.' && nm[2] == L'\0');
        if (!is_dot && !is_dotdot) {
            int nlen = 0;
            wchar_t *copy;
            while (nm[nlen] != L'\0') {
                nlen += 1;
            }
            if (count == cap) {
                int ncap = cap == 0 ? 16 : cap * 2;
                wchar_t **nn = (wchar_t **)realloc(names, (size_t)ncap * sizeof(wchar_t *));
                if (nn == NULL) {
                    FindClose(h);
                    loom_fs_time_trap("loom: out of memory");
                }
                names = nn;
                cap = ncap;
            }
            copy = (wchar_t *)malloc(((size_t)nlen + 1) * sizeof(wchar_t));
            if (copy == NULL) {
                FindClose(h);
                loom_fs_time_trap("loom: out of memory");
            }
            memcpy(copy, nm, ((size_t)nlen + 1) * sizeof(wchar_t));
            names[count] = copy;
            count += 1;
        }
        if (!FindNextFileW(h, &fd)) {
            if (GetLastError() != ERROR_NO_MORE_FILES) {
                ok = false;
            }
            break;
        }
    }
    FindClose(h);
    for (i = 0; i < count; i += 1) {
        const wchar_t *nm = names[i];
        int nlen = 0;
        int clen;
        wchar_t *child;
        DWORD attrs;
        if (!ok) {
            free(names[i]);
            continue;
        }
        while (nm[nlen] != L'\0') {
            nlen += 1;
        }
        clen = dlen + 1 + nlen;
        child = (wchar_t *)malloc(((size_t)clen + 1) * sizeof(wchar_t));
        if (child == NULL) {
            int k;
            for (k = i; k < count; k += 1) {
                free(names[k]);
            }
            free(names);
            loom_fs_time_trap("loom: out of memory");
        }
        memcpy(child, dir, (size_t)dlen * sizeof(wchar_t));
        child[dlen] = L'\\';
        memcpy(child + dlen + 1, nm, (size_t)nlen * sizeof(wchar_t));
        child[clen] = L'\0';
        attrs = GetFileAttributesW(child);
        if (attrs == INVALID_FILE_ATTRIBUTES) {
            ok = false;
        } else if ((attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
            /* Junction or symlink: remove the link itself, never recurse. */
            if ((attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
                if (!RemoveDirectoryW(child)) {
                    ok = false;
                }
            } else {
                if (!DeleteFileW(child)) {
                    ok = false;
                }
            }
        } else if ((attrs & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            if (!loom_fs_win_remove_tree(child, clen)) {
                ok = false;
            }
        } else {
            if (!DeleteFileW(child)) {
                ok = false;
            }
        }
        free(child);
        free(names[i]);
    }
    free(names);
    if (!ok) {
        return false;
    }
    return RemoveDirectoryW(dir) != 0;
}

#else

static char *loom_fs_dup_cstr(const loom_string *path) {
    char *c;
    if (!loom_fs_path_valid(path) || path->len == INT64_MAX) {
        return NULL;
    }
    c = (char *)malloc((size_t)path->len + 1);
    if (c == NULL) {
        loom_fs_time_trap("loom: out of memory");
    }
    if (path->len > 0) {
        memcpy(c, path->ptr, (size_t)path->len);
    }
    c[path->len] = '\0';
    return c;
}

static bool loom_fs_posix_refuse(const char *c) {
    size_t len = strlen(c);
    size_t start;
    size_t flen;
    if (len == 0) {
        return true;
    }
    while (len > 0 && c[len - 1] == '/') {
        len -= 1;
    }
    if (len == 0) {
        return true;
    }
    start = len;
    while (start > 0 && c[start - 1] != '/') {
        start -= 1;
    }
    flen = len - start;
    if (flen == 1 && c[start] == '.') {
        return true;
    }
    if (flen == 2 && c[start] == '.' && c[start + 1] == '.') {
        return true;
    }
    return false;
}

static bool loom_fs_utf8_valid(const unsigned char *p, int64_t len) {
    int64_t i = 0;
    while (i < len) {
        unsigned char b0 = p[i];
        if (b0 < 0x80u) {
            i += 1;
        } else if (b0 >= 0xC2u && b0 <= 0xDFu) {
            if (i + 1 >= len || p[i + 1] < 0x80u || p[i + 1] > 0xBFu) {
                return false;
            }
            i += 2;
        } else if (b0 == 0xE0u) {
            if (i + 2 >= len || p[i + 1] < 0xA0u || p[i + 1] > 0xBFu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu) {
                return false;
            }
            i += 3;
        } else if ((b0 >= 0xE1u && b0 <= 0xECu) || (b0 >= 0xEEu && b0 <= 0xEFu)) {
            if (i + 2 >= len || p[i + 1] < 0x80u || p[i + 1] > 0xBFu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu) {
                return false;
            }
            i += 3;
        } else if (b0 == 0xEDu) {
            if (i + 2 >= len || p[i + 1] < 0x80u || p[i + 1] > 0x9Fu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu) {
                return false;
            }
            i += 3;
        } else if (b0 == 0xF0u) {
            if (i + 3 >= len || p[i + 1] < 0x90u || p[i + 1] > 0xBFu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu
                || p[i + 3] < 0x80u || p[i + 3] > 0xBFu) {
                return false;
            }
            i += 4;
        } else if (b0 >= 0xF1u && b0 <= 0xF3u) {
            if (i + 3 >= len || p[i + 1] < 0x80u || p[i + 1] > 0xBFu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu
                || p[i + 3] < 0x80u || p[i + 3] > 0xBFu) {
                return false;
            }
            i += 4;
        } else if (b0 == 0xF4u) {
            if (i + 3 >= len || p[i + 1] < 0x80u || p[i + 1] > 0x8Fu
                || p[i + 2] < 0x80u || p[i + 2] > 0xBFu
                || p[i + 3] < 0x80u || p[i + 3] > 0xBFu) {
                return false;
            }
            i += 4;
        } else {
            return false;
        }
    }
    return true;
}

static bool loom_fs_posix_remove_tree(const char *dir) {
    /* Remove one entry per opendir pass: unlinking while readdir runs can skip names. */
    for (;;) {
        DIR *d;
        struct dirent *de;
        const char *nm = NULL;
        size_t dlen;
        size_t nlen;
        char *child;
        struct stat st;
        bool ok;

        d = opendir(dir);
        if (d == NULL) {
            return false;
        }
        for (;;) {
            errno = 0;
            de = readdir(d);
            if (de == NULL) {
                if (errno != 0) {
                    closedir(d);
                    return false;
                }
                break;
            }
            nm = de->d_name;
            if (nm[0] == '.' && (nm[1] == '\0' || (nm[1] == '.' && nm[2] == '\0'))) {
                nm = NULL;
                continue;
            }
            break;
        }
        if (nm == NULL) {
            closedir(d);
            return rmdir(dir) == 0;
        }
        dlen = strlen(dir);
        nlen = strlen(nm);
        child = (char *)malloc(dlen + 1 + nlen + 1);
        if (child == NULL) {
            closedir(d);
            loom_fs_time_trap("loom: out of memory");
        }
        memcpy(child, dir, dlen);
        child[dlen] = '/';
        memcpy(child + dlen + 1, nm, nlen + 1);
        closedir(d);
        ok = true;
        if (lstat(child, &st) != 0) {
            ok = false;
        } else if (S_ISLNK(st.st_mode)) {
            if (unlink(child) != 0) {
                ok = false;
            }
        } else if (S_ISDIR(st.st_mode)) {
            if (!loom_fs_posix_remove_tree(child)) {
                ok = false;
            }
        } else {
            if (unlink(child) != 0) {
                ok = false;
            }
        }
        free(child);
        if (!ok) {
            return false;
        }
    }
}

#endif

/* ------------------------------------------------------------------- fs */

static bool loom_fs_exists(const loom_string *path) {
#ifdef _WIN32
    wchar_t *w;
    int wlen = 0;
    DWORD attrs;
    w = loom_fs_to_wide(path, &wlen);
    if (w == NULL) {
        return false;
    }
    attrs = GetFileAttributesW(w);
    free(w);
    return attrs != INVALID_FILE_ATTRIBUTES;
#else
    char *c;
    struct stat st;
    int r;
    if (!loom_fs_path_valid(path) || path->len <= 0) {
        return false;
    }
    c = loom_fs_dup_cstr(path);
    if (c == NULL) {
        return false;
    }
    r = stat(c, &st);
    free(c);
    return r == 0;
#endif
}

static bool loom_fs_is_dir(const loom_string *path) {
#ifdef _WIN32
    wchar_t *w;
    int wlen = 0;
    DWORD attrs;
    w = loom_fs_to_wide(path, &wlen);
    if (w == NULL) {
        return false;
    }
    attrs = GetFileAttributesW(w);
    free(w);
    return attrs != INVALID_FILE_ATTRIBUTES
        && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
#else
    char *c;
    struct stat st;
    int ok;
    if (!loom_fs_path_valid(path) || path->len <= 0) {
        return false;
    }
    c = loom_fs_dup_cstr(path);
    if (c == NULL) {
        return false;
    }
    ok = stat(c, &st) == 0 && S_ISDIR(st.st_mode);
    free(c);
    return ok;
#endif
}

static bool loom_fs_mkdir_all(const loom_string *path, const char **err_out) {
#ifdef _WIN32
    wchar_t *w;
    int wlen = 0;
    int end;
    int root;
    int i;
    bool ok = true;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "mkdir failed";
        return false;
    }
    w = loom_fs_to_wide(path, &wlen);
    if (w == NULL) {
        *err_out = "mkdir failed";
        return false;
    }
    end = wlen;
    while (end > 1 && loom_fs_win_is_sep(w[end - 1])) {
        end -= 1;
    }
    w[end] = L'\0';
    root = 0;
    if (end >= 2 && loom_fs_win_is_sep(w[0]) && loom_fs_win_is_sep(w[1])) {
        int idx = 2;
        int comps = 0;
        while (idx < end && comps < 2) {
            while (idx < end && loom_fs_win_is_sep(w[idx])) {
                idx += 1;
            }
            if (idx >= end) {
                break;
            }
            while (idx < end && !loom_fs_win_is_sep(w[idx])) {
                idx += 1;
            }
            comps += 1;
        }
        root = idx;
    } else if (end >= 2 && w[1] == L':'
               && ((w[0] >= L'A' && w[0] <= L'Z') || (w[0] >= L'a' && w[0] <= L'z'))) {
        root = 2;
    }
    i = root;
    while (ok && i < end) {
        int j;
        wchar_t saved;
        while (i < end && loom_fs_win_is_sep(w[i])) {
            i += 1;
        }
        if (i >= end) {
            break;
        }
        j = i;
        while (j < end && !loom_fs_win_is_sep(w[j])) {
            j += 1;
        }
        i = j;
        saved = w[i];
        w[i] = L'\0';
        if (!loom_fs_win_ensure_dir(w)) {
            ok = false;
        }
        w[i] = saved;
    }
    free(w);
    if (!ok) {
        *err_out = "mkdir failed";
        return false;
    }
    return true;
#else
    char *c;
    size_t len;
    size_t i;
    bool ok = true;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "mkdir failed";
        return false;
    }
    c = loom_fs_dup_cstr(path);
    if (c == NULL) {
        *err_out = "mkdir failed";
        return false;
    }
    len = (size_t)path->len;
    while (len > 1 && c[len - 1] == '/') {
        len -= 1;
        c[len] = '\0';
    }
    for (i = 1; i <= len && ok; i += 1) {
        if (i == len || c[i] == '/') {
            char saved = c[i];
            struct stat st;
            c[i] = '\0';
            if (c[0] != '\0') {
                if (mkdir(c, 0777) != 0) {
                    if (!(stat(c, &st) == 0 && S_ISDIR(st.st_mode))) {
                        ok = false;
                    }
                }
            }
            c[i] = saved;
        }
    }
    free(c);
    if (!ok) {
        *err_out = "mkdir failed";
        return false;
    }
    return true;
#endif
}

static bool loom_fs_remove_file(const loom_string *path, const char **err_out) {
#ifdef _WIN32
    wchar_t *w;
    int wlen = 0;
    DWORD attrs;
    bool ok = false;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "remove failed";
        return false;
    }
    w = loom_fs_to_wide(path, &wlen);
    if (w == NULL) {
        *err_out = "remove failed";
        return false;
    }
    attrs = GetFileAttributesW(w);
    if (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        ok = DeleteFileW(w) != 0;
    }
    free(w);
    if (!ok) {
        *err_out = "remove failed";
        return false;
    }
    return true;
#else
    char *c;
    struct stat st;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "remove failed";
        return false;
    }
    c = loom_fs_dup_cstr(path);
    if (c == NULL) {
        *err_out = "remove failed";
        return false;
    }
    if (lstat(c, &st) != 0 || S_ISDIR(st.st_mode)
        || !(S_ISREG(st.st_mode) || S_ISLNK(st.st_mode))) {
        free(c);
        *err_out = "remove failed";
        return false;
    }
    if (unlink(c) != 0) {
        free(c);
        *err_out = "remove failed";
        return false;
    }
    free(c);
    return true;
#endif
}

static bool loom_fs_remove_dir_all(const loom_string *path, const char **err_out) {
#ifdef _WIN32
    wchar_t *w;
    int wlen = 0;
    int end;
    DWORD attrs;
    bool ok;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    w = loom_fs_to_wide(path, &wlen);
    if (w == NULL) {
        *err_out = "remove failed";
        return false;
    }
    end = wlen;
    while (end > 0 && loom_fs_win_is_sep(w[end - 1])) {
        end -= 1;
    }
    w[end] = L'\0';
    if (loom_fs_win_refuse(w, end)) {
        free(w);
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    attrs = GetFileAttributesW(w);
    if (attrs == INVALID_FILE_ATTRIBUTES) {
        free(w);
        *err_out = "remove failed";
        return false;
    }
    if ((attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0) {
        free(w);
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    if ((attrs & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        free(w);
        *err_out = "remove failed";
        return false;
    }
    ok = loom_fs_win_remove_tree(w, end);
    free(w);
    if (!ok) {
        *err_out = "remove failed";
        return false;
    }
    return true;
#else
    char *c;
    int64_t len;
    struct stat st;
    bool ok;

    if (!loom_fs_path_valid(path) || path->len == 0) {
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    c = loom_fs_dup_cstr(path);
    if (c == NULL) {
        *err_out = "remove failed";
        return false;
    }
    len = path->len;
    while (len > 0 && c[len - 1] == '/') {
        len -= 1;
    }
    c[len] = '\0';
    if (len == 0 || loom_fs_posix_refuse(c)) {
        free(c);
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    if (lstat(c, &st) != 0) {
        free(c);
        *err_out = "remove failed";
        return false;
    }
    if (S_ISLNK(st.st_mode)) {
        free(c);
        *err_out = "refusing to remove unsafe path";
        return false;
    }
    if (!S_ISDIR(st.st_mode)) {
        free(c);
        *err_out = "remove failed";
        return false;
    }
    ok = loom_fs_posix_remove_tree(c);
    free(c);
    if (!ok) {
        *err_out = "remove failed";
        return false;
    }
    return true;
#endif
}

static bool loom_fs_list_dir(const loom_string *path, loom_vec_string *out, const char **err_out) {
    loom_vec_string vec;
    memset(out, 0, sizeof(*out));
    memset(&vec, 0, sizeof(vec));
#ifdef _WIN32
    {
        wchar_t *w;
        int wlen = 0;
        bool need_sep;
        int plen;
        wchar_t *pat;
        WIN32_FIND_DATAW fd;
        HANDLE h;
        bool ok = true;

        if (!loom_fs_path_valid(path) || path->len == 0) {
            *err_out = "list_dir failed";
            return false;
        }
        w = loom_fs_to_wide(path, &wlen);
        if (w == NULL) {
            *err_out = "list_dir failed";
            return false;
        }
        need_sep = !loom_fs_win_is_sep(w[wlen - 1]);
        plen = wlen + (need_sep ? 1 : 0) + 1;
        pat = (wchar_t *)malloc(((size_t)plen + 1) * sizeof(wchar_t));
        if (pat == NULL) {
            free(w);
            loom_fs_time_trap("loom: out of memory");
        }
        memcpy(pat, w, (size_t)wlen * sizeof(wchar_t));
        if (need_sep) {
            pat[wlen] = L'\\';
            pat[wlen + 1] = L'*';
        } else {
            pat[wlen] = L'*';
        }
        pat[plen] = L'\0';
        free(w);
        h = FindFirstFileW(pat, &fd);
        free(pat);
        if (h == INVALID_HANDLE_VALUE) {
            *err_out = "list_dir failed";
            return false;
        }
        for (;;) {
            const wchar_t *nm = fd.cFileName;
            bool is_dot = (nm[0] == L'.' && nm[1] == L'\0');
            bool is_dotdot = (nm[0] == L'.' && nm[1] == L'.' && nm[2] == L'\0');
            if (!is_dot && !is_dotdot) {
                int u8len;
                int u8n;
                char *u8;
                u8len = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, nm, -1,
                                            NULL, 0, NULL, NULL);
                if (u8len <= 0) {
                    ok = false;
                } else {
                    u8 = (char *)malloc((size_t)u8len);
                    if (u8 == NULL) {
                        FindClose(h);
                        loom_fs_time_trap("loom: out of memory");
                    }
                    u8n = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, nm, -1,
                                              u8, u8len, NULL, NULL);
                    if (u8n <= 0) {
                        free(u8);
                        ok = false;
                    } else {
                        /* u8len includes the trailing NUL */
                        loom_fs_vec_string_push_raw(&vec, loom_string_new(u8, (int64_t)(u8len - 1)));
                        free(u8);
                    }
                }
            }
            if (!ok) {
                break;
            }
            if (!FindNextFileW(h, &fd)) {
                if (GetLastError() != ERROR_NO_MORE_FILES) {
                    ok = false;
                }
                break;
            }
        }
        FindClose(h);
        if (!ok) {
            loom_fs_vec_string_free(&vec);
            *err_out = "list_dir failed";
            return false;
        }
    }
#else
    {
        char *c;
        DIR *d;
        bool ok = true;

        if (!loom_fs_path_valid(path) || path->len == 0) {
            *err_out = "list_dir failed";
            return false;
        }
        c = loom_fs_dup_cstr(path);
        if (c == NULL) {
            *err_out = "list_dir failed";
            return false;
        }
        d = opendir(c);
        free(c);
        if (d == NULL) {
            *err_out = "list_dir failed";
            return false;
        }
        for (;;) {
            struct dirent *de;
            const char *nm;
            int64_t nlen;
            errno = 0;
            de = readdir(d);
            if (de == NULL) {
                if (errno != 0) {
                    ok = false;
                }
                break;
            }
            nm = de->d_name;
            if (nm[0] == '.' && (nm[1] == '\0' || (nm[1] == '.' && nm[2] == '\0'))) {
                continue;
            }
            nlen = (int64_t)strlen(nm);
            if (!loom_fs_utf8_valid((const unsigned char *)nm, nlen)) {
                continue;
            }
            loom_fs_vec_string_push_raw(&vec, loom_string_new(nm, nlen));
        }
        closedir(d);
        if (!ok) {
            loom_fs_vec_string_free(&vec);
            *err_out = "list_dir failed";
            return false;
        }
    }
#endif
    if (vec.len > 1) {
        qsort(vec.data, (size_t)vec.len, sizeof(loom_string), loom_fs_str_cmp);
    }
    vec.id = loom_trace_alloc(vec.len);
    *out = vec;
    return true;
}

/* ----------------------------------------------------------------- time */

static int64_t loom_time_unix_ms(void) {
#ifdef _WIN32
    FILETIME ft;
    ULARGE_INTEGER ui;
    GetSystemTimeAsFileTime(&ft);
    ui.LowPart = ft.dwLowDateTime;
    ui.HighPart = ft.dwHighDateTime;
    /* 100ns ticks between 1601-01-01 and 1970-01-01 = 116444736000000000 */
    return (int64_t)((ui.QuadPart - 116444736000000000ULL) / 10000ULL);
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * 1000 + (int64_t)(ts.tv_nsec / 1000000L);
#endif
}

static int64_t loom_time_monotonic_ms(void) {
#ifdef _WIN32
    LARGE_INTEGER freq;
    LARGE_INTEGER now;
    uint64_t q;
    uint64_t f;
    if (!QueryPerformanceFrequency(&freq) || !QueryPerformanceCounter(&now)) {
        return 0;
    }
    if (freq.QuadPart <= 0 || now.QuadPart < 0) {
        return 0;
    }
    q = (uint64_t)now.QuadPart;
    f = (uint64_t)freq.QuadPart;
    return (int64_t)((q / f) * 1000ULL + ((q % f) * 1000ULL) / f);
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * 1000 + (int64_t)(ts.tv_nsec / 1000000L);
#endif
}

static void loom_time_sleep_ms(int64_t ms) {
    if (ms < 0) {
        loom_fs_time_trap("loom: negative sleep");
    }
    if (ms == 0) {
        return;
    }
#ifdef _WIN32
    while (ms > 0) {
        DWORD chunk;
        if (ms > 1000000000LL) {
            chunk = 1000000000UL;
        } else {
            chunk = (DWORD)ms;
        }
        Sleep(chunk);
        ms -= (int64_t)chunk;
    }
#else
    while (ms > 0) {
        struct timespec req;
        struct timespec rem;
        req.tv_sec = (time_t)(ms / 1000);
        req.tv_nsec = (long)((ms % 1000) * 1000000LL);
        if (nanosleep(&req, &rem) == 0) {
            break;
        }
        if (errno != EINTR) {
            break;
        }
        ms = (int64_t)rem.tv_sec * 1000
            + ((int64_t)rem.tv_nsec + 999999LL) / 1000000LL;
    }
#endif
}
