#!/usr/bin/env python3
"""Executable verification harness for Loom M5 desktop support.

Uses Python 3 standard library only. Runs on Windows, Linux, and macOS.
Reads the git checkout, the compiled loomc binary, real host probes
(WebView2 Runtime, vendored SDK, Win32 SDK via vcvars64.bat, WSL GCC,
Edge/Playwright), and validates desktop proof bundles strictly.

While loomc reports a milestone below m5, every M5 case is recorded as
UNMET_PRECONDITION. The doctor and the twelve-probe negative self-check still
run against the real host and the real validator.
"""

from __future__ import annotations

import argparse
import copy
import datetime as dt
import errno
import hashlib
import importlib.util
import json
import os
import platform
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path
from typing import Any, Callable

SCRIPT_DIR = Path(__file__).resolve().parent
SKILL_DIR = SCRIPT_DIR.parent
REPO_ROOT = SKILL_DIR.parents[2]
FEATURES_DIR = SKILL_DIR / "features"
REFERENCES_DIR = SKILL_DIR / "references"
ARTIFACTS_ROOT = REPO_ROOT / "artifacts" / "verify-loom-desktop"
DESIGN_DOC = REPO_ROOT / "docs" / "M5_DESKTOP_DESIGN.md"

MILESTONE_ORDER = {"m0": 0, "m1": 1, "m2": 2, "m3": 3, "m4": 4, "m5": 5}
REQUIRED_MILESTONE = "m5"
VALID_MANIFEST_MILESTONES = ("m5", "all")
VALID_CASE_MILESTONES = ("m5",)
VALID_MODES = ("compiler", "headless-rpc", "native-webview2", "security", "meta")
VALID_STATUSES = ("PASS", "FAIL", "SKIPPED_ENV", "UNMET_PRECONDITION")
DEFAULT_TIMEOUT_SEC = 60
REQUIRED_FEATURE_H2 = [
    "Sub-features",
    "How to get to it (user POV)",
    "Driving it with loom_desktop_verify",
    "Gotchas",
]
EXPECTED_FEATURES = [
    "modules-and-imports",
    "f64-string-json-fs",
    "ffi-linker-and-subsystem",
    "webview2-shell-and-rpc",
    "desktop-e2e-app",
]
SAFE_RUN_ID_RE = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?$")
WINDOWS_RESERVED_NAMES = frozenset(
    {"con", "prn", "aux", "nul", *(f"com{i}" for i in range(1, 10)), *(f"lpt{i}" for i in range(1, 10))}
)
VALID_RUN_KINDS = ("suite", "feature", "self-check")
ERROR_CODE_RE = re.compile(r"^E0\d{3}$")
SHA256_HEX_RE = re.compile(r"^[0-9a-f]{64}$")
DROP_SUMMARY_RE = re.compile(
    r"^\[loom-trace\] summary allocs=(\d+) drops=(\d+) live=(-?\d+)$", re.MULTILINE
)
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
MIN_SCREENSHOT_DIM = 32
MAX_SCREENSHOT_DIM = 8192
MAX_SCREENSHOT_PIXELS = 4096 * 2160
MAX_PNG_DECOMPRESSED_BYTES = 64 * 1024 * 1024
MAX_PNG_FILE_BYTES = 32 * 1024 * 1024
PNG_STREAM_CHUNK_BYTES = 65536
EXPECTED_SELF_CHECK_IDS = frozenset(
    {
        "meta-catch-schema-incomplete",
        "meta-catch-artifact-path-escape",
        "meta-catch-pass-exit-contradiction",
        "meta-catch-native-ui-evidence",
        "meta-catch-lingering-pid",
        "meta-catch-pass-with-unready-doctor",
        "meta-catch-unhashable-enum-no-traceback",
        "meta-catch-drop-balance",
        "meta-catch-pass-crash-and-token-leak",
        "meta-catch-catalog-and-run-id",
        "meta-catch-cleanup-fail-closed-pid",
        "meta-catch-cleanup-evidence-loss",
    }
)
WEBVIEW2_CLIENT_GUID = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
WEBVIEW2_REG_PATHS = [
    (
        "HKLM_WOW6432Node",
        r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients" + "\\" + WEBVIEW2_CLIENT_GUID,
    ),
    ("HKLM", r"SOFTWARE\Microsoft\EdgeUpdate\Clients" + "\\" + WEBVIEW2_CLIENT_GUID),
    ("HKCU", r"SOFTWARE\Microsoft\EdgeUpdate\Clients" + "\\" + WEBVIEW2_CLIENT_GUID),
]


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def _make_valid_png(width: int = 32, height: int = 32) -> bytes:
    raw_rows = b"".join(b"\x00" + (b"\x20\x40\x60" * width) for _ in range(height))
    return (
        PNG_SIGNATURE
        + _png_chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + _png_chunk(b"IDAT", zlib.compress(raw_rows))
        + _png_chunk(b"IEND", b"")
    )


VALID_PNG_BYTES = _make_valid_png(32, 32)

MANIFEST_ALLOWED_KEYS = frozenset(
    {
        "schema_version",
        "run_id",
        "run_kind",
        "target_feature",
        "timestamp_utc",
        "git_commit",
        "loomc_version",
        "milestone",
        "status",
        "doctor_artifact",
        "summary",
        "cases",
    }
)
SUMMARY_ALLOWED_KEYS = frozenset({"passed", "failed", "skipped_env", "unmet_precondition"})
CASE_ALLOWED_KEYS = frozenset(
    {
        "id",
        "feature",
        "entry_point",
        "mode",
        "milestone",
        "status",
        "command",
        "exit_code",
        "expected_exit_code",
        "expected_error_code",
        "observed_error_codes",
        "reason",
        "evidence_dir",
        "artifacts",
        "requires_drop_balance",
        "drop_balance",
        "process_cleanup",
        "ui_artifacts",
    }
)
DROP_BALANCE_ALLOWED_KEYS = frozenset({"allocs", "drops", "live"})
PROCESS_CLEANUP_ALLOWED_KEYS = frozenset({"spawned_pids", "lingering_pids_after_teardown", "teardown"})
UI_ARTIFACTS_ALLOWED_KEYS = frozenset({"dom_snapshot", "screenshot_png"})
TOKEN_LEAK_RE = re.compile(
    r"(?:LOOM_RPC_TOKEN\s*[=:]|X-Loom-Token(?:\s*%3a|\s*[:=])|--rpc-token\b|--token\b|"
    r"[?&]token=[0-9a-f]{16,}|\bbearer\s+[0-9a-f]{16,}|"
    r'(?:"token"|\btoken)\s*[=:]\s*[\'"]?[0-9a-f]{16,}|'
    r"window\.__LOOM_TOKEN\s*=\s*['\"][0-9a-f]{16,}['\"])",
    re.IGNORECASE,
)

FEATURE_CASES: list[dict[str, Any]] = [
    # modules-and-imports
    {
        "id": "m5_mod_import_basic",
        "feature": "modules-and-imports",
        "entry_point": "loomc check/run on project and relative imports with pub dot access",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.1 import/pub/mod.sym module loader",
        "planned_cmd": ["loomc", "run", "--format", "json", "<scratch>/m5_mod_import_basic/root.lm"],
    },
    {
        "id": "m5_mod_cycle_e0601",
        "feature": "modules-and-imports",
        "entry_point": "loomc check on mutually importing modules",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0601",
        "gate_note": "M5.1 import cycle detection E0601",
        "planned_cmd": ["loomc", "check", "--format", "json", "<scratch>/m5_mod_cycle_e0601/root.lm"],
    },
    {
        "id": "m5_mod_private_e0602",
        "feature": "modules-and-imports",
        "entry_point": "loomc check on cross-module private item access",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0602",
        "gate_note": "M5.1 pub visibility enforcement E0602",
        "planned_cmd": ["loomc", "check", "--format", "json", "<scratch>/m5_mod_private_e0602/root.lm"],
    },
    {
        "id": "m5_mod_missing_e0603",
        "feature": "modules-and-imports",
        "entry_point": "loomc check on missing and malformed imports",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0603",
        "gate_note": "M5.1 import resolution E0603",
        "planned_cmd": ["loomc", "check", "--format", "json", "<scratch>/m5_mod_missing_e0603/root.lm"],
    },
    {
        "id": "m5_mod_emit_c_deterministic",
        "feature": "modules-and-imports",
        "entry_point": "loomc emit-c twice from distinct directories for module mangling",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.1 deterministic loom_mod_<hash12>_ mangling",
        "planned_cmd": ["loomc", "emit-c", "<scratch>/m5_mod_emit_c_deterministic/a/root.lm"],
    },
    {
        "id": "m5_mod_cli_integration",
        "feature": "modules-and-imports",
        "entry_point": "loomc fmt/test/build/run over a module directory",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.1 fmt/test/build/run module directory integration",
        "planned_cmd": ["loomc", "test", "--format", "json", "<scratch>/m5_mod_cli_integration/project"],
    },
    # f64-string-json-fs
    {
        "id": "m5_f64_parse_format",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run f64 parse_f64/f64_to_string/f64_is_nan/f64_is_finite",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 f64 scalar, parse_f64, deterministic f64_to_string",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_f64_parse_format/main.lm"],
    },
    {
        "id": "m5_f64_trap_nan_to_int",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run f64_to_int on NaN",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 102,
        "expected_error_code": None,
        "gate_note": "M5.2 f64_to_int NaN trap exit 102",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_f64_trap_nan_to_int/main.lm"],
    },
    {
        "id": "m5_f64_trap_inf_and_range",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run f64_to_int on infinity and out-of-range values",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 102,
        "expected_error_code": None,
        "gate_note": "M5.2 f64_to_int infinity/range trap exit 102",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_f64_trap_inf_and_range/main.lm"],
    },
    {
        "id": "m5_bytes_roundtrip",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run Bytes file_write_bytes/file_read_bytes and bytes_to_string",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 Bytes buffer, file byte I/O, UTF-8 validation",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_bytes_roundtrip/main.lm"],
    },
    {
        "id": "m5_bytes_trap_bounds",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run Bytes out-of-bounds index and byte 256",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 102,
        "expected_error_code": None,
        "gate_note": "M5.2 Bytes bounds and byte range traps exit 102",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_bytes_trap_bounds/main.lm"],
    },
    {
        "id": "m5_string_extensions",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run String trim/contains/starts_with/ends_with/replace/split/slice",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 String extension methods",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_string_extensions/main.lm"],
    },
    {
        "id": "m5_string_trap_slice",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run String.slice out of bounds and UTF-8 boundary",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 102,
        "expected_error_code": None,
        "gate_note": "M5.2 String.slice range and UTF-8 boundary traps exit 102",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_string_trap_slice/main.lm"],
    },
    {
        "id": "m5_json_roundtrip_sorted",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run json_parse/json_stringify sorted-key output",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 JsonValue parser and deterministic sorted-key stringify",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_json_roundtrip_sorted/main.lm"],
    },
    {
        "id": "m5_json_depth_limit",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run json_parse at depth 64 and 65",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 json_parse depth limit 64 returns Err without stack overflow",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_json_depth_limit/main.lm"],
    },
    {
        "id": "m5_json_drop_balance",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run Json success/error paths with LOOM_TRACE_DROPS=1",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 JsonValue drop balance live=0",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_json_drop_balance/main.lm"],
    },
    {
        "id": "m5_fs_time",
        "feature": "f64-string-json-fs",
        "entry_point": "loomc run fs_* helpers and time_unix_ms/time_monotonic_ms/time_sleep_ms",
        "mode": "compiler",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.2 fs and time stdlib",
        "planned_cmd": ["loomc", "run", "<scratch>/m5_fs_time/main.lm"],
    },
    # ffi-linker-and-subsystem
    {
        "id": "m5_ffi_f64_rawptr",
        "feature": "ffi-linker-and-subsystem",
        "entry_point": "loomc build --link-c with extern C f64 and RawPtr",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.3 extern C f64 and RawPtr",
        "planned_cmd": ["loomc", "build", "--link-c", "<scratch>/m5_ffi_f64_rawptr/helper.c", "<scratch>/m5_ffi_f64_rawptr/main.lm", "-o", "<scratch>/m5_ffi_f64_rawptr/out.exe"],
    },
    {
        "id": "m5_link_lib_and_dirs",
        "feature": "ffi-linker-and-subsystem",
        "entry_point": "loomc build --include-dir --lib-dir --link-lib against a scratch static library",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.3 --link-lib, --lib-dir, --include-dir",
        "planned_cmd": ["loomc", "build", "--include-dir", "<inc>", "--lib-dir", "<libdir>", "--link-lib", "loom_m5_helper", "<scratch>/m5_link_lib_and_dirs/main.lm", "-o", "<scratch>/m5_link_lib_and_dirs/out.exe"],
    },
    {
        "id": "m5_link_reject_metachar_e0604",
        "feature": "ffi-linker-and-subsystem",
        "entry_point": "loomc build --link-lib/--lib-dir with shell metacharacters",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0604",
        "gate_note": "M5.3 linker flag metacharacter rejection E0604",
        "planned_cmd": ["loomc", "build", "--format", "json", "--link-lib", "kernel32&calc", "<scratch>/m5_link_reject_metachar_e0604/main.lm", "-o", "<scratch>/m5_link_reject_metachar_e0604/out.exe"],
    },
    {
        "id": "m5_subsystem_console_and_windows",
        "feature": "ffi-linker-and-subsystem",
        "entry_point": "loomc build --subsystem console and --subsystem windows",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.3 --subsystem console|windows PE subsystem selection",
        "requires_env": "windows",
        "planned_cmd": ["loomc", "build", "--subsystem", "windows", "<scratch>/m5_subsystem_console_and_windows/main.lm", "-o", "<scratch>/m5_subsystem_console_and_windows/gui.exe"],
    },
    {
        "id": "m5_subsystem_reject_nonwindows_e0604",
        "feature": "ffi-linker-and-subsystem",
        "entry_point": "loomc build --subsystem windows on a non-Windows host",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0604",
        "gate_note": "M5.3 --subsystem windows rejection on non-Windows hosts E0604",
        "requires_env": "non-windows",
        "planned_cmd": ["loomc", "build", "--format", "json", "--subsystem", "windows", "<scratch>/m5_subsystem_reject_nonwindows_e0604/main.lm", "-o", "<scratch>/m5_subsystem_reject_nonwindows_e0604/out"],
    },
    # webview2-shell-and-rpc
    {
        "id": "m5_headless_rpc_parity",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "run desktop app --headless-rpc and exchange JSON-RPC frames over 127.0.0.1",
        "mode": "headless-rpc",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 headless loopback RPC transport and dual envelope parity",
        "planned_cmd": ["<scratch>/m5_headless_rpc_parity/app", "--headless-rpc", "--data-dir", "<scratch>/m5_headless_rpc_parity/data"],
    },
    {
        "id": "m5_webview2_native_dom_png",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "run native WebView2 app with isolated profile and loopback CDP capture",
        "mode": "native-webview2",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 native WebView2 Win32 shell, DOM snapshot, PNG screenshot",
        "requires_env": "native-webview2",
        "planned_cmd": ["<scratch>/m5_webview2_native_dom_png/app", "--devtools-port", "<loopback-port>"],
    },
    {
        "id": "m5_webview2_profile_and_job_teardown",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "isolated LOOM_WEBVIEW_USER_DATA_DIR and Job Object teardown by tracked PID",
        "mode": "native-webview2",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 per-run WebView2 profile isolation and zero-orphan PID teardown",
        "requires_env": "native-webview2",
        "planned_cmd": ["<scratch>/m5_webview2_profile_and_job_teardown/app"],
    },
    {
        "id": "m5_security_origin_allowlist",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "block external origin navigation and popups",
        "mode": "security",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5 security navigation allowlist and popup cancellation",
        "planned_cmd": ["<scratch>/m5_security_origin_allowlist/security_probe"],
    },
    {
        "id": "m5_security_path_traversal",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "reject .., percent-encoded traversal, backslash, and symlink escape",
        "mode": "security",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5 security asset path canonicalization",
        "planned_cmd": ["<scratch>/m5_security_path_traversal/security_probe"],
    },
    {
        "id": "m5_security_token_and_cdp",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "require per-launch token and keep CDP disabled by default",
        "mode": "security",
        "requires_drop_balance": False,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5 security session token, devtools_port default-off and loopback-only bind",
        "planned_cmd": ["<scratch>/m5_security_token_and_cdp/security_probe"],
    },
    {
        "id": "m5_build_reject_missing_runtime_e0605",
        "feature": "webview2-shell-and-rpc",
        "entry_point": "loomc build calling desktop_start without --runtime",
        "mode": "compiler",
        "requires_drop_balance": False,
        "expected_exit_code": 1,
        "expected_error_code": "E0605",
        "gate_note": "M5.4 desktop builtin misuse E0605",
        "planned_cmd": ["loomc", "build", "--format", "json", "<scratch>/m5_build_reject_missing_runtime_e0605/main.lm", "-o", "<scratch>/m5_build_reject_missing_runtime_e0605/out.exe"],
    },
    # desktop-e2e-app
    {
        "id": "m5_notes_crud_persist",
        "feature": "desktop-e2e-app",
        "entry_point": "desktop_notes notes.create/update/delete/list with notes.json persistence and restart",
        "mode": "headless-rpc",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 examples/desktop_notes CRUD and sorted-key persistence",
        "planned_cmd": ["<scratch>/m5_notes_crud_persist/desktop_notes", "--headless-rpc", "--data-dir", "<scratch>/m5_notes_crud_persist/data"],
    },
    {
        "id": "m5_notes_search",
        "feature": "desktop-e2e-app",
        "entry_point": "desktop_notes notes.search case-insensitive filtering sorted by id",
        "mode": "headless-rpc",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 examples/desktop_notes search module",
        "planned_cmd": ["<scratch>/m5_notes_search/desktop_notes", "--headless-rpc", "--data-dir", "<scratch>/m5_notes_search/data"],
    },
    {
        "id": "m5_notes_export_worker",
        "feature": "desktop-e2e-app",
        "entry_point": "desktop_notes export.start background scope/spawn worker and export.status polling",
        "mode": "headless-rpc",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 examples/desktop_notes scoped export worker",
        "planned_cmd": ["<scratch>/m5_notes_export_worker/desktop_notes", "--headless-rpc", "--data-dir", "<scratch>/m5_notes_export_worker/data"],
    },
    {
        "id": "m5_notes_native_dom_png",
        "feature": "desktop-e2e-app",
        "entry_point": "desktop_notes native window DOM and PNG capture through loopback CDP",
        "mode": "native-webview2",
        "requires_drop_balance": True,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "gate_note": "M5.4 examples/desktop_notes native WebView2 UI evidence",
        "requires_env": "native-webview2",
        "planned_cmd": ["<scratch>/m5_notes_native_dom_png/desktop_notes", "--devtools-port", "<loopback-port>", "--data-dir", "<scratch>/m5_notes_native_dom_png/data"],
    },
]

