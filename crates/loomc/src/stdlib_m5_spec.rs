//! M5.2 scalar/data stdlib metadata for the compiler wiring step (`m5-a-wire`).
//!
//! This module is pure Rust (no dependencies on other loomc modules) and is
//! the single source of truth shared by `checker.rs`, `codegen.rs`, and
//! `stdlib.rs` when wiring `f64`, `Bytes`, and `String` extensions:
//!
//! - [`M5_SCALAR_FNS`]: free/associated builtins (`f64_*`, `parse_*`,
//!   `bytes_*`, `file_*_bytes`, `Bytes.new`).
//! - [`M5_STRING_METHODS`]: methods callable on `String`.
//! - [`M5_BYTES_METHODS`]: methods callable on `Bytes` (indexing goes through
//!   [`M5_BYTES_INDEX_GET`] / [`M5_BYTES_INDEX_SET`]).
//! - [`M5_SCALAR_TRAPS`]: exact trap lines and exit code from
//!   `docs/M5_DESKTOP_DESIGN.md` section 7.
//! - [`RYU_D2S_C`] / [`STDLIB_M5_C`]: the C11 runtime sources emitted into
//!   every generated translation unit that uses an M5.2 feature.
//!
//! C calling conventions implemented by `stdlib_m5.c.inc` (all functions are
//! `static`):
//! - Loom `int` -> `int64_t`, `bool` -> `bool`, `f64` -> `double`,
//!   `String` -> `loom_string`, `Vec[String]` -> `loom_vec_string`,
//!   `Bytes` -> `loom_bytes`.
//! - Borrowed `String`/`Bytes` parameters are `const T *`; mutable receivers
//!   (`Bytes.push`, `Bytes[i] = byte`) are `T *`.
//! - A `Plain(T)` result is the C return value. A `Result(T, String)` helper
//!   returns `bool`: on `true` it writes `T` through its trailing `out`
//!   pointer; on `false` it writes a static error literal through `err_out`
//!   (`const char **`), which the caller wraps with `loom_string_new`.
//! - Required prelude symbols from `codegen.rs`: `loom_string`,
//!   `loom_vec_string`, `loom_string_new`, `loom_trace_alloc`,
//!   `loom_trace_drop` (plus `loom_vec_string_drop` for callers dropping the
//!   result of `String.split`).
//! - Emit [`RYU_D2S_C`] followed by [`STDLIB_M5_C`] after the Vec typedefs are
//!   emitted and before generated wrapper bodies (for example at the top of
//!   `stdlib::wrappers`), and reference every name in
//!   [`RYU_RUNTIME_FUNCTIONS`] and [`M5_RUNTIME_FUNCTIONS`] with
//!   `push_ref(&mut refs, name)` so unused-function warnings stay quiet under
//!   GCC `-Wall -Wextra -Werror` and MSVC `/W4 /WX`.

/// Shortest round-trip binary64 formatter (`loom_ryu_d2s`).
pub const RYU_D2S_C: &str = include_str!("ryu_d2s.c.inc");

/// M5.2 C11 runtime for `f64`, `Bytes`, and `String` extensions.
pub const STDLIB_M5_C: &str = include_str!("stdlib_m5.c.inc");

/// Size of the buffer `loom_ryu_d2s` expects (including the trailing NUL).
pub const RYU_D2S_MAX_LEN: usize = 32;

/// Exit code for every defined Loom runtime trap.
pub const M5_TRAP_EXIT_CODE: i32 = 102;

pub const M5_ERR_FLOAT_OUT_OF_RANGE: &str = "float out of range";
pub const M5_ERR_INVALID_FLOAT: &str = "invalid float";
pub const M5_ERR_INTEGER_OUT_OF_RANGE: &str = "integer out of range";
pub const M5_ERR_INVALID_INTEGER: &str = "invalid integer";
pub const M5_ERR_INVALID_UTF8: &str = "invalid utf-8";
pub const M5_ERR_FILE_READ_FAILED: &str = "file_read failed";
pub const M5_ERR_FILE_WRITE_FAILED: &str = "file_write failed";

