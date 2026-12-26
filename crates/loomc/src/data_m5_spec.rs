//! M5.2 data stdlib metadata for the compiler wiring step (`m5-b-wire`).
//!
//! Pure Rust (no dependencies on other loomc modules). Single source of truth
//! shared by `checker.rs`, `codegen.rs`, and `stdlib.rs` when wiring
//! `JsonValue`, `json_*`, `fs_*`, and `time_*`:
//!
//! - [`M5_JSON_FNS`], [`M5_FS_FNS`], [`M5_TIME_FNS`]: free/associated builtins
//!   and their exact C11 helper signatures.
//! - [`M5_DATA_TRAPS`]: exact trap lines and exit code from
//!   `docs/M5_DESKTOP_DESIGN.md` section 7 and
//!   `.cursor/skills/verify-loom-desktop/references/m5-error-codes.md`.
//! - [`JSON_RT_C`] / [`FS_TIME_RT_C`]: the C11 runtime sources emitted into
//!   every generated translation unit that uses an M5.2 data feature.
//!
//! ## C calling conventions (all helpers are `static`)
//!
//! - Loom `int` -> `int64_t`, `bool` -> `bool`, `f64` -> `double`,
//!   `String` -> `loom_string`, `Vec[String]` -> `loom_vec_string`,
//!   `JsonValue` -> `LoomJsonValue`, `Vec[JsonValue]` -> `LoomVec_JsonValue`.
//! - Borrowed owned values are `const T *`. A `Plain(T)` result is the C
//!   return value.
//! - `Result(T, String)` helpers return `bool`: on `true` they write `T`
//!   through a trailing `out` pointer (omitted for `()`), on `false` they
//!   write a static error literal through `err_out` (`const char **`), which
//!   the caller wraps with `loom_string_new`.
//! - `Option(T)` helpers return `bool`: on `true` they write an **owned clone**
//!   of `T` through the trailing `out` pointer, on `false` `out` is zeroed
//!   and nothing is allocated. The caller wraps the pair into `Option[T]`.
//!
//! ## Codegen wiring notes (`m5-b-wire`)
//!
//! 1. Prelude symbols required before [`JSON_RT_C`] / [`FS_TIME_RT_C`]:
//!    `loom_string`, `loom_vec_string` (both with `uint64_t id`),
//!    `loom_string_new`, `loom_trace_alloc`, `loom_trace_drop`, and (for
//!    [`JSON_RT_C`]) `LOOM_RYU_D2S_MAX` + `loom_ryu_d2s` from
//!    [`crate`]`ryu_d2s.c.inc` / `m5_stdlib_spec`-equivalent `RYU_D2S_C`.
//!    On non-Windows targets the generated translation unit MUST emit
//!    `#define _POSIX_C_SOURCE 200809L` **before any system header**.
//! 2. Emit order inside the translation unit:
//!    prelude (types/helpers) -> `ryu_d2s.c.inc` -> `stdlib_m5.c.inc` ->
//!    [`JSON_RT_C`] -> [`FS_TIME_RT_C`] -> generated Vec/struct definitions
//!    -> user functions -> `main` with `(void)name;` refs.
//! 3. [`JSON_RT_C`] declares all `JsonValue`-family types itself in strict
//!    C11 order (`LoomJsonValue`, `LoomJsonEntry`, `LoomVec_JsonValue`,
//!    `LoomVec_JsonEntry`, plus aliases `loom_s_JsonValue`,
//!    `loom_s_JsonEntry`, `loom_vec_JsonValue`, `loom_vec_JsonEntry`).
//!    Codegen MUST skip its own enum/struct/Vec typedefs and Vec helper
//!    emission for those four types; instead map:
//!    - `Vec[JsonValue]` -> `LoomVec_JsonValue`, helpers
//!      `loom_vec_JsonValue_{new,push,at,at_mut,set,drop,move}`;
//!    - `Vec[JsonEntry]` -> `LoomVec_JsonEntry`, helpers
//!      `loom_vec_JsonEntry_{new,push,at,at_mut,set,drop,move}`;
//!    - `JsonValue` enum payloads use codegen's normal enum layout:
//!      `f_tag` (1..=7 per [`JSON_VALUE_TAGS`]) and `f_data.vN.p0`
//!      (`v2.p0: bool`, `v3.p0: int64_t`, `v4.p0: double`,
//!      `v5.p0: loom_string`, `v6.p0: LoomVec_JsonValue`,
//!      `v7.p0: LoomVec_JsonEntry`); Null has no payload;
//!    - `JsonEntry` struct fields are **`key`** and **`value`** (not
//!      `f_key`/`f_value`), so struct literals/field access must map
//!      `key`/`value` accordingly;
//!    - enum drop/clone call [`JSON_VALUE_DROP_FN`] / [`JSON_VALUE_CLONE_FN`]
//!      (and [`JSON_ENTRY_DROP_FN`] / [`JSON_ENTRY_CLONE_FN`] for entries).
//! 4. Silence unused-function warnings with `(void)name;` in `main` for every
//!    name in [`JSON_RUNTIME_FUNCTIONS`] (when Json is used) and
//!    [`FS_TIME_RUNTIME_FUNCTIONS`] (when fs/time is used; it lists only
//!    functions defined on both Windows and POSIX). The platform-only helpers
//!    in [`FS_TIME_WIN32_FUNCTIONS`] / [`FS_TIME_POSIX_FUNCTIONS`] are
//!    referenced transitively by the portable functions, so never reference
//!    them unconditionally.