FEATURE_BY_NAME = {feat: [c for c in FEATURE_CASES if c["feature"] == feat] for feat in EXPECTED_FEATURES}
CASE_BY_ID = {c["id"]: c for c in FEATURE_CASES}


def utc_now() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def default_run_id() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ") + f"-{os.getpid()}"


def validate_run_id(run_id: str) -> str:
    if (
        not isinstance(run_id, str)
        or not run_id
        or not SAFE_RUN_ID_RE.match(run_id)
        or ".." in run_id
        or run_id.split(".", 1)[0].lower() in WINDOWS_RESERVED_NAMES
    ):
        raise ValueError(
            f"invalid run-id '{run_id}': must match [A-Za-z0-9][A-Za-z0-9._-]*[A-Za-z0-9], "
            "contain no '..', and not be a Windows reserved device name"
        )
    return run_id


def scratch_root_default() -> Path:
    root = os.environ.get("LOOM_DESKTOP_VERIFY_SCRATCH_ROOT", "").strip()
    return Path(root) if root else Path(tempfile.gettempdir())


def scratch_dir_for(run_id: str, scratch_root: Path | None = None) -> Path:
    base = scratch_root if scratch_root is not None else scratch_root_default()
    return base / f"loom-desktop-verify-{run_id}"


def exe_suffix() -> str:
    return ".exe" if os.name == "nt" else ""


def run_subprocess(
    cmd: list[str],
    cwd: Path | None = None,
    timeout: int = DEFAULT_TIMEOUT_SEC,
    extra_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd or REPO_ROOT,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        return {"exit_code": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr, "timed_out": False}
    except subprocess.TimeoutExpired as exc:
        out = exc.stdout.decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        err = exc.stderr.decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        return {
            "exit_code": -1,
            "stdout": out,
            "stderr": err + f"\n[verify-loom-desktop] process timed out after {timeout}s",
            "timed_out": True,
        }
    except OSError as exc:
        return {
            "exit_code": -1,
            "stdout": "",
            "stderr": f"[verify-loom-desktop] failed to spawn process: {exc}",
            "timed_out": False,
        }


def resolve_loomc(override: str | None) -> Path:
    if override:
        return Path(override).resolve()
    env_bin = os.environ.get("LOOM_BIN", "").strip()
    if env_bin:
        return Path(env_bin).resolve()
    return REPO_ROOT / "target" / "debug" / f"loomc{exe_suffix()}"


def _compiler_source_inputs() -> list[tuple[str, Path]]:
    crate_dir = REPO_ROOT / "crates" / "loomc"
    inputs: list[tuple[str, Path]] = []
    for rel, path in [
        ("crates/loomc/Cargo.toml", crate_dir / "Cargo.toml"),
        ("crates/loomc/build.rs", crate_dir / "build.rs"),
    ]:
        if path.is_file():
            inputs.append((rel, path))
    src_dir = crate_dir / "src"
    if src_dir.is_dir():
        for p in sorted(src_dir.rglob("*")):
            if not p.is_file():
                continue
            name_low = p.name.lower()
            if name_low.endswith((".rs", ".c", ".h", ".inc")):
                rel_posix = p.relative_to(REPO_ROOT).as_posix()
                inputs.append((rel_posix, p))
    inputs.sort(key=lambda item: item[0])
    return inputs


def compute_checkout_source_fingerprint() -> str:
    h = hashlib.sha256()
    for rel, path in _compiler_source_inputs():
        raw = path.read_bytes().replace(b"\r\n", b"\n")
        h.update(b"FILE ")
        h.update(rel.encode("utf-8"))
        h.update(b"\n")
        h.update(raw)
        h.update(b"\n")
    return h.hexdigest()


def git_info() -> dict[str, Any]:
    commit = "UNCOMMITTED"
    dirty = True
    try:
        r = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=10,
        )
        if r.returncode == 0 and r.stdout.strip():
            commit = r.stdout.strip()
        s = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=10,
        )
        if s.returncode == 0:
            dirty = bool(s.stdout.strip())
    except OSError:
        pass
    return {"commit": commit, "dirty": dirty}


def check_mtime_stale(loomc_path: Path) -> bool:
    if not loomc_path.is_file():
        return True
    bin_mtime = loomc_path.stat().st_mtime
    watch_paths = [p for _, p in _compiler_source_inputs()]
    runtime_dir = REPO_ROOT / "runtime"
    if runtime_dir.is_dir():
        for p in runtime_dir.rglob("*"):
            if p.is_file() and p.name.lower().endswith((".c", ".h", ".inc")):
                watch_paths.append(p)
    for src in watch_paths:
        if src.stat().st_mtime > bin_mtime:
            return True
    return False


def check_skill_structure() -> dict[str, Any]:
    errors: list[str] = []
    skill_md = SKILL_DIR / "SKILL.md"
    skill_links: list[str] = []
    if not skill_md.is_file():
        errors.append("missing SKILL.md")
    else:
        text = skill_md.read_text(encoding="utf-8")
        if not text.startswith("---\n") or "name: verify-loom-desktop" not in text or "description:" not in text:
            errors.append("SKILL.md missing required YAML frontmatter (name: verify-loom-desktop, description)")
        skill_links = re.findall(r"\]\(\./features/([^)]+\.md)\)", text)
        for s_link in skill_links:
            if not (FEATURES_DIR / s_link).is_file():
                errors.append(f"SKILL.md broken feature link: ./features/{s_link}")
        for feat in EXPECTED_FEATURES:
            if f"{feat}.md" not in skill_links:
                errors.append(f"SKILL.md does not link ./features/{feat}.md")

    readme = FEATURES_DIR / "README.md"
    readme_links: list[str] = []
    if not readme.is_file():
        errors.append("missing features/README.md")
    else:
        rtext = readme.read_text(encoding="utf-8")
        readme_links = re.findall(r"\]\(\./([^/)]+\.md)\)", rtext)
        if not readme_links:
            errors.append("features/README.md lists no feature links")
        for feat in EXPECTED_FEATURES:
            if f"{feat}.md" not in readme_links:
                errors.append(f"features/README.md does not list ./{feat}.md")
        for fname in readme_links:
            fpath = FEATURES_DIR / fname
            if not fpath.is_file():
                errors.append(f"broken feature link: features/{fname}")
                continue
            ftext = fpath.read_text(encoding="utf-8")
            if not ftext.startswith("# "):
                errors.append(f"features/{fname} missing H1 title")
            h2s = re.findall(r"^##\s+(.+?)\s*$", ftext, flags=re.MULTILINE)
            if h2s != REQUIRED_FEATURE_H2:
                errors.append(f"features/{fname} H2 headings {h2s} do not match contract {REQUIRED_FEATURE_H2}")

    err_codes = REFERENCES_DIR / "m5-error-codes.md"
    if not err_codes.is_file():
        errors.append("missing references/m5-error-codes.md")
    else:
        etext = err_codes.read_text(encoding="utf-8")
        for code in ("E0601", "E0602", "E0603", "E0604", "E0605"):
            if code not in etext:
                errors.append(f"references/m5-error-codes.md missing {code}")

    schema_path = REFERENCES_DIR / "desktop-evidence-schema.json"
    if not schema_path.is_file():
        errors.append("missing references/desktop-evidence-schema.json")
    else:
        try:
            schema = json.loads(schema_path.read_text(encoding="utf-8"))
            if not isinstance(schema, dict):
                errors.append("references/desktop-evidence-schema.json must be a JSON object")
            elif schema.get("properties", {}).get("schema_version", {}).get("const") != "verify-loom-desktop/v1":
                errors.append("references/desktop-evidence-schema.json schema_version const must be verify-loom-desktop/v1")
        except (json.JSONDecodeError, AttributeError, TypeError) as exc:
            errors.append(f"invalid references/desktop-evidence-schema.json: {exc}")

    if not DESIGN_DOC.is_file() or DESIGN_DOC.stat().st_size == 0:
        errors.append("missing or empty docs/M5_DESKTOP_DESIGN.md")

    return {
        "ok": len(errors) == 0,
        "errors": errors,
        "features": readme_links,
        "skill_feature_links": skill_links,
    }


def _probe_webview2_runtime() -> dict[str, Any]:
    result: dict[str, Any] = {
        "applicable": os.name == "nt",
        "installed": False,
        "version": "",
        "name": "",
        "registry_entries": [],
        "binaries": [],
        "note": "",
    }
    if os.name != "nt":
        result["note"] = "not applicable on this platform"
        return result
    entries: list[dict[str, str]] = []
    version = ""
    name = ""
    try:
        import winreg  # type: ignore

        hives = {
            "HKLM_WOW6432Node": winreg.HKEY_LOCAL_MACHINE,
            "HKLM": winreg.HKEY_LOCAL_MACHINE,
            "HKCU": winreg.HKEY_CURRENT_USER,
        }
        for label, subkey in WEBVIEW2_REG_PATHS:
            try:
                with winreg.OpenKey(hives[label], subkey) as key:
                    pv = str(winreg.QueryValueEx(key, "pv")[0])
                    nm = str(winreg.QueryValueEx(key, "name")[0])
                    entries.append({"hive": label, "subkey": subkey, "pv": pv, "name": nm})
                    if not version and pv:
                        version = pv
                        name = nm
            except OSError:
                continue
    except ImportError:
        pass
    binaries: list[str] = []
    for base in (
        r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application",
        r"C:\Program Files\Microsoft\EdgeWebView\Application",
    ):
        if os.path.isdir(base):
            try:
                for entry in sorted(os.listdir(base)):
                    exe = os.path.join(base, entry, "msedgewebview2.exe")
                    if os.path.isfile(exe):
                        binaries.append(exe)
            except OSError:
                pass
        for found in sorted(Path(base).glob("*/msedgewebview2.exe")):
            sp = str(found)
            if sp not in binaries:
                binaries.append(sp)
    if not version and binaries:
        parent = Path(binaries[-1]).parent.name
        if re.match(r"^\d+\.", parent):
            version = parent
    result["registry_entries"] = entries
    result["binaries"] = binaries
    result["version"] = version
    result["name"] = name
    result["installed"] = bool(entries and version) or bool(binaries)
    if not entries and not binaries:
        result["note"] = "WebView2 Runtime registry keys and binaries not found"
    return result


def _scan_webview2_files(roots: list[str], max_depth: int = 6) -> tuple[list[str], list[str], int]:
    header_hits: list[str] = []
    loader_hits: list[str] = []
    scanned = 0
    seen_roots: set[str] = set()
    for root in roots:
        if not root:
            continue
        try:
            norm = os.path.abspath(root)
        except OSError:
            continue
        key = os.path.normcase(norm)
        if key in seen_roots or not os.path.isdir(norm):
            continue
        seen_roots.add(key)
        stack: list[tuple[str, int]] = [(norm, 0)]
        while stack:
            current, depth = stack.pop()
            try:
                with os.scandir(current) as it:
                    for entry in it:
                        scanned += 1
                        try:
                            if entry.is_dir(follow_symlinks=False):
                                if depth < max_depth and entry.name.lower() not in (".git", "node_modules"):
                                    stack.append((entry.path, depth + 1))
                            else:
                                lname = entry.name.lower()
                                if lname == "webview2.h" and len(header_hits) < 10:
                                    header_hits.append(entry.path)
                                elif lname == "webview2loader.dll" and len(loader_hits) < 40:
                                    loader_hits.append(entry.path)
                        except OSError:
                            continue
            except OSError:
                continue
    header_hits.sort()
    loader_hits.sort()
    return header_hits, loader_hits, scanned


def _probe_webview2_sdk() -> dict[str, Any]:
    pf = os.environ.get("ProgramFiles", r"C:\Program Files")
    pf86 = os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")
    roots = [
        r"D:\BuildTools2022",
        r"D:\Windows Kits",
        os.path.join(pf86, "Windows Kits"),
        os.path.join(pf, "Microsoft Visual Studio"),
        os.path.join(pf86, "Microsoft Visual Studio"),
        str(Path.home() / ".nuget" / "packages" / "microsoft.web.webview2"),
    ]
    header_hits, loader_hits, entries_scanned = _scan_webview2_files(roots, max_depth=6)
    vendored_dir = REPO_ROOT / "runtime" / "third_party" / "webview2"
    c_abi_header = (REPO_ROOT / "runtime" / "loom_webview2_c_abi.h").is_file()
    vendored_ref = (vendored_dir / "WebView2.idl").is_file() or (vendored_dir / "WebView2.h").is_file()
    vendored_loader = (vendored_dir / "WebView2Loader.dll").is_file()
    vendored_manifest = (vendored_dir / "VENDORED.md").is_file()
    return {
        "searched_roots": roots,
        "entries_scanned": entries_scanned,
        "header_found": bool(header_hits),
        "header_paths": header_hits,
        "loader_found": bool(loader_hits),
        "loader_paths": loader_hits,
        "vendored_dir": str(vendored_dir),
        "c_abi_header": c_abi_header,
        "vendored_abi_ref": vendored_ref,
        "vendored_loader": vendored_loader,
        "vendored_manifest": vendored_manifest,
        "sdk_ready_in_repo": c_abi_header and vendored_loader and vendored_manifest,
        "note": (
            "No WebView2 SDK files found under SDK/NuGet roots; M5.4 compiles against strict-C11 "
            "COM vtables in runtime/loom_webview2_c_abi.h and vendors x64 WebView2Loader.dll plus "
            "ABI reference + VENDORED.md under runtime/third_party/webview2/. Third-party app copies "
            "under Program Files are intentionally ignored."
            if not header_hits
            else "Host-provided WebView2 SDK header found as reference; M5.4 compiles via strict-C11 "
            "runtime/loom_webview2_c_abi.h and prefers the vendored x64 WebView2Loader.dll."
        ),
    }


def _find_vcvars64() -> str:
    env_override = os.environ.get("VCVARS64_PATH", "").strip()
    if env_override and os.path.isfile(env_override):
        return env_override
    candidates = [
        r"D:\BuildTools2022\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat",
    ]
    for cand in candidates:
        if os.path.isfile(cand):
            return cand
    for base in (r"C:\Program Files (x86)\Microsoft Visual Studio", r"C:\Program Files\Microsoft Visual Studio"):
        if os.path.isdir(base):
            for found in sorted(Path(base).glob("**/VC/Auxiliary/Build/vcvars64.bat")):
                return str(found)
    which = shutil.which("vcvars64.bat")
    return which or ""


def _probe_win32_sdk() -> dict[str, Any]:
    result: dict[str, Any] = {
        "applicable": os.name == "nt",
        "vcvars64_path": "",
        "vcvars_ok": False,
        "cl_path": "",
        "cl_version": "",
        "include_dirs": [],
        "lib_dirs": [],
        "headers": {"windows_h": False, "ole2_h": False},
        "libs": {"user32": False, "ole32": False, "shell32": False, "ws2_32": False, "advapi32": False},
        "found": False,
        "error": "",
    }
    if os.name != "nt":
        result["error"] = "not applicable on this platform"
        return result
    vcvars = _find_vcvars64()
    result["vcvars64_path"] = vcvars
    if not vcvars:
        result["error"] = "vcvars64.bat not found"
        return result
    temp_dir = Path(tempfile.mkdtemp(prefix="loom-dsk-vcprobe-"))
    try:
        probe_bat = temp_dir / "probe.cmd"
        probe_bat.write_text(
            "@echo off\r\n"
            f'call "{vcvars}" >nul 2>&1\r\n'
            "if errorlevel 1 exit /b 3\r\n"
            "echo LOOM_VCVARS_OK\r\n"
            "cl 2>&1\r\n"
            "where cl\r\n"
            "echo LOOM_INCLUDE=%INCLUDE%\r\n"
            "echo LOOM_LIB=%LIB%\r\n",
            encoding="utf-8",
        )
        res = run_subprocess(["cmd", "/C", str(probe_bat)], timeout=90)
        out = res.get("stdout", "") + "\n" + res.get("stderr", "")
        result["vcvars_ok"] = "LOOM_VCVARS_OK" in out
        cl_path = ""
        include_line = ""
        lib_line = ""
        for line in out.splitlines():
            s = line.strip()
            if s.lower().endswith("cl.exe") and "\\" in s:
                cl_path = s
            elif s.startswith("LOOM_INCLUDE="):
                include_line = s[len("LOOM_INCLUDE="):]
            elif s.startswith("LOOM_LIB="):
                lib_line = s[len("LOOM_LIB="):]
        result["cl_path"] = cl_path
        m = re.search(
            r"(?:Version\s+|C/C\+\+[^\r\n]*?\s)(\d{2}\.\d+\.\d+(?:\.\d+)?)",
            out,
            flags=re.IGNORECASE,
        )
        if not m:
            for line in out.splitlines():
                if "microsoft" in line.lower() and "c/c++" in line.lower():
                    m2 = re.search(r"\b(\d{2}\.\d+\.\d+(?:\.\d+)?)\b", line)
                    if m2:
                        m = m2
                        break
        if m:
            result["cl_version"] = m.group(1)
        inc_dirs = [d for d in include_line.split(";") if d.strip()]
        lib_dirs = [d for d in lib_line.split(";") if d.strip()]
        result["include_dirs"] = inc_dirs
        result["lib_dirs"] = lib_dirs
        header_names: set[str] = set()
        for d in inc_dirs:
            if os.path.isdir(d):
                try:
                    for entry in os.scandir(d):
                        header_names.add(entry.name.lower())
                except OSError:
                    continue
        result["headers"] = {
            "windows_h": "windows.h" in header_names,
            "ole2_h": "ole2.h" in header_names,
        }
        lib_names: set[str] = set()
        for d in lib_dirs:
            if os.path.isdir(d):
                try:
                    for entry in os.scandir(d):
                        lib_names.add(entry.name.lower())
                except OSError:
                    continue
        result["libs"] = {
            "user32": "user32.lib" in lib_names,
            "ole32": "ole32.lib" in lib_names,
            "shell32": "shell32.lib" in lib_names,
            "ws2_32": "ws2_32.lib" in lib_names,
            "advapi32": "advapi32.lib" in lib_names,
        }
        result["found"] = bool(
            result["vcvars_ok"]
            and result["headers"]["windows_h"]
            and result["headers"]["ole2_h"]
            and all(result["libs"].values())
        )
        if res.get("timed_out"):
            result["error"] = "vcvars64 probe timed out"
        elif not result["vcvars_ok"]:
            result["error"] = "vcvars64.bat invocation failed"
    finally:
        shutil.rmtree(temp_dir, ignore_errors=True)
    return result


