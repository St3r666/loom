//! M4 runtime support: Map/Pool type-erased state and native wrappers for
//! Map/Pool methods, CLI arguments, file I/O, assert, and int_to_string.
use crate::ast::{Native, Program, Type};
use crate::checker::CheckInfo;
use crate::codegen::{c_type, fn_header};
use crate::data_m5_spec::{DataFnSpec, DataRet, DataTy, M5_FS_FNS, M5_JSON_FNS, M5_TIME_FNS};
use crate::stdlib_m5_spec::{M5MethodSpec, M5Ret, M5ScalarFnSpec, M5Ty, M5_BYTES_METHODS, M5_SCALAR_FNS, M5_STRING_METHODS};

pub const MAP_RUNTIME: &str = r#"
typedef struct {
    size_t key_size;
    size_t val_size;
    uint64_t (*hash)(const void *key);
    bool (*eq)(const void *a, const void *b);
    void (*key_drop)(void *key);
    void (*val_drop)(void *val);
    void (*val_clone)(const void *src, void *dst);
} loom_map_desc;

typedef struct {
    unsigned char *keys;
    unsigned char *vals;
    unsigned char *state;
    uint64_t *hashes;
    size_t cap;
    size_t count;
    size_t filled;
    const loom_map_desc *desc;
} loom_hashmap;

uint64_t loom_hash_int(const void *key) {
    int64_t v;
    uint64_t x;
    memcpy(&v, key, sizeof(v));
    x = (uint64_t)v;
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    x *= 0xc4ceb9fe1a85ec53ULL;
    x ^= x >> 33;
    return x;
}

bool loom_eq_int(const void *a, const void *b) {
    int64_t x, y;
    memcpy(&x, a, sizeof(x));
    memcpy(&y, b, sizeof(y));
    return x == y;
}

uint64_t loom_hash_string(const void *key) {
    const loom_string *s = (const loom_string *)key;
    uint64_t h = 1469598103934665603ULL;
    int64_t i;
    for (i = 0; i < s->len; i += 1) {
        h ^= (uint64_t)(unsigned char)s->ptr[i];
        h *= 1099511628211ULL;
    }
    return h;
}

bool loom_eq_string(const void *a, const void *b) {
    const loom_string *x = (const loom_string *)a;
    const loom_string *y = (const loom_string *)b;
    if (x->len != y->len) { return false; }
    if (x->len == 0) { return true; }
    return memcmp(x->ptr, y->ptr, (size_t)x->len) == 0;
}

loom_hashmap *loom_hashmap_new(const loom_map_desc *desc) {
    loom_hashmap *m = (loom_hashmap *)calloc(1, sizeof(loom_hashmap));
    if (m == NULL) { loom_trap_oom(); }
    m->cap = 8;
    m->keys = (unsigned char *)calloc(m->cap, desc->key_size);
    m->vals = (unsigned char *)calloc(m->cap, desc->val_size);
    m->state = (unsigned char *)calloc(m->cap, 1);
    m->hashes = (uint64_t *)calloc(m->cap, sizeof(uint64_t));
    if (m->keys == NULL || m->vals == NULL || m->state == NULL || m->hashes == NULL) {
        loom_trap_oom();
    }
    m->desc = desc;
    return m;
}

size_t loom_hashmap_slot(const loom_hashmap *m, uint64_t h, const void *key, bool *found) {
    size_t mask = m->cap - 1;
    size_t i = (size_t)h & mask;
    for (;;) {
        unsigned char st = m->state[i];
        if (st == 0) {
            *found = false;
            return i;
        }
        if (st == 1 && m->hashes[i] == h
            && m->desc->eq(m->keys + i * m->desc->key_size, key)) {
            *found = true;
            return i;
        }
        i = (i + 1) & mask;
    }
}