/// Strict RFC 8259 `JsonValue` C11 runtime (`json_rt.c.inc`).
pub const JSON_RT_C: &str = include_str!("json_rt.c.inc");

/// Portable Windows/POSIX `fs_*` and `time_*` C11 runtime (`fs_time_rt.c.inc`).
pub const FS_TIME_RT_C: &str = include_str!("fs_time_rt.c.inc");

/// Maximum nesting depth (open arrays + open objects) accepted by `json_parse`.
pub const JSON_DEPTH_LIMIT: usize = 64;

/// Exit code for every defined Loom runtime trap.
pub const M5_TRAP_EXIT_CODE: i32 = 102;

pub const JSON_ERR_DEPTH: &str = "json depth limit exceeded";
pub const JSON_ERR_INTEGER_OUT_OF_RANGE: &str = "json integer out of range";
pub const JSON_ERR_FLOAT_OUT_OF_RANGE: &str = "json float out of range";
pub const JSON_ERR_SYNTAX: &str = "invalid json";
pub const JSON_ERR_UTF8: &str = "invalid utf-8";

pub const FS_ERR_MKDIR_FAILED: &str = "mkdir failed";
pub const FS_ERR_REMOVE_FAILED: &str = "remove failed";
pub const FS_ERR_LIST_DIR_FAILED: &str = "list_dir failed";
pub const FS_ERR_UNSAFE_PATH: &str = "refusing to remove unsafe path";

pub const TRAP_NEGATIVE_SLEEP: &str = "loom: negative sleep";

/// Canonical C type names for the `JsonValue` family.
pub const JSON_VALUE_C_TYPE: &str = "LoomJsonValue";
pub const JSON_ENTRY_C_TYPE: &str = "LoomJsonEntry";
pub const JSON_VEC_VALUE_C_TYPE: &str = "LoomVec_JsonValue";
pub const JSON_VEC_ENTRY_C_TYPE: &str = "LoomVec_JsonEntry";

/// `JsonValue` variant names with their C `f_tag` values (1-based, matching
/// codegen.rs enum emission). Variant payloads are at `f_data.v<tag>.p0`.
pub const JSON_VALUE_TAGS: &[(&str, i64)] = &[
    ("Null", 1),
    ("Bool", 2),
    ("Int", 3),
    ("Float", 4),
    ("Str", 5),
    ("Arr", 6),
    ("Obj", 7),
];

pub const JSON_TAG_NULL: i64 = 1;
pub const JSON_TAG_BOOL: i64 = 2;
pub const JSON_TAG_INT: i64 = 3;
pub const JSON_TAG_FLOAT: i64 = 4;
pub const JSON_TAG_STR: i64 = 5;
pub const JSON_TAG_ARR: i64 = 6;
pub const JSON_TAG_OBJ: i64 = 7;

pub const JSON_VALUE_DROP_FN: &str = "loom_json_value_drop";
pub const JSON_VALUE_CLONE_FN: &str = "loom_json_value_clone";
pub const JSON_ENTRY_DROP_FN: &str = "loom_json_entry_drop";
pub const JSON_ENTRY_CLONE_FN: &str = "loom_json_entry_clone";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataTy {
    Int,
    Bool,
    F64,
    String,
    Unit,
    VecString,
    JsonValue,
    VecJsonValue,
}

