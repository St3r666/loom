//! Strict C11 runtime. One monitor protects all queues so a select can
//! inspect multiple queues and sleep without a lost wakeup. No user code
//! or recursive drop runs while the monitor is held.
use crate::ast::{Native, Program};
use crate::checker::CheckInfo;
use crate::codegen::{c_type, drop_name_pure, fn_header};

pub const RUNTIME: &str = r#"
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef HANDLE loom_thread;
#define LOOM_ENTRY DWORD WINAPI
static CRITICAL_SECTION loom_mutex;
static CONDITION_VARIABLE loom_changed;
static void loom_init(void) { InitializeCriticalSection(&loom_mutex); InitializeConditionVariable(&loom_changed); }
static void loom_lock(void) { EnterCriticalSection(&loom_mutex); }
static void loom_unlock(void) { LeaveCriticalSection(&loom_mutex); }
void loom_wait(void) { if (!SleepConditionVariableCS(&loom_changed, &loom_mutex, INFINITE)) abort(); }
void loom_wake(void) { WakeAllConditionVariable(&loom_changed); }
loom_thread loom_start(LPTHREAD_START_ROUTINE fn, void *ctx) {
    HANDLE h = CreateThread(NULL, 0, fn, ctx, 0, NULL);
    if (!h) abort();
    return h;
}
void loom_join(loom_thread h) {
    if (WaitForSingleObject(h, INFINITE) != WAIT_OBJECT_0) abort();
    CloseHandle(h);
}
#else
#include <pthread.h>
typedef pthread_t loom_thread;
#define LOOM_ENTRY void *
static pthread_mutex_t loom_mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t loom_changed = PTHREAD_COND_INITIALIZER;
static void loom_init(void) {}
static void loom_lock(void) { if (pthread_mutex_lock(&loom_mutex)) abort(); }
static void loom_unlock(void) { if (pthread_mutex_unlock(&loom_mutex)) abort(); }
void loom_wait(void) { if (pthread_cond_wait(&loom_changed, &loom_mutex)) abort(); }
void loom_wake(void) { if (pthread_cond_broadcast(&loom_changed)) abort(); }
loom_thread loom_start(void *(*fn)(void *), void *ctx) {
    pthread_t h;
    if (pthread_create(&h, NULL, fn, ctx)) abort();
    return h;
}
void loom_join(loom_thread h) { if (pthread_join(h, NULL)) abort(); }
#endif

typedef struct {
    unsigned char *buf;
    size_t cap, width, head, count, senders, refs, tasks;
    bool closed, sealed, joining;
    void (*drop)(void *);
} loom_queue;

loom_queue *loom_new(int64_t cap, size_t width, void (*drop)(void *)) {
    loom_queue *q = (loom_queue *)calloc(1, sizeof(loom_queue));
    if (!q || cap <= 0 || (uint64_t)cap > SIZE_MAX / width) exit(102);
    q->cap = (size_t)cap;
    q->width = width;
    q->buf = (unsigned char *)calloc(q->cap, width);
    if (!q->buf) exit(102);
    q->drop = drop;
    q->refs = 1;
    return q;
}
void loom_close(loom_queue *q) {
    loom_lock();
    q->closed = true;
    loom_wake();
    loom_unlock();
}
void loom_finish_senders(loom_queue *q) {
    loom_lock();
    q->sealed = true;
    if (!q->senders) q->closed = true;
    loom_wake();
    loom_unlock();
}
void loom_seal(loom_queue *q) {
    loom_lock();
    q->joining = true;
    if (!q->tasks) q->closed = true;
    loom_wake();
    loom_unlock();
}
void loom_add_sender(loom_queue *q, bool explicit_handle) {
    loom_lock();
    q->senders++;
    q->refs++;
    if (explicit_handle) q->sealed = true;
    else q->tasks++;
    loom_unlock();
}
void loom_release_sender(loom_queue *q, bool task) {
    loom_lock();
    if (task && --q->tasks == 0 && q->joining) q->closed = true;
    if (--q->senders == 0 && q->sealed) q->closed = true;
    bool last = --q->refs == 0;
    loom_wake();
    loom_unlock();
    if (last) free(q);
}
bool loom_send(loom_queue *q, void *src) {
    loom_lock();
    while (q->count == q->cap && !q->closed) loom_wait();
    bool ok = !q->closed;
    if (ok) {
        size_t tail = (q->head + q->count) % q->cap;
        memcpy(q->buf + tail * q->width, src, q->width);
        q->count++;
        loom_wake();
    }
    loom_unlock();
    if (!ok && q->drop) q->drop(src);
    return ok;
}
// Return 0 for empty/open, 1 for Some, 2 for closed/drained.
int loom_take(loom_queue *q, void *dest) {
    if (!q->count) return q->closed ? 2 : 0;
    memcpy(dest, q->buf + q->head * q->width, q->width);
    q->head = (q->head + 1) % q->cap;
    q->count--;
    loom_wake();
    return 1;
}
bool loom_ready(loom_queue *q) { return q->count > 0 || q->closed; }
uint32_t loom_rand(void) {
    static uint64_t state = 0x9e3779b97f4a7c15ULL;
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    return (uint32_t)(state >> 32);
}
void loom_queue_drop(loom_queue *q) {
    loom_close(q);
    while (q->count) {
        if (q->drop) q->drop(q->buf + q->head * q->width);
        q->head = (q->head + 1) % q->cap;
        q->count--;
    }
    free(q->buf);
    loom_lock();
    bool last = --q->refs == 0;
    loom_unlock();
    if (last) free(q);
}
"#;