void loom_hashmap_grow(loom_hashmap *m) {
    size_t ncap = m->cap * 2;
    unsigned char *nkeys;
    unsigned char *nvals;
    unsigned char *nstate;
    uint64_t *nhashes;
    size_t i;
    if (ncap < m->cap || ncap > SIZE_MAX / 4) { loom_trap_oom(); }
    nkeys = (unsigned char *)calloc(ncap, m->desc->key_size);
    nvals = (unsigned char *)calloc(ncap, m->desc->val_size);
    nstate = (unsigned char *)calloc(ncap, 1);
    nhashes = (uint64_t *)calloc(ncap, sizeof(uint64_t));
    if (nkeys == NULL || nvals == NULL || nstate == NULL || nhashes == NULL) {
        loom_trap_oom();
    }
    for (i = 0; i < m->cap; i += 1) {
        size_t j;
        if (m->state[i] != 1) { continue; }
        j = (size_t)(m->hashes[i] & (uint64_t)(ncap - 1));
        while (nstate[j] == 1) { j = (j + 1) & (ncap - 1); }
        nstate[j] = 1;
        nhashes[j] = m->hashes[i];
        memcpy(nkeys + j * m->desc->key_size, m->keys + i * m->desc->key_size, m->desc->key_size);
        memcpy(nvals + j * m->desc->val_size, m->vals + i * m->desc->val_size, m->desc->val_size);
    }
    free(m->keys);
    free(m->vals);
    free(m->state);
    free(m->hashes);
    m->keys = nkeys;
    m->vals = nvals;
    m->state = nstate;
    m->hashes = nhashes;
    m->cap = ncap;
    m->filled = m->count;
}

void loom_hashmap_set(loom_hashmap *m, const void *key, const void *val) {
    const loom_map_desc *d = m->desc;
    uint64_t h = d->hash(key);
    bool found = false;
    size_t i = loom_hashmap_slot(m, h, key, &found);
    if (found) {
        if (d->key_drop != NULL) { d->key_drop((void *)key); }
        if (d->val_drop != NULL) { d->val_drop(m->vals + i * d->val_size); }
        memcpy(m->vals + i * d->val_size, val, d->val_size);
        return;
    }
    if ((m->filled + 1) * 4 >= m->cap * 3) {
        loom_hashmap_grow(m);
        i = loom_hashmap_slot(m, h, key, &found);
    }
    m->state[i] = 1;
    m->hashes[i] = h;
    memcpy(m->keys + i * d->key_size, key, d->key_size);
    memcpy(m->vals + i * d->val_size, val, d->val_size);
    m->count += 1;
    m->filled += 1;
}

bool loom_hashmap_get(const loom_hashmap *m, const void *key, void *out) {
    const loom_map_desc *d = m->desc;
    bool found = false;
    size_t i = loom_hashmap_slot(m, d->hash(key), key, &found);
    const unsigned char *src;
    if (!found) { return false; }
    src = m->vals + i * d->val_size;
    if (d->val_clone != NULL) { d->val_clone(src, out); }
    else { memcpy(out, src, d->val_size); }
    return true;
}

bool loom_hashmap_contains(const loom_hashmap *m, const void *key) {
    bool found = false;
    (void)loom_hashmap_slot(m, m->desc->hash(key), key, &found);
    return found;
}

bool loom_hashmap_remove(loom_hashmap *m, const void *key, void *out) {
    const loom_map_desc *d = m->desc;
    bool found = false;
    size_t i = loom_hashmap_slot(m, d->hash(key), key, &found);
    if (!found) { return false; }
    if (d->key_drop != NULL) { d->key_drop(m->keys + i * d->key_size); }
    memcpy(out, m->vals + i * d->val_size, d->val_size);
    m->state[i] = 2;
    m->hashes[i] = 0;
    m->count -= 1;
    return true;
}

void loom_hashmap_drop_all(loom_hashmap *m) {
    const loom_map_desc *d = m->desc;
    size_t i;
    for (i = 0; i < m->cap; i += 1) {
        if (m->state[i] != 1) { continue; }
        if (d->key_drop != NULL) { d->key_drop(m->keys + i * d->key_size); }
        if (d->val_drop != NULL) { d->val_drop(m->vals + i * d->val_size); }
    }
    free(m->keys);
    free(m->vals);
    free(m->state);
    free(m->hashes);
    free(m);
}
"#;

pub const POOL_RUNTIME: &str = r#"
typedef struct {
    size_t elem_size;
    void (*drop)(void *elem);
    void (*clone)(const void *src, void *dst);
} loom_pool_desc;

typedef struct {
    unsigned char *data;
    uint64_t *gen;
    unsigned char *used;
    int64_t *free_ids;
    int64_t slots;
    int64_t cap;
    int64_t free_count;
    int64_t count;
    const loom_pool_desc *desc;
} loom_pool;