def _first_line(text: str) -> str:
    for line in text.splitlines():
        s = line.strip()
        if s:
            return s
    return ""


def _probe_wsl_gcc() -> dict[str, Any]:
    if os.name != "nt":
        return {"applicable": False, "available": False, "version": ""}
    res = run_subprocess(["wsl", "gcc", "--version"], timeout=25)
    version = _first_line(res.get("stdout", ""))
    return {"applicable": True, "available": res["exit_code"] == 0 and bool(version), "version": version}


def _probe_posix_gcc() -> dict[str, Any]:
    for name in ("gcc", "cc", "clang"):
        exe = shutil.which(name)
        if not exe:
            continue
        res = run_subprocess([exe, "--version"], timeout=10)
        version = _first_line(res.get("stdout", "") or res.get("stderr", ""))
        if res["exit_code"] == 0:
            return {"available": True, "path": exe, "version": version}
    return {"available": False, "path": "", "version": ""}


def _probe_browser_tools() -> dict[str, Any]:
    edge_paths = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    edge_path = ""
    for candidate in edge_paths:
        if os.path.isfile(candidate):
            edge_path = candidate
            break
    edge_version = ""
    if edge_path:
        app_dir = Path(edge_path).parent
        ver_dirs: list[tuple[tuple[int, ...], str]] = []
        try:
            for entry in os.scandir(app_dir):
                if entry.is_dir(follow_symlinks=False) and re.match(r"^\d+\.\d+\.\d+\.\d+$", entry.name):
                    ver_dirs.append((tuple(int(p) for p in entry.name.split(".")), entry.name))
        except OSError:
            pass
        if ver_dirs:
            ver_dirs.sort()
            edge_version = ver_dirs[-1][1]
    if not edge_version and os.name == "nt":
        try:
            import winreg  # type: ignore

            edge_guid = "{56EB18F8-B008-4CBD-B6D2-8C97FE7E9062}"
            for hive, subkey in (
                (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{edge_guid}"),
                (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\Microsoft\EdgeUpdate\Clients\{edge_guid}"),
                (winreg.HKEY_CURRENT_USER, rf"SOFTWARE\Microsoft\EdgeUpdate\Clients\{edge_guid}"),
            ):
                try:
                    with winreg.OpenKey(hive, subkey) as key:
                        pv = str(winreg.QueryValueEx(key, "pv")[0]).strip()
                        if pv:
                            edge_version = pv
                            break
                except OSError:
                    continue
        except ImportError:
            pass
    return {
        "edge_path": edge_path,
        "edge_version": edge_version,
        "playwright_module": importlib.util.find_spec("playwright") is not None,
        "playwright_cli": shutil.which("playwright") or "",
        "python_version": platform.python_version(),
        "platform": platform.platform(),
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
    }


def run_doctor_probe(loomc_override: str | None) -> dict[str, Any]:
    loomc_path = resolve_loomc(loomc_override)
    ginfo = git_info()
    structure = check_skill_structure()
    checkout_fp = compute_checkout_source_fingerprint()

    loomc_exists = loomc_path.is_file()
    mtime_stale = check_mtime_stale(loomc_path) if loomc_exists else True
    version_str = ""
    loomc_doc: dict[str, Any] = {
        "ok": False,
        "milestone": "m0",
        "git_rev": "",
        "source_fingerprint": "",
        "c_compiler": {"found": False, "kind": "none", "path": "", "c11_strict": False},
        "sanitizers": {"address": False, "undefined": False, "thread": False, "rtc": False},
    }

    if loomc_exists:
        vr = run_subprocess([str(loomc_path), "--version"])
        if vr["exit_code"] == 0:
            version_str = vr["stdout"].strip()
        dr = run_subprocess([str(loomc_path), "doctor", "--json"])
        if dr["stdout"].strip():
            try:
                parsed = json.loads(dr["stdout"].strip())
                if isinstance(parsed, dict):
                    loomc_doc = parsed
                else:
                    loomc_doc["parse_error"] = dr["stdout"].strip()
            except json.JSONDecodeError:
                loomc_doc["parse_error"] = dr["stdout"].strip()

    binary_fp = str(loomc_doc.get("source_fingerprint", ""))
    fp_match = bool(binary_fp) and binary_fp == checkout_fp
    stale = (not fp_match) or mtime_stale
    active_milestone = str(loomc_doc.get("milestone", "m0"))
    m5_compiler_ready = MILESTONE_ORDER.get(active_milestone, -1) >= MILESTONE_ORDER[REQUIRED_MILESTONE]

    webview2_runtime = _probe_webview2_runtime()
    webview2_sdk = _probe_webview2_sdk()
    win32_sdk = _probe_win32_sdk()
    wsl_gcc = _probe_wsl_gcc()
    posix_gcc = _probe_posix_gcc()
    browser = _probe_browser_tools()

    if os.name == "nt":
        host_support_ok = bool(webview2_runtime["installed"] and win32_sdk["found"])
    else:
        host_support_ok = bool(posix_gcc["available"])

    c_compiler = loomc_doc.get("c_compiler", {}) if isinstance(loomc_doc.get("c_compiler"), dict) else {}
    loomc_healthy = (
        loomc_exists
        and fp_match
        and not stale
        and bool(loomc_doc.get("ok"))
        and bool(c_compiler.get("c11_strict"))
    )
    ok = loomc_healthy and structure["ok"] and host_support_ok

    return {
        "ok": ok,
        "timestamp_utc": utc_now(),
        "repo_root": str(REPO_ROOT),
        "git": ginfo,
        "loomc_path": str(loomc_path),
        "loomc_exists": loomc_exists,
        "mtime_stale": mtime_stale,
        "checkout_source_fingerprint": checkout_fp,
        "binary_source_fingerprint": binary_fp,
        "fingerprint_match": fp_match,
        "stale_binary": stale,
        "loomc_version": version_str or "unavailable",
        "active_milestone": active_milestone,
        "required_milestone": REQUIRED_MILESTONE,
        "m5_compiler_ready": m5_compiler_ready,
        "loomc_healthy": loomc_healthy,
        "host_support_ok": host_support_ok,
        "loomc_doctor": loomc_doc,
        "host_probes": {
            "webview2_runtime": webview2_runtime,
            "webview2_sdk": webview2_sdk,
            "win32_sdk": win32_sdk,
            "wsl_gcc": wsl_gcc,
            "posix_gcc": posix_gcc,
            "browser_and_python": browser,
        },
        "skill_structure": structure,
    }


def native_ui_host_ready(doctor_data: dict[str, Any]) -> bool:
    if os.name != "nt":
        return False
    probes = doctor_data.get("host_probes", {})
    runtime = probes.get("webview2_runtime", {})
    sdk = probes.get("webview2_sdk", {})
    return bool(runtime.get("installed") and sdk.get("sdk_ready_in_repo"))


# ---------------------------------------------------------------------------
# Evidence validation
# ---------------------------------------------------------------------------


def is_non_empty_str(val: Any) -> bool:
    return isinstance(val, str) and len(val) > 0


def is_plain_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def is_str_in(val: Any, allowed: tuple[str, ...]) -> bool:
    return isinstance(val, str) and val in allowed


def is_crash_exit_code(code: Any) -> bool:
    if isinstance(code, bool) or not isinstance(code, int):
        return False
    return code == 101 or code < 0 or code >= 0xC0000000


def resolve_confined_path(base_dir: Path, rel_str: Any, label: str) -> tuple[Path | None, str | None]:
    if not is_non_empty_str(rel_str):
        return None, f"{label} must be a non-empty relative path string"
    if "\x00" in rel_str:
        return None, f"{label} contains a NUL byte"
    if rel_str.startswith(("/", "\\")) or re.match(r"^[A-Za-z]:", rel_str):
        return None, f"{label} ({rel_str!r}) must be relative, not absolute"
    parts = re.split(r"[\\/]+", rel_str)
    if any(p == ".." for p in parts):
        return None, f"{label} ({rel_str!r}) escapes bundle via '..'"
    rel_path = Path(rel_str)
    if rel_path.is_absolute():
        return None, f"{label} ({rel_str!r}) must be relative, not absolute"
    base_resolved = base_dir.resolve()
    try:
        candidate = (base_resolved / rel_path).resolve()
    except OSError as exc:
        return None, f"{label} ({rel_str!r}) cannot be resolved: {exc}"
    try:
        candidate.relative_to(base_resolved)
    except ValueError:
        return None, f"{label} ({rel_str!r}) resolves outside bundle root {base_resolved}"
    return candidate, None


def _rel_inside(child: Path, parent: Path, label: str) -> str | None:
    try:
        child.relative_to(parent)
    except ValueError:
        return f"{label} lies outside its evidence directory"
    return None


_PNG_COLOR_CHANNELS = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}
_PNG_COLOR_DEPTHS = {
    0: (1, 2, 4, 8, 16),
    2: (8, 16),
    3: (1, 2, 4, 8),
    4: (8, 16),
    6: (8, 16),
}
_ADAM7_PASSES = (
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
)


def _expected_png_decompressed_size(
    width: int, height: int, bit_depth: int, color_type: int, interlace: int
) -> int:
    bpp = _PNG_COLOR_CHANNELS[color_type] * bit_depth
    if interlace == 0:
        row_bytes = (width * bpp + 7) // 8
        return height * (1 + row_bytes)
    total = 0
    for x0, y0, dx, dy in _ADAM7_PASSES:
        if width <= x0 or height <= y0:
            continue
        pw = (width - x0 + dx - 1) // dx
        ph = (height - y0 + dy - 1) // dy
        if pw > 0 and ph > 0:
            total += ph * (1 + (pw * bpp + 7) // 8)
    return total


def validate_png_bytes(data: bytes) -> str | None:
    if len(data) > MAX_PNG_FILE_BYTES:
        return f"not a valid PNG (file size {len(data)} exceeds {MAX_PNG_FILE_BYTES} bytes)"
    if len(data) < 33 or not data.startswith(PNG_SIGNATURE):
        return "not a valid PNG (missing 8-byte PNG signature)"
    offset = 8
    saw_ihdr = False
    saw_iend = False
    idat_parts: list[bytes] = []
    width = height = bit_depth = color_type = interlace = 0
    chunk_index = 0
    while offset + 12 <= len(data):
        length = struct.unpack(">I", data[offset : offset + 4])[0]
        ctype = data[offset + 4 : offset + 8]
        chunk_end = offset + 8 + length
        if chunk_end + 4 > len(data):
            return f"truncated PNG chunk {ctype!r}"
        payload = data[offset + 8 : chunk_end]
        stored_crc = struct.unpack(">I", data[chunk_end : chunk_end + 4])[0]
        calc_crc = zlib.crc32(ctype + payload) & 0xFFFFFFFF
        if stored_crc != calc_crc:
            return f"not a valid PNG (CRC mismatch in chunk {ctype!r})"
        if chunk_index == 0:
            if ctype != b"IHDR" or length != 13:
                return "not a valid PNG (first chunk must be 13-byte IHDR)"
            width, height, bit_depth, color_type, comp, flt, interlace = struct.unpack(">IIBBBBB", payload)
            if width < MIN_SCREENSHOT_DIM or height < MIN_SCREENSHOT_DIM or width > MAX_SCREENSHOT_DIM or height > MAX_SCREENSHOT_DIM:
                return (
                    f"not a valid PNG (IHDR dimensions {width}x{height} outside "
                    f"[{MIN_SCREENSHOT_DIM}..{MAX_SCREENSHOT_DIM}])"
                )
            if width * height > MAX_SCREENSHOT_PIXELS:
                return (
                    f"not a valid PNG (IHDR pixel count {width * height} exceeds cap "
                    f"{MAX_SCREENSHOT_PIXELS})"
                )
            if color_type not in _PNG_COLOR_DEPTHS or bit_depth not in _PNG_COLOR_DEPTHS[color_type]:
                return f"not a valid PNG (invalid IHDR color_type={color_type} bit_depth={bit_depth})"
            if comp != 0 or flt != 0 or interlace not in (0, 1):
                return "not a valid PNG (invalid IHDR compression/filter/interlace)"
            saw_ihdr = True
        elif ctype == b"IDAT":
            idat_parts.append(payload)
        elif ctype == b"IEND":
            if length != 0:
                return "not a valid PNG (IEND chunk must have zero length)"
            saw_iend = True
            offset = chunk_end + 4
            break
        offset = chunk_end + 4
        chunk_index += 1
    if not saw_ihdr:
        return "not a valid PNG (missing IHDR chunk)"
    if not idat_parts:
        return "not a valid PNG (missing IDAT image data chunk)"
    if not saw_iend:
        return "not a valid PNG (missing IEND terminator chunk)"
    if offset != len(data):
        return "not a valid PNG (trailing bytes after IEND)"
    expected_bytes = _expected_png_decompressed_size(width, height, bit_depth, color_type, interlace)
    if expected_bytes > MAX_PNG_DECOMPRESSED_BYTES:
        return (
            f"not a valid PNG (declared decompressed size {expected_bytes} exceeds cap "
            f"{MAX_PNG_DECOMPRESSED_BYTES})"
        )
    # Stream-decompress in bounded chunks so a crafted zlib bomb never allocates > PNG_STREAM_CHUNK_BYTES.
    total_out = 0
    try:
        decomp = zlib.decompressobj()
        for part in idat_parts:
            pending = part
            while pending:
                out_chunk = decomp.decompress(pending, PNG_STREAM_CHUNK_BYTES)
                total_out += len(out_chunk)
                if total_out > expected_bytes or total_out > MAX_PNG_DECOMPRESSED_BYTES:
                    return (
                        f"not a valid PNG (IDAT decompressed output exceeds expected "
                        f"{expected_bytes} bytes)"
                    )
                pending = decomp.unconsumed_tail
        while not decomp.eof:
            tail = decomp.flush(PNG_STREAM_CHUNK_BYTES)
            if not tail:
                break
            total_out += len(tail)
            if total_out > expected_bytes or total_out > MAX_PNG_DECOMPRESSED_BYTES:
                return (
                    f"not a valid PNG (IDAT decompressed output exceeds expected "
                    f"{expected_bytes} bytes)"
                )
        if not decomp.eof or decomp.unused_data:
            return "not a valid PNG (IDAT stream incomplete or has trailing compressed bytes)"
    except zlib.error as exc:
        return f"not a valid PNG (IDAT zlib decompression failed: {exc})"
    if total_out != expected_bytes:
        return (
            f"not a valid PNG (decompressed IDAT length {total_out} != expected "
            f"{expected_bytes} for {width}x{height})"
        )
    return None


def _scan_json_strings_for_tokens(obj: Any, path: str, add: Callable[[str], None]) -> None:
    if isinstance(obj, str):
        if TOKEN_LEAK_RE.search(obj):
            add(f"{path} exposes RPC token")
    elif isinstance(obj, list):
        for i, item in enumerate(obj):
            _scan_json_strings_for_tokens(item, f"{path}[{i}]", add)
    elif isinstance(obj, dict):
        for k, v in obj.items():
            if isinstance(k, str) and TOKEN_LEAK_RE.search(k):
                add(f"{path} key exposes RPC token")
            _scan_json_strings_for_tokens(v, f"{path}.{k}", add)


def _extract_codes_from_transcript(stdout_text: str, stderr_text: str) -> set[str]:
    found: set[str] = set()
    stripped = stdout_text.strip()
    if stripped:
        try:
            parsed = json.loads(stripped)
            if isinstance(parsed, dict) and isinstance(parsed.get("diagnostics"), list):
                for d in parsed["diagnostics"]:
                    if isinstance(d, dict) and isinstance(d.get("code"), str):
                        found.add(d["code"])
        except json.JSONDecodeError:
            pass
    for text in (stdout_text, stderr_text):
        for m in re.findall(r"error\[(E0\d{3})\]", text):
            found.add(m)
        for m in re.findall(r'"code"\s*:\s*"(E0\d{3})"', text):
            found.add(m)
    return found


def validate_evidence_dir(run_dir: Path) -> tuple[bool, list[str]]:
    errors: list[str] = []

    def add(msg: str) -> None:
        errors.append(msg)

    run_dir_resolved = run_dir.resolve()
    manifest_path = run_dir_resolved / "manifest.json"
    if not manifest_path.is_file():
        return False, [f"missing manifest.json in {run_dir_resolved}"]
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (json.JSONDecodeError, OSError, UnicodeDecodeError) as exc:
        return False, [f"corrupt manifest.json: {exc}"]
    if not isinstance(manifest, dict):
        return False, ["manifest root must be a JSON object"]

    extra_manifest = sorted(set(manifest.keys()) - MANIFEST_ALLOWED_KEYS)
    if extra_manifest:
        add(f"manifest contains unexpected properties: {extra_manifest}")
    _scan_json_strings_for_tokens(manifest, "manifest", add)

    for k in ("run_id", "timestamp_utc", "git_commit", "loomc_version"):
        if not is_non_empty_str(manifest.get(k)):
            add(f"manifest.{k} must be a non-empty string")
    rid_val = manifest.get("run_id")
    if is_non_empty_str(rid_val):
        try:
            validate_run_id(rid_val)
        except ValueError as exc:
            add(f"manifest.run_id invalid: {exc}")
        if rid_val != run_dir_resolved.name:
            add(f"manifest.run_id ({rid_val!r}) does not match run directory name ({run_dir_resolved.name!r})")

    run_kind = manifest.get("run_kind")
    if not is_str_in(run_kind, VALID_RUN_KINDS):
        add(f"manifest.run_kind must be one of {VALID_RUN_KINDS}, got {run_kind!r}")
    target_feature = manifest.get("target_feature")
    if run_kind == "feature":
        if not is_str_in(target_feature, tuple(EXPECTED_FEATURES)):
            add(f"manifest.target_feature must be a valid feature for run_kind='feature', got {target_feature!r}")
    elif "target_feature" in manifest:
        add(f"manifest.target_feature must be omitted unless run_kind='feature', got {target_feature!r}")

    if manifest.get("schema_version") != "verify-loom-desktop/v1":
        add(f"manifest.schema_version must equal 'verify-loom-desktop/v1', got {manifest.get('schema_version')!r}")
    if not is_str_in(manifest.get("milestone"), VALID_MANIFEST_MILESTONES):
        add(f"manifest.milestone must be a valid milestone string, got {manifest.get('milestone')!r}")
    if not is_str_in(manifest.get("status"), ("PASS", "FAIL")):
        add(f"manifest.status must be 'PASS' or 'FAIL', got {manifest.get('status')!r}")

    doc_obj: dict[str, Any] | None = None
    doc_path, doc_err = resolve_confined_path(
        run_dir_resolved, manifest.get("doctor_artifact"), "manifest.doctor_artifact"
    )
    if doc_err:
        add(doc_err)
    elif doc_path is None or not doc_path.is_file():
        add(f"missing doctor artifact: {manifest.get('doctor_artifact')!r}")
    else:
        try:
            parsed_doc = json.loads(doc_path.read_text(encoding="utf-8"))
            if not isinstance(parsed_doc, dict):
                add("doctor artifact must be a JSON object")
            else:
                doc_obj = parsed_doc
        except (json.JSONDecodeError, OSError, UnicodeDecodeError) as exc:
            add(f"corrupt doctor artifact: {exc}")

    summary = manifest.get("summary")
    if not isinstance(summary, dict):
        add("manifest.summary must be an object")
        summary = {}
    else:
        extra_summary = sorted(set(summary.keys()) - SUMMARY_ALLOWED_KEYS)
        if extra_summary:
            add(f"manifest.summary contains unexpected properties: {extra_summary}")
        for sk in ("passed", "failed", "skipped_env", "unmet_precondition"):
            sv = summary.get(sk)
            if not is_plain_int(sv) or sv < 0:
                add(f"manifest.summary.{sk} must be a non-negative integer")

    cases = manifest.get("cases")
    if not isinstance(cases, list) or len(cases) == 0:
        add("manifest.cases must be a non-empty array")
        cases = []

    counted = {"passed": 0, "failed": 0, "skipped_env": 0, "unmet_precondition": 0}
    seen_ids: set[str] = set()
    requires_m5_compiler = run_kind in ("suite", "feature")

    for idx, c in enumerate(cases):
        if not isinstance(c, dict):
            add(f"cases[{idx}] must be an object")
            continue
        cid = c.get("id")
        label = cid if is_non_empty_str(cid) else f"cases[{idx}]"
        extra_case = sorted(set(c.keys()) - CASE_ALLOWED_KEYS)
        if extra_case:
            add(f"case {label} contains unexpected properties: {extra_case}")
        if not is_non_empty_str(cid):
            add(f"cases[{idx}].id must be a non-empty string")
        elif cid in seen_ids:
            add(f"duplicate case id {cid!r}")
        else:
            seen_ids.add(cid)

        for req_str in ("feature", "entry_point", "reason"):
            if not is_non_empty_str(c.get(req_str)):
                add(f"case {label} missing required non-empty string '{req_str}'")
        if is_non_empty_str(c.get("reason")) and TOKEN_LEAK_RE.search(c["reason"]):
            add(f"case {label}.reason exposes RPC token")

        mode = c.get("mode")
        if not is_str_in(mode, VALID_MODES):
            add(f"case {label} has invalid mode {mode!r}")
        elif mode != "meta":
            requires_m5_compiler = True

        if not is_str_in(c.get("milestone"), VALID_CASE_MILESTONES):
            add(f"case {label} has invalid milestone {c.get('milestone')!r}")

        st = c.get("status")
        if not is_str_in(st, VALID_STATUSES):
            add(f"case {label} has invalid status {st!r}")
        else:
            key = {
                "PASS": "passed",
                "FAIL": "failed",
                "SKIPPED_ENV": "skipped_env",
                "UNMET_PRECONDITION": "unmet_precondition",
            }[st]
            counted[key] += 1

        # Catalog binding checks for non-self-check runs
        if run_kind == "self-check":
            if mode != "meta":
                add(f"self-check case {label} must have mode 'meta', got {mode!r}")
            if c.get("feature") != "verify-harness-meta":
                add(f"self-check case {label} must have feature 'verify-harness-meta', got {c.get('feature')!r}")
        elif run_kind in ("suite", "feature") and is_non_empty_str(cid):
            cat = CASE_BY_ID.get(cid)
            if cat is None:
                add(f"case {label} is not a registered catalog case ID")
            else:
                if c.get("feature") != cat["feature"]:
                    add(f"case {label}.feature ({c.get('feature')!r}) != catalog feature ({cat['feature']!r})")
                if mode != cat["mode"]:
                    add(f"case {label}.mode ({mode!r}) != catalog mode ({cat['mode']!r})")
                if c.get("expected_exit_code") != cat["expected_exit_code"]:
                    add(
                        f"case {label}.expected_exit_code ({c.get('expected_exit_code')!r}) != "
                        f"catalog ({cat['expected_exit_code']!r})"
                    )
                if c.get("expected_error_code") != cat["expected_error_code"]:
                    add(
                        f"case {label}.expected_error_code ({c.get('expected_error_code')!r}) != "
                        f"catalog ({cat['expected_error_code']!r})"
                    )
                if cat.get("requires_drop_balance") and c.get("requires_drop_balance") is not True:
                    add(f"case {label} must set requires_drop_balance=true per catalog")

        cmd_val = c.get("command")
        if not isinstance(cmd_val, list) or len(cmd_val) == 0 or not all(is_non_empty_str(x) for x in cmd_val):
            add(f"case {label}.command must be a non-empty array of strings")
        elif any(TOKEN_LEAK_RE.search(arg) for arg in cmd_val):
            add(f"case {label}.command exposes RPC token argument")

        if "exit_code" not in c:
            add(f"case {label} missing required 'exit_code'")
            ec: Any = None
        else:
            ec = c["exit_code"]
            if ec is not None and not is_plain_int(ec):
                add(f"case {label}.exit_code must be integer or null")
            elif is_plain_int(ec) and is_crash_exit_code(ec) and st != "FAIL":
                add(f"case {label} with status {st!r} recorded crash exit code {ec}")

        if "expected_exit_code" not in c:
            add(f"case {label} missing required 'expected_exit_code'")
            eec: Any = None
        else:
            eec = c["expected_exit_code"]
            if eec is not None and not is_plain_int(eec):
                add(f"case {label}.expected_exit_code must be integer or null")
            elif is_plain_int(eec) and is_crash_exit_code(eec):
                add(f"case {label}.expected_exit_code cannot be crash exit code {eec}")

        if "expected_error_code" not in c:
            add(f"case {label} missing required 'expected_error_code'")
        elif c["expected_error_code"] is not None:
            if not isinstance(c["expected_error_code"], str) or not ERROR_CODE_RE.match(c["expected_error_code"]):
                add(f"case {label}.expected_error_code must be null or E0xxx, got {c['expected_error_code']!r}")

        obs_codes = c.get("observed_error_codes")
        if not isinstance(obs_codes, list) or not all(isinstance(x, str) and ERROR_CODE_RE.match(x) for x in obs_codes):
            add(f"case {label}.observed_error_codes must be an array of E0xxx strings")
            obs_codes = []

        if st == "PASS":
            if not is_plain_int(ec):
                add(f"PASS case {label} must record a concrete integer exit_code, got {ec!r}")
            if not is_plain_int(eec):
                add(f"PASS case {label} must record a concrete integer expected_exit_code, got {eec!r}")
            elif is_plain_int(ec) and ec != eec:
                add(f"PASS case {label} exit_code ({ec}) contradicts expected_exit_code ({eec})")
            exp_err = c.get("expected_error_code")
            if is_non_empty_str(exp_err) and exp_err not in obs_codes:
                add(
                    f"PASS case {label} expected_error_code ({exp_err!r}) missing from observed_error_codes ({obs_codes!r})"
                )

        rdb = c.get("requires_drop_balance")
        if "requires_drop_balance" in c and not isinstance(rdb, bool):
            add(f"case {label}.requires_drop_balance must be boolean")

        db = c.get("drop_balance")
        db_valid_dict = False
        if "drop_balance" in c:
            if not isinstance(db, dict):
                add(f"case {label}.drop_balance must be an object")
            else:
                extra_db = sorted(set(db.keys()) - DROP_BALANCE_ALLOWED_KEYS)
                if extra_db:
                    add(f"case {label}.drop_balance contains unexpected properties: {extra_db}")
                fields_ok = True
                for f in ("allocs", "drops", "live"):
                    if not is_plain_int(db.get(f)):
                        add(f"case {label}.drop_balance.{f} must be an integer")
                        fields_ok = False
                if fields_ok:
                    db_valid_dict = True
                    if db["allocs"] < 0 or db["drops"] < 0:
                        add(f"case {label}.drop_balance allocs/drops must be non-negative")
                    if db["live"] != db["allocs"] - db["drops"]:
                        add(
                            f"case {label}.drop_balance live ({db['live']}) != allocs - drops "
                            f"({db['allocs']} - {db['drops']})"
                        )
                    if st == "PASS" and (db["live"] != 0 or db["allocs"] != db["drops"]):
                        add(
                            f"PASS case {label} drop_balance not balanced: allocs={db['allocs']} "
                            f"drops={db['drops']} live={db['live']}"
                        )
        if st == "PASS" and (mode in ("headless-rpc", "native-webview2") or rdb is True):
            if "drop_balance" not in c or not isinstance(db, dict):
                add(
                    f"PASS case {label} missing required drop_balance for mode {mode!r} "
                    f"requires_drop_balance={rdb!r}"
                )

        if st == "PASS" and mode in ("headless-rpc", "native-webview2") and "process_cleanup" not in c:
            add(f"PASS {mode} case {label} missing required process_cleanup")

        pc_spawned: list[int] | None = None
        if "process_cleanup" in c:
            pc = c["process_cleanup"]
            if not isinstance(pc, dict):
                add(f"case {label}.process_cleanup must be an object")
            else:
                extra_pc = sorted(set(pc.keys()) - PROCESS_CLEANUP_ALLOWED_KEYS)
                if extra_pc:
                    add(f"case {label}.process_cleanup contains unexpected properties: {extra_pc}")
                sp = pc.get("spawned_pids")
                lp = pc.get("lingering_pids_after_teardown")
                td = pc.get("teardown")
                if not isinstance(sp, list) or not all(is_plain_int(x) and x >= 1 for x in sp):
                    add(f"case {label}.process_cleanup.spawned_pids must be an array of positive integers")
                else:
                    if len(set(sp)) != len(sp):
                        add(f"case {label}.process_cleanup.spawned_pids contains duplicate PIDs")
                    if st == "PASS" and mode in ("headless-rpc", "native-webview2") and len(sp) == 0:
                        add(f"PASS {mode} case {label} process_cleanup.spawned_pids must be non-empty")
                    pc_spawned = list(sp)
                if not isinstance(lp, list) or not all(is_plain_int(x) and x >= 1 for x in lp):
                    add(
                        f"case {label}.process_cleanup.lingering_pids_after_teardown must be an array of positive integers"
                    )
                else:
                    if len(set(lp)) != len(lp):
                        add(f"case {label}.process_cleanup.lingering_pids_after_teardown contains duplicate PIDs")
                    if st == "PASS" and len(lp) > 0:
                        add(f"PASS case {label} has lingering_pids_after_teardown {lp}")
                if not is_non_empty_str(td):
                    add(f"case {label}.process_cleanup.teardown must be a non-empty string")

        ev_dir_raw = c.get("evidence_dir")
        ev_dir_path, ev_err = resolve_confined_path(
            run_dir_resolved, ev_dir_raw, f"case {label}.evidence_dir"
        )
        if ev_err:
            add(ev_err)
            ev_dir_path = None
        else:
            if is_non_empty_str(cid) and ev_dir_raw != f"cases/{cid}":
                add(f"case {label}.evidence_dir ({ev_dir_raw!r}) must equal 'cases/{cid}'")
            if ev_dir_path is None or not ev_dir_path.is_dir():
                add(f"case {label} evidence_dir does not exist: {ev_dir_raw!r}")
                ev_dir_path = None
            elif ev_dir_path == run_dir_resolved:
                add(f"case {label}.evidence_dir cannot be the run root")

        seen_ui_paths: dict[Path, str] = {}
        seen_artifact_paths: dict[Path, str] = {}

        # ui_artifacts (required for PASS native-webview2)
        if st == "PASS" and mode == "native-webview2" and "ui_artifacts" not in c:
            add(f"PASS native-webview2 case {label} missing ui_artifacts (dom_snapshot, screenshot_png)")
        if "ui_artifacts" in c:
            ua = c["ui_artifacts"]
            if not isinstance(ua, dict):
                add(f"case {label}.ui_artifacts must be an object")
            else:
                extra_ua = sorted(set(ua.keys()) - UI_ARTIFACTS_ALLOWED_KEYS)
                if extra_ua:
                    add(f"case {label}.ui_artifacts contains unexpected properties: {extra_ua}")
                for key_name, file_label in (
                    ("dom_snapshot", f"case {label}.ui_artifacts.dom_snapshot"),
                    ("screenshot_png", f"case {label}.ui_artifacts.screenshot_png"),
                ):
                    rel = ua.get(key_name)
                    upath, uerr = resolve_confined_path(run_dir_resolved, rel, file_label)
                    if uerr:
                        add(uerr)
                        continue
                    assert upath is not None
                    if ev_dir_path is not None:
                        inside_err = _rel_inside(upath, ev_dir_path, file_label)
                        if inside_err:
                            add(inside_err)
                    if upath in seen_ui_paths:
                        add(f"{file_label} aliases {seen_ui_paths[upath]}")
                    else:
                        seen_ui_paths[upath] = file_label
                    if not upath.is_file():
                        add(f"{file_label} missing artifact file {rel!r}")
                        continue
                    if key_name == "dom_snapshot":
                        try:
                            dom_text = upath.read_text(encoding="utf-8")
                        except (OSError, UnicodeDecodeError) as exc:
                            add(f"{file_label} unreadable as UTF-8: {exc}")
                            continue
                        if not dom_text.strip():
                            add(f"{file_label} is empty; native DOM snapshot must contain page markup")
                        if TOKEN_LEAK_RE.search(dom_text):
                            add(f"{file_label} exposes RPC token")
                    else:
                        try:
                            file_sz = upath.stat().st_size
                            if file_sz > MAX_PNG_FILE_BYTES:
                                add(
                                    f"{file_label} exceeds maximum PNG file size "
                                    f"({file_sz} > {MAX_PNG_FILE_BYTES} bytes)"
                                )
                                continue
                            png_bytes = upath.read_bytes()
                        except OSError as exc:
                            add(f"{file_label} unreadable: {exc}")
                            continue
                        png_err = validate_png_bytes(png_bytes)
                        if png_err:
                            add(f"{file_label} is {png_err}")

        artifacts = c.get("artifacts")
        if not isinstance(artifacts, dict):
            add(f"case {label}.artifacts must be an object")
            continue
        req_art_keys = ["cmd.txt", "stdout.txt", "stderr.txt", "exit_code.txt"]
        if st == "PASS" and mode in ("headless-rpc", "native-webview2"):
            req_art_keys.append("pids_snapshot.json")
        for req_f in req_art_keys:
            if req_f not in artifacts:
                add(f"case {label} missing required artifact key '{req_f}'")

        stdout_text = ""
        stderr_text = ""
        pids_snap_path: Path | None = None
        for aname, rel in artifacts.items():
            if not is_non_empty_str(aname) or "/" in aname or "\\" in aname or ".." in aname or "\x00" in aname:
                add(f"case {label}.artifacts has invalid artifact key {aname!r}")
                continue
            ap, aerr = resolve_confined_path(run_dir_resolved, rel, f"case {label}.artifacts[{aname!r}]")
            if aerr:
                add(aerr)
                continue
            assert ap is not None
            if ev_dir_path is not None:
                inside_err = _rel_inside(ap, ev_dir_path, f"case {label}.artifacts[{aname!r}]")
                if inside_err:
                    add(inside_err)
            if ap in seen_artifact_paths:
                add(f"case {label}.artifacts[{aname!r}] aliases {seen_artifact_paths[ap]}")
            else:
                seen_artifact_paths[ap] = f"artifacts[{aname!r}]"
            if aname in ("cmd.txt", "stdout.txt", "stderr.txt", "exit_code.txt", "pids_snapshot.json") and ap in seen_ui_paths:
                add(f"case {label}.artifacts[{aname!r}] aliases {seen_ui_paths[ap]}")
            if not ap.is_file():
                add(f"case {label} missing artifact file {rel!r}")
                continue
            if aname == "cmd.txt":
                try:
                    cmd_text = ap.read_text(encoding="utf-8", errors="replace")
                except OSError:
                    cmd_text = ""
                if TOKEN_LEAK_RE.search(cmd_text):
                    add(f"case {label} cmd.txt exposes RPC token")
            elif aname == "stdout.txt":
                try:
                    stdout_text = ap.read_text(encoding="utf-8", errors="replace")
                except OSError:
                    stdout_text = ""
                if TOKEN_LEAK_RE.search(stdout_text):
                    add(f"case {label} stdout.txt exposes RPC token")
            elif aname == "stderr.txt":
                try:
                    stderr_text = ap.read_text(encoding="utf-8", errors="replace")
                except OSError:
                    stderr_text = ""
                if TOKEN_LEAK_RE.search(stderr_text):
                    add(f"case {label} stderr.txt exposes RPC token")
                if "panicked at" in stderr_text.lower() and st != "FAIL":
                    add(f"case {label} with status {st!r} stderr contains Rust panic output")
            elif aname == "exit_code.txt" and "exit_code" in c:
                try:
                    raw_ec = ap.read_text(encoding="utf-8", errors="replace").strip()
                except OSError:
                    raw_ec = ""
                expected_str = str(c.get("exit_code"))
                if raw_ec != expected_str:
                    add(f"case {label} exit_code.txt ({raw_ec}) != manifest exit_code ({expected_str})")
            elif aname == "pids_snapshot.json":
                pids_snap_path = ap

        # Cross-check drop_balance verbatim against stderr.txt trace summary
        if mode != "meta" and (db_valid_dict or (st == "PASS" and (mode in ("headless-rpc", "native-webview2") or rdb is True))):
            parsed_db = parse_drop_balance(stderr_text)
            if parsed_db is None:
                add(f"case {label} stderr.txt missing [loom-trace] summary required to back drop_balance")
            elif db_valid_dict and parsed_db != db:
                add(
                    f"case {label} drop_balance ({db}) contradicts stderr.txt [loom-trace] summary ({parsed_db})"
                )

        # Cross-check expected_error_code / observed_error_codes against stdout/stderr transcripts
        if st == "PASS" and mode != "meta":
            transcript_codes = _extract_codes_from_transcript(stdout_text, stderr_text)
            exp_err = c.get("expected_error_code")
            if is_non_empty_str(exp_err) and exp_err not in transcript_codes:
                add(
                    f"PASS case {label} expected_error_code ({exp_err!r}) not found in stdout.txt/stderr.txt transcripts"
                )
            for oc in obs_codes:
                if oc not in transcript_codes:
                    add(
                        f"PASS case {label} observed_error_codes entry {oc!r} not backed by stdout.txt/stderr.txt"
                    )

        # Cross-check process_cleanup.spawned_pids against pids_snapshot.json
        if st == "PASS" and mode in ("headless-rpc", "native-webview2") and pids_snap_path is not None:
            try:
                snap_raw = json.loads(pids_snap_path.read_text(encoding="utf-8"))
            except (json.JSONDecodeError, OSError, UnicodeDecodeError) as exc:
                add(f"case {label} corrupt pids_snapshot.json: {exc}")
                snap_raw = None
            if snap_raw is not None:
                if not isinstance(snap_raw, list) or len(snap_raw) == 0:
                    add(f"case {label} pids_snapshot.json must be a non-empty array")
                else:
                    snap_pids: list[int] = []
                    for sidx, item in enumerate(snap_raw):
                        if (
                            not isinstance(item, dict)
                            or not is_plain_int(item.get("pid"))
                            or item["pid"] < 1
                            or not is_plain_int(item.get("create_time"))
                            or item["create_time"] <= 0
                        ):
                            add(
                                f"case {label} pids_snapshot.json[{sidx}] must have positive integer pid and create_time"
                            )
                        else:
                            snap_pids.append(item["pid"])
                    if len(snap_pids) != len(set(snap_pids)):
                        add(f"case {label} pids_snapshot.json contains duplicate PID entries")
                    if pc_spawned is not None and sorted(set(pc_spawned)) != sorted(set(snap_pids)):
                        add(
                            f"case {label} process_cleanup.spawned_pids ({pc_spawned}) != "
                            f"pids_snapshot.json PIDs ({sorted(set(snap_pids))})"
                        )

    # Suite / feature / self-check catalog completeness
    if run_kind == "suite":
        expected_ids = {c["id"] for c in FEATURE_CASES}
        missing_ids = sorted(expected_ids - seen_ids)
        if missing_ids:
            add(f"suite manifest missing required catalog cases: {missing_ids}")
    elif run_kind == "feature" and is_str_in(target_feature, tuple(EXPECTED_FEATURES)):
        expected_ids = {c["id"] for c in FEATURE_BY_NAME[target_feature]}
        missing_ids = sorted(expected_ids - seen_ids)
        extra_ids = sorted(seen_ids - expected_ids)
        if missing_ids:
            add(f"feature manifest ({target_feature}) missing required catalog cases: {missing_ids}")
        if extra_ids:
            add(f"feature manifest ({target_feature}) contains out-of-scope cases: {extra_ids}")
    elif run_kind == "self-check":
        missing_sc = sorted(EXPECTED_SELF_CHECK_IDS - seen_ids)
        extra_sc = sorted(seen_ids - EXPECTED_SELF_CHECK_IDS)
        if missing_sc:
            add(f"self-check manifest missing canonical negative-control probes: {missing_sc}")
        if extra_sc:
            add(f"self-check manifest contains unknown probe IDs: {extra_sc}")

    for k, v in counted.items():
        if summary.get(k) != v:
            add(f"summary.{k} ({summary.get(k)}) != counted cases ({v})")

    expected_status = (
        "PASS"
        if counted["failed"] == 0 and counted["unmet_precondition"] == 0 and counted["passed"] > 0
        else "FAIL"
    )
    if manifest.get("status") != expected_status:
        add(f"manifest.status ({manifest.get('status')!r}) inconsistent with case counts (expected {expected_status!r})")

    # Doctor internal & cross-manifest prerequisite checks
    if doc_obj is not None:
        status_val = manifest.get("status")
        doc_git = doc_obj.get("git")
        if not isinstance(doc_git, dict) or doc_git.get("commit") != manifest.get("git_commit"):
            add(
                f"doctor.git.commit ({doc_git.get('commit') if isinstance(doc_git, dict) else None!r}) "
                f"!= manifest.git_commit ({manifest.get('git_commit')!r})"
            )
        elif not isinstance(doc_git.get("dirty"), bool):
            add(f"doctor.git.dirty must be boolean, got {doc_git.get('dirty')!r}")
        if doc_obj.get("loomc_version") != manifest.get("loomc_version"):
            add(
                f"doctor.loomc_version ({doc_obj.get('loomc_version')!r}) "
                f"!= manifest.loomc_version ({manifest.get('loomc_version')!r})"
            )
        cc_doc = doc_obj.get("loomc_doctor")
        if not isinstance(cc_doc, dict):
            add("doctor.loomc_doctor must be an object")
            cc_doc = {}
        else:
            if cc_doc.get("ok") is not True:
                add(f"doctor.loomc_doctor.ok must be true, got {cc_doc.get('ok')!r}")
            active_ms = doc_obj.get("active_milestone")
            if cc_doc.get("milestone") != active_ms:
                add(
                    f"doctor.loomc_doctor.milestone ({cc_doc.get('milestone')!r}) "
                    f"!= doctor.active_milestone ({active_ms!r})"
                )
            expected_ready = (
                is_non_empty_str(active_ms)
                and MILESTONE_ORDER.get(active_ms, -1) >= MILESTONE_ORDER[REQUIRED_MILESTONE]
            )
            if doc_obj.get("m5_compiler_ready") is not expected_ready:
                add(
                    f"doctor.m5_compiler_ready ({doc_obj.get('m5_compiler_ready')!r}) "
                    f"contradicts active_milestone ({active_ms!r})"
                )
            chk_fp = doc_obj.get("checkout_source_fingerprint")
            bin_fp = doc_obj.get("binary_source_fingerprint")
            sub_fp = cc_doc.get("source_fingerprint")
            if (
                not is_non_empty_str(chk_fp)
                or not SHA256_HEX_RE.match(chk_fp)
                or chk_fp != bin_fp
                or sub_fp != bin_fp
            ):
                add(
                    "doctor fingerprints (checkout_source_fingerprint, binary_source_fingerprint, "
                    "loomc_doctor.source_fingerprint) must be identical 64-hex SHA-256 digests"
                )
            ver_str = str(doc_obj.get("loomc_version", ""))
            inner_ver = cc_doc.get("version")
            if is_non_empty_str(inner_ver) and inner_ver not in ver_str:
                add(f"doctor.loomc_doctor.version ({inner_ver!r}) inconsistent with doctor.loomc_version ({ver_str!r})")
            inner_rev = cc_doc.get("git_rev")
            if is_non_empty_str(inner_rev) and f"rev {inner_rev}" not in ver_str:
                add(f"doctor.loomc_doctor.git_rev ({inner_rev!r}) inconsistent with doctor.loomc_version ({ver_str!r})")
            if is_non_empty_str(bin_fp) and f"fp {bin_fp[:16]}" not in ver_str:
                add(f"doctor.binary_source_fingerprint prefix inconsistent with doctor.loomc_version ({ver_str!r})")
        if status_val == "PASS":
            if doc_obj.get("ok") is not True:
                add(f"PASS manifest requires doctor.ok == true, got {doc_obj.get('ok')!r}")
            if doc_obj.get("host_support_ok") is not True:
                add(f"PASS manifest requires doctor.host_support_ok == true, got {doc_obj.get('host_support_ok')!r}")
            if doc_obj.get("stale_binary") is not False:
                add(f"PASS manifest requires doctor.stale_binary == false, got {doc_obj.get('stale_binary')!r}")
            if doc_obj.get("fingerprint_match") is not True:
                add(f"PASS manifest requires doctor.fingerprint_match == true, got {doc_obj.get('fingerprint_match')!r}")
            ss_doc = doc_obj.get("skill_structure")
            if not isinstance(ss_doc, dict) or ss_doc.get("ok") is not True:
                add("PASS manifest requires doctor.skill_structure.ok == true")
            c11_ok = (
                isinstance(cc_doc.get("c_compiler"), dict)
                and cc_doc["c_compiler"].get("c11_strict") is True
            )
            if not c11_ok:
                add("PASS manifest requires doctor.loomc_doctor.c_compiler.c11_strict == true")
            if requires_m5_compiler:
                if isinstance(doc_git, dict) and doc_git.get("dirty") is not False:
                    add(f"PASS non-meta manifest requires clean checkout (doctor.git.dirty == false), got {doc_git.get('dirty')!r}")
                if doc_obj.get("m5_compiler_ready") is not True:
                    add(
                        "PASS manifest with non-meta M5 cases requires doctor.m5_compiler_ready == true, "
                        f"got {doc_obj.get('m5_compiler_ready')!r}"
                    )
                active = doc_obj.get("active_milestone")
                if not is_str_in(active, ("m5",)) or MILESTONE_ORDER.get(active, -1) < MILESTONE_ORDER["m5"]:
                    add(f"PASS manifest requires doctor.active_milestone >= m5, got {active!r}")
                ver_str = str(doc_obj.get("loomc_version", ""))
                if re.search(r"-m[0-4]\b", ver_str):
                    add(f"PASS M5 manifest has pre-m5 doctor.loomc_version ({ver_str!r})")
                inner_ver = str(cc_doc.get("version", ""))
                if re.search(r"-m[0-4]\b", inner_ver):
                    add(f"PASS M5 manifest has pre-m5 doctor.loomc_doctor.version ({inner_ver!r})")
        elif status_val == "FAIL":
            if doc_obj.get("ok") is not True:
                add(f"manifest requires doctor.ok == true, got {doc_obj.get('ok')!r}")
            ss_doc = doc_obj.get("skill_structure")
            if not isinstance(ss_doc, dict) or ss_doc.get("ok") is not True:
                add("manifest requires doctor.skill_structure.ok == true")

    return len(errors) == 0, errors


# ---------------------------------------------------------------------------
# Evidence writers, runners
# ---------------------------------------------------------------------------


def write_case_evidence(
    run_dir: Path,
    case_id: str,
    cmd: list[str],
    res: dict[str, Any],
    extra_files: dict[str, str | bytes] | None = None,
) -> tuple[str, dict[str, str]]:
    case_dir = run_dir / "cases" / case_id
    case_dir.mkdir(parents=True, exist_ok=True)
    entries: dict[str, str | bytes] = {
        "cmd.txt": " ".join(cmd) + "\n",
        "stdout.txt": res.get("stdout", ""),
        "stderr.txt": res.get("stderr", ""),
        "exit_code.txt": f"{res.get('exit_code')}\n",
    }
    if extra_files:
        entries.update(extra_files)
    artifacts: dict[str, str] = {}
    for name, content in entries.items():
        p = case_dir / name
        if isinstance(content, bytes):
            p.write_bytes(content)
        else:
            p.write_text(content, encoding="utf-8")
        artifacts[name] = str(p.relative_to(run_dir).as_posix())
    return str(case_dir.relative_to(run_dir).as_posix()), artifacts


def build_manifest(
    run_id: str,
    doctor_data: dict[str, Any],
    milestone: str,
    cases: list[dict[str, Any]],
    *,
    run_kind: str,
    target_feature: str | None = None,
) -> dict[str, Any]:
    counts = {"passed": 0, "failed": 0, "skipped_env": 0, "unmet_precondition": 0}
    key_map = {
        "PASS": "passed",
        "FAIL": "failed",
        "SKIPPED_ENV": "skipped_env",
        "UNMET_PRECONDITION": "unmet_precondition",
    }
    for c in cases:
        st = c.get("status")
        if st in key_map:
            counts[key_map[st]] += 1
    status = (
        "PASS"
        if counts["failed"] == 0 and counts["unmet_precondition"] == 0 and counts["passed"] > 0
        else "FAIL"
    )
    out: dict[str, Any] = {
        "schema_version": "verify-loom-desktop/v1",
        "run_id": run_id,
        "run_kind": run_kind,
        "timestamp_utc": utc_now(),
        "git_commit": doctor_data["git"]["commit"],
        "loomc_version": doctor_data["loomc_version"] or "unavailable",
        "milestone": milestone,
        "status": status,
        "doctor_artifact": "doctor.json",
        "summary": counts,
        "cases": cases,
    }
    if run_kind == "feature" and target_feature is not None:
        out["target_feature"] = target_feature
    return out


def prepare_run(
    run_id_raw: str | None, loomc_override: str | None
) -> tuple[str, Path, Path, Path, dict[str, Any]]:
    run_id = validate_run_id(run_id_raw or default_run_id())
    run_dir = ARTIFACTS_ROOT / run_id
    run_dir.mkdir(parents=True, exist_ok=True)
    scratch_dir = scratch_dir_for(run_id)
    scratch_dir.mkdir(parents=True, exist_ok=True)
    doctor_data = run_doctor_probe(loomc_override)
    (run_dir / "doctor.json").write_text(json.dumps(doctor_data, indent=2) + "\n", encoding="utf-8")
    (scratch_dir / "pids.json").write_text("[]\n", encoding="utf-8")
    loomc_path = resolve_loomc(loomc_override)
    return run_id, run_dir, scratch_dir, loomc_path, doctor_data


def print_summary(manifest: dict[str, Any], run_dir: Path) -> None:
    s = manifest["summary"]
    print(
        f"verify-loom-desktop [{manifest['status']}] run_id={manifest['run_id']} milestone={manifest['milestone']} "
        f"passed={s['passed']} failed={s['failed']} skipped_env={s['skipped_env']} unmet={s['unmet_precondition']}"
    )
    for c in manifest["cases"]:
        print(f"  [{c['status']:18}] {c['id']} -- {c['reason']}")
    print(f"  evidence: {run_dir}")


def record_meta_case(
    run_dir: Path,
    case_id: str,
    entry_point: str,
    cmd: list[str],
    caught: bool,
    detail: str,
    stdout_payload: str,
    observed_codes: list[str] | None = None,
) -> dict[str, Any]:
    ev, art = write_case_evidence(
        run_dir,
        case_id,
        cmd,
        {"exit_code": 0 if caught else 1, "stdout": stdout_payload, "stderr": ""},
    )
    return {
        "id": case_id,
        "feature": "verify-harness-meta",
        "entry_point": entry_point,
        "mode": "meta",
        "milestone": "m5",
        "status": "PASS" if caught else "FAIL",
        "command": cmd,
        "exit_code": 0 if caught else 1,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": observed_codes or [],
        "reason": detail,
        "evidence_dir": ev,
        "artifacts": art,
    }


# ---------------------------------------------------------------------------
# M5 case execution hooks (inactive while loomc < m5)
# ---------------------------------------------------------------------------


def parse_drop_balance(stderr: str) -> dict[str, int] | None:
    matches = DROP_SUMMARY_RE.findall(stderr or "")
    if not matches:
        return None
    allocs, drops, live = matches[-1]
    return {"allocs": int(allocs), "drops": int(drops), "live": int(live)}


_WIN32_K32_CACHE: Any = None


def _win32_kernel32() -> Any:
    global _WIN32_K32_CACHE
    if _WIN32_K32_CACHE is not None:
        return _WIN32_K32_CACHE
    import ctypes
    from ctypes import wintypes

    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k32.OpenProcess.restype = wintypes.HANDLE
    k32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
    k32.GetExitCodeProcess.restype = wintypes.BOOL
    k32.GetProcessTimes.argtypes = [
        wintypes.HANDLE,
        ctypes.POINTER(wintypes.FILETIME),
        ctypes.POINTER(wintypes.FILETIME),
        ctypes.POINTER(wintypes.FILETIME),
        ctypes.POINTER(wintypes.FILETIME),
    ]
    k32.GetProcessTimes.restype = wintypes.BOOL
    k32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
    k32.TerminateProcess.restype = wintypes.BOOL
    k32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    k32.WaitForSingleObject.restype = wintypes.DWORD
    k32.CloseHandle.argtypes = [wintypes.HANDLE]
    k32.CloseHandle.restype = wintypes.BOOL
    _WIN32_K32_CACHE = k32
    return k32


def _posix_proc_start_time(pid: int) -> int | None:
    stat_path = Path(f"/proc/{pid}/stat")
    if not stat_path.is_file():
        return None
    try:
        raw = stat_path.read_text(encoding="utf-8", errors="replace")
        rparen = raw.rfind(")")
        if rparen < 0:
            return None
        fields = raw[rparen + 2 :].split()
        # proc(5): field 3 is index 0; field 22 (starttime) is index 19.
        if len(fields) <= 19:
            return None
        return int(fields[19])
    except (OSError, ValueError):
        return None


def _pid_alive(pid: int, expected_create_time: int) -> bool:
    if not is_plain_int(pid) or pid <= 0 or not is_plain_int(expected_create_time) or expected_create_time <= 0:
        return False
    if os.name == "nt":
        try:
            import ctypes
            from ctypes import wintypes

            PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
            k32 = _win32_kernel32()
            handle = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(pid))
            if not handle:
                return False
            try:
                code = wintypes.DWORD()
                if not k32.GetExitCodeProcess(handle, ctypes.byref(code)):
                    return False
                if code.value != 259:
                    return False
                creation = wintypes.FILETIME()
                exit_t = wintypes.FILETIME()
                kernel_t = wintypes.FILETIME()
                user_t = wintypes.FILETIME()
                if not k32.GetProcessTimes(
                    handle,
                    ctypes.byref(creation),
                    ctypes.byref(exit_t),
                    ctypes.byref(kernel_t),
                    ctypes.byref(user_t),
                ):
                    return False
                ct = (creation.dwHighDateTime << 32) | creation.dwLowDateTime
                return ct == expected_create_time
            finally:
                k32.CloseHandle(handle)
        except Exception:
            return False
    actual_ct = _posix_proc_start_time(pid)
    if actual_ct is None or actual_ct != expected_create_time:
        return False
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def _terminate_verified_pid(pid: int, expected_create_time: int) -> tuple[bool, bool]:
    """Terminate one exact PID after verifying its creation time on the same handle.

    Fail-closed: refuses to signal if expected_create_time is missing or non-positive.
    Returns (was_running_match, terminated_cleanly). Never kills by image name.
    """
    if not is_plain_int(pid) or pid <= 0 or not is_plain_int(expected_create_time) or expected_create_time <= 0:
        return False, False
    if os.name == "nt":
        try:
            import ctypes
            from ctypes import wintypes

            PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
            PROCESS_TERMINATE = 0x0001
            SYNCHRONIZE = 0x00100000
            WAIT_OBJECT_0 = 0x00000000
            k32 = _win32_kernel32()
            access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE
            handle = k32.OpenProcess(access, False, int(pid))
            if not handle:
                return False, True
            try:
                code = wintypes.DWORD()
                if not k32.GetExitCodeProcess(handle, ctypes.byref(code)) or code.value != 259:
                    return False, True
                creation = wintypes.FILETIME()
                exit_t = wintypes.FILETIME()
                kernel_t = wintypes.FILETIME()
                user_t = wintypes.FILETIME()
                if not k32.GetProcessTimes(
                    handle,
                    ctypes.byref(creation),
                    ctypes.byref(exit_t),
                    ctypes.byref(kernel_t),
                    ctypes.byref(user_t),
                ):
                    return False, True
                ct = (creation.dwHighDateTime << 32) | creation.dwLowDateTime
                if ct != expected_create_time:
                    return False, True
                k32.TerminateProcess(handle, 1)
                wait_rc = k32.WaitForSingleObject(handle, 3000)
                return True, wait_rc == WAIT_OBJECT_0
            finally:
                k32.CloseHandle(handle)
        except Exception:
            return False, False
    if not Path("/proc").is_dir():
        return False, False
    pidfd: int | None = None
    try:
        pidfd_open = getattr(os, "pidfd_open", None)
        pidfd_send_signal = getattr(signal, "pidfd_send_signal", None)
        if pidfd_open is not None and pidfd_send_signal is not None:
            try:
                pidfd = pidfd_open(pid, 0)
            except OSError as exc:
                if exc.errno == errno.ESRCH:
                    return False, True
                return True, False
        if not _pid_alive(pid, expected_create_time):
            return False, True
        try:
            if pidfd is not None and pidfd_send_signal is not None:
                pidfd_send_signal(pidfd, signal.SIGTERM)
            else:
                os.kill(pid, signal.SIGTERM)
        except OSError as exc:
            if exc.errno == errno.ESRCH:
                return False, True
            # Fail closed on EPERM or unexpected signal errors instead of treating as exited.
            return True, False
    finally:
        if pidfd is not None:
            try:
                os.close(pidfd)
            except OSError:
                pass
    waited = 0.0
    while waited < 3.0:
        if not _pid_alive(pid, expected_create_time):
            return True, True
        time.sleep(0.1)
        waited += 0.1
    return True, not _pid_alive(pid, expected_create_time)


def _stop_tracked_pids(scratch_dir: Path, messages: list[str]) -> int:
    pids_file = scratch_dir / "pids.json"
    if not pids_file.is_file():
        return 0
    try:
        raw = json.loads(pids_file.read_text(encoding="utf-8"))
    except (json.JSONDecodeError, OSError, UnicodeDecodeError) as exc:
        messages.append(f"cleanup [FAIL]: corrupt pids.json: {exc}")
        return 1
    if not isinstance(raw, list):
        messages.append("cleanup [FAIL]: pids.json must be a JSON array of {pid, create_time} objects")
        return 1
    had_error = False
    entries: list[dict[str, int]] = []
    for idx, item in enumerate(raw):
        if (
            not isinstance(item, dict)
            or not is_plain_int(item.get("pid"))
            or item["pid"] < 1
            or not is_plain_int(item.get("create_time"))
            or item["create_time"] <= 0
        ):
            messages.append(
                f"cleanup [FAIL]: refusing to terminate unverified pids.json[{idx}] entry "
                f"(requires positive integer pid and create_time): {item!r}"
            )
            had_error = True
            continue
        entries.append({"pid": int(item["pid"]), "create_time": int(item["create_time"])})
    survivors: list[int] = []
    for entry in entries:
        pid = entry["pid"]
        ctime = entry["create_time"]
        matched, stopped = _terminate_verified_pid(pid, ctime)
        if not matched:
            if not stopped:
                had_error = True
                messages.append(
                    f"cleanup [FAIL]: could not verify start time for tracked PID {pid}; refusing to signal"
                )
            continue
        if not stopped or _pid_alive(pid, ctime):
            survivors.append(pid)
            messages.append(f"cleanup [FAIL]: tracked PID {pid} still alive after verified-handle termination")
        else:
            messages.append(f"cleanup: terminated tracked PID {pid}")
    return 1 if (had_error or survivors) else 0


def cleanup_run(
    run_id_raw: str,
    scratch_root: Path | None = None,
    artifacts_root: Path | None = None,
) -> tuple[int, list[str]]:
    messages: list[str] = []
    try:
        run_id = validate_run_id(run_id_raw)
    except ValueError as exc:
        return 1, [f"cleanup [FAIL]: {exc}"]
    sroot = scratch_root if scratch_root is not None else scratch_root_default()
    aroot = artifacts_root if artifacts_root is not None else ARTIFACTS_ROOT
    sdir = scratch_dir_for(run_id, sroot)
    code = 0
    if sdir.exists():
        stop_rc = _stop_tracked_pids(sdir, messages)
        code |= stop_rc
        if stop_rc != 0:
            messages.append(
                f"cleanup [FAIL]: preserving scratch dir {sdir} (pids.json kept for inspection/retry)"
            )
        else:
            try:
                shutil.rmtree(sdir)
                messages.append(f"cleanup: removed scratch dir {sdir}")
            except OSError as exc:
                messages.append(f"cleanup [FAIL]: could not remove scratch dir {sdir}: {exc}")
                code = 1
    else:
        messages.append(f"cleanup: scratch dir already absent ({sdir})")
    ev_manifest = aroot / run_id / "manifest.json"
    if not ev_manifest.is_file():
        messages.append(f"cleanup [FAIL]: evidence manifest missing at {ev_manifest}")
        return 1, messages
    messages.append(f"cleanup [OK]: evidence preserved at {ev_manifest}")
    return code, messages


def _gated_case(defn: dict[str, Any], doctor_data: dict[str, Any], run_dir: Path) -> dict[str, Any]:
    active = doctor_data.get("active_milestone", "m0")
    reason = (
        f"loomc active milestone {active} < required m5; missing construct: {defn['gate_note']}"
    )
    cmd = list(defn["planned_cmd"])
    stderr = f"verify-loom-desktop: UNMET_PRECONDITION: {reason}\n"
    ev, art = write_case_evidence(
        run_dir, defn["id"], cmd, {"exit_code": None, "stdout": "", "stderr": stderr}
    )
    case = {
        "id": defn["id"],
        "feature": defn["feature"],
        "entry_point": defn["entry_point"],
        "mode": defn["mode"],
        "milestone": "m5",
        "status": "UNMET_PRECONDITION",
        "command": cmd,
        "exit_code": None,
        "expected_exit_code": defn["expected_exit_code"],
        "expected_error_code": defn["expected_error_code"],
        "observed_error_codes": [],
        "reason": reason,
        "evidence_dir": ev,
        "artifacts": art,
    }
    if defn.get("requires_drop_balance"):
        case["requires_drop_balance"] = True
    return case


def _skipped_case(
    defn: dict[str, Any], reason: str, run_dir: Path
) -> dict[str, Any]:
    cmd = list(defn["planned_cmd"])
    stderr = f"verify-loom-desktop: SKIPPED_ENV: {reason}\n"
    ev, art = write_case_evidence(
        run_dir, defn["id"], cmd, {"exit_code": None, "stdout": "", "stderr": stderr}
    )
    case = {
        "id": defn["id"],
        "feature": defn["feature"],
        "entry_point": defn["entry_point"],
        "mode": defn["mode"],
        "milestone": "m5",
        "status": "SKIPPED_ENV",
        "command": cmd,
        "exit_code": None,
        "expected_exit_code": defn["expected_exit_code"],
        "expected_error_code": defn["expected_error_code"],
        "observed_error_codes": [],
        "reason": reason,
        "evidence_dir": ev,
        "artifacts": art,
    }
    if defn.get("requires_drop_balance"):
        case["requires_drop_balance"] = True
    return case


# Case executors are wired per M5 delivery wave. A missing executor fails the
# case instead of guessing, so no case can report PASS without a real recipe.
M5_EXECUTORS: dict[str, Callable[[dict[str, Any], dict[str, Any]], dict[str, Any]]] = {}


def run_m5_case(defn: dict[str, Any], ctx: dict[str, Any]) -> dict[str, Any]:
    run_dir: Path = ctx["run_dir"]
    doctor_data: dict[str, Any] = ctx["doctor"]
    if not ctx.get("m5_ready"):
        return _gated_case(defn, doctor_data, run_dir)

    requires_env = defn.get("requires_env")
    if requires_env == "windows" and os.name != "nt":
        return _skipped_case(
            defn,
            "host is non-Windows; Windows PE --subsystem selection requires Windows",
            run_dir,
        )
    if requires_env == "non-windows" and os.name == "nt":
        return _skipped_case(
            defn,
            "host is Windows; non-Windows --subsystem rejection requires Linux or WSL",
            run_dir,
        )
    if requires_env == "native-webview2" and not native_ui_host_ready(doctor_data):
        return _skipped_case(
            defn,
            "native WebView2 host prerequisites missing (Windows, WebView2 Runtime, C11 ABI + vendored loader)",
            run_dir,
        )

    executor = M5_EXECUTORS.get(defn["id"])
    if executor is None:
        cmd = list(defn["planned_cmd"])
        reason = (
            "M5 compiler is ready but no executor recipe is wired for this case yet; "
            "wire it in the owning M5 wave before expecting PASS"
        )
        ev, art = write_case_evidence(
            run_dir,
            defn["id"],
            cmd,
            {"exit_code": None, "stdout": "", "stderr": f"verify-loom-desktop: FAIL: {reason}\n"},
        )
        case = {
            "id": defn["id"],
            "feature": defn["feature"],
            "entry_point": defn["entry_point"],
            "mode": defn["mode"],
            "milestone": "m5",
            "status": "FAIL",
            "command": cmd,
            "exit_code": None,
            "expected_exit_code": defn["expected_exit_code"],
            "expected_error_code": defn["expected_error_code"],
            "observed_error_codes": [],
            "reason": reason,
            "evidence_dir": ev,
            "artifacts": art,
        }
        if defn.get("requires_drop_balance"):
            case["requires_drop_balance"] = True
        return case
    return executor(defn, ctx)


def run_feature_cases(feature: str, ctx: dict[str, Any]) -> list[dict[str, Any]]:
    return [run_m5_case(d, ctx) for d in FEATURE_BY_NAME.get(feature, [])]


def cmd_doctor(args: argparse.Namespace) -> int:
    data = run_doctor_probe(args.loomc)
    if args.json:
        print(json.dumps(data, indent=2))
    else:
        print(f"verify-loom-desktop doctor: {'OK' if data['ok'] else 'FAILED'}")
        print(f"  git: {data['git']['commit']} (dirty={data['git']['dirty']})")
        print(
            f"  loomc: {data['loomc_path']} (exists={data['loomc_exists']}, "
            f"stale={data['stale_binary']}, fingerprint_match={data['fingerprint_match']})"
        )
        print(
            f"  version: {data['loomc_version']} (active_milestone={data['active_milestone']}, "
            f"required={data['required_milestone']}, m5_compiler_ready={data['m5_compiler_ready']})"
        )
        print(
            f"  checkout_fp: {data['checkout_source_fingerprint'][:16]}  "
            f"binary_fp: {data['binary_source_fingerprint'][:16] or 'none'}"
        )
        hp = data["host_probes"]
        wv = hp["webview2_runtime"]
        sdk = hp["webview2_sdk"]
        w32 = hp["win32_sdk"]
        wsl = hp["wsl_gcc"]
        br = hp["browser_and_python"]
        print(
            f"  webview2_runtime: installed={wv['installed']} version={wv['version']} "
            f"binaries={len(wv['binaries'])}"
        )
        print(
            f"  webview2_sdk: header_found={sdk['header_found']} loader_hits={len(sdk['loader_paths'])} "
            f"vendored_in_repo={sdk['sdk_ready_in_repo']}"
        )
        print(
            f"  win32_sdk: found={w32['found']} vcvars64={w32['vcvars64_path']} "
            f"cl_version={w32['cl_version'] or 'n/a'}"
        )
        print(
            f"  wsl_gcc: available={wsl['available']} ({wsl['version'][:60]})"
        )
        print(
            f"  edge: {br['edge_path']} version={br['edge_version']}; "
            f"playwright_module={br['playwright_module']} cli={bool(br['playwright_cli'])}"
        )
        print(f"  host_support_ok: {data['host_support_ok']}")
        print(f"  skill_structure: ok={data['skill_structure']['ok']}")
        for err in data["skill_structure"]["errors"]:
            print(f"    - {err}")
    return 0 if data["ok"] else 1


def cmd_run_feature(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom-desktop: doctor check failed; run `loom_desktop_verify.py doctor` for details.", file=sys.stderr)
        return 1
    milestone = args.milestone or "m5"
    ctx = {
        "loomc": loomc,
        "doctor": doctor_data,
        "run_dir": run_dir,
        "scratch": scratch_dir,
        "run_id": run_id,
        "m5_ready": bool(doctor_data.get("m5_compiler_ready")),
    }
    cases = run_feature_cases(args.feature, ctx)
    manifest = build_manifest(
        run_id, doctor_data, milestone, cases, run_kind="feature", target_feature=args.feature
    )
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


def cmd_run_suite(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom-desktop: doctor check failed; run `loom_desktop_verify.py doctor` for details.", file=sys.stderr)
        return 1
    milestone = args.milestone or "m5"
    ctx = {
        "loomc": loomc,
        "doctor": doctor_data,
        "run_dir": run_dir,
        "scratch": scratch_dir,
        "run_id": run_id,
        "m5_ready": bool(doctor_data.get("m5_compiler_ready")),
    }
    cases: list[dict[str, Any]] = []
    for feat in EXPECTED_FEATURES:
        cases.extend(run_feature_cases(feat, ctx))
    manifest = build_manifest(run_id, doctor_data, milestone, cases, run_kind="suite")
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


# ---------------------------------------------------------------------------
# Negative self-check (12 probes against real validator & fail-closed cleanup)
# ---------------------------------------------------------------------------


def _write_synthetic_bundle(
    target_dir: Path,
    doctor_payload: dict[str, Any],
    *,
    target_feature: str = "modules-and-imports",
    case_index: int = 0,
    case_mutator: Callable[[dict[str, Any], Path], None] | None = None,
    manifest_mutator: Callable[[dict[str, Any]], None] | None = None,
) -> None:
    target_dir.mkdir(parents=True, exist_ok=True)
    (target_dir / "doctor.json").write_text(json.dumps(doctor_payload, indent=2) + "\n", encoding="utf-8")
    cases_out: list[dict[str, Any]] = []
    feature_defs = FEATURE_BY_NAME[target_feature]
    for idx, defn in enumerate(feature_defs):
        cid = defn["id"]
        cdir = target_dir / "cases" / cid
        cdir.mkdir(parents=True, exist_ok=True)
        mode = defn["mode"]
        exp_ec = defn["expected_exit_code"]
        exp_err = defn["expected_error_code"]
        cmd = list(defn["planned_cmd"])
        (cdir / "cmd.txt").write_text(" ".join(cmd) + "\n", encoding="utf-8")
        if exp_err:
            diag_json = json.dumps(
                {
                    "ok": False,
                    "diagnostics": [
                        {
                            "code": exp_err,
                            "severity": "error",
                            "message": f"synthetic {exp_err}",
                            "file": "main.lm",
                            "line": 1,
                            "column": 1,
                        }
                    ],
                }
            )
            (cdir / "stdout.txt").write_text(diag_json + "\n", encoding="utf-8")
            obs_codes = [exp_err]
        else:
            (cdir / "stdout.txt").write_text("ok\n", encoding="utf-8")
            obs_codes = []
        needs_drop = mode in ("headless-rpc", "native-webview2") or bool(defn.get("requires_drop_balance"))
        stderr_body = "[loom-trace] summary allocs=2 drops=2 live=0\n" if needs_drop else ""
        (cdir / "stderr.txt").write_text(stderr_body, encoding="utf-8")
        (cdir / "exit_code.txt").write_text(f"{exp_ec}\n", encoding="utf-8")

        artifacts: dict[str, str] = {
            "cmd.txt": f"cases/{cid}/cmd.txt",
            "stdout.txt": f"cases/{cid}/stdout.txt",
            "stderr.txt": f"cases/{cid}/stderr.txt",
            "exit_code.txt": f"cases/{cid}/exit_code.txt",
        }
        case: dict[str, Any] = {
            "id": cid,
            "feature": defn["feature"],
            "entry_point": defn["entry_point"],
            "mode": mode,
            "milestone": "m5",
            "status": "PASS",
            "command": cmd,
            "exit_code": exp_ec,
            "expected_exit_code": exp_ec,
            "expected_error_code": exp_err,
            "observed_error_codes": obs_codes,
            "reason": "synthetic control",
            "evidence_dir": f"cases/{cid}",
            "artifacts": artifacts,
        }
        if defn.get("requires_drop_balance"):
            case["requires_drop_balance"] = True
        if needs_drop:
            case["drop_balance"] = {"allocs": 2, "drops": 2, "live": 0}
        if mode in ("headless-rpc", "native-webview2"):
            snap = [{"pid": 1234, "create_time": 133800000000000000}]
            (cdir / "pids_snapshot.json").write_text(json.dumps(snap) + "\n", encoding="utf-8")
            artifacts["pids_snapshot.json"] = f"cases/{cid}/pids_snapshot.json"
            case["process_cleanup"] = {
                "spawned_pids": [1234],
                "lingering_pids_after_teardown": [],
                "teardown": "verified-handle exact-pid termination after close",
            }
        if mode == "native-webview2":
            (cdir / "dom_snapshot.txt").write_text(
                '<html><body data-ready="true">control</body></html>\n', encoding="utf-8"
            )
            (cdir / "screenshot.png").write_bytes(VALID_PNG_BYTES)
            case["ui_artifacts"] = {
                "dom_snapshot": f"cases/{cid}/dom_snapshot.txt",
                "screenshot_png": f"cases/{cid}/screenshot.png",
            }
        if case_mutator is not None and idx == case_index:
            case_mutator(case, cdir)
        cases_out.append(case)

    git_commit = doctor_payload.get("git", {}).get("commit", "test")
    loomc_ver = doctor_payload.get("loomc_version", "loomc 1.0.0-m5 (rev test, fp 0123456789abcdef)")
    manifest: dict[str, Any] = {
        "schema_version": "verify-loom-desktop/v1",
        "run_id": target_dir.name,
        "run_kind": "feature",
        "target_feature": target_feature,
        "timestamp_utc": utc_now(),
        "git_commit": git_commit,
        "loomc_version": loomc_ver,
        "milestone": "m5",
        "status": "PASS",
        "doctor_artifact": "doctor.json",
        "summary": {
            "passed": len(cases_out),
            "failed": 0,
            "skipped_env": 0,
            "unmet_precondition": 0,
        },
        "cases": cases_out,
    }
    if manifest_mutator is not None:
        manifest_mutator(manifest)
    (target_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


def cmd_self_check_negative(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom-desktop: doctor check failed; cannot run negative-control self-check.", file=sys.stderr)
        return 1

    probes_root = scratch_dir / "neg_probes"
    probes_root.mkdir(parents=True, exist_ok=True)
    m5_ready_doc = copy.deepcopy(doctor_data)
    m5_ready_doc["m5_compiler_ready"] = True
    m5_ready_doc["active_milestone"] = "m5"
    if isinstance(m5_ready_doc.get("git"), dict):
        m5_ready_doc["git"]["dirty"] = False
    m5_ready_doc["loomc_version"] = re.sub(r"-m[0-4]\b", "-m5", str(m5_ready_doc.get("loomc_version", "loomc 1.0.0-m5")))
    if isinstance(m5_ready_doc.get("loomc_doctor"), dict):
        m5_ready_doc["loomc_doctor"]["milestone"] = "m5"
        m5_ready_doc["loomc_doctor"]["ok"] = True
        if "version" in m5_ready_doc["loomc_doctor"]:
            m5_ready_doc["loomc_doctor"]["version"] = re.sub(
                r"-m[0-4]\b", "-m5", str(m5_ready_doc["loomc_doctor"]["version"])
            )

    meta_cases: list[dict[str, Any]] = []

    # Control 0: healthy feature baselines (compiler + desktop-e2e-app) must pass before mutations are trusted.
    control_dir = probes_root / "baseline-control"
    _write_synthetic_bundle(control_dir, m5_ready_doc, target_feature="modules-and-imports")
    ctrl_ok, ctrl_errs = validate_evidence_dir(control_dir)

    e2e_control_dir = probes_root / "e2e-control"
    _write_synthetic_bundle(e2e_control_dir, m5_ready_doc, target_feature="desktop-e2e-app")
    ok_nctrl, errs_nctrl = validate_evidence_dir(e2e_control_dir)
    # In desktop-e2e-app: idx 0 is m5_notes_crud_persist (headless-rpc), idx 3 is m5_notes_native_dom_png (native-webview2).

    # Probe 1: schema-incomplete manifest + unexpected extra properties.
    inc_dir = probes_root / "schema-incomplete"
    def mut_incomplete(m: dict[str, Any]) -> None:
        m["unexpected_top"] = True
        c = m["cases"][0]
        c["unexpected_case"] = 42
        for k in ("feature", "entry_point", "mode", "milestone", "command", "evidence_dir"):
            c.pop(k, None)
    _write_synthetic_bundle(inc_dir, m5_ready_doc, manifest_mutator=mut_incomplete)
    ok_inc, errs_inc = validate_evidence_dir(inc_dir)
    caught_inc = (
        ctrl_ok
        and (not ok_inc)
        and len(errs_inc) >= 8
        and any("unexpected properties" in e for e in errs_inc)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-schema-incomplete",
            "self-check-negative (schema completeness and additionalProperties: false)",
            ["validate_evidence_dir", str(inc_dir)],
            caught_inc,
            f"validator rejected missing fields and unexpected properties with {len(errs_inc)} errors"
            if caught_inc
            else f"ctrl_ok={ctrl_ok} ctrl_errs={ctrl_errs} ok={ok_inc} errs={errs_inc}",
            "\n".join(errs_inc) + "\n",
        )
    )

    # Probe 2: artifact path escape, root evidence_dir='.', and transcript file aliasing.
    outside_file = scratch_dir / "outside_secret.txt"
    outside_file.write_text("0\n", encoding="utf-8")
    esc_dir = probes_root / "path-escape"
    def mut_escape(case: dict[str, Any], cdir: Path) -> None:
        case["artifacts"]["cmd.txt"] = str(outside_file.resolve())
        case["artifacts"]["stdout.txt"] = "../outside_secret.txt"
        case["artifacts"]["stderr.txt"] = "../outside_secret.txt"
        case["artifacts"]["exit_code.txt"] = str(outside_file.resolve())
    _write_synthetic_bundle(esc_dir, m5_ready_doc, case_mutator=mut_escape)
    ok_esc, errs_esc = validate_evidence_dir(esc_dir)

    alias_dir = probes_root / "artifact-alias"
    def mut_alias(case: dict[str, Any], cdir: Path) -> None:
        case["evidence_dir"] = "."
        case["artifacts"]["stdout.txt"] = case["artifacts"]["cmd.txt"]
    _write_synthetic_bundle(alias_dir, m5_ready_doc, case_mutator=mut_alias)
    ok_alias, errs_alias = validate_evidence_dir(alias_dir)

    caught_esc = (
        ctrl_ok
        and (not ok_esc)
        and len(errs_esc) >= 4
        and (not ok_alias)
        and any("must equal 'cases/" in e for e in errs_alias)
        and any("aliases" in e for e in errs_alias)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-artifact-path-escape",
            "self-check-negative (artifact path confinement, evidence_dir binding, anti-aliasing)",
            ["validate_evidence_dir", str(esc_dir), str(alias_dir)],
            caught_esc,
            "validator blocked absolute/'..' escapes, evidence_dir='.', and transcript file aliasing"
            if caught_esc
            else f"esc={errs_esc}; alias={errs_alias}",
            "\n".join(errs_esc + errs_alias) + "\n",
        )
    )

    # Probe 3: PASS oracle contradictions (exit mismatch, null exit/expected_exit, fabricated error code).
    contra_dir = probes_root / "pass-exit-contradiction"
    def mut_contra(case: dict[str, Any], cdir: Path) -> None:
        case["exit_code"] = 0
        case["expected_exit_code"] = 102
        (cdir / "exit_code.txt").write_text("0\n", encoding="utf-8")
    _write_synthetic_bundle(contra_dir, m5_ready_doc, case_mutator=mut_contra)
    ok_contra, errs_contra = validate_evidence_dir(contra_dir)

    null_ec_dir = probes_root / "pass-null-exit"
    def mut_null_ec(case: dict[str, Any], cdir: Path) -> None:
        case["exit_code"] = 0
        case["expected_exit_code"] = None
    _write_synthetic_bundle(null_ec_dir, m5_ready_doc, case_mutator=mut_null_ec)
    ok_null_ec, errs_null_ec = validate_evidence_dir(null_ec_dir)

    fake_err_dir = probes_root / "pass-fake-error-code"
    def mut_fake_err(case: dict[str, Any], cdir: Path) -> None:
        # case index 1 is m5_mod_cycle_e0601 (expects E0601); wipe stdout/stderr so E0601 is unbacked.
        (cdir / "stdout.txt").write_text("", encoding="utf-8")
        (cdir / "stderr.txt").write_text("", encoding="utf-8")
    _write_synthetic_bundle(fake_err_dir, m5_ready_doc, case_index=1, case_mutator=mut_fake_err)
    ok_ferr, errs_ferr = validate_evidence_dir(fake_err_dir)

    caught_contra = (
        ctrl_ok
        and (not ok_contra)
        and any("contradicts expected_exit_code" in e for e in errs_contra)
        and (not ok_null_ec)
        and any("concrete integer expected_exit_code" in e for e in errs_null_ec)
        and (not ok_ferr)
        and any("not found in stdout.txt/stderr.txt" in e for e in errs_ferr)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-pass-exit-contradiction",
            "self-check-negative (PASS oracle mismatch, null expected_exit_code, unbacked error code)",
            ["validate_evidence_dir", str(contra_dir), str(null_ec_dir), str(fake_err_dir)],
            caught_contra,
            "validator rejected PASS exit mismatch, null expected_exit_code, and unbacked error codes"
            if caught_contra
            else f"contra={errs_contra}; null_ec={errs_null_ec}; ferr={errs_ferr}",
            "\n".join(errs_contra + errs_null_ec + errs_ferr) + "\n",
        )
    )

    # Probe 4: PASS native-webview2 UI evidence (missing ui, empty DOM, fake PNG, bad CRC, bad zlib, bad dims).
    missing_ui_dir = probes_root / "native-missing-ui"
    def mut_missing_ui(case: dict[str, Any], cdir: Path) -> None:
        case.pop("ui_artifacts", None)
    _write_synthetic_bundle(
        missing_ui_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_missing_ui
    )
    ok_miss, errs_miss = validate_evidence_dir(missing_ui_dir)

    fake_png_dir = probes_root / "native-fake-png"
    def mut_fake_png(case: dict[str, Any], cdir: Path) -> None:
        (cdir / "screenshot.png").write_bytes(b"this is not a png file\n")
        (cdir / "dom_snapshot.txt").write_text("   \n", encoding="utf-8")
    _write_synthetic_bundle(
        fake_png_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_fake_png
    )
    ok_fake, errs_fake = validate_evidence_dir(fake_png_dir)

    bad_zlib_dir = probes_root / "native-bad-zlib-png"
    def mut_bad_zlib(case: dict[str, Any], cdir: Path) -> None:
        bad_png = (
            PNG_SIGNATURE
            + _png_chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 2, 0, 0, 0))
            + _png_chunk(b"IDAT", b"not-zlib-at-all")
            + _png_chunk(b"IEND", b"")
        )
        (cdir / "screenshot.png").write_bytes(bad_png)
    _write_synthetic_bundle(
        bad_zlib_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_bad_zlib
    )
    ok_zlib, errs_zlib = validate_evidence_dir(bad_zlib_dir)

    bad_dims_dir = probes_root / "native-bad-dims-png"
    def mut_bad_dims(case: dict[str, Any], cdir: Path) -> None:
        # 64x64 header with only 32x32 scanlines
        raw_32 = b"".join(b"\x00" + (b"\x00\x00\x00" * 32) for _ in range(32))
        bad_png = (
            PNG_SIGNATURE
            + _png_chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
            + _png_chunk(b"IDAT", zlib.compress(raw_32))
            + _png_chunk(b"IEND", b"")
        )
        (cdir / "screenshot.png").write_bytes(bad_png)
    _write_synthetic_bundle(
        bad_dims_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_bad_dims
    )
    ok_dims, errs_dims = validate_evidence_dir(bad_dims_dir)

    bomb_png_dir = probes_root / "native-png-bomb"
    def mut_bomb_png(case: dict[str, Any], cdir: Path) -> None:
        # 6144x6144 RGBA16 declares 288 MiB & 37.7M pixels — must be rejected before inflating.
        tiny_idat = zlib.compress(b"\x00" * 1024)
        bomb_png = (
            PNG_SIGNATURE
            + _png_chunk(b"IHDR", struct.pack(">IIBBBBB", 6144, 6144, 16, 6, 0, 0, 0))
            + _png_chunk(b"IDAT", tiny_idat)
            + _png_chunk(b"IEND", b"")
        )
        (cdir / "screenshot.png").write_bytes(bomb_png)
    _write_synthetic_bundle(
        bomb_png_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_bomb_png
    )
    ok_bomb, errs_bomb = validate_evidence_dir(bomb_png_dir)

    caught_ui = (
        ok_nctrl
        and (not ok_miss)
        and any("ui_artifacts" in e for e in errs_miss)
        and (not ok_fake)
        and any("not a valid PNG" in e for e in errs_fake)
        and any("is empty" in e for e in errs_fake)
        and (not ok_zlib)
        and any("zlib decompression failed" in e for e in errs_zlib)
        and (not ok_dims)
        and any("decompressed IDAT length" in e for e in errs_dims)
        and (not ok_bomb)
        and any("exceeds cap" in e for e in errs_bomb)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-native-ui-evidence",
            "self-check-negative (native WebView2 DOM+PNG structure, zlib, scanline size, and bomb cap)",
            ["validate_evidence_dir", str(fake_png_dir), str(bad_zlib_dir), str(bad_dims_dir), str(bomb_png_dir)],
            caught_ui,
            "native control passed; validator rejected missing UI, empty DOM, fake PNG, corrupt IDAT zlib, dimension mismatch, and 6144x6144 bomb"
            if caught_ui
            else f"nctrl={ok_nctrl} {errs_nctrl}; miss={errs_miss}; fake={errs_fake}; zlib={errs_zlib}; dims={errs_dims}; bomb={errs_bomb}",
            "\n".join(errs_miss + errs_fake + errs_zlib + errs_dims + errs_bomb) + "\n",
        )
    )

    # Probe 5: PASS runtime process_cleanup (lingering PID, duplicate PIDs, missing pc, unbacked PIDs).
    leak_dir = probes_root / "lingering-pid"
    def mut_leak(case: dict[str, Any], cdir: Path) -> None:
        case["process_cleanup"]["lingering_pids_after_teardown"] = [424242]
        case["process_cleanup"]["spawned_pids"] = [1234, 1234]
    _write_synthetic_bundle(
        leak_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=3, case_mutator=mut_leak
    )
    ok_leak, errs_leak = validate_evidence_dir(leak_dir)

    missing_pc_dir = probes_root / "missing-process-cleanup"
    def mut_missing_pc(case: dict[str, Any], cdir: Path) -> None:
        case.pop("process_cleanup", None)
    _write_synthetic_bundle(
        missing_pc_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_missing_pc
    )
    ok_mpc, errs_mpc = validate_evidence_dir(missing_pc_dir)

    fab_pid_dir = probes_root / "fabricated-pids"
    def mut_fab_pid(case: dict[str, Any], cdir: Path) -> None:
        case["process_cleanup"]["spawned_pids"] = [999999]
    _write_synthetic_bundle(
        fab_pid_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_fab_pid
    )
    ok_fab, errs_fab = validate_evidence_dir(fab_pid_dir)

    dup_snap_dir = probes_root / "duplicate-snapshot-pids"
    def mut_dup_snap(case: dict[str, Any], cdir: Path) -> None:
        dup_snap = [{"pid": 1234, "create_time": 111}, {"pid": 1234, "create_time": 222}]
        (cdir / "pids_snapshot.json").write_text(json.dumps(dup_snap) + "\n", encoding="utf-8")
    _write_synthetic_bundle(
        dup_snap_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_dup_snap
    )
    ok_dsnap, errs_dsnap = validate_evidence_dir(dup_snap_dir)

    caught_leak = (
        ok_nctrl
        and (not ok_leak)
        and any("lingering_pids_after_teardown" in e for e in errs_leak)
        and any("duplicate PIDs" in e for e in errs_leak)
        and (not ok_mpc)
        and any("missing required process_cleanup" in e for e in errs_mpc)
        and (not ok_fab)
        and any("pids_snapshot.json PIDs" in e for e in errs_fab)
        and (not ok_dsnap)
        and any("duplicate PID entries" in e for e in errs_dsnap)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-lingering-pid",
            "self-check-negative (required process_cleanup, zero-orphan teardown, unique pids_snapshot.json parity)",
            ["validate_evidence_dir", str(leak_dir), str(missing_pc_dir), str(fab_pid_dir), str(dup_snap_dir)],
            caught_leak,
            "validator rejected lingering PIDs, duplicate PIDs, omitted process_cleanup, fabricated PIDs, and duplicate snapshot PIDs"
            if caught_leak
            else f"leak={errs_leak}; mpc={errs_mpc}; fab={errs_fab}; dsnap={errs_dsnap}",
            "\n".join(errs_leak + errs_mpc + errs_fab + errs_dsnap) + "\n",
        )
    )

    # Probe 6: PASS manifest with unready doctor OR internally forged/dirty doctor.json.
    unready_dir = probes_root / "pass-unready-doctor"
    _write_synthetic_bundle(unready_dir, doctor_data)
    ok_unready, errs_unready = validate_evidence_dir(unready_dir)

    forged_doc = copy.deepcopy(m5_ready_doc)
    forged_doc["loomc_doctor"]["milestone"] = "m4"
    forged_doc["loomc_doctor"]["version"] = "1.0.0-m4"
    forged_doc["loomc_doctor"]["git_rev"] = "deadbee"
    forged_doc["loomc_doctor"]["ok"] = False
    forged_doc["loomc_doctor"]["source_fingerprint"] = "deadbeef" * 8
    forged_doc["git"]["commit"] = "aaaaaaa"
    forged_doc["git"]["dirty"] = True
    forged_dir = probes_root / "pass-forged-doctor"
    def mut_forged_manifest(m: dict[str, Any]) -> None:
        m["git_commit"] = "bbbbbbb"
    _write_synthetic_bundle(forged_dir, forged_doc, manifest_mutator=mut_forged_manifest)
    ok_forged, errs_forged = validate_evidence_dir(forged_dir)

    caught_doc = (
        ctrl_ok
        and (not ok_unready)
        and any("m5_compiler_ready" in e for e in errs_unready)
        and (not ok_forged)
        and any("doctor.loomc_doctor.ok" in e for e in errs_forged)
        and any("doctor.loomc_doctor.milestone" in e for e in errs_forged)
        and any("doctor.loomc_doctor.version" in e for e in errs_forged)
        and any("doctor.loomc_doctor.git_rev" in e for e in errs_forged)
        and any("doctor.git.dirty == false" in e for e in errs_forged)
        and any("doctor fingerprints" in e for e in errs_forged)
        and any("doctor.git.commit" in e for e in errs_forged)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-pass-with-unready-doctor",
            "self-check-negative (PASS doctor prerequisite, inner version/git_rev, clean git.dirty)",
            ["validate_evidence_dir", str(unready_dir), str(forged_dir)],
            caught_doc,
            "validator rejected m4 doctor, dirty checkout, and internally contradictory forged doctor.json"
            if caught_doc
            else f"unready={errs_unready}; forged={errs_forged}",
            "\n".join(errs_unready + errs_forged) + "\n",
        )
    )

    # Probe 7: unhashable enum values (list/dict) + boolean-as-int must produce structured errors.
    unhash_dir = probes_root / "unhashable-enum"
    def mut_unhash_case(case: dict[str, Any], cdir: Path) -> None:
        case["mode"] = {"bad": "dict"}
        case["status"] = ["PASS"]
        case["exit_code"] = True
        case["drop_balance"] = {"allocs": True, "drops": False, "live": 0}
    def mut_unhash_manifest(m: dict[str, Any]) -> None:
        m["milestone"] = ["m5"]
    _write_synthetic_bundle(
        unhash_dir, m5_ready_doc, case_mutator=mut_unhash_case, manifest_mutator=mut_unhash_manifest
    )
    try:
        ok_unh, errs_unh = validate_evidence_dir(unhash_dir)
        caught_unh = (
            ctrl_ok
            and (not ok_unh)
            and any("manifest.milestone" in e for e in errs_unh)
            and any("invalid mode" in e for e in errs_unh)
            and any("exit_code must be integer or null" in e for e in errs_unh)
        )
        unh_out = "\n".join(errs_unh) + "\n"
        unh_detail = (
            "validator rejected list milestone, dict mode/status, and boolean-as-int without TypeError"
            if caught_unh
            else f"control_ok={ctrl_ok} ok={ok_unh} errs={errs_unh}"
        )
    except Exception as exc:  # noqa: BLE001
        caught_unh = False
        unh_out = f"unhandled exception: {type(exc).__name__}: {exc}\n"
        unh_detail = f"validator raised {type(exc).__name__}: {exc}"
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-unhashable-enum-no-traceback",
            "self-check-negative (unhashable enum and boolean-as-int safety)",
            ["validate_evidence_dir", str(unhash_dir)],
            caught_unh,
            unh_detail,
            unh_out,
        )
    )

    # Probe 8: missing, unbalanced, or stderr-contradicted drop_balance.
    missing_drop_dir = probes_root / "drop-missing"
    def mut_missing_drop(case: dict[str, Any], cdir: Path) -> None:
        case.pop("drop_balance", None)
    _write_synthetic_bundle(
        missing_drop_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_missing_drop
    )
    ok_mdrop, errs_mdrop = validate_evidence_dir(missing_drop_dir)

    contra_drop_dir = probes_root / "drop-stderr-mismatch"
    def mut_contra_drop(case: dict[str, Any], cdir: Path) -> None:
        (cdir / "stderr.txt").write_text("[loom-trace] summary allocs=5 drops=2 live=3\n", encoding="utf-8")
    _write_synthetic_bundle(
        contra_drop_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_contra_drop
    )
    ok_cdrop, errs_cdrop = validate_evidence_dir(contra_drop_dir)

    empty_trace_dir = probes_root / "drop-empty-stderr"
    def mut_empty_trace(case: dict[str, Any], cdir: Path) -> None:
        (cdir / "stderr.txt").write_text("", encoding="utf-8")
    _write_synthetic_bundle(
        empty_trace_dir, m5_ready_doc, target_feature="desktop-e2e-app", case_index=0, case_mutator=mut_empty_trace
    )
    ok_edrop, errs_edrop = validate_evidence_dir(empty_trace_dir)

    caught_drop = (
        ok_nctrl
        and (not ok_mdrop)
        and any("missing required drop_balance" in e for e in errs_mdrop)
        and (not ok_cdrop)
        and any("contradicts stderr.txt" in e for e in errs_cdrop)
        and (not ok_edrop)
        and any("stderr.txt missing [loom-trace] summary" in e for e in errs_edrop)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-drop-balance",
            "self-check-negative (drop balance live=0 and stderr.txt cross-check)",
            ["validate_evidence_dir", str(contra_drop_dir), str(empty_trace_dir)],
            caught_drop,
            "validator rejected missing drop_balance, missing stderr trace, and stderr/manifest contradiction"
            if caught_drop
            else f"mdrop={errs_mdrop}; cdrop={errs_cdrop}; edrop={errs_edrop}",
            "\n".join(errs_mdrop + errs_cdrop + errs_edrop) + "\n",
        )
    )

    # Probe 9: PASS crash/panic/token-leak across all channels & shapes rejected; honest FAIL crash accepted.
    pass_crash_dir = probes_root / "pass-crash-panic"
    def mut_pass_crash(case: dict[str, Any], cdir: Path) -> None:
        case["exit_code"] = 101
        case["entry_point"] = "probe?token=0123456789abcdef0123456789abcdef"
        case["command"] = ["curl", "-H", "X-Loom-Token: 0123456789abcdef0123456789abcdef"]
        case["reason"] = "Authorization: Bearer 0123456789abcdef0123456789abcdef"
        (cdir / "cmd.txt").write_text("curl -H X-Loom-Token%3A 0123456789abcdef0123456789abcdef\n", encoding="utf-8")
        (cdir / "exit_code.txt").write_text("101\n", encoding="utf-8")
        (cdir / "stderr.txt").write_text(
            "token=0123456789abcdef0123456789abcdef\nthread 'main' panicked at src/main.rs:1\n",
            encoding="utf-8",
        )
    _write_synthetic_bundle(pass_crash_dir, m5_ready_doc, case_mutator=mut_pass_crash)
    ok_pcrash, errs_pcrash = validate_evidence_dir(pass_crash_dir)

    honest_fail_dir = probes_root / "honest-fail-crash"
    def mut_honest_fail_case(case: dict[str, Any], cdir: Path) -> None:
        case["status"] = "FAIL"
        case["exit_code"] = 101
        case["reason"] = "compiler panicked with exit 101"
        (cdir / "exit_code.txt").write_text("101\n", encoding="utf-8")
        (cdir / "stderr.txt").write_text("thread 'main' panicked at src/main.rs:1\n", encoding="utf-8")
    def mut_honest_fail_manifest(m: dict[str, Any]) -> None:
        m["status"] = "FAIL"
        m["summary"] = {
            "passed": len(m["cases"]) - 1,
            "failed": 1,
            "skipped_env": 0,
            "unmet_precondition": 0,
        }
    _write_synthetic_bundle(
        honest_fail_dir,
        m5_ready_doc,
        case_mutator=mut_honest_fail_case,
        manifest_mutator=mut_honest_fail_manifest,
    )
    ok_hfail, errs_hfail = validate_evidence_dir(honest_fail_dir)

    caught_crash = (
        (not ok_pcrash)
        and any("crash exit code 101" in e for e in errs_pcrash)
        and any("Rust panic output" in e for e in errs_pcrash)
        and any("entry_point exposes RPC token" in e for e in errs_pcrash)
        and any(".reason exposes RPC token" in e for e in errs_pcrash)
        and any("cmd.txt exposes RPC token" in e for e in errs_pcrash)
        and any("stderr.txt exposes RPC token" in e for e in errs_pcrash)
        and any(".command exposes RPC token" in e for e in errs_pcrash)
        and ok_hfail
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-pass-crash-and-token-leak",
            "self-check-negative (PASS crash/panic/token rejection across all channels and shapes vs honest FAIL)",
            ["validate_evidence_dir", str(pass_crash_dir), str(honest_fail_dir)],
            caught_crash,
            "validator rejected PASS crash/panic and token leaks across entry_point/reason/command/cmd/stderr while accepting honest FAIL"
            if caught_crash
            else f"pcrash={errs_pcrash}; hfail ok={ok_hfail} errs={errs_hfail}",
            "\n".join(errs_pcrash + errs_hfail) + "\n",
        )
    )

    # Probe 10: catalog/self-check completeness, target_feature: null parity, run_id binding.
    cat_dir = probes_root / "catalog-dropped-case"
    def mut_catalog(m: dict[str, Any]) -> None:
        m["run_id"] = "wrong-run-id"
        m["cases"] = m["cases"][:1]
        m["summary"]["passed"] = 1
    _write_synthetic_bundle(cat_dir, m5_ready_doc, manifest_mutator=mut_catalog)
    ok_cat, errs_cat = validate_evidence_dir(cat_dir)

    forged_sc_dir = probes_root / "forged-self-check"
    def mut_forged_sc(m: dict[str, Any]) -> None:
        m["run_kind"] = "self-check"
        m["target_feature"] = None
        c = m["cases"][0]
        c["id"] = "fake-meta-probe"
        c["feature"] = "verify-harness-meta"
        c["mode"] = "meta"
        c["evidence_dir"] = "cases/fake-meta-probe"
        m["cases"] = [c]
        m["summary"]["passed"] = 1
    _write_synthetic_bundle(forged_sc_dir, doctor_data, manifest_mutator=mut_forged_sc)
    ok_fsc, errs_fsc = validate_evidence_dir(forged_sc_dir)

    bad_rids_rejected = True
    for bad_rid in (".", "..", "CON", "con.txt", "NUL", "../evil", "-bad", "bad."):
        try:
            validate_run_id(bad_rid)
            bad_rids_rejected = False
        except ValueError:
            pass
    caught_cat = (
        ctrl_ok
        and bad_rids_rejected
        and (not ok_cat)
        and any("does not match run directory name" in e for e in errs_cat)
        and any("missing required catalog cases" in e for e in errs_cat)
        and (not ok_fsc)
        and any("target_feature must be omitted" in e for e in errs_fsc)
        and any("missing canonical negative-control probes" in e for e in errs_fsc)
        and any("unknown probe IDs" in e for e in errs_fsc)
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-catalog-and-run-id",
            "self-check-negative (catalog/self-check completeness, target_feature parity, run_id validation)",
            ["validate_evidence_dir", str(cat_dir), str(forged_sc_dir)],
            caught_cat,
            "validator rejected dropped catalog cases, forged self-check probes, target_feature=null, run_id mismatch, and reserved run-ids"
            if caught_cat
            else f"bad_rids_rejected={bad_rids_rejected}; cat={errs_cat}; fsc={errs_fsc}",
            "\n".join(errs_cat + errs_fsc) + "\n",
        )
    )

    # Probe 11: fail-closed cleanup refuses unverified PIDs (bare int, missing/null create_time, corrupt JSON)
    # and preserves scratch dir so pids.json is not lost.
    fc_root = probes_root / "cleanup-fail-closed"
    fc_scratch = fc_root / "scratch"
    fc_artifacts = fc_root / "artifacts"
    fc_results: list[bool] = []
    fc_logs: list[str] = []
    for sub_id, payload in (
        ("bare-int", json.dumps([os.getpid()])),
        ("null-ctime", json.dumps([{"pid": os.getpid(), "create_time": None}])),
        ("corrupt-json", "{not valid json"),
    ):
        sdir = fc_scratch / f"loom-desktop-verify-{sub_id}"
        sdir.mkdir(parents=True, exist_ok=True)
        (sdir / "pids.json").write_text(payload + "\n", encoding="utf-8")
        adir = fc_artifacts / sub_id
        adir.mkdir(parents=True, exist_ok=True)
        (adir / "manifest.json").write_text('{"ok": true}\n', encoding="utf-8")
        rc_fc, msgs_fc = cleanup_run(sub_id, scratch_root=fc_scratch, artifacts_root=fc_artifacts)
        # Process is still alive (we're still running!), exit code must be 1, scratch dir preserved.
        ok_sub = rc_fc == 1 and sdir.is_dir() and (sdir / "pids.json").is_file()
        fc_results.append(ok_sub)
        fc_logs.extend(msgs_fc)
    caught_fc = all(fc_results)
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-cleanup-fail-closed-pid",
            "self-check-negative (fail-closed PID verification refuses bare/null create_time and preserves scratch)",
            ["cleanup_run", "bare-int", "null-ctime", "corrupt-json"],
            caught_fc,
            "cleanup refused bare-int, null create_time, and corrupt pids.json without killing PID and preserved scratch"
            if caught_fc
            else f"fc_results={fc_results} logs={fc_logs}",
            "\n".join(fc_logs) + "\n",
        )
    )

    # Probe 12: cleanup preserves evidence, guards PID create_time mismatch, and fails on missing manifest.
    clean_root = probes_root / "cleanup-probe"
    clean_scratch = clean_root / "scratch"
    clean_artifacts = clean_root / "artifacts"
    keep_scratch = clean_scratch / "loom-desktop-verify-keep"
    (keep_scratch / "profile").mkdir(parents=True, exist_ok=True)
    (keep_scratch / "profile" / "data.txt").write_text("temp\n", encoding="utf-8")
    if os.name == "nt" or Path("/proc").is_dir():
        (keep_scratch / "pids.json").write_text(
            json.dumps([{"pid": os.getpid(), "create_time": 1}]) + "\n", encoding="utf-8"
        )
    keep_artifacts = clean_artifacts / "keep"
    keep_artifacts.mkdir(parents=True, exist_ok=True)
    (keep_artifacts / "manifest.json").write_text('{"sentinel": true}\n', encoding="utf-8")
    code_keep, msgs_keep = cleanup_run("keep", scratch_root=clean_scratch, artifacts_root=clean_artifacts)
    pid_guard_ok = not _pid_alive(os.getpid(), expected_create_time=1)
    keep_ok = (
        code_keep == 0
        and pid_guard_ok
        and (not keep_scratch.exists())
        and (keep_artifacts / "manifest.json").is_file()
        and (keep_artifacts / "manifest.json").read_text(encoding="utf-8") == '{"sentinel": true}\n'
    )

    lost_scratch = clean_scratch / "loom-desktop-verify-lost"
    lost_scratch.mkdir(parents=True, exist_ok=True)
    (lost_scratch / "tmp.txt").write_text("temp\n", encoding="utf-8")
    code_lost, msgs_lost = cleanup_run("lost", scratch_root=clean_scratch, artifacts_root=clean_artifacts)
    lost_caught = code_lost == 1 and any("evidence manifest missing" in m for m in msgs_lost)
    caught_cleanup = keep_ok and lost_caught
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-cleanup-evidence-loss",
            "self-check-negative (cleanup preserves manifest, detects missing evidence, guards PID create_time)",
            ["cleanup_run", "keep", "lost"],
            caught_cleanup,
            "cleanup preserved manifest.json, refused mismatched create_time PID, and failed loudly for missing manifest"
            if caught_cleanup
            else f"keep_ok={keep_ok} pid_guard_ok={pid_guard_ok} code_keep={code_keep} msgs_keep={msgs_keep}; lost_caught={lost_caught} code_lost={code_lost} msgs_lost={msgs_lost}",
            "\n".join(msgs_keep + msgs_lost) + "\n",
        )
    )

    manifest = build_manifest(run_id, doctor_data, "m5", meta_cases, run_kind="self-check")
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def cmd_check_evidence(args: argparse.Namespace) -> int:
    run_dir = Path(args.run_dir)
    if not run_dir.is_absolute():
        run_dir = (REPO_ROOT / run_dir).resolve()
    ok, errs = validate_evidence_dir(run_dir)
    if ok:
        print(f"check-evidence [OK]: {run_dir}")
        return 0
    print(f"check-evidence [FAIL]: {run_dir}")
    for e in errs:
        print(f"  - {e}")
    return 1