impl DataTy {
    pub const fn loom_name(self) -> &'static str {
        match self {
            DataTy::Int => "int",
            DataTy::Bool => "bool",
            DataTy::F64 => "f64",
            DataTy::String => "String",
            DataTy::Unit => "()",
            DataTy::VecString => "Vec[String]",
            DataTy::JsonValue => "JsonValue",
            DataTy::VecJsonValue => "Vec[JsonValue]",
        }
    }

    pub const fn c_type(self) -> &'static str {
        match self {
            DataTy::Int => "int64_t",
            DataTy::Bool => "bool",
            DataTy::F64 => "double",
            DataTy::String => "loom_string",
            DataTy::Unit => "void",
            DataTy::VecString => "loom_vec_string",
            DataTy::JsonValue => "LoomJsonValue",
            DataTy::VecJsonValue => "LoomVec_JsonValue",
        }
    }

    /// Owned (non-`Copy`) types: borrowed as `const T *`, cloned on return.
    pub const fn is_owned(self) -> bool {
        matches!(
            self,
            DataTy::String | DataTy::VecString | DataTy::JsonValue | DataTy::VecJsonValue
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataRet {
    Plain(DataTy),
    /// `Result[ok, String]`: C `bool` + `out` (unless `()`) + `err_out`.
    Result(DataTy),
    /// `Option[ok]`: C `bool` + owned clone through `out`.
    Option(DataTy),
}

impl DataRet {
    pub const fn ok_ty(self) -> DataTy {
        match self {
            DataRet::Plain(t) | DataRet::Result(t) | DataRet::Option(t) => t,
        }
    }

    pub const fn is_result(self) -> bool {
        matches!(self, DataRet::Result(_))
    }

    pub const fn is_option(self) -> bool {
        matches!(self, DataRet::Option(_))
    }

    pub const fn loom_sig(self) -> &'static str {
        match self {
            DataRet::Plain(t) => match t {
                DataTy::VecString => "Vec[String]",
                DataTy::JsonValue => "JsonValue",
                DataTy::VecJsonValue => "Vec[JsonValue]",
                other => other.loom_name(),
            },
            DataRet::Result(t) => match t {
                DataTy::Unit => "Result[(), String]",
                DataTy::VecString => "Result[Vec[String], String]",
                DataTy::JsonValue => "Result[JsonValue, String]",
                DataTy::VecJsonValue => "Result[Vec[JsonValue], String]",
                DataTy::String => "Result[String, String]",
                DataTy::Int => "Result[int, String]",
                DataTy::Bool => "Result[bool, String]",
                DataTy::F64 => "Result[f64, String]",
            },
            DataRet::Option(t) => match t {
                DataTy::VecString => "Option[Vec[String]]",
                DataTy::JsonValue => "Option[JsonValue]",
                DataTy::VecJsonValue => "Option[Vec[JsonValue]]",
                DataTy::String => "Option[String]",
                DataTy::Int => "Option[int]",
                DataTy::Bool => "Option[bool]",
                DataTy::F64 => "Option[f64]",
                DataTy::Unit => "Option[()]",
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataParam {
    pub name: &'static str,
    pub ty: DataTy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataFnSpec {
    pub loom_name: &'static str,
    pub c_helper: &'static str,
    pub params: &'static [DataParam],
    pub ret: DataRet,
    /// Exact C return type of `c_helper`.
    pub c_return: &'static str,
    /// Exact C function head as it appears in the runtime `.c.inc`.
    pub c_signature: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M5DataTrapSpec {
    /// Exact stderr line printed before exiting.
    pub message: &'static str,
    pub exit_code: i32,
    /// C runtime helpers that can raise this trap.
    pub c_helpers: &'static [&'static str],
    pub trigger: &'static str,
}

const P_TEXT: &[DataParam] = &[DataParam { name: "text", ty: DataTy::String }];
const P_V: &[DataParam] = &[DataParam { name: "v", ty: DataTy::JsonValue }];
const P_V_KEY: &[DataParam] = &[
    DataParam { name: "v", ty: DataTy::JsonValue },
    DataParam { name: "key", ty: DataTy::String },
];
const P_V_INDEX: &[DataParam] = &[
    DataParam { name: "v", ty: DataTy::JsonValue },
    DataParam { name: "index", ty: DataTy::Int },
];
const P_PATH: &[DataParam] = &[DataParam { name: "path", ty: DataTy::String }];
const P_MS: &[DataParam] = &[DataParam { name: "ms", ty: DataTy::Int }];
const P_NONE: &[DataParam] = &[];

pub const M5_JSON_FNS: &[DataFnSpec] = &[
    DataFnSpec {
        loom_name: "json_parse",
        c_helper: "loom_json_parse",
        params: P_TEXT,
        ret: DataRet::Result(DataTy::JsonValue),
        c_return: "bool",
        c_signature: "static bool loom_json_parse(const loom_string *text, LoomJsonValue *out, const char **err_out)",
    },
    DataFnSpec {
        loom_name: "json_stringify",
        c_helper: "loom_json_stringify",
        params: P_V,
        ret: DataRet::Plain(DataTy::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_json_stringify(const LoomJsonValue *v)",
    },
    DataFnSpec {
        loom_name: "json_get",
        c_helper: "loom_json_get",
        params: P_V_KEY,
        ret: DataRet::Option(DataTy::JsonValue),
        c_return: "bool",
        c_signature: "static bool loom_json_get(const LoomJsonValue *v, const loom_string *key, LoomJsonValue *out)",
    },
    DataFnSpec {
        loom_name: "json_at",
        c_helper: "loom_json_at",
        params: P_V_INDEX,
        ret: DataRet::Option(DataTy::JsonValue),
        c_return: "bool",
        c_signature: "static bool loom_json_at(const LoomJsonValue *v, int64_t index, LoomJsonValue *out)",
    },
    DataFnSpec {
        loom_name: "json_as_int",
        c_helper: "loom_json_as_int",
        params: P_V,
        ret: DataRet::Option(DataTy::Int),
        c_return: "bool",
        c_signature: "static bool loom_json_as_int(const LoomJsonValue *v, int64_t *out)",
    },
    DataFnSpec {
        loom_name: "json_as_f64",
        c_helper: "loom_json_as_f64",
        params: P_V,
        ret: DataRet::Option(DataTy::F64),
        c_return: "bool",
        c_signature: "static bool loom_json_as_f64(const LoomJsonValue *v, double *out)",
    },
    DataFnSpec {
        loom_name: "json_as_bool",
        c_helper: "loom_json_as_bool",
        params: P_V,
        ret: DataRet::Option(DataTy::Bool),
        c_return: "bool",
        c_signature: "static bool loom_json_as_bool(const LoomJsonValue *v, bool *out)",
    },
    DataFnSpec {
        loom_name: "json_as_string",
        c_helper: "loom_json_as_string",
        params: P_V,
        ret: DataRet::Option(DataTy::String),
        c_return: "bool",
        c_signature: "static bool loom_json_as_string(const LoomJsonValue *v, loom_string *out)",
    },
    DataFnSpec {
        loom_name: "json_as_array",
        c_helper: "loom_json_as_array",
        params: P_V,
        ret: DataRet::Option(DataTy::VecJsonValue),
        c_return: "bool",
        c_signature: "static bool loom_json_as_array(const LoomJsonValue *v, LoomVec_JsonValue *out)",
    },
    DataFnSpec {
        loom_name: "json_type_name",
        c_helper: "loom_json_type_name",
        params: P_V,
        ret: DataRet::Plain(DataTy::String),
        c_return: "loom_string",
        c_signature: "static loom_string loom_json_type_name(const LoomJsonValue *v)",
    },
];

pub const M5_FS_FNS: &[DataFnSpec] = &[
    DataFnSpec {
        loom_name: "fs_exists",
        c_helper: "loom_fs_exists",
        params: P_PATH,
        ret: DataRet::Plain(DataTy::Bool),
        c_return: "bool",
        c_signature: "static bool loom_fs_exists(const loom_string *path)",
    },
    DataFnSpec {
        loom_name: "fs_is_dir",
        c_helper: "loom_fs_is_dir",
        params: P_PATH,
        ret: DataRet::Plain(DataTy::Bool),
        c_return: "bool",
        c_signature: "static bool loom_fs_is_dir(const loom_string *path)",
    },
    DataFnSpec {
        loom_name: "fs_mkdir_all",
        c_helper: "loom_fs_mkdir_all",
        params: P_PATH,
        ret: DataRet::Result(DataTy::Unit),
        c_return: "bool",
        c_signature: "static bool loom_fs_mkdir_all(const loom_string *path, const char **err_out)",
    },
    DataFnSpec {
        loom_name: "fs_remove_file",
        c_helper: "loom_fs_remove_file",
        params: P_PATH,
        ret: DataRet::Result(DataTy::Unit),
        c_return: "bool",
        c_signature: "static bool loom_fs_remove_file(const loom_string *path, const char **err_out)",
    },
    DataFnSpec {
        loom_name: "fs_remove_dir_all",
        c_helper: "loom_fs_remove_dir_all",
        params: P_PATH,
        ret: DataRet::Result(DataTy::Unit),
        c_return: "bool",
        c_signature: "static bool loom_fs_remove_dir_all(const loom_string *path, const char **err_out)",
    },
    DataFnSpec {
        loom_name: "fs_list_dir",
        c_helper: "loom_fs_list_dir",
        params: P_PATH,
        ret: DataRet::Result(DataTy::VecString),
        c_return: "bool",
        c_signature: "static bool loom_fs_list_dir(const loom_string *path, loom_vec_string *out, const char **err_out)",
    },
];

pub const M5_TIME_FNS: &[DataFnSpec] = &[
    DataFnSpec {
        loom_name: "time_unix_ms",
        c_helper: "loom_time_unix_ms",
        params: P_NONE,
        ret: DataRet::Plain(DataTy::Int),
        c_return: "int64_t",
        c_signature: "static int64_t loom_time_unix_ms(void)",
    },
    DataFnSpec {
        loom_name: "time_monotonic_ms",
        c_helper: "loom_time_monotonic_ms",
        params: P_NONE,
        ret: DataRet::Plain(DataTy::Int),
        c_return: "int64_t",
        c_signature: "static int64_t loom_time_monotonic_ms(void)",
    },
    DataFnSpec {
        loom_name: "time_sleep_ms",
        c_helper: "loom_time_sleep_ms",
        params: P_MS,
        ret: DataRet::Plain(DataTy::Unit),
        c_return: "void",
        c_signature: "static void loom_time_sleep_ms(int64_t ms)",
    },
];

/// Runtime traps introduced by M5.2 data helpers
/// (docs/M5_DESKTOP_DESIGN.md section 7).
pub const M5_DATA_TRAPS: &[M5DataTrapSpec] = &[M5DataTrapSpec {
    message: TRAP_NEGATIVE_SLEEP,
    exit_code: M5_TRAP_EXIT_CODE,
    c_helpers: &["loom_time_sleep_ms", "loom_fs_time_trap"],
    trigger: "time_sleep_ms with a negative argument",
}];

/// Every `static` function defined in `json_rt.c.inc` (for `push_ref`).
pub const JSON_RUNTIME_FUNCTIONS: &[&str] = &[
    "loom_json_trap",
    "loom_json_buf_reserve",
    "loom_json_buf_putc",
    "loom_json_buf_write",
    "loom_json_buf_free",
    "loom_json_string_free",
    "loom_json_string_eq",
    "loom_vec_JsonValue_new",
    "loom_vec_JsonValue_push",
    "loom_vec_JsonValue_at",
    "loom_vec_JsonValue_at_mut",
    "loom_vec_JsonValue_set",
    "loom_vec_JsonValue_drop",
    "loom_vec_JsonValue_move",
    "loom_vec_JsonEntry_new",
    "loom_vec_JsonEntry_push",
    "loom_vec_JsonEntry_at",
    "loom_vec_JsonEntry_at_mut",
    "loom_vec_JsonEntry_set",
    "loom_vec_JsonEntry_drop",
    "loom_vec_JsonEntry_move",
    "loom_json_value_drop",
    "loom_json_entry_drop",
    "loom_json_value_clone",
    "loom_json_entry_clone",
    "loom_json_fail",
    "loom_json_skip_ws",
    "loom_json_f64_is_finite",
    "loom_json_utf8_len",
    "loom_json_hex_val",
    "loom_json_read_hex4",
    "loom_json_encode_utf8",
    "loom_json_parse_string",
    "loom_json_parse_number",
    "loom_json_parse_array_body",
    "loom_json_parse_object_body",
    "loom_json_parse_value",
    "loom_json_parse",
    "loom_json_write_string",
    "loom_json_write_int",
    "loom_json_entry_key_less",
    "loom_json_sort_indices",
    "loom_json_write_value",
    "loom_json_stringify",
    "loom_json_get",
    "loom_json_at",
    "loom_json_as_int",
    "loom_json_as_f64",
    "loom_json_as_bool",
    "loom_json_as_string",
    "loom_json_as_array",
    "loom_json_type_name",
];

/// `static` functions in `fs_time_rt.c.inc` defined on both Windows and POSIX
/// (safe to reference unconditionally with `(void)name;`).
pub const FS_TIME_RUNTIME_FUNCTIONS: &[&str] = &[
    "loom_fs_time_trap",
    "loom_fs_path_valid",
    "loom_fs_string_free",
    "loom_fs_vec_string_free",
    "loom_fs_str_cmp",
    "loom_fs_vec_string_push_raw",
    "loom_fs_exists",
    "loom_fs_is_dir",
    "loom_fs_mkdir_all",
    "loom_fs_remove_file",
    "loom_fs_remove_dir_all",
    "loom_fs_list_dir",
    "loom_time_unix_ms",
    "loom_time_monotonic_ms",
    "loom_time_sleep_ms",
];

/// `static` helpers in `fs_time_rt.c.inc` compiled only under `_WIN32`.
pub const FS_TIME_WIN32_FUNCTIONS: &[&str] = &[
    "loom_fs_win_is_sep",
    "loom_fs_to_wide",
    "loom_fs_win_refuse",
    "loom_fs_win_ensure_dir",
    "loom_fs_win_remove_tree",
];

/// `static` helpers in `fs_time_rt.c.inc` compiled only on POSIX.
pub const FS_TIME_POSIX_FUNCTIONS: &[&str] = &[
    "loom_fs_dup_cstr",
    "loom_fs_posix_refuse",
    "loom_fs_utf8_valid",
    "loom_fs_posix_remove_tree",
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

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn sources_present_and_strict_c11() {
        assert!(JSON_RT_C.len() > 10000);
        assert!(FS_TIME_RT_C.len() > 8000);
        for forbidden in [
            "__int128",
            "snprintf",
            "sprintf",
            "setlocale",
            "localeconv",
            "__attribute__",
            "__builtin",
            "typeof",
        ] {
            assert!(
                !JSON_RT_C.contains(forbidden),
                "json_rt.c.inc must not contain {forbidden}"
            );
            assert!(
                !FS_TIME_RT_C.contains(forbidden),
                "fs_time_rt.c.inc must not contain {forbidden}"
            );
        }
        assert!(JSON_RT_C.contains("#include <stdbool.h>"));
        assert!(JSON_RT_C.contains("#include <string.h>"));
        assert!(JSON_RT_C.contains("strtod("));
        assert!(FS_TIME_RT_C.contains("#include <windows.h>"));
        assert!(FS_TIME_RT_C.contains("#define _POSIX_C_SOURCE 200809L"));
        assert!(FS_TIME_RT_C.contains("#include <windows.h>"));
        assert!(FS_TIME_RT_C.contains("#include <dirent.h>"));
    }

    #[test]
    fn runtime_function_lists_cover_every_static_fn() {
        assert_eq!(
            static_fns(JSON_RT_C),
            set(JSON_RUNTIME_FUNCTIONS),
            "JSON_RUNTIME_FUNCTIONS out of sync with json_rt.c.inc"
        );
        let portable = set(FS_TIME_RUNTIME_FUNCTIONS);
        let win = set(FS_TIME_WIN32_FUNCTIONS);
        let posix = set(FS_TIME_POSIX_FUNCTIONS);
        assert!(portable.is_disjoint(&win));
        assert!(portable.is_disjoint(&posix));
        assert!(win.is_disjoint(&posix));
        let union: BTreeSet<String> = portable
            .union(&win)
            .cloned()
            .chain(posix.iter().cloned())
            .collect();
        assert_eq!(
            static_fns(FS_TIME_RT_C),
            union,
            "FS_TIME_* function lists out of sync with fs_time_rt.c.inc"
        );
        for list in [
            JSON_RUNTIME_FUNCTIONS,
            FS_TIME_RUNTIME_FUNCTIONS,
            FS_TIME_WIN32_FUNCTIONS,
            FS_TIME_POSIX_FUNCTIONS,
        ] {
            let s = set(list);
            assert_eq!(s.len(), list.len(), "duplicate entry in runtime list");
        }
        // Windows-only helpers sit inside #ifdef _WIN32, POSIX ones in #else.
        let fs_src = FS_TIME_RT_C.replace("\r\n", "\n");
        let win_start = fs_src
            .find("#ifdef _WIN32\n\nstatic bool loom_fs_win_is_sep")
            .expect("win32 helper block not found");
        let else_pos = fs_src[win_start..].find("\n#else\n").unwrap() + win_start;
        let endif_pos = fs_src[else_pos..].find("\n#endif\n").unwrap() + else_pos;
        for name in FS_TIME_WIN32_FUNCTIONS {
            assert!(
                fs_src[win_start..else_pos].contains(&format!("{name}(")),
                "win helper {name} not inside _WIN32 block"
            );
        }
        for name in FS_TIME_POSIX_FUNCTIONS {
            assert!(
                fs_src[else_pos..endif_pos].contains(&format!("{name}(")),
                "posix helper {name} not inside POSIX block"
            );
        }
    }

    #[test]
    fn all_signatures_appear_verbatim() {
        for f in M5_JSON_FNS {
            assert!(
                JSON_RT_C.contains(f.c_signature),
                "missing signature in json_rt.c.inc: {}",
                f.c_signature
            );
            assert!(JSON_RUNTIME_FUNCTIONS.contains(&f.c_helper), "{}", f.c_helper);
        }
        for f in M5_FS_FNS.iter().chain(M5_TIME_FNS.iter()) {
            assert!(
                FS_TIME_RT_C.contains(f.c_signature),
                "missing signature in fs_time_rt.c.inc: {}",
                f.c_signature
            );
            assert!(
                FS_TIME_RUNTIME_FUNCTIONS.contains(&f.c_helper),
                "{}",
                f.c_helper
            );
        }
    }

    #[test]
    fn c_return_matches_declared_return_type() {
        for f in M5_JSON_FNS.iter().chain(M5_FS_FNS.iter()).chain(M5_TIME_FNS.iter()) {
            let expected = match f.ret {
                DataRet::Plain(ty) => ty.c_type(),
                DataRet::Result(_) | DataRet::Option(_) => "bool",
            };
            assert_eq!(f.c_return, expected, "{}", f.loom_name);
            assert!(
                f.c_signature
                    .starts_with(&format!("static {} {}(", f.c_return, f.c_helper)),
                "signature/return mismatch: {}",
                f.c_signature
            );
            match f.ret {
                DataRet::Plain(_) => {}
                DataRet::Result(ok) => {
                    if ok != DataTy::Unit {
                        assert!(
                            f.c_signature
                                .contains(&format!("{} *out", ok.c_type())),
                            "{}",
                            f.c_helper
                        );
                    }
                    assert!(
                        f.c_signature.ends_with("const char **err_out)"),
                        "{}",
                        f.c_helper
                    );
                }
                DataRet::Option(ok) => {
                    assert!(
                        f.c_signature.contains(&format!("{} *out", ok.c_type())),
                        "{}",
                        f.c_helper
                    );
                    assert!(f.c_signature.ends_with("*out)"), "{}", f.c_helper);
                }
            }
        }
    }

    #[test]
    fn tables_complete_and_unique() {
        assert_eq!(M5_JSON_FNS.len(), 10);
        assert_eq!(M5_FS_FNS.len(), 6);
        assert_eq!(M5_TIME_FNS.len(), 3);

        let mut names = BTreeSet::new();
        for f in M5_JSON_FNS.iter().chain(M5_FS_FNS.iter()).chain(M5_TIME_FNS.iter()) {
            assert!(names.insert(f.loom_name), "dup loom {}", f.loom_name);
            assert!(names.insert(f.c_helper), "dup helper {}", f.c_helper);
        }

        // Exact Loom-facing names from docs/M5_DESKTOP_DESIGN.md section 3.
        let json_names: Vec<&str> = M5_JSON_FNS.iter().map(|f| f.loom_name).collect();
        assert_eq!(
            json_names,
            vec![
                "json_parse",
                "json_stringify",
                "json_get",
                "json_at",
                "json_as_int",
                "json_as_f64",
                "json_as_bool",
                "json_as_string",
                "json_as_array",
                "json_type_name",
            ]
        );
        let fs_names: Vec<&str> = M5_FS_FNS.iter().map(|f| f.loom_name).collect();
        assert_eq!(
            fs_names,
            vec![
                "fs_exists",
                "fs_is_dir",
                "fs_mkdir_all",
                "fs_remove_file",
                "fs_remove_dir_all",
                "fs_list_dir",
            ]
        );
        let time_names: Vec<&str> = M5_TIME_FNS.iter().map(|f| f.loom_name).collect();
        assert_eq!(
            time_names,
            vec!["time_unix_ms", "time_monotonic_ms", "time_sleep_ms"]
        );

        // json_as_f64 accepts both Float and Int in the C helper.
        assert!(JSON_RT_C.contains("v->f_tag == LOOM_JSON_TAG_FLOAT"));
        assert!(JSON_RT_C.contains("v->f_tag == LOOM_JSON_TAG_INT"));
        for h in [JSON_VALUE_DROP_FN, JSON_VALUE_CLONE_FN, JSON_ENTRY_DROP_FN, JSON_ENTRY_CLONE_FN] {
            assert!(JSON_RUNTIME_FUNCTIONS.contains(&h), "missing {h}");
        }
    }

    #[test]
    fn traps_match_design_registry() {
        assert_eq!(M5_DATA_TRAPS.len(), 1);
        for t in M5_DATA_TRAPS {
            assert_eq!(t.message, "loom: negative sleep");
            assert_eq!(t.exit_code, 102);
            assert!(FS_TIME_RT_C.contains(&format!("\"{}\"", t.message)));
            for h in t.c_helpers {
                assert!(FS_TIME_RT_C.contains(h), "missing trap helper {h}");
            }
        }
        assert!(FS_TIME_RT_C.contains("exit(102)"));
    }

    #[test]
    fn error_literals_match_runtime() {
        for e in [
            JSON_ERR_DEPTH,
            JSON_ERR_INTEGER_OUT_OF_RANGE,
            JSON_ERR_FLOAT_OUT_OF_RANGE,
            JSON_ERR_SYNTAX,
            JSON_ERR_UTF8,
        ] {
            assert!(
                JSON_RT_C.contains(&format!("\"{e}\"")),
                "missing json error literal {e}"
            );
        }
        for e in [
            FS_ERR_MKDIR_FAILED,
            FS_ERR_REMOVE_FAILED,
            FS_ERR_LIST_DIR_FAILED,
            FS_ERR_UNSAFE_PATH,
        ] {
            assert!(
                FS_TIME_RT_C.contains(&format!("\"{e}\"")),
                "missing fs error literal {e}"
            );
        }
        assert_eq!(JSON_DEPTH_LIMIT, 64);
        assert!(JSON_RT_C.contains("#define LOOM_JSON_DEPTH_LIMIT 64"));
        assert!(JSON_RT_C.contains("ps->depth >= LOOM_JSON_DEPTH_LIMIT"));
        assert!(JSON_RT_C.contains("loom_ryu_d2s(x, buf)"));
        assert!(JSON_RT_C.contains("char buf[LOOM_RYU_D2S_MAX];"));
    }

    #[test]
    fn json_type_layout_matches_codegen_contract() {
        let json_rt_s = JSON_RT_C.replace("\r\n", "\n");
        let json_rt = json_rt_s.as_str();
        
        let fwd_v = json_rt
            .find("typedef struct LoomJsonValue LoomJsonValue;")
            .unwrap();
        let fwd_e = json_rt
            .find("typedef struct LoomJsonEntry LoomJsonEntry;")
            .unwrap();
        let vec_v = json_rt.find("} LoomVec_JsonValue;").unwrap();
        let vec_e = json_rt.find("} LoomVec_JsonEntry;").unwrap();
        let def_v = json_rt
            .find("\nstruct LoomJsonValue {\n    int64_t f_tag;")
            .unwrap();
        let def_e = json_rt
            .find("\nstruct LoomJsonEntry {\n    loom_string key;")
            .unwrap();
        assert!(fwd_v < vec_v && fwd_e < vec_v);
        assert!(vec_v < def_v && vec_e < def_v);
        assert!(def_v < def_e, "LoomJsonValue must be complete before LoomJsonEntry");
        assert!(json_rt.contains("LoomJsonValue *data;\n    int64_t len;\n    int64_t cap;\n    uint64_t id;\n} LoomVec_JsonValue;"));
        assert!(json_rt.contains("LoomJsonEntry *data;\n    int64_t len;\n    int64_t cap;\n    uint64_t id;\n} LoomVec_JsonEntry;"));
        assert!(json_rt.contains("struct LoomJsonEntry {\n    loom_string key;\n    LoomJsonValue value;\n};"));
        assert!(json_rt.contains("int64_t f_tag;"));
        assert!(json_rt.contains("struct { bool p0; } v2;"));
        assert!(json_rt.contains("struct { int64_t p0; } v3;"));
        assert!(json_rt.contains("struct { double p0; } v4;"));
        assert!(json_rt.contains("struct { loom_string p0; } v5;"));
        assert!(json_rt.contains("struct { LoomVec_JsonValue p0; } v6;"));
        assert!(json_rt.contains("struct { LoomVec_JsonEntry p0; } v7;"));
        assert_eq!(
            JSON_VALUE_TAGS,
            &[
                ("Null", 1),
                ("Bool", 2),
                ("Int", 3),
                ("Float", 4),
                ("Str", 5),
                ("Arr", 6),
                ("Obj", 7),
            ]
        );
        for alias in [
            "typedef LoomJsonValue loom_s_JsonValue;",
            "typedef LoomJsonEntry loom_s_JsonEntry;",
            "typedef LoomVec_JsonValue loom_vec_JsonValue;",
            "typedef LoomVec_JsonEntry loom_vec_JsonEntry;",
        ] {
            assert!(json_rt.contains(alias), "missing alias {alias}");
        }
        for helper in [
            "loom_vec_JsonValue_new",
            "loom_vec_JsonValue_push",
            "loom_vec_JsonValue_at",
            "loom_vec_JsonValue_at_mut",
            "loom_vec_JsonValue_set",
            "loom_vec_JsonValue_drop",
            "loom_vec_JsonValue_move",
            "loom_vec_JsonEntry_new",
            "loom_vec_JsonEntry_push",
            "loom_vec_JsonEntry_at",
            "loom_vec_JsonEntry_at_mut",
            "loom_vec_JsonEntry_set",
            "loom_vec_JsonEntry_drop",
            "loom_vec_JsonEntry_move",
        ] {
            assert!(JSON_RUNTIME_FUNCTIONS.contains(&helper), "missing {helper}");
        }
    }

    #[test]
    fn trace_balance_hooks_present() {
        assert!(JSON_RT_C.contains("loom_trace_alloc("));
        assert!(JSON_RT_C.contains("loom_trace_drop("));
        assert!(JSON_RT_C.contains("loom_string_new("));
        assert!(FS_TIME_RT_C.contains("loom_trace_alloc("));
        assert!(FS_TIME_RT_C.contains("loom_trace_drop("));
        assert!(FS_TIME_RT_C.contains("loom_string_new("));
        assert!(FS_TIME_RT_C.contains("qsort("));
        assert!(FS_TIME_RT_C.contains("loom_fs_vec_string_push_raw"));
    }
}