loom_pool *loom_pool_new(const loom_pool_desc *desc) {
    loom_pool *p = (loom_pool *)calloc(1, sizeof(loom_pool));
    if (p == NULL) { loom_trap_oom(); }
    p->desc = desc;
    return p;
}

void loom_pool_grow(loom_pool *p) {
    int64_t ncap = p->cap == 0 ? 8 : p->cap * 2;
    unsigned char *nd;
    uint64_t *ng;
    unsigned char *nu;
    int64_t *nf;
    if (ncap <= p->cap) { loom_trap_oom(); }
    nd = (unsigned char *)realloc(p->data, (size_t)ncap * p->desc->elem_size);
    if (nd == NULL) { loom_trap_oom(); }
    p->data = nd;
    ng = (uint64_t *)realloc(p->gen, (size_t)ncap * sizeof(uint64_t));
    if (ng == NULL) { loom_trap_oom(); }
    p->gen = ng;
    nu = (unsigned char *)realloc(p->used, (size_t)ncap);
    if (nu == NULL) { loom_trap_oom(); }
    p->used = nu;
    nf = (int64_t *)realloc(p->free_ids, (size_t)ncap * sizeof(int64_t));
    if (nf == NULL) { loom_trap_oom(); }
    p->free_ids = nf;
    memset(p->used + p->cap, 0, (size_t)(ncap - p->cap));
    memset(p->gen + p->cap, 0, (size_t)(ncap - p->cap) * sizeof(uint64_t));
    memset(p->data + (size_t)p->cap * p->desc->elem_size, 0, (size_t)(ncap - p->cap) * p->desc->elem_size);
    p->cap = ncap;
}

void loom_pool_insert(loom_pool *p, const void *val, int64_t *out_index, uint64_t *out_gen) {
    int64_t slot;
    if (p->free_count > 0) {
        p->free_count -= 1;
        slot = p->free_ids[p->free_count];
    } else {
        if (p->slots == p->cap) { loom_pool_grow(p); }
        slot = p->slots;
        p->slots += 1;
    }
    p->gen[slot] += 1;
    memcpy(p->data + (size_t)slot * p->desc->elem_size, val, p->desc->elem_size);
    p->used[slot] = 1;
    p->count += 1;
    *out_index = slot;
    *out_gen = p->gen[slot];
}

int64_t loom_pool_valid(const loom_pool *p, int64_t index, uint64_t gen) {
    if (index < 0 || index >= p->slots) { return -1; }
    if (!p->used[index] || p->gen[index] != gen) { return -1; }
    return index;
}

bool loom_pool_get(const loom_pool *p, int64_t index, uint64_t gen, void *out) {
    int64_t slot = loom_pool_valid(p, index, gen);
    const unsigned char *src;
    if (slot < 0) { return false; }
    src = p->data + (size_t)slot * p->desc->elem_size;
    if (p->desc->clone != NULL) { p->desc->clone(src, out); }
    else { memcpy(out, src, p->desc->elem_size); }
    return true;
}

bool loom_pool_set(loom_pool *p, int64_t index, uint64_t gen, const void *val) {
    int64_t slot = loom_pool_valid(p, index, gen);
    unsigned char *dst;
    if (slot < 0) {
        if (p->desc->drop != NULL) { p->desc->drop((void *)val); }
        return false;
    }
    dst = p->data + (size_t)slot * p->desc->elem_size;
    if (p->desc->drop != NULL) { p->desc->drop(dst); }
    memcpy(dst, val, p->desc->elem_size);
    return true;
}

bool loom_pool_remove(loom_pool *p, int64_t index, uint64_t gen, void *out) {
    int64_t slot = loom_pool_valid(p, index, gen);
    unsigned char *dst;
    if (slot < 0) { return false; }
    dst = p->data + (size_t)slot * p->desc->elem_size;
    memcpy(out, dst, p->desc->elem_size);
    memset(dst, 0, p->desc->elem_size);
    p->used[slot] = 0;
    p->gen[slot] += 1;
    p->free_ids[p->free_count] = slot;
    p->free_count += 1;
    p->count -= 1;
    return true;
}

bool loom_pool_contains(const loom_pool *p, int64_t index, uint64_t gen) {
    return loom_pool_valid(p, index, gen) >= 0;
}