pub fn wrappers(program: &Program, info: &CheckInfo, out: &mut String) {
    for (f, kind) in program.natives.values() {
        if !matches!(
            kind,
            Native::New | Native::Send | Native::Recv | Native::Close | Native::Sender | Native::Select(_)
        ) {
            continue;
        }
        let header = fn_header(f, &format!("loom_fn_{}", f.name));
        let ret = c_type(&f.ret);
        let mut drop = "NULL".to_string();
        let mut width = String::new();
        if let Native::New = kind {
            let elem = &program.channels[&f.ret.to_string()];
            width = c_type(elem);
            if let Some(df) = drop_name_pure(info, elem) {
                drop = format!("loom_destroy_{}", f.name);
                out.push_str(&format!(
                    "static void {drop}(void *item) {{ {df}(({width} *)item); }}\n"
                ));
            }
        }
        out.push_str(&format!("{header} {{\n"));
        match kind{
            Native::New=>out.push_str(&format!("    {ret} r = {{ loom_new(loom_p_a0, sizeof({width}), {drop}) }};\n    return r;\n")),
            Native::Send=>out.push_str("    return loom_send(loom_p_a0->q, &loom_p_a1);\n"),
            Native::Close=>out.push_str("    loom_close(loom_p_a0->q);\n"),
            Native::Sender=>out.push_str(&format!("    {ret} r = {{ loom_p_a0->q }};\n    loom_add_sender(r.q, true);\n    return r;\n")),
            Native::Recv=>out.push_str(&format!("    {ret} r = {{0}};\n    loom_lock();\n    while (!(r.f_tag = loom_take(loom_p_a0->q, &r.f_data.v1.p0))) loom_wait();\n    loom_unlock();\n    return r;\n")),
            Native::Select(default)=>{
                let arms = f.params.len() / 2;
                out.push_str("    loom_lock();\n    for (;;) {\n");
                out.push_str(&format!("        int ready[{arms}];\n        int ready_count = 0;\n"));
                for i in 0..arms{
                    out.push_str(&format!(
                        "        if (loom_ready(loom_p_a{}->q)) {{ ready[ready_count++] = {i}; }}\n",
                        i * 2
                    ));
                }
                out.push_str(if *default {
                    "        if (ready_count == 0) { loom_unlock(); return -1; }\n"
                } else {
                    "        if (ready_count == 0) { loom_wait(); continue; }\n"
                });
                // Pick among all ready arms so a closed channel cannot starve the others.
                out.push_str("        int arm = ready[loom_rand() % (uint32_t)ready_count];\n        switch (arm) {\n");
                for i in 0..arms{
                    let (chan, slot) = (i * 2, i * 2 + 1);
                    out.push_str(&format!(
                        "        case {i}: loom_p_a{slot}->f_tag = loom_take(loom_p_a{chan}->q, &loom_p_a{slot}->f_data.v1.p0); break;\n"
                    ));
                }
                out.push_str("        default: break;\n        }\n        loom_unlock();\n        return arm;\n    }\n");
            }
            _ => {}
        }
        out.push_str("}\n");
    }
}