def cmd_cleanup(args: argparse.Namespace) -> int:
    code, messages = cleanup_run(args.run_id)
    for msg in messages:
        if "FAIL" in msg:
            print(msg, file=sys.stderr)
        else:
            print(msg)
    return code


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="loom_desktop_verify.py", description="Loom M5 desktop end-to-end verification runner"
    )
    sub = p.add_subparsers(dest="command", required=True)

    p_doc = sub.add_parser("doctor", help="Read-only host, loomc, and skill structure probe")
    p_doc.add_argument("--json", action="store_true", help="Emit JSON output")
    p_doc.add_argument("--loomc", default=None, help="Explicit path to loomc binary")
    p_doc.set_defaults(func=cmd_doctor)

    p_feat = sub.add_parser("run-feature", help="Run one mapped desktop feature and record evidence")
    p_feat.add_argument("feature", choices=EXPECTED_FEATURES)
    p_feat.add_argument("--milestone", choices=["m5", "all"], default=None)
    p_feat.add_argument("--run-id", default=None)
    p_feat.add_argument("--loomc", default=None)
    p_feat.set_defaults(func=cmd_run_feature)

    p_suite = sub.add_parser("run-suite", help="Run all mapped M5 desktop features")
    p_suite.add_argument("--milestone", choices=["m5", "all"], default=None)
    p_suite.add_argument("--run-id", default=None)
    p_suite.add_argument("--loomc", default=None)
    p_suite.set_defaults(func=cmd_run_suite)

    p_neg = sub.add_parser("self-check-negative", help="Prove the validator and cleanup catch twelve injected defects")
    p_neg.add_argument("--run-id", default=None)
    p_neg.add_argument("--loomc", default=None)
    p_neg.set_defaults(func=cmd_self_check_negative)

    p_chk = sub.add_parser("check-evidence", help="Validate an evidence bundle against the desktop schema")
    p_chk.add_argument("run_dir", help="Path to artifacts/verify-loom-desktop/<run-id>")
    p_chk.set_defaults(func=cmd_check_evidence)

    p_cln = sub.add_parser("cleanup", help="Terminate exact tracked PIDs, remove scratch, preserve evidence")
    p_cln.add_argument("run_id", help="Run ID to clean up")
    p_cln.set_defaults(func=cmd_cleanup)

    return p


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    try:
        return args.func(args)
    except ValueError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