void loom_pool_drop_all(loom_pool *p) {
    int64_t i;
    for (i = 0; i < p->slots; i += 1) {
        if (!p->used[i]) { continue; }
        if (p->desc->drop != NULL) {
            p->desc->drop(p->data + (size_t)i * p->desc->elem_size);
        }
        p->used[i] = 0;
    }
    free(p->data);
    free(p->gen);
    free(p->used);
    free(p->free_ids);
    free(p);
}
"#;

fn struct_name(t: &Type) -> &str {
    match t {
        Type::Struct(n) => n,
        _ => "",
    }
}

pub fn wrappers(program: &Program, _info: &CheckInfo, out: &mut String) {
    let mut args_get = false;
    let mut int_to_string = false;
    for (f, kind) in program.natives.values() {
        match kind {
            Native::ArgsGet => args_get = true,
            Native::IntToString => int_to_string = true,
            _ => {}
        }
        if !matches!(
            kind,
            Native::ArgsLen
                | Native::ArgsGet
                | Native::Assert
                | Native::IntToString
                | Native::FileRead
                | Native::FileWrite
                | Native::MapNew(_, _)
                | Native::MapSet(_, _)
                | Native::MapGet(_, _)
                | Native::MapContains(_, _)
                | Native::MapRemove(_, _)
                | Native::MapLen(_, _)
                | Native::MapIsEmpty(_, _)
                | Native::PoolNew(_)
                | Native::PoolInsert(_)
                | Native::PoolGet(_)
                | Native::PoolSet(_)
                | Native::PoolRemove(_)
                | Native::PoolContains(_)
                | Native::PoolLen(_)
                | Native::PoolIsEmpty(_)
                | Native::M5(_)
        ) {
            continue;
        }
        let _ = f;
    }
    if args_get {
        out.push_str(
            "loom_string loom_args_get(int64_t i) {\n    const char *s;\n    size_t n;\n    if (i < 0 || i >= (int64_t)loom_argc) { loom_trap_oob(); }\n    s = loom_argv[i] != NULL ? loom_argv[i] : \"\";\n    n = strlen(s);\n    if (n > (size_t)INT64_MAX) { loom_trap_oom(); }\n    return loom_string_new(s, (int64_t)n);\n}\n\n",
        );
    }
    if int_to_string {
        out.push_str(
            "loom_string loom_int_to_string(int64_t v) {\n    char buf[32];\n    size_t pos = sizeof(buf) - 1;\n    uint64_t mag;\n    buf[pos] = '\\0';\n    mag = v < 0 ? (uint64_t)(-(v + 1)) + 1 : (uint64_t)v;\n    do {\n        pos -= 1;\n        buf[pos] = (char)('0' + (int)(mag % 10));\n        mag /= 10;\n    } while (mag != 0);\n    if (v < 0) {\n        pos -= 1;\n        buf[pos] = '-';\n    }\n    return loom_string_new(buf + pos, (int64_t)(sizeof(buf) - 1 - pos));\n}\n\n",
        );
    }
    for (f, kind) in program.natives.values() {
        if !matches!(
            kind,
            Native::ArgsLen
                | Native::ArgsGet
                | Native::Assert
                | Native::IntToString
                | Native::FileRead
                | Native::FileWrite
                | Native::MapNew(_, _)
                | Native::MapSet(_, _)
                | Native::MapGet(_, _)
                | Native::MapContains(_, _)
                | Native::MapRemove(_, _)
                | Native::MapLen(_, _)
                | Native::MapIsEmpty(_, _)
                | Native::PoolNew(_)
                | Native::PoolInsert(_)
                | Native::PoolGet(_)
                | Native::PoolSet(_)
                | Native::PoolRemove(_)
                | Native::PoolContains(_)
                | Native::PoolLen(_)
                | Native::PoolIsEmpty(_)
                | Native::M5(_)
        ) {
            continue;
        }
        let header = fn_header(f, &format!("loom_fn_{}", f.name));
        let ret = c_type(&f.ret);
        let rname = struct_name(&f.ret);
        out.push_str(&format!("{header} {{\n"));
        match kind {
            Native::MapNew(_, _) => {
                out.push_str(&format!(
                    "    {ret} r;\n    memset(&r, 0, sizeof(r));\n    r.m = loom_hashmap_new(&loom_map_desc_{rname});\n    r.id = loom_trace_alloc(0);\n    return r;\n"
                ));
            }
            Native::MapSet(_, _) => {
                out.push_str("    loom_hashmap_set(loom_p_a0->m, &loom_p_a1, &loom_p_a2);\n");
            }
            Native::MapGet(k, _) => {
                let key = key_expr(k);
                out.push_str(&format!(
                    "    {ret} r;\n    bool found;\n    memset(&r, 0, sizeof(r));\n    found = loom_hashmap_get(loom_p_a0->m, {key}, &r.f_data.v1.p0);\n    r.f_tag = found ? 1 : 2;\n    return r;\n"
                ));
            }
            Native::MapRemove(k, _) => {
                let key = key_expr(k);
                out.push_str(&format!(
                    "    {ret} r;\n    bool found;\n    memset(&r, 0, sizeof(r));\n    found = loom_hashmap_remove(loom_p_a0->m, {key}, &r.f_data.v1.p0);\n    r.f_tag = found ? 1 : 2;\n    return r;\n"
                ));
            }
            Native::MapContains(k, _) => {
                let key = key_expr(k);
                out.push_str(&format!(
                    "    return loom_hashmap_contains(loom_p_a0->m, {key});\n"
                ));
            }
            Native::MapLen(_, _) => {
                out.push_str("    return (int64_t)loom_p_a0->m->count;\n");
            }
            Native::MapIsEmpty(_, _) => {
                out.push_str("    return loom_p_a0->m->count == 0;\n");
            }
            Native::PoolNew(_) => {
                out.push_str(&format!(
                    "    {ret} r;\n    memset(&r, 0, sizeof(r));\n    r.p = loom_pool_new(&loom_pool_desc_{rname});\n    r.id = loom_trace_alloc(0);\n    return r;\n"
                ));
            }
            Native::PoolInsert(_) => {
                out.push_str(&format!(
                    "    {ret} r;\n    memset(&r, 0, sizeof(r));\n    loom_pool_insert(loom_p_a0->p, &loom_p_a1, &r.f_index, &r.f_gen);\n    return r;\n"
                ));
            }
            Native::PoolGet(_) => {
                out.push_str(&format!(
                    "    {ret} r;\n    bool found;\n    memset(&r, 0, sizeof(r));\n    found = loom_pool_get(loom_p_a0->p, loom_p_a1->f_index, loom_p_a1->f_gen, &r.f_data.v1.p0);\n    r.f_tag = found ? 1 : 2;\n    return r;\n"
                ));
            }
            Native::PoolSet(_) => {
                out.push_str("    return loom_pool_set(loom_p_a0->p, loom_p_a1->f_index, loom_p_a1->f_gen, &loom_p_a2);\n");
            }
            Native::PoolRemove(_) => {
                out.push_str(&format!(
                    "    {ret} r;\n    bool found;\n    memset(&r, 0, sizeof(r));\n    found = loom_pool_remove(loom_p_a0->p, loom_p_a1->f_index, loom_p_a1->f_gen, &r.f_data.v1.p0);\n    r.f_tag = found ? 1 : 2;\n    return r;\n"
                ));
            }
            Native::PoolContains(_) => {
                out.push_str("    return loom_pool_contains(loom_p_a0->p, loom_p_a1->f_index, loom_p_a1->f_gen);\n");
            }
            Native::PoolLen(_) => {
                out.push_str("    return loom_p_a0->p->count;\n");
            }
            Native::PoolIsEmpty(_) => {
                out.push_str("    return loom_p_a0->p->count == 0;\n");
            }
            Native::ArgsLen => {
                out.push_str("    return (int64_t)loom_argc;\n");
            }
            Native::ArgsGet => {
                out.push_str("    return loom_args_get(loom_p_a0);\n");
            }
            Native::Assert => {
                out.push_str(
                    "    if (!loom_p_a0) {\n        fprintf(stderr, \"loom: assertion failed\\n\");\n        exit(102);\n    }\n",
                );
            }
            Native::IntToString => {
                out.push_str("    return loom_int_to_string(loom_p_a0);\n");
            }
            Native::FileWrite => {
                out.push_str(&format!(
                    "    {ret} r;\n    FILE *fp = NULL;\n    bool ok = true;\n    memset(&r, 0, sizeof(r));\n#ifdef _MSC_VER\n    if (fopen_s(&fp, loom_p_a0->ptr, \"wb\") != 0) {{ fp = NULL; }}\n#else\n    fp = fopen(loom_p_a0->ptr, \"wb\");\n#endif\n    if (fp == NULL) {{\n        r.f_tag = 2;\n        r.f_data.v2.p0 = loom_string_new(\"file_write failed\", 17);\n        return r;\n    }}\n    if (loom_p_a1->len > 0) {{\n        if (loom_p_a1->ptr == NULL || fwrite(loom_p_a1->ptr, 1, (size_t)loom_p_a1->len, fp) != (size_t)loom_p_a1->len) {{\n            ok = false;\n        }}\n    }}\n    if (fclose(fp) != 0) {{ ok = false; }}\n    if (!ok) {{\n        r.f_tag = 2;\n        r.f_data.v2.p0 = loom_string_new(\"file_write failed\", 17);\n        return r;\n    }}\n    r.f_tag = 1;\n    r.f_data.v1.p0 = 0;\n    return r;\n"
                ));
            }
            Native::FileRead => {
                out.push_str(&format!(
                    "    {ret} r;\n    FILE *fp = NULL;\n    char *buf = NULL;\n    size_t len = 0;\n    size_t cap = 0;\n    memset(&r, 0, sizeof(r));\n#ifdef _MSC_VER\n    if (fopen_s(&fp, loom_p_a0->ptr, \"rb\") != 0) {{ fp = NULL; }}\n#else\n    fp = fopen(loom_p_a0->ptr, \"rb\");\n#endif\n    if (fp == NULL) {{\n        r.f_tag = 2;\n        r.f_data.v2.p0 = loom_string_new(\"file_read failed\", 16);\n        return r;\n    }}\n    for (;;) {{\n        size_t n;\n        if (len == cap) {{\n            size_t ncap = cap == 0 ? 4096 : cap * 2;\n            char *nb;\n            if (ncap < cap || ncap > (size_t)INT64_MAX) {{\n                fclose(fp);\n                free(buf);\n                r.f_tag = 2;\n                r.f_data.v2.p0 = loom_string_new(\"file_read failed\", 16);\n                return r;\n            }}\n            nb = (char *)realloc(buf, ncap);\n            if (nb == NULL) {{\n                fclose(fp);\n                free(buf);\n                r.f_tag = 2;\n                r.f_data.v2.p0 = loom_string_new(\"file_read failed\", 16);\n                return r;\n            }}\n            buf = nb;\n            cap = ncap;\n        }}\n        n = fread(buf + len, 1, cap - len, fp);\n        len += n;\n        if (n == 0) {{\n            if (ferror(fp)) {{\n                fclose(fp);\n                free(buf);\n                r.f_tag = 2;\n                r.f_data.v2.p0 = loom_string_new(\"file_read failed\", 16);\n                return r;\n            }}\n            break;\n        }}\n    }}\n    fclose(fp);\n    r.f_tag = 1;\n    if (len > 0) {{ r.f_data.v1.p0 = loom_string_new(buf, (int64_t)len); }}\n    else {{ r.f_data.v1.p0 = loom_string_new(\"\", 0); }}\n    free(buf);\n    return r;\n"
                ));
            }
            Native::M5(key) => {
                emit_m5_wrapper(key, &ret, out);
            }
            _ => {}
        }
        out.push_str("}\n\n");
    }
}