/// C helper names for `Bytes` indexing (not named methods on the Loom side).
pub const M5_BYTES_INDEX_GET: &str = "loom_bytes_get";
pub const M5_BYTES_INDEX_SET: &str = "loom_bytes_set";
pub const M5_BYTES_INDEX_GET_SIGNATURE: &str =
    "static int64_t loom_bytes_get(const loom_bytes *b, int64_t i)";
pub const M5_BYTES_INDEX_SET_SIGNATURE: &str =
    "static void loom_bytes_set(loom_bytes *b, int64_t i, int64_t byte)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum M5Ty {
    Int,
    Bool,
    F64,
    String,
    Bytes,
    Unit,
    VecString,
}

impl M5Ty {
    pub const fn loom_name(self) -> &'static str {
        match self {
            M5Ty::Int => "int",
            M5Ty::Bool => "bool",
            M5Ty::F64 => "f64",
            M5Ty::String => "String",
            M5Ty::Bytes => "Bytes",
            M5Ty::Unit => "()",
            M5Ty::VecString => "Vec[String]",
        }
    }

    pub const fn c_type(self) -> &'static str {
        match self {
            M5Ty::Int => "int64_t",
            M5Ty::Bool => "bool",
            M5Ty::F64 => "double",
            M5Ty::String => "loom_string",
            M5Ty::Bytes => "loom_bytes",
            M5Ty::Unit => "void",
            M5Ty::VecString => "loom_vec_string",
        }
    }

    /// Owned (non-Copy) Loom types: passed as `const T *` when borrowed.
    pub const fn is_owned(self) -> bool {
        matches!(self, M5Ty::String | M5Ty::Bytes | M5Ty::VecString)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M5Ret {
    Plain(M5Ty),
    /// `Result[ok, String]`; C helper returns `bool` plus `out`/`err_out`.
    Result(M5Ty),
}

impl M5Ret {
    pub const fn ok_ty(self) -> M5Ty {
        match self {
            M5Ret::Plain(t) | M5Ret::Result(t) => t,
        }
    }

    pub const fn is_result(self) -> bool {
        matches!(self, M5Ret::Result(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M5Param {
    pub name: &'static str,
    pub ty: M5Ty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M5ScalarFnSpec {
    /// Loom-facing builtin spelling (for example `f64_from_int`).
    pub loom_name: &'static str,
    pub c_helper: &'static str,
    pub params: &'static [M5Param],
    pub ret: M5Ret,
    /// Exact C return type of `c_helper`.
    pub c_return: &'static str,
    /// Exact C function head as it appears in `stdlib_m5.c.inc`.
    pub c_signature: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M5MethodSpec {
    /// Receiver type name (`"String"` or `"Bytes"`).
    pub receiver: &'static str,
    pub recv_ty: M5Ty,
    pub name: &'static str,
    pub c_helper: &'static str,
    /// Parameters after the receiver.
    pub params: &'static [M5Param],
    pub ret: M5Ret,
    pub c_return: &'static str,
    pub c_signature: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M5TrapSpec {
    /// Exact stderr line printed before exiting.
    pub message: &'static str,
    pub exit_code: i32,
    /// C runtime helpers that can raise this trap.
    pub c_helpers: &'static [&'static str],
    pub trigger: &'static str,
}

const P_X_F64: &[M5Param] = &[M5Param { name: "x", ty: M5Ty::F64 }];
const P_N_INT: &[M5Param] = &[M5Param { name: "n", ty: M5Ty::Int }];
const P_S_STRING: &[M5Param] = &[M5Param { name: "s", ty: M5Ty::String }];
const P_PATH_STRING: &[M5Param] = &[M5Param { name: "path", ty: M5Ty::String }];
const P_B_BYTES: &[M5Param] = &[M5Param { name: "b", ty: M5Ty::Bytes }];
const P_NONE: &[M5Param] = &[];

pub const M5_SCALAR_FNS: &[M5ScalarFnSpec] = &[
    M5ScalarFnSpec {
        loom_name: "f64_from_int",
        c_helper: "loom_f64_from_int",
        params: P_N_INT,
        ret: M5Ret::Plain(M5Ty::F64),
        c_return: "double",
        c_signature: "static double loom_f64_from_int(int64_t n)",
    },
    M5ScalarFnSpec {
        loom_name: "f64_to_int",
        c_helper: "loom_f64_to_int",
        params: P_X_F64,
        ret: M5Ret::Plain(M5Ty::Int),
        c_return: "int64_t",
        c_signature: "static int64_t loom_f64_to_int(double x)",
    },
    M5ScalarFnSpec {
        loom_name: "f64_is_nan",
        c_helper: "loom_f64_is_nan",
        params: P_X_F64,
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_f64_is_nan(double x)",
    },
    M5ScalarFnSpec {
        loom_name: "f64_is_finite",
        c_helper: "loom_f64_is_finite",
        params: P_X_F64,
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_f64_is_finite(double x)",
    },
    M5ScalarFnSpec {
        loom_name: "parse_f64",
        c_helper: "loom_parse_f64",
        params: P_S_STRING,
        ret: M5Ret::Result(M5Ty::F64),
        c_return: "bool",
        c_signature: "static bool loom_parse_f64(const loom_string *s, double *out, const char **err_out)",
    },
    M5ScalarFnSpec {
        loom_name: "parse_int",
        c_helper: "loom_parse_int",
        params: P_S_STRING,
        ret: M5Ret::Result(M5Ty::Int),
        c_return: "bool",
        c_signature: "static bool loom_parse_int(const loom_string *s, int64_t *out, const char **err_out)",
    },
    M5ScalarFnSpec {
        loom_name: "f64_to_string",
        c_helper: "loom_f64_to_string",
        params: P_X_F64,
        ret: M5Ret::Plain(M5Ty::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_f64_to_string(double x)",
    },
    M5ScalarFnSpec {
        loom_name: "Bytes.new",
        c_helper: "loom_bytes_new",
        params: P_NONE,
        ret: M5Ret::Plain(M5Ty::Bytes),
        c_return: "loom_bytes",
        c_signature: "static loom_bytes loom_bytes_new(void)",
    },
    M5ScalarFnSpec {
        loom_name: "bytes_from_string",
        c_helper: "loom_bytes_from_string",
        params: P_S_STRING,
        ret: M5Ret::Plain(M5Ty::Bytes),
        c_return: "loom_bytes",
        c_signature: "static loom_bytes loom_bytes_from_string(const loom_string *s)",
    },
    M5ScalarFnSpec {
        loom_name: "file_read_bytes",
        c_helper: "loom_file_read_bytes",
        params: P_PATH_STRING,
        ret: M5Ret::Result(M5Ty::Bytes),
        c_return: "bool",
        c_signature: "static bool loom_file_read_bytes(const loom_string *path, loom_bytes *out, const char **err_out)",
    },
    M5ScalarFnSpec {
        loom_name: "file_write_bytes",
        c_helper: "loom_file_write_bytes",
        params: &[
            M5Param { name: "path", ty: M5Ty::String },
            M5Param { name: "data", ty: M5Ty::Bytes },
        ],
        ret: M5Ret::Result(M5Ty::Unit),
        c_return: "bool",
        c_signature: "static bool loom_file_write_bytes(const loom_string *path, const loom_bytes *data, const char **err_out)",
    },
    M5ScalarFnSpec {
        loom_name: "bytes_to_string",
        c_helper: "loom_bytes_to_string",
        params: P_B_BYTES,
        ret: M5Ret::Result(M5Ty::String),
        c_return: "bool",
        c_signature: "static bool loom_bytes_to_string(const loom_bytes *b, loom_string *out, const char **err_out)",
    },
];

pub const M5_STRING_METHODS: &[M5MethodSpec] = &[
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "trim",
        c_helper: "loom_str_trim",
        params: P_NONE,
        ret: M5Ret::Plain(M5Ty::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_str_trim(const loom_string *s)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "contains",
        c_helper: "loom_str_contains",
        params: &[M5Param { name: "needle", ty: M5Ty::String }],
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_str_contains(const loom_string *s, const loom_string *needle)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "starts_with",
        c_helper: "loom_str_starts_with",
        params: &[M5Param { name: "prefix", ty: M5Ty::String }],
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_str_starts_with(const loom_string *s, const loom_string *prefix)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "ends_with",
        c_helper: "loom_str_ends_with",
        params: &[M5Param { name: "suffix", ty: M5Ty::String }],
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_str_ends_with(const loom_string *s, const loom_string *suffix)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "replace",
        c_helper: "loom_str_replace",
        params: &[
            M5Param { name: "from", ty: M5Ty::String },
            M5Param { name: "to", ty: M5Ty::String },
        ],
        ret: M5Ret::Plain(M5Ty::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_str_replace(const loom_string *s, const loom_string *from, const loom_string *to)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "split",
        c_helper: "loom_str_split",
        params: &[M5Param { name: "sep", ty: M5Ty::String }],
        ret: M5Ret::Plain(M5Ty::VecString),
        c_return: "loom_vec_string",
        c_signature: "static loom_vec_string loom_str_split(const loom_string *s, const loom_string *sep)",
    },
    M5MethodSpec {
        receiver: "String",
        recv_ty: M5Ty::String,
        name: "slice",
        c_helper: "loom_str_slice",
        params: &[
            M5Param { name: "start", ty: M5Ty::Int },
            M5Param { name: "end", ty: M5Ty::Int },
        ],
        ret: M5Ret::Plain(M5Ty::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_str_slice(const loom_string *s, int64_t start, int64_t end)",
    },
];

pub const M5_BYTES_METHODS: &[M5MethodSpec] = &[
    M5MethodSpec {
        receiver: "Bytes",
        recv_ty: M5Ty::Bytes,
        name: "len",
        c_helper: "loom_bytes_len",
        params: P_NONE,
        ret: M5Ret::Plain(M5Ty::Int),
        c_return: "int64_t",
        c_signature: "static int64_t loom_bytes_len(const loom_bytes *b)",
    },
    M5MethodSpec {
        receiver: "Bytes",
        recv_ty: M5Ty::Bytes,
        name: "is_empty",
        c_helper: "loom_bytes_is_empty",
        params: P_NONE,
        ret: M5Ret::Plain(M5Ty::Bool),
        c_return: "bool",
        c_signature: "static bool loom_bytes_is_empty(const loom_bytes *b)",
    },
    M5MethodSpec {
        receiver: "Bytes",
        recv_ty: M5Ty::Bytes,
        name: "clone",
        c_helper: "loom_bytes_clone",
        params: P_NONE,
        ret: M5Ret::Plain(M5Ty::Bytes),
        c_return: "loom_bytes",
        c_signature: "static loom_bytes loom_bytes_clone(const loom_bytes *b)",
    },
    M5MethodSpec {
        receiver: "Bytes",
        recv_ty: M5Ty::Bytes,
        name: "push",
        c_helper: "loom_bytes_push",
        params: &[M5Param { name: "byte", ty: M5Ty::Int }],
        ret: M5Ret::Plain(M5Ty::Unit),
        c_return: "void",
        c_signature: "static void loom_bytes_push(loom_bytes *b, int64_t byte)",
    },
];

/// Runtime traps introduced by M5.2 scalars (docs/M5_DESKTOP_DESIGN.md §7).
pub const M5_SCALAR_TRAPS: &[M5TrapSpec] = &[
    M5TrapSpec {
        message: "loom: float out of range",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_f64_to_int"],
        trigger: "f64_to_int on NaN, infinite, or out-of-range value",
    },
    M5TrapSpec {
        message: "loom: byte out of range",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_bytes_push", "loom_bytes_set"],
        trigger: "Bytes.push or byte index assignment outside 0..255",
    },
    M5TrapSpec {
        message: "loom: index out of bounds",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_bytes_get", "loom_bytes_set"],
        trigger: "Bytes index out of range",
    },
    M5TrapSpec {
        message: "loom: string index out of bounds",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_str_slice"],
        trigger: "String.slice byte range violation",
    },
    M5TrapSpec {
        message: "loom: invalid utf-8 boundary",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_str_slice"],
        trigger: "String.slice splitting a UTF-8 code point",
    },
    M5TrapSpec {
        message: "loom: empty separator",
        exit_code: M5_TRAP_EXIT_CODE,
        c_helpers: &["loom_str_split"],
        trigger: "String.split with an empty separator",
    },
];

/// Every `static` function defined in `ryu_d2s.c.inc` (for `push_ref`).
pub const RYU_RUNTIME_FUNCTIONS: &[&str] = &[
    "loom_ryu_bn_zero",
    "loom_ryu_bn_set_u64",
    "loom_ryu_bn_cmp",
    "loom_ryu_bn_mul_small",
    "loom_ryu_bn_shl",
    "loom_ryu_bn_add",
    "loom_ryu_bn_sub",
    "loom_ryu_d2s",
];

/// Every `static` function defined in `stdlib_m5.c.inc` (for `push_ref`).
pub const M5_RUNTIME_FUNCTIONS: &[&str] = &[
    "loom_m5_trap",
    "loom_f64_is_nan",
    "loom_f64_is_inf",
    "loom_f64_is_finite",
    "loom_f64_from_int",
    "loom_f64_to_int",
    "loom_parse_f64",
    "loom_parse_int",
    "loom_f64_to_string",
    "loom_bytes_new",
    "loom_bytes_from_string",
    "loom_bytes_drop",
    "loom_bytes_clone",
    "loom_bytes_len",
    "loom_bytes_is_empty",
    "loom_m5_bytes_reserve",
    "loom_bytes_push",
    "loom_bytes_get",
    "loom_bytes_set",
    "loom_m5_path_ok",
    "loom_m5_open_file",
    "loom_file_read_bytes",
    "loom_file_write_bytes",
    "loom_m5_validate_utf8",
    "loom_bytes_to_string",
    "loom_m5_is_space",
    "loom_m5_find",
    "loom_m5_vec_string_push",
    "loom_str_trim",
    "loom_str_contains",
    "loom_str_starts_with",
    "loom_str_ends_with",
    "loom_str_replace",
    "loom_str_split",
    "loom_str_slice",
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Extract the identifier of every `static` function definition in `src`.
    fn static_fns(src: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for line in src.lines() {
            let t = line.trim_start();
            let rest = t
                .strip_prefix("LOOM_M5_NORETURN static ")
                .or_else(|| t.strip_prefix("static "));
            let rest = match rest {
                Some(r) => r,
                None => continue,
            };
            if !line.contains('{') || !rest.contains('(') {
                continue;
            }
            let before_paren = &rest[..rest.find('(').unwrap()];
            let name = before_paren
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_start_matches('*');
            assert!(!name.is_empty(), "failed to parse static fn: {line}");
            out.insert(name.to_string());
        }
        out
    }

    #[test]
    fn sources_present_and_pure_c11() {
        assert!(RYU_D2S_C.len() > 2000);
        assert!(STDLIB_M5_C.len() > 5000);
        for forbidden in ["__int128", "snprintf", "setlocale", "localeconv"] {
            assert!(
                !RYU_D2S_C.contains(forbidden),
                "ryu_d2s.c.inc must not contain {forbidden}"
            );
            assert!(
                !STDLIB_M5_C.contains(forbidden),
                "stdlib_m5.c.inc must not contain {forbidden}"
            );
        }
        // Generated C11 only includes standard headers (plus windows.h for wide paths).
        assert!(STDLIB_M5_C.contains("#include <windows.h>"));
    }

    #[test]
    fn runtime_function_lists_cover_every_static_fn() {
        assert_eq!(static_fns(RYU_D2S_C), RYU_RUNTIME_FUNCTIONS.iter().map(|s| s.to_string()).collect());
        assert_eq!(static_fns(STDLIB_M5_C), M5_RUNTIME_FUNCTIONS.iter().map(|s| s.to_string()).collect());
        let all: BTreeSet<&str> = RYU_RUNTIME_FUNCTIONS
            .iter()
            .chain(M5_RUNTIME_FUNCTIONS.iter())
            .copied()
            .collect();
        assert_eq!(all.len(), RYU_RUNTIME_FUNCTIONS.len() + M5_RUNTIME_FUNCTIONS.len());
    }

    #[test]
    fn all_signatures_appear_verbatim() {
        for f in M5_SCALAR_FNS {
            assert!(
                STDLIB_M5_C.contains(f.c_signature),
                "missing signature: {}",
                f.c_signature
            );
            assert!(M5_RUNTIME_FUNCTIONS.contains(&f.c_helper), "{}", f.c_helper);
        }
        for m in M5_STRING_METHODS.iter().chain(M5_BYTES_METHODS.iter()) {
            assert!(
                STDLIB_M5_C.contains(m.c_signature),
                "missing signature: {}",
                m.c_signature
            );
            assert!(M5_RUNTIME_FUNCTIONS.contains(&m.c_helper), "{}", m.c_helper);
        }
        assert!(STDLIB_M5_C.contains(M5_BYTES_INDEX_GET_SIGNATURE));
        assert!(STDLIB_M5_C.contains(M5_BYTES_INDEX_SET_SIGNATURE));
        assert!(RYU_D2S_C.contains("static int loom_ryu_d2s(double x, char *out)"));
        assert_eq!(RYU_D2S_MAX_LEN, 32);
        assert!(STDLIB_M5_C.contains("char buf[LOOM_RYU_D2S_MAX];"));
        assert!(RYU_D2S_C.contains(&format!("#define LOOM_RYU_D2S_MAX {RYU_D2S_MAX_LEN}")));
    }

    #[test]
    fn c_return_matches_declared_return_type() {
        let check = |sig: &str, c_return: &str, helper: &str| {
            assert!(
                sig.starts_with(&format!("static {c_return} {helper}(")),
                "signature/return mismatch: {sig}"
            );
        };
        for f in M5_SCALAR_FNS {
            let expected = match f.ret {
                M5Ret::Plain(ty) => ty.c_type(),
                M5Ret::Result(_) => "bool",
            };
            assert_eq!(f.c_return, expected, "{}", f.loom_name);
            check(f.c_signature, f.c_return, f.c_helper);
            if f.ret.is_result() {
                let out_ty = f.ret.ok_ty().c_type();
                let sig = match out_ty {
                    "void" => f.c_signature.to_string(),
                    t => format!("{t} *out"),
                };
                if out_ty != "void" {
                    assert!(sig.contains(&format!("{out_ty} *out")), "{}", f.c_helper);
                }
                assert!(f.c_signature.ends_with("const char **err_out)"), "{}", f.c_helper);
            }
        }
        for m in M5_STRING_METHODS.iter().chain(M5_BYTES_METHODS.iter()) {
            let expected = match m.ret {
                M5Ret::Plain(ty) => ty.c_type(),
                M5Ret::Result(_) => "bool",
            };
            assert_eq!(m.c_return, expected, "{}", m.name);
            check(m.c_signature, m.c_return, m.c_helper);
        }
    }

    #[test]
    fn tables_complete_and_unique() {
        assert_eq!(M5_SCALAR_FNS.len(), 12);
        assert_eq!(M5_STRING_METHODS.len(), 7);
        assert_eq!(M5_BYTES_METHODS.len(), 4);

        let mut names = BTreeSet::new();
        for f in M5_SCALAR_FNS {
            assert!(names.insert(f.loom_name), "dup {}", f.loom_name);
            assert!(names.insert(f.c_helper), "dup {}", f.c_helper);
        }
        for m in M5_STRING_METHODS.iter().chain(M5_BYTES_METHODS.iter()) {
            assert!(names.insert(m.c_helper), "dup {}", m.c_helper);
        }
        let mut seen = BTreeSet::new();
        for m in M5_STRING_METHODS.iter().chain(M5_BYTES_METHODS.iter()) {
            assert!(seen.insert(m.c_helper), "dup method helper {}", m.c_helper);
            assert!(M5_RUNTIME_FUNCTIONS.contains(&m.c_helper));
        }
        for f in M5_SCALAR_FNS {
            assert!(seen.insert(f.c_helper), "dup fn helper {}", f.c_helper);
            assert!(M5_RUNTIME_FUNCTIONS.contains(&f.c_helper));
        }
        for h in [
            "loom_f64_is_inf",
            "loom_bytes_drop",
            M5_BYTES_INDEX_GET,
            M5_BYTES_INDEX_SET,
        ] {
            assert!(M5_RUNTIME_FUNCTIONS.contains(&h), "missing {h}");
        }
        let rt: BTreeSet<&str> = M5_RUNTIME_FUNCTIONS.iter().copied().collect();
        assert_eq!(rt.len(), M5_RUNTIME_FUNCTIONS.len());

        for m in M5_STRING_METHODS {
            assert_eq!(m.receiver, "String");
            assert_eq!(m.recv_ty, M5Ty::String);
        }
        for m in M5_BYTES_METHODS {
            assert_eq!(m.receiver, "Bytes");
            assert_eq!(m.recv_ty, M5Ty::Bytes);
        }
    }

    #[test]
    fn traps_match_design_registry() {
        let expected = [
            "loom: float out of range",
            "loom: byte out of range",
            "loom: index out of bounds",
            "loom: string index out of bounds",
            "loom: invalid utf-8 boundary",
            "loom: empty separator",
        ];
        let actual: Vec<&str> = M5_SCALAR_TRAPS.iter().map(|t| t.message).collect();
        assert_eq!(actual, expected);
        for t in M5_SCALAR_TRAPS {
            assert_eq!(t.exit_code, 102);
            assert!(
                STDLIB_M5_C.contains(&format!("\"{}\"", t.message)),
                "C runtime never raises {}",
                t.message
            );
            for h in t.c_helpers {
                assert!(STDLIB_M5_C.contains(h), "missing trap helper {h}");
            }
        }
        assert!(STDLIB_M5_C.contains("exit(102)"));
    }

    #[test]
    fn error_literals_match_runtime() {
        for e in [
            M5_ERR_FLOAT_OUT_OF_RANGE,
            M5_ERR_INVALID_FLOAT,
            M5_ERR_INTEGER_OUT_OF_RANGE,
            M5_ERR_INVALID_INTEGER,
            M5_ERR_INVALID_UTF8,
            M5_ERR_FILE_READ_FAILED,
            M5_ERR_FILE_WRITE_FAILED,
        ] {
            assert!(STDLIB_M5_C.contains(&format!("\"{e}\"")), "missing error literal {e}");
        }
    }

    #[test]
    fn bytes_type_layout_matches_codegen_trace_convention() {
        let m5_src_fn_s = STDLIB_M5_C.replace("\r\n", "\n");
        let m5_src_fn = m5_src_fn_s.as_str();
        
        assert!(m5_src_fn.contains("uint8_t *data;\n    int64_t len;\n    int64_t cap;\n    uint64_t id;"));
        assert!(m5_src_fn.contains("b.id = loom_trace_alloc(0);"));
        assert!(m5_src_fn.contains("loom_trace_alloc(len)"));
        assert!(m5_src_fn.contains("loom_trace_drop(b->id, b->len)"));
        assert!(m5_src_fn.contains("loom_string_new("));
        assert!(m5_src_fn.contains("loom_ryu_d2s(x, buf)"));
    }
}