fn m5_args(n: usize) -> String {
    (0..n)
        .map(|i| format!("loom_p_a{}", i))
        .collect::<Vec<_>>()
        .join(", ")
}

fn emit_m5_result(tag_ok: bool, ok_unit: bool, call: &str, out: &mut String) {
    out.push_str("    const char *err = NULL;\n    bool ok;\n");
    if tag_ok {
        out.push_str("    memset(&r, 0, sizeof(r));\n");
    }
    out.push_str(&format!("    ok = {};\n", call));
    out.push_str("    if (ok) {\n        r.f_tag = 1;\n");
    if ok_unit {
        out.push_str("        r.f_data.v1.p0 = 0;\n");
    }
    out.push_str("    } else {\n        const char *emsg = err != NULL ? err : \"error\";\n        r.f_tag = 2;\n        r.f_data.v2.p0 = loom_string_new(emsg, (int64_t)strlen(emsg));\n    }\n    return r;\n");
}

fn emit_m5_scalar(spec: &M5ScalarFnSpec, ret: &str, out: &mut String) {
    let args = m5_args(spec.params.len());
    match spec.ret {
        M5Ret::Plain(t) => {
            if t == M5Ty::Unit {
                out.push_str(&format!("    {}({});\n", spec.c_helper, args));
            } else {
                out.push_str(&format!("    return {}({});\n", spec.c_helper, args));
            }
        }
        M5Ret::Result(t) => {
            out.push_str(&format!("    {} r;\n", ret));
            let call = if t == M5Ty::Unit {
                format!("{}({}, &err)", spec.c_helper, args)
            } else {
                format!("{}({}, &r.f_data.v1.p0, &err)", spec.c_helper, args)
            };
            emit_m5_result(true, t == M5Ty::Unit, &call, out);
        }
    }
}

fn emit_m5_method(spec: &M5MethodSpec, ret: &str, out: &mut String) {
    let args = m5_args(spec.params.len() + 1);
    match spec.ret {
        M5Ret::Plain(t) => {
            if t == M5Ty::Unit {
                out.push_str(&format!("    {}({});\n", spec.c_helper, args));
            } else {
                out.push_str(&format!("    return {}({});\n", spec.c_helper, args));
            }
        }
        M5Ret::Result(t) => {
            out.push_str(&format!("    {} r;\n", ret));
            let call = if t == M5Ty::Unit {
                format!("{}({}, &err)", spec.c_helper, args)
            } else {
                format!("{}({}, &r.f_data.v1.p0, &err)", spec.c_helper, args)
            };
            emit_m5_result(true, t == M5Ty::Unit, &call, out);
        }
    }
}

fn emit_m5_data(spec: &DataFnSpec, ret: &str, out: &mut String) {
    let args = m5_args(spec.params.len());
    match spec.ret {
        DataRet::Plain(t) => {
            if t == DataTy::Unit {
                out.push_str(&format!("    {}({});\n", spec.c_helper, args));
            } else {
                out.push_str(&format!("    return {}({});\n", spec.c_helper, args));
            }
        }
        DataRet::Result(t) => {
            out.push_str(&format!("    {} r;\n", ret));
            let call = if t == DataTy::Unit {
                format!("{}({}, &err)", spec.c_helper, args)
            } else {
                format!("{}({}, &r.f_data.v1.p0, &err)", spec.c_helper, args)
            };
            emit_m5_result(true, t == DataTy::Unit, &call, out);
        }
        DataRet::Option(_) => {
            out.push_str(&format!("    {} r;\n    bool found;\n    memset(&r, 0, sizeof(r));\n", ret));
            out.push_str(&format!(
                "    found = {}({}, &r.f_data.v1.p0);\n    r.f_tag = found ? 1 : 2;\n    return r;\n",
                spec.c_helper, args
            ));
        }
    }
}

fn emit_m5_wrapper(key: &str, ret: &str, out: &mut String) {
    if crate::desktop::emit_desktop_wrapper(key, ret, out) {
        return;
    }
    if key == "raw_is_null" {
        out.push_str("    return loom_p_a0 == NULL;\n");
        return;
    }
    if let Some(spec) = M5_SCALAR_FNS.iter().find(|s| s.loom_name == key) {
        emit_m5_scalar(spec, ret, out);
        return;
    }
    if let Some(spec) = M5_STRING_METHODS
        .iter()
        .chain(M5_BYTES_METHODS.iter())
        .find(|m| format!("{}.{}", m.receiver, m.name) == key)
    {
        emit_m5_method(spec, ret, out);
        return;
    }
    if let Some(spec) = M5_JSON_FNS
        .iter()
        .chain(M5_FS_FNS.iter())
        .chain(M5_TIME_FNS.iter())
        .find(|s| s.loom_name == key)
    {
        emit_m5_data(spec, ret, out);
        return;
    }
}

fn key_expr(k: &Type) -> &'static str {
    if *k == Type::Int {
        "&loom_p_a1"
    } else {
        "(const void *)loom_p_a1"
    }
}
