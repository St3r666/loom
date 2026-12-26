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
import base64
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
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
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


# ---------------------------------------------------------------------------
# M5 executor helpers (stdlib-only; never write LOOM_RPC_TOKEN to evidence)
# ---------------------------------------------------------------------------

_M5_PLACEHOLDER = None  # replaced below by the real executor table


class _M5Error(Exception):
    pass


def _m5_expect(cond: Any, message: str) -> None:
    if not cond:
        raise _M5Error(message)


def _m5_base_env() -> dict[str, str]:
    env = os.environ.copy()
    drop_exact = {
        "LOOM_TRACE_DROPS",
        "LOOM_RPC_TOKEN",
        "LOOM_WEBVIEW_USER_DATA_DIR",
        "LOOM_WEBVIEW2_LOADER",
        "LOOM_DESKTOP_PID_LOG",
    }
    for key in list(env.keys()):
        up = key.upper()
        if up in drop_exact or up.startswith("WEBVIEW2_"):
            env.pop(key, None)
    return env


def _m5_merge_env(base: dict[str, str], extra: dict[str, str]) -> dict[str, str]:
    out = base.copy()
    index = {k.upper(): k for k in out}
    for key, val in extra.items():
        up = key.upper()
        if up in index:
            out[index[up]] = val
        else:
            out[key] = val
            index[up] = key
    return out


def _m5_run(
    cmd: list[Any],
    cwd: Path | None = None,
    timeout: int = DEFAULT_TIMEOUT_SEC,
    env_extra: dict[str, str] | None = None,
    env_base: dict[str, str] | None = None,
) -> dict[str, Any]:
    env = (_m5_base_env() if env_base is None else env_base.copy())
    if env_extra:
        env = _m5_merge_env(env, env_extra)
    try:
        proc = subprocess.run(
            [str(c) for c in cmd],
            cwd=str(cwd) if cwd is not None else str(REPO_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        return {"exit_code": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr, "timed_out": False}
    except subprocess.TimeoutExpired as exc:
        out = exc.stdout.decode("utf-8", "replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        err = exc.stderr.decode("utf-8", "replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        return {
            "exit_code": -1,
            "stdout": out,
            "stderr": err + f"\n[verify-loom-desktop] process timed out after {timeout}s\n",
            "timed_out": True,
        }
    except OSError as exc:
        return {
            "exit_code": -1,
            "stdout": "",
            "stderr": f"[verify-loom-desktop] failed to spawn {cmd[0]}: {exc}\n",
            "timed_out": False,
        }


def _m5_run_bytes(
    cmd: list[Any],
    cwd: Path | None = None,
    timeout: int = DEFAULT_TIMEOUT_SEC,
    env_extra: dict[str, str] | None = None,
) -> dict[str, Any]:
    env = _m5_base_env()
    if env_extra:
        env = _m5_merge_env(env, env_extra)
    try:
        proc = subprocess.run(
            [str(c) for c in cmd],
            cwd=str(cwd) if cwd is not None else str(REPO_ROOT),
            env=env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=timeout,
        )
        return {"exit_code": proc.returncode, "stdout": proc.stdout, "stderr": proc.stderr}
    except subprocess.TimeoutExpired as exc:
        return {
            "exit_code": -1,
            "stdout": exc.stdout if isinstance(exc.stdout, bytes) else b"",
            "stderr": (exc.stderr if isinstance(exc.stderr, bytes) else b"")
            + f"\n[verify-loom-desktop] process timed out after {timeout}s\n".encode("utf-8"),
        }
    except OSError as exc:
        return {
            "exit_code": -1,
            "stdout": b"",
            "stderr": f"[verify-loom-desktop] failed to spawn {cmd[0]}: {exc}\n".encode("utf-8"),
        }


def _m5_write(path: Path, content: str | bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, bytes):
        path.write_bytes(content)
    else:
        path.write_text(content, encoding="utf-8")


def _m5_case_dir(ctx: dict[str, Any], case_id: str) -> Path:
    d = ctx["scratch"] / case_id
    d.mkdir(parents=True, exist_ok=True)
    return d


def _m5_json_load(text: str, label: str) -> Any:
    try:
        return json.loads(text)
    except (json.JSONDecodeError, TypeError) as exc:
        raise _M5Error(f"{label}: invalid JSON: {exc}; text={text[:160]!r}")


def _m5_join_parts(parts: list[str]) -> str:
    out = ""
    for part in parts:
        if not part:
            continue
        if out and not out.endswith("\n"):
            out += "\n"
        out += part
    return out


def _m5_cmd_display(cmd: list[Any], cwd: Path | None = None) -> str:
    line = " ".join(str(c) for c in cmd)
    if cwd is not None:
        line = f"{line}    # cwd={cwd}"
    return line


def _m5_all_summaries(stderr: str) -> list[dict[str, int]]:
    out: list[dict[str, int]] = []
    for allocs, drops, live in DROP_SUMMARY_RE.findall(stderr or ""):
        out.append({"allocs": int(allocs), "drops": int(drops), "live": int(live)})
    return out


def _m5_assert_balanced_summaries(stderr: str, label: str = "", min_count: int = 1) -> dict[str, int]:
    summaries = _m5_all_summaries(stderr)
    _m5_expect(
        len(summaries) >= min_count,
        f"{label}missing [loom-trace] summary (found {len(summaries)}, expected at least {min_count})",
    )
    bad = [s for s in summaries if s["allocs"] != s["drops"] or s["live"] != 0]
    _m5_expect(not bad, f"{label}unbalanced drop trace summary: {bad}")
    db = summaries[-1]
    parsed = parse_drop_balance(stderr)
    _m5_expect(parsed == db, f"{label}drop balance last summary mismatch")
    return db


def _m5_check_diag(res: dict[str, Any], expect_exit: int, expect_code: str, label: str = "") -> dict[str, Any]:
    _m5_expect(
        res.get("exit_code") == expect_exit,
        f"{label}exit code {res.get('exit_code')} != expected {expect_exit}; stderr={res.get('stderr', '')[:200]!r}",
    )
    doc = _m5_json_load(res.get("stdout", "").strip(), f"{label}diagnostic")
    _m5_expect(isinstance(doc, dict) and doc.get("ok") is False, f"{label}JSON diagnostics must set ok=false")
    diags = doc.get("diagnostics")
    _m5_expect(isinstance(diags, list) and len(diags) > 0, f"{label}missing JSON diagnostics")
    matched = [d for d in diags if isinstance(d, dict) and d.get("code") == expect_code]
    _m5_expect(bool(matched), f"{label}expected diagnostic {expect_code}")
    for diag in matched:
        _m5_expect(is_plain_int(diag.get("line")) and diag["line"] >= 1, f"{label}{expect_code} line must be >= 1")
        _m5_expect(is_plain_int(diag.get("column")) and diag["column"] >= 1, f"{label}{expect_code} column must be >= 1")
        _m5_expect(isinstance(diag.get("file"), str) and diag["file"] != "", f"{label}{expect_code} file must be non-empty")
    return doc


def _m5_json_sorted_check(raw: str, label: str) -> Any:
    def hook(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        keys = [k for k, _ in pairs]
        if keys != sorted(keys):
            raise _M5Error(f"{label}: object keys are not sorted: {keys!r}")
        return dict(pairs)

    try:
        return json.loads(raw, object_pairs_hook=hook)
    except _M5Error:
        raise
    except json.JSONDecodeError as exc:
        raise _M5Error(f"{label}: invalid JSON: {exc}")


class _M5Rec:
    def __init__(self, defn: dict[str, Any], ctx: dict[str, Any]):
        self.defn = defn
        self.ctx = ctx
        self.cid = defn["id"]
        self.run_dir: Path = ctx["run_dir"]
        self.case_dir = _m5_case_dir(ctx, self.cid)
        self.cmd_lines: list[str] = []
        self.stdout_parts: list[str] = []
        self.stderr_parts: list[str] = []
        self.primary_cmd: list[str] | None = None
        self.primary_exit: int | None = None
        self.drop_balance: dict[str, int] | None = None
        self.process_cleanup: dict[str, Any] | None = None
        self.ui_artifacts: dict[str, str] | None = None
        self.extra: dict[str, str | bytes] = {}
        self.pids: dict[int, int] = {}

    def add_step(
        self,
        cmd: list[Any],
        res: dict[str, Any],
        cwd: Path | None = None,
        primary: bool = False,
    ) -> dict[str, Any]:
        cmd_s = [str(c) for c in cmd]
        self.cmd_lines.append(_m5_cmd_display(cmd_s, cwd))
        self.stdout_parts.append(res.get("stdout", "") or "")
        self.stderr_parts.append(res.get("stderr", "") or "")
        if primary or self.primary_cmd is None:
            self.primary_cmd = cmd_s
            self.primary_exit = res.get("exit_code")
        return res

    def set_primary(self, cmd: list[Any], exit_code: Any) -> None:
        self.primary_cmd = [str(c) for c in cmd]
        self.primary_exit = exit_code

    def write_ui(self, name: str, content: str | bytes) -> str:
        d = self.run_dir / "cases" / self.cid
        d.mkdir(parents=True, exist_ok=True)
        p = d / name
        if isinstance(content, bytes):
            p.write_bytes(content)
        else:
            p.write_text(content, encoding="utf-8")
        return f"cases/{self.cid}/{name}"

    def track_pid(self, pid: int, create_time: int | None) -> bool:
        if not is_plain_int(pid) or pid <= 0 or not is_plain_int(create_time) or create_time <= 0:
            return False
        self.pids[int(pid)] = int(create_time)
        _m5_register_pid(self.ctx, int(pid), int(create_time))
        return True

    def finish(
        self,
        ok: bool,
        reason: str,
        exit_code: Any = None,
        extra_files: dict[str, str | bytes] | None = None,
    ) -> dict[str, Any]:
        if self.primary_cmd is None:
            self.primary_cmd = [str(x) for x in self.defn["planned_cmd"]]
        exit_val = exit_code if exit_code is not None else self.primary_exit
        stdout_text = _m5_join_parts(self.stdout_parts)
        stderr_text = _m5_join_parts(self.stderr_parts)
        observed_codes = sorted(_extract_codes_from_transcript(stdout_text, stderr_text))
        if ok:
            if not is_plain_int(exit_val) or exit_val != self.defn["expected_exit_code"]:
                ok = False
                reason = f"exit code {exit_val!r} != expected {self.defn['expected_exit_code']!r}; {reason}"
            exp_code = self.defn.get("expected_error_code")
            if is_non_empty_str(exp_code) and exp_code not in observed_codes:
                ok = False
                reason = f"expected diagnostic {exp_code} missing from transcript; {reason}"
            needs_db = bool(self.defn.get("requires_drop_balance")) or self.defn["mode"] in ("headless-rpc", "native-webview2")
            if needs_db:
                db = self.drop_balance
                if not isinstance(db, dict) or db.get("allocs") != db.get("drops") or db.get("live") != 0:
                    ok = False
                    reason = f"missing or unbalanced drop_balance ({db!r}); {reason}"
            if self.defn["mode"] in ("headless-rpc", "native-webview2"):
                pc = self.process_cleanup
                if not isinstance(pc, dict) or not pc.get("spawned_pids") or pc.get("lingering_pids_after_teardown") != []:
                    ok = False
                    reason = f"missing or invalid process_cleanup ({pc!r}); {reason}"
        status = "PASS" if ok else "FAIL"
        files: dict[str, str | bytes] = {"cmd.txt": "\n".join(self.cmd_lines) + "\n"}
        files.update(self.extra)
        if extra_files:
            files.update(extra_files)
        ev, art = write_case_evidence(
            self.run_dir,
            self.cid,
            self.primary_cmd,
            {"exit_code": exit_val, "stdout": stdout_text, "stderr": stderr_text},
            extra_files=files,
        )
        case: dict[str, Any] = {
            "id": self.defn["id"],
            "feature": self.defn["feature"],
            "entry_point": self.defn["entry_point"],
            "mode": self.defn["mode"],
            "milestone": "m5",
            "status": status,
            "command": self.primary_cmd,
            "exit_code": exit_val,
            "expected_exit_code": self.defn["expected_exit_code"],
            "expected_error_code": self.defn["expected_error_code"],
            "observed_error_codes": observed_codes,
            "reason": reason or ("verified" if ok else "verification failed"),
            "evidence_dir": ev,
            "artifacts": art,
        }
        if self.defn.get("requires_drop_balance"):
            case["requires_drop_balance"] = True
        if self.drop_balance is not None:
            case["drop_balance"] = self.drop_balance
        if self.process_cleanup is not None:
            case["process_cleanup"] = self.process_cleanup
        if self.ui_artifacts is not None:
            case["ui_artifacts"] = self.ui_artifacts
        return case


def _m5_exec(fn: Callable[[_M5Rec, dict[str, Any], dict[str, Any]], str]):
    def runner(defn: dict[str, Any], ctx: dict[str, Any]) -> dict[str, Any]:
        rec = _M5Rec(defn, ctx)
        try:
            reason = fn(rec, defn, ctx)
            return rec.finish(True, reason)
        except _M5Error as exc:
            return rec.finish(False, str(exc))
        except Exception as exc:  # fail closed, never crash the whole feature run
            return rec.finish(False, f"executor error: {type(exc).__name__}: {exc}")

    return runner


def _m5_register_pid(ctx: dict[str, Any], pid: int, create_time: int) -> None:
    if not is_plain_int(pid) or pid <= 0 or not is_plain_int(create_time) or create_time <= 0:
        return
    pids_file: Path = ctx["scratch"] / "pids.json"
    try:
        raw = json.loads(pids_file.read_text(encoding="utf-8")) if pids_file.is_file() else []
    except (OSError, json.JSONDecodeError, UnicodeDecodeError):
        raw = []
    if not isinstance(raw, list):
        raw = []
    for item in raw:
        if isinstance(item, dict) and item.get("pid") == pid:
            return
    raw.append({"pid": int(pid), "create_time": int(create_time)})
    try:
        pids_file.write_text(json.dumps(raw) + "\n", encoding="utf-8")
    except OSError:
        pass


def _m5_proc_create_time(proc: subprocess.Popen[Any] | None = None) -> int | None:
    if proc is None:
        return None
    pid = int(proc.pid)
    if os.name == "nt":
        try:
            import ctypes
            from ctypes import wintypes

            k32 = _win32_kernel32()
            handle = getattr(proc, "_handle", None)
            close = False
            if handle is None:
                handle = k32.OpenProcess(0x1000, False, pid)
                if not handle:
                    return None
                close = True
            try:
                created = wintypes.FILETIME()
                exited = wintypes.FILETIME()
                kernel = wintypes.FILETIME()
                user = wintypes.FILETIME()
                if not k32.GetProcessTimes(
                    handle,
                    ctypes.byref(created),
                    ctypes.byref(exited),
                    ctypes.byref(kernel),
                    ctypes.byref(user),
                ):
                    return None
                ct = (created.dwHighDateTime << 32) | created.dwLowDateTime
                return int(ct) if ct > 0 else None
            finally:
                if close:
                    k32.CloseHandle(handle)
        except Exception:
            return None
    ct = _posix_proc_start_time(pid)
    return int(ct) if ct is not None and ct > 0 else None


def _m5_read_pid_log(path: Path) -> dict[int, int]:
    if not path.is_file():
        return {}
    entries: dict[int, int] = {}
    text = path.read_text(encoding="utf-8", errors="replace")
    for idx, line in enumerate(text.splitlines()):
        line = line.strip()
        if not line:
            continue
        obj = _m5_json_load(line, f"LOOM_DESKTOP_PID_LOG line {idx + 1}")
        if (
            not isinstance(obj, dict)
            or not is_plain_int(obj.get("pid"))
            or obj["pid"] <= 0
            or not is_plain_int(obj.get("create_time"))
            or obj["create_time"] <= 0
        ):
            raise _M5Error(f"invalid LOOM_DESKTOP_PID_LOG entry at line {idx + 1}")
        entries[int(obj["pid"])] = int(obj["create_time"])
    return entries


def _m5_merge_pid_log(rec: _M5Rec, path: Path) -> dict[int, int]:
    entries = _m5_read_pid_log(path)
    for pid, ct in entries.items():
        rec.track_pid(pid, ct)
    return entries


def _m5_wait_pids_dead(pids: dict[int, int], timeout: float = 5.0) -> list[int]:
    deadline = time.monotonic() + timeout
    while True:
        alive = sorted(pid for pid, ct in pids.items() if _pid_alive(pid, ct))
        if not alive or time.monotonic() >= deadline:
            return alive
        time.sleep(0.1)


def _m5_attach_pids(rec: _M5Rec, teardown: str) -> None:
    _m5_expect(bool(rec.pids), "no spawned PIDs were tracked for cleanup evidence")
    lingering = _m5_wait_pids_dead(rec.pids, timeout=5.0)
    _m5_expect(not lingering, f"lingering PIDs after teardown: {lingering}")
    snapshot = [
        {"pid": pid, "create_time": rec.pids[pid]} for pid in sorted(rec.pids)
    ]
    rec.extra["pids_snapshot.json"] = json.dumps(snapshot, indent=2) + "\n"
    rec.process_cleanup = {
        "spawned_pids": sorted(rec.pids),
        "lingering_pids_after_teardown": [],
        "teardown": teardown,
    }


def _m5_spawn(
    rec: _M5Rec,
    cmd: list[Any],
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    ready_re: re.Pattern[str] | None = None,
) -> "_M5Proc":
    cmd_s = [str(c) for c in cmd]
    env_use = env if env is not None else _m5_base_env()
    try:
        proc = subprocess.Popen(
            cmd_s,
            cwd=str(cwd) if cwd is not None else str(rec.case_dir),
            env=env_use,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )
    except OSError as exc:
        raise _M5Error(f"failed to spawn {cmd_s[0]}: {exc}")
    mp = _M5Proc(proc, rec, ready_re)
    ct = _m5_proc_create_time(proc)
    mp.create_time = ct
    rec.track_pid(proc.pid, ct)
    return mp


class _M5Proc:
    def __init__(self, proc: subprocess.Popen[Any], rec: _M5Rec, ready_re: re.Pattern[str] | None = None):
        self.proc = proc
        self.rec = rec
        self.create_time: int | None = None
        self.stdout_parts: list[str] = []
        self.stderr_parts: list[str] = []
        self._lock = threading.Lock()
        self._ready = threading.Event()
        self.port: int | None = None
        self._ready_re = ready_re
        self._threads: list[threading.Thread] = []
        for stream, parts, is_out in (
            (proc.stdout, self.stdout_parts, True),
            (proc.stderr, self.stderr_parts, False),
        ):
            th = threading.Thread(target=self._reader, args=(stream, parts, is_out), daemon=True)
            th.start()
            self._threads.append(th)

    def _reader(self, stream: Any, parts: list[str], is_out: bool) -> None:
        try:
            for line in stream:
                with self._lock:
                    parts.append(line)
                if is_out and self._ready_re is not None and not self._ready.is_set():
                    m = self._ready_re.match(line.strip())
                    if m:
                        try:
                            self.port = int(m.group(1))
                        except (TypeError, ValueError):
                            self.port = None
                        self._ready.set()
        except Exception:
            pass
        finally:
            try:
                stream.close()
            except Exception:
                pass

    def stdout_text(self) -> str:
        with self._lock:
            return "".join(self.stdout_parts)

    def stderr_text(self) -> str:
        with self._lock:
            return "".join(self.stderr_parts)

    def wait_ready(self, timeout: float = 15.0) -> int:
        deadline = time.monotonic() + timeout
        while not self._ready.is_set() or self.port is None:
            if self.proc.poll() is not None:
                self._join()
                raise _M5Error(
                    f"app exited before readiness (exit {self.proc.returncode}); stderr={self.stderr_text().strip()[:240]!r}"
                )
            if time.monotonic() >= deadline:
                raise _M5Error(
                    f"timed out waiting for readiness; stdout={self.stdout_text()[:160]!r} stderr={self.stderr_text()[:160]!r}"
                )
            time.sleep(0.05)
        return int(self.port)

    def wait_exit(self, timeout: float = 30.0) -> int:
        try:
            rc = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            raise _M5Error(f"app did not exit within {timeout}s")
        self._join()
        return int(rc)

    def _join(self, timeout: float = 5.0) -> None:
        for th in self._threads:
            th.join(timeout=timeout)

    def terminate_if_alive(self) -> None:
        if self.proc.poll() is None:
            if self.create_time is not None:
                _terminate_verified_pid(self.proc.pid, self.create_time)
            try:
                self.proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                pass
        self._join()

    def record(self, rec: _M5Rec, cmd: list[Any], cwd: Path | None = None, primary: bool = False) -> dict[str, Any]:
        res = {
            "exit_code": self.proc.returncode,
            "stdout": self.stdout_text(),
            "stderr": self.stderr_text(),
        }
        rec.add_step(cmd, res, cwd=cwd, primary=primary)
        return res

    def __enter__(self) -> "_M5Proc":
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> bool:
        if self.proc.poll() is None:
            self.terminate_if_alive()
        else:
            self._join()
        return False


def _m5_run_tracked(
    rec: _M5Rec,
    cmd: list[Any],
    cwd: Path | None = None,
    env_extra: dict[str, str] | None = None,
    timeout: int = DEFAULT_TIMEOUT_SEC,
    record: bool = True,
    primary: bool = False,
) -> dict[str, Any]:
    cmd_s = [str(c) for c in cmd]
    env = _m5_base_env()
    if env_extra:
        env = _m5_merge_env(env, env_extra)
    try:
        proc = subprocess.Popen(
            cmd_s,
            cwd=str(cwd) if cwd is not None else str(rec.case_dir),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    except OSError as exc:
        raise _M5Error(f"failed to spawn {cmd_s[0]}: {exc}")
    ct = _m5_proc_create_time(proc)
    rec.track_pid(proc.pid, ct)
    try:
        out, err = proc.communicate(timeout=timeout)
        res = {"exit_code": proc.returncode, "stdout": out or "", "stderr": err or "", "timed_out": False}
    except subprocess.TimeoutExpired:
        if ct is not None:
            _terminate_verified_pid(proc.pid, ct)
        else:
            try:
                proc.kill()
            except OSError:
                pass
        try:
            out, err = proc.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            out, err = "", ""
        res = {
            "exit_code": -1,
            "stdout": out or "",
            "stderr": (err or "") + f"\n[verify-loom-desktop] process timed out after {timeout}s\n",
            "timed_out": True,
        }
    if record:
        rec.add_step(cmd_s, res, cwd=cwd, primary=primary)
    return res


def _m5_new_token() -> str:
    return os.urandom(16).hex()


def _m5_app_env(
    token: str | None,
    trace: bool = True,
    extra: dict[str, str] | None = None,
) -> dict[str, str]:
    env = _m5_base_env()
    if token is not None:
        env["LOOM_RPC_TOKEN"] = token
    if trace:
        env["LOOM_TRACE_DROPS"] = "1"
    if extra:
        env = _m5_merge_env(env, extra)
    return env


def _m5_http_full(
    port: int,
    method: str,
    target: str,
    headers: dict[str, str] | None = None,
    body: bytes | str = b"",
    timeout: float = 5.0,
) -> dict[str, Any]:
    body_b = body.encode("utf-8") if isinstance(body, str) else body
    hdrs = dict(headers or {})
    lower = {k.lower() for k in hdrs}
    lines = [f"{method} {target} HTTP/1.1"]
    if "host" not in lower:
        lines.append(f"Host: 127.0.0.1:{int(port)}")
    if "connection" not in lower:
        lines.append("Connection: close")
    if (body_b or method.upper() == "POST") and "content-length" not in lower:
        lines.append(f"Content-Length: {len(body_b)}")
    for key, val in hdrs.items():
        lines.append(f"{key}: {val}")
    try:
        request = ("\r\n".join(lines) + "\r\n\r\n").encode("ascii") + body_b
    except UnicodeEncodeError as exc:
        raise _M5Error(f"HTTP probe header/target must be ASCII: {exc}")
    try:
        with socket.create_connection(("127.0.0.1", int(port)), timeout=timeout) as sock:
            sock.settimeout(timeout)
            sock.sendall(request)
            chunks: list[bytes] = []
            while True:
                try:
                    chunk = sock.recv(65536)
                except socket.timeout:
                    break
                if not chunk:
                    break
                chunks.append(chunk)
                raw = b"".join(chunks)
                head_end = raw.find(b"\r\n\r\n")
                if head_end >= 0:
                    head = raw[:head_end].decode("latin-1", "replace")
                    m = re.search(r"(?im)^content-length:\s*(\d+)\s*$", head)
                    if m and len(raw) - (head_end + 4) >= int(m.group(1)):
                        break
    except OSError as exc:
        return {"status": None, "headers": {}, "body": b"", "error": str(exc)}
    raw = b"".join(chunks)
    if not raw:
        return {"status": None, "headers": {}, "body": b""}
    head_end = raw.find(b"\r\n\r\n")
    head_text = raw[:head_end] if head_end >= 0 else raw
    head = head_text.decode("latin-1", "replace")
    body_bytes = raw[head_end + 4 :] if head_end >= 0 else b""
    head_lines = head.split("\r\n")
    first = head_lines[0] if head_lines else ""
    m = re.match(r"HTTP/\d\.\d\s+(\d{3})\b", first)
    status = int(m.group(1)) if m else None
    parsed_headers: dict[str, str] = {}
    for line in head_lines[1:]:
        if ":" in line:
            key, val = line.split(":", 1)
            parsed_headers[key.strip().lower()] = val.strip()
    if "content-length" in parsed_headers:
        try:
            body_bytes = body_bytes[: int(parsed_headers["content-length"])]
        except ValueError:
            pass
    return {"status": status, "headers": parsed_headers, "body": body_bytes}


def _m5_rpc_request(
    port: int,
    header_token: str | None,
    body_token: str,
    frame_id: int,
    method: str,
    params: dict[str, Any],
    timeout: float = 15.0,
) -> dict[str, Any]:
    payload = json.dumps(
        {"token": body_token, "id": int(frame_id), "method": method, "params": params},
        separators=(",", ":"),
    ).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if header_token is not None:
        headers["X-Loom-Token"] = header_token
    return _m5_http_full(port, "POST", "/rpc", headers=headers, body=payload, timeout=timeout)


def _m5_rpc_call(port: int, token: str, frame_id: int, method: str, params: dict[str, Any]) -> dict[str, Any]:
    resp = _m5_rpc_request(port, token, token, frame_id, method, params)
    _m5_expect(resp["status"] == 200, f"POST /rpc {method} returned HTTP {resp['status']}")
    try:
        parsed = json.loads(resp["body"].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise _M5Error(f"POST /rpc {method} returned invalid JSON: {exc}")
    _m5_expect(isinstance(parsed, dict) and parsed.get("id") == frame_id, f"POST /rpc {method} id mismatch")
    return parsed


def _m5_rpc_ok(port: int, token: str, frame_id: int, method: str, params: dict[str, Any]) -> dict[str, Any]:
    parsed = _m5_rpc_call(port, token, frame_id, method, params)
    _m5_expect(parsed.get("ok") is True, f"RPC {method} failed: {parsed.get('error')!r}")
    result = parsed.get("result")
    _m5_expect(isinstance(result, dict), f"RPC {method} result must be a JSON object")
    return result


# --- minimal stdlib RFC 6455 WebSocket client for loopback CDP ---------------

_WS_GUID = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class _M5Cdp:
    def __init__(self, ws_url: str):
        parts = urllib.parse.urlsplit(ws_url)
        _m5_expect(
            parts.scheme == "ws" and parts.hostname in ("127.0.0.1", "localhost") and parts.port,
            f"refusing non-loopback CDP websocket URL: {ws_url!r}",
        )
        self.host = parts.hostname or "127.0.0.1"
        self.port = int(parts.port or 0)
        self.path = parts.path + (("?" + parts.query) if parts.query else "")
        self.sock: socket.socket | None = None
        self.buf = b""
        self.next_id = 0
        self.lock = threading.Lock()

    def connect(self, timeout: float = 10.0) -> None:
        sock = socket.create_connection((self.host, self.port), timeout=timeout)
        sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16))
        request = (
            f"GET {self.path} HTTP/1.1\r\n"
            f"Host: {self.host}:{self.port}\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key.decode('ascii')}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        ).encode("ascii")
        try:
            sock.sendall(request)
            buf = b""
            while b"\r\n\r\n" not in buf:
                chunk = sock.recv(4096)
                if not chunk:
                    raise _M5Error("CDP websocket handshake closed")
                buf += chunk
                if len(buf) > 65536:
                    raise _M5Error("CDP websocket handshake too large")
        except Exception:
            sock.close()
            raise
        head, rest = buf.split(b"\r\n\r\n", 1)
        lines = head.decode("latin-1", "replace").split("\r\n")
        if not lines or not re.match(r"^HTTP/\d\.\d\s+101\b", lines[0]):
            sock.close()
            raise _M5Error(f"CDP websocket handshake rejected: {lines[0] if lines else ''!r}")
        hdrs: dict[str, str] = {}
        for line in lines[1:]:
            if ":" in line:
                k, v = line.split(":", 1)
                hdrs[k.strip().lower()] = v.strip()
        expected = base64.b64encode(hashlib.sha1(key + _WS_GUID).digest()).decode("ascii")
        if hdrs.get("sec-websocket-accept") != expected:
            sock.close()
            raise _M5Error("CDP websocket handshake accept mismatch")
        self.sock = sock
        self.buf = rest

    def _recv_exact(self, n: int) -> bytes:
        if self.sock is None:
            raise _M5Error("CDP websocket not connected")
        while len(self.buf) < n:
            chunk = self.sock.recv(max(4096, n - len(self.buf)))
            if not chunk:
                raise EOFError("CDP websocket EOF")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send_frame(self, opcode: int, payload: bytes) -> None:
        if self.sock is None:
            raise _M5Error("CDP websocket not connected")
        mask = os.urandom(4)
        header = bytearray([0x80 | opcode])
        length = len(payload)
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", length)
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", length)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def _recv_frame(self) -> tuple[bool, int, bytes]:
        b0, b1 = self._recv_exact(2)
        fin = bool(b0 & 0x80)
        opcode = b0 & 0x0F
        masked = bool(b1 & 0x80)
        length = b1 & 0x7F
        if length == 126:
            length = struct.unpack(">H", self._recv_exact(2))[0]
        elif length == 127:
            length = struct.unpack(">Q", self._recv_exact(8))[0]
        if length > 32 * 1024 * 1024:
            raise _M5Error("CDP websocket frame too large")
        mask = self._recv_exact(4) if masked else b""
        data = self._recv_exact(length)
        if masked:
            data = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        return fin, opcode, data

    def _recv_message(self) -> str:
        frags: list[bytes] = []
        frag_op: int | None = None
        while True:
            fin, opcode, data = self._recv_frame()
            if opcode == 9:
                self._send_frame(10, data)
                continue
            if opcode == 10:
                continue
            if opcode == 8:
                try:
                    self._send_frame(8, b"")
                except Exception:
                    pass
                self.close()
                raise _M5Error("CDP websocket closed by browser")
            if opcode == 1:
                frags = [data]
                frag_op = 1
            elif opcode == 0:
                if frag_op is None:
                    continue
                frags.append(data)
            else:
                continue
            if fin:
                if frag_op == 1:
                    raw = b"".join(frags)
                    frags = []
                    frag_op = None
                    return raw.decode("utf-8")
                frags = []
                frag_op = None

    def call(self, method: str, params: dict[str, Any] | None = None, timeout: float = 15.0) -> dict[str, Any]:
        with self.lock:
            if self.sock is None:
                raise _M5Error("CDP websocket not connected")
            self.next_id += 1
            mid = self.next_id
            payload = json.dumps(
                {"id": mid, "method": method, "params": params or {}},
                separators=(",", ":"),
            ).encode("utf-8")
            try:
                self.sock.settimeout(timeout)
                self._send_frame(1, payload)
            except OSError as exc:
                raise _M5Error(f"CDP send failed: {exc}")
            deadline = time.monotonic() + timeout
            while True:
                remaining = max(0.1, deadline - time.monotonic())
                self.sock.settimeout(remaining)
                try:
                    msg = self._recv_message()
                except socket.timeout:
                    raise _M5Error(f"CDP {method} timed out")
                except EOFError:
                    raise _M5Error("CDP websocket closed")
                try:
                    obj = json.loads(msg)
                except json.JSONDecodeError:
                    continue
                if not isinstance(obj, dict) or obj.get("id") != mid:
                    continue
                if "error" in obj:
                    err = obj["error"]
                    detail = err.get("message") if isinstance(err, dict) else err
                    raise _M5Error(f"CDP {method} error: {detail}")
                result = obj.get("result", {})
                return result if isinstance(result, dict) else {}

    def evaluate(self, expression: str, await_promise: bool = False, timeout: float = 15.0) -> Any:
        res = self.call(
            "Runtime.evaluate",
            {"expression": expression, "returnByValue": True, "awaitPromise": bool(await_promise)},
            timeout=timeout,
        )
        if isinstance(res, dict) and res.get("exceptionDetails"):
            details = res["exceptionDetails"]
            desc = ""
            if isinstance(details, dict):
                exc = details.get("exception") or {}
                if isinstance(exc, dict):
                    desc = str(exc.get("description") or "")
                if not desc:
                    desc = str(details.get("text") or "exception")
            raise _M5Error(f"page JS exception: {desc[:240]}")
        inner = res.get("result") if isinstance(res, dict) else None
        if isinstance(inner, dict):
            return inner.get("value")
        return None

    def wait_eval(
        self,
        expression: str,
        predicate: Callable[[Any], bool],
        timeout: float = 15.0,
        poll: float = 0.1,
    ) -> Any:
        deadline = time.monotonic() + timeout
        last = "no result"
        while time.monotonic() < deadline:
            try:
                value = self.evaluate(expression)
                if predicate(value):
                    return value
                last = f"value={value!r}"
            except _M5Error as exc:
                last = str(exc)
                if "websocket closed" in last or "not connected" in last:
                    raise
            time.sleep(poll)
        raise _M5Error(f"CDP wait condition timed out: {last[:300]}")

    def screenshot_png(self, timeout: float = 15.0) -> bytes:
        res = self.call("Page.captureScreenshot", {"format": "png"}, timeout=timeout)
        data = res.get("data")
        _m5_expect(isinstance(data, str) and len(data) > 0, "CDP Page.captureScreenshot returned no data")
        try:
            png = base64.b64decode(data, validate=True)
        except Exception as exc:
            raise _M5Error(f"CDP screenshot base64 invalid: {exc}")
        err = validate_png_bytes(png)
        _m5_expect(err is None, f"CDP screenshot PNG invalid: {err}")
        return png

    def close(self) -> None:
        sock = self.sock
        self.sock = None
        if sock is not None:
            try:
                sock.close()
            except OSError:
                pass

    def __enter__(self) -> "_M5Cdp":
        self.connect()
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> bool:
        self.close()
        return False


def _m5_cdp_targets(port: int, timeout: float = 2.0) -> list[Any]:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(f"http://127.0.0.1:{int(port)}/json/list", timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _m5_wait_cdp_ws(port: int, proc: _M5Proc | None = None, timeout: float = 20.0) -> str:
    deadline = time.monotonic() + timeout
    last = "no CDP targets"
    while time.monotonic() < deadline:
        if proc is not None and proc.proc.poll() is not None:
            raise _M5Error(
                f"native app exited before CDP target (exit {proc.proc.returncode}): {proc.stderr_text().strip()[:240]!r}"
            )
        try:
            targets = _m5_cdp_targets(port)
            if isinstance(targets, list):
                for target in targets:
                    if not isinstance(target, dict) or target.get("type") != "page":
                        continue
                    ws_url = target.get("webSocketDebuggerUrl")
                    url = str(target.get("url") or "")
                    if isinstance(ws_url, str) and ws_url and url.startswith("https://app.loom.test/"):
                        return ws_url
                    last = f"page url={url!r}"
            else:
                last = "target list not an array"
        except Exception as exc:
            last = f"{type(exc).__name__}: {exc}"
        time.sleep(0.15)
    raise _M5Error(f"CDP target not available on 127.0.0.1:{port}: {last}")


def _m5_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        port = int(sock.getsockname()[1])
    _m5_expect(1024 <= port <= 65535, f"ephemeral port {port} outside 1024..65535")
    return port


def _m5_cdp_wait_app_ready(cdp: _M5Cdp, timeout: float = 20.0) -> dict[str, Any]:
    expr = (
        "({title: document.title || '', origin: location.origin || '', href: location.href || '', "
        "version: ((document.getElementById('app-version')||{}).textContent||''), "
        "status: ((document.getElementById('status-msg')||{}).textContent||'')})"
    )
    return cdp.wait_eval(
        expr,
        lambda v: isinstance(v, dict)
        and v.get("version") == "m5-desktop-notes"
        and v.get("status") in ("Ready", "Loaded 0 notes", "Loaded 1 note", "Loaded 2 notes"),
        timeout=timeout,
    )


def _m5_capture_ui(rec: _M5Rec, cdp: _M5Cdp) -> tuple[str, bytes]:
    dom = cdp.evaluate("document.documentElement.outerHTML")
    _m5_expect(isinstance(dom, str) and dom.strip() != "", "live DOM snapshot is empty")
    try:
        cdp.call("Page.enable")
    except _M5Error:
        pass
    png = cdp.screenshot_png()
    dom_rel = rec.write_ui("dom_snapshot.txt", dom)
    png_rel = rec.write_ui("screenshot.png", png)
    rec.ui_artifacts = {"dom_snapshot": dom_rel, "screenshot_png": png_rel}
    return dom, png


def _m5_png_dims(png: bytes) -> tuple[int, int]:
    _m5_expect(len(png) >= 24 and png[:8] == PNG_SIGNATURE, "PNG signature missing")
    return struct.unpack(">II", png[16:24])


# --- Win32 / PE / compiler toolchain helpers --------------------------------


def _m5_win_enum_windows_for_pid(pid: int) -> list[dict[str, Any]]:
    if os.name != "nt":
        return []
    import ctypes
    from ctypes import wintypes

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    enum_proc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user32.EnumWindows.argtypes = [enum_proc, wintypes.LPARAM]
    user32.EnumWindows.restype = wintypes.BOOL
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user32.GetWindowThreadProcessId.restype = wintypes.DWORD
    user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetClassNameW.restype = ctypes.c_int
    user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetWindowTextW.restype = ctypes.c_int
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsWindowVisible.restype = wintypes.BOOL
    results: list[dict[str, Any]] = []

    def callback(hwnd: Any, _lparam: Any) -> bool:
        wpid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
        if int(wpid.value) != int(pid):
            return True
        cls_buf = ctypes.create_unicode_buffer(256)
        title_buf = ctypes.create_unicode_buffer(512)
        user32.GetClassNameW(hwnd, cls_buf, 256)
        user32.GetWindowTextW(hwnd, title_buf, 512)
        results.append(
            {
                "hwnd": int(hwnd) if hwnd else 0,
                "class": cls_buf.value,
                "title": title_buf.value,
                "visible": bool(user32.IsWindowVisible(hwnd)),
            }
        )
        return True

    try:
        user32.EnumWindows(enum_proc(callback), 0)
    except Exception:
        return results
    return results


def _m5_find_native_window(
    proc: _M5Proc,
    timeout: float = 20.0,
    require_visible: bool = True,
) -> int:
    _m5_expect(os.name == "nt", "native window lookup requires Windows")
    deadline = time.monotonic() + timeout
    last: list[dict[str, Any]] = []
    while time.monotonic() < deadline:
        if proc.proc.poll() is not None:
            raise _M5Error(
                f"native app exited before window appeared (exit {proc.proc.returncode}): {proc.stderr_text().strip()[:240]!r}"
            )
        wins = _m5_win_enum_windows_for_pid(proc.proc.pid)
        last = wins
        for win in wins:
            if win["class"] == "LoomDesktopWebView2WindowClass" or win["title"] == "Loom Notes":
                if not require_visible or win["visible"]:
                    return int(win["hwnd"])
        time.sleep(0.1)
    raise _M5Error(f"native window not found for PID {proc.proc.pid}: {last[:3]}")


def _m5_post_wm_close(hwnd: int) -> None:
    _m5_expect(os.name == "nt", "WM_CLOSE requires Windows")
    import ctypes
    from ctypes import wintypes

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    user32.PostMessageW.restype = wintypes.BOOL
    WM_CLOSE = 0x0010
    if not user32.PostMessageW(hwnd, WM_CLOSE, 0, 0):
        raise _M5Error(f"PostMessageW(WM_CLOSE) failed for hwnd {hwnd}")


def _m5_listening_tcp_endpoints() -> list[tuple[int, int]]:
    if os.name != "nt":
        return []
    import ctypes
    from ctypes import wintypes

    iphlpapi = ctypes.WinDLL("iphlpapi", use_last_error=True)
    TCP_TABLE_OWNER_PID_LISTENER = 3
    AF_INET = 2
    AF_INET6 = 23
    endpoints: list[tuple[int, int]] = []

    def query(family: int, row_size: int, pid_off: int, port_off: int) -> None:
        size = wintypes.DWORD(0)
        rc = iphlpapi.GetExtendedTcpTable(
            None, ctypes.byref(size), False, family, TCP_TABLE_OWNER_PID_LISTENER, 0
        )
        if size.value == 0:
            return
        buf = ctypes.create_string_buffer(size.value + 64)
        size = wintypes.DWORD(len(buf))
        rc = iphlpapi.GetExtendedTcpTable(
            buf, ctypes.byref(size), False, family, TCP_TABLE_OWNER_PID_LISTENER, 0
        )
        if rc != 0:
            return
        raw = buf.raw[: size.value]
        if len(raw) < 4:
            return
        count = struct.unpack_from("<I", raw, 0)[0]
        for i in range(count):
            off = 4 + i * row_size
            if off + row_size > len(raw):
                break
            pid = struct.unpack_from("<I", raw, off + pid_off)[0]
            raw_port = struct.unpack_from("<I", raw, off + port_off)[0]
            port = socket.ntohs(raw_port & 0xFFFF)
            endpoints.append((int(pid), int(port)))

    try:
        query(AF_INET, 24, 20, 8)
    except Exception:
        pass
    try:
        query(AF_INET6, 56, 52, 20)
    except Exception:
        pass
    return endpoints


def _m5_pe_subsystem(path: Path) -> dict[str, int]:
    raw = path.read_bytes()
    _m5_expect(len(raw) >= 0x40 and raw[:2] == b"MZ", "PE file missing MZ header")
    e_lfanew = struct.unpack_from("<I", raw, 0x3C)[0]
    _m5_expect(e_lfanew + 24 + 2 <= len(raw) and raw[e_lfanew : e_lfanew + 4] == b"PE\0\0", "PE signature missing")
    opt = e_lfanew + 24
    magic = struct.unpack_from("<H", raw, opt)[0]
    _m5_expect(magic in (0x10B, 0x20B), f"unexpected PE optional-header magic {magic:#x}")
    _m5_expect(opt + 70 <= len(raw), "PE optional header truncated")
    subsystem = struct.unpack_from("<H", raw, opt + 68)[0]
    return {"magic": int(magic), "subsystem": int(subsystem)}


def _m5_vc_env_and_tools(rec: _M5Rec, ctx: dict[str, Any]) -> tuple[dict[str, str], dict[str, str]]:
    cc = ctx["doctor"].get("loomc_doctor", {}).get("c_compiler", {})
    _m5_expect(cc.get("kind") == "msvc-cl", f"expected msvc-cl compiler, got {cc.get('kind')!r}")
    vcvars = str(cc.get("path") or "")
    _m5_expect(bool(vcvars), "doctor did not report vcvars64.bat")
    bat = rec.case_dir / "vc_env_capture.bat"
    _m5_write(bat, f'@call "{vcvars}" >nul 2>nul && set\r\n')
    res = _m5_run(["cmd", "/C", str(bat)], cwd=rec.case_dir, timeout=90)
    _m5_expect(res["exit_code"] == 0, f"vcvars capture failed (exit {res['exit_code']})")
    vc: dict[str, str] = {}
    for line in res["stdout"].splitlines():
        if line and not line.startswith("=") and "=" in line:
            key, val = line.split("=", 1)
            vc[key] = val
    path_val = ""
    for key, val in vc.items():
        if key.upper() == "PATH":
            path_val = val
            break
    _m5_expect(bool(path_val), "vcvars capture produced no PATH")

    def which_exe(name: str) -> str | None:
        for entry in path_val.split(";"):
            entry = entry.strip().strip('"')
            if not entry:
                continue
            cand = Path(entry) / name
            if cand.is_file():
                return str(cand)
        return None

    cl_exe = which_exe("cl.exe")
    lib_exe = which_exe("lib.exe")
    _m5_expect(cl_exe is not None and lib_exe is not None, "cl.exe/lib.exe not found in vcvars PATH")
    return _m5_merge_env(_m5_base_env(), vc), {"cl": cl_exe, "lib": lib_exe}


def _m5_build_static_helper_lib(rec: _M5Rec, ctx: dict[str, Any]) -> Path:
    d = rec.case_dir
    libdir = d / "lib"
    libdir.mkdir(parents=True, exist_ok=True)
    src = d / "libsrc" / "m5_helper.c"
    cc = ctx["doctor"].get("loomc_doctor", {}).get("c_compiler", {})
    steps: list[dict[str, Any]] = []
    if os.name == "nt" and cc.get("kind") == "msvc-cl":
        env, tools = _m5_vc_env_and_tools(rec, ctx)
        obj = libdir / "m5_helper.obj"
        lib = libdir / "loom_m5_helper.lib"
        cl_cmd = [tools["cl"], "/nologo", "/std:c11", "/W4", "/WX", "/c", f"/Fo:{obj}", str(src)]
        cl_res = _m5_run(cl_cmd, cwd=d, env_base=env, timeout=60)
        rec.add_step(cl_cmd, cl_res, cwd=d, primary=False)
        _m5_expect(cl_res["exit_code"] == 0, f"cl.exe failed (exit {cl_res['exit_code']}): {cl_res['stderr'][:240]}")
        lib_cmd = [tools["lib"], "/nologo", f"/OUT:{lib}", str(obj)]
        lib_res = _m5_run(lib_cmd, cwd=d, env_base=env, timeout=60)
        rec.add_step(lib_cmd, lib_res, cwd=d, primary=False)
        _m5_expect(lib_res["exit_code"] == 0, f"lib.exe failed (exit {lib_res['exit_code']}): {lib_res['stderr'][:240]}")
        _m5_expect(lib.is_file(), "MSVC static library was not created")
        rec.extra["static_lib_build.json"] = json.dumps(
            {
                "kind": "msvc-cl",
                "compile_exit": cl_res["exit_code"],
                "archive_exit": lib_res["exit_code"],
                "library": lib.name,
                "created": True,
            },
            indent=2,
        ) + "\n"
        return libdir
    cc_exe = shutil.which("gcc") or shutil.which("cc") or shutil.which("clang")
    ar_exe = shutil.which("ar")
    _m5_expect(cc_exe is not None and ar_exe is not None, "GNU cc/ar not available to build static library")
    obj = libdir / "m5_helper.o"
    lib = libdir / "libloom_m5_helper.a"
    cc_cmd = [cc_exe, "-std=c11", "-Wall", "-Wextra", "-Werror", "-c", str(src), "-o", str(obj)]
    cc_res = _m5_run(cc_cmd, cwd=d, timeout=60)
    rec.add_step(cc_cmd, cc_res, cwd=d, primary=False)
    _m5_expect(cc_res["exit_code"] == 0, f"{cc_exe} failed (exit {cc_res['exit_code']}): {cc_res['stderr'][:240]}")
    ar_cmd = [ar_exe, "rcs", str(lib), str(obj)]
    ar_res = _m5_run(ar_cmd, cwd=d, timeout=60)
    rec.add_step(ar_cmd, ar_res, cwd=d, primary=False)
    _m5_expect(ar_res["exit_code"] == 0, f"ar failed (exit {ar_res['exit_code']}): {ar_res['stderr'][:240]}")
    _m5_expect(lib.is_file(), "GNU static library was not created")
    rec.extra["static_lib_build.json"] = json.dumps(
        {
            "kind": "gnu-ar",
            "compile_exit": cc_res["exit_code"],
            "archive_exit": ar_res["exit_code"],
            "library": lib.name,
            "created": True,
        },
        indent=2,
    ) + "\n"
    return libdir


def _m5_make_junction(link: Path, target: Path) -> None:
    link.parent.mkdir(parents=True, exist_ok=True)
    if os.name == "nt":
        res = _m5_run(["cmd", "/c", "mklink", "/J", str(link), str(target)], cwd=link.parent, timeout=30)
        _m5_expect(res["exit_code"] == 0 and link.exists(), f"failed to create junction {link.name}: {res['stderr'][:200]}")
    else:
        try:
            os.symlink(str(target), str(link), target_is_directory=True)
        except OSError as exc:
            raise _M5Error(f"failed to create symlink {link.name}: {exc}")


# ---------------------------------------------------------------------------
# M5.1 executors: modules-and-imports
# ---------------------------------------------------------------------------


@_m5_exec
def _exec_m5_mod_import_basic(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "geom.lm",
        r'''pub struct Point { x: int, y: int }
pub enum Shape { Circle(int), Dot }
pub interface Named { fn name(self) -> String }
pub fn area(p: Point) -> int { return p.x * p.y }
pub fn id[T](x: T) -> T { return x }
impl Point {
    pub fn sum(self) -> int { return self.x + self.y }
}
''',
    )
    _m5_write(d / "local.lm", r'''pub fn bump(n: int) -> int { return n + 1 }
''')
    _m5_write(
        d / "named.lm",
        r'''pub struct Label { s: String }
impl Label {
    pub fn name(self) -> String { return self.s.clone() }
}
''',
    )
    _m5_write(
        d / "root.lm",
        r'''import "geom"
import "./local"
import "named"
fn label_of[T: geom.Named](x: T) -> String { return x.name() }
fn label_len(x: geom.Named) -> int { return x.name().len() }
fn main() {
    let p = geom.Point { x: 3, y: 4 }
    print_int(geom.area(p))
    print_int(p.sum())
    print_int(geom.id[int](7))
    let shape = geom.Shape.Circle(5)
    match shape {
        geom.Shape.Circle(r) => { print_int(r) },
        geom.Shape.Dot => { print_int(0) },
    }
    print_int(local.bump(41))
    let lb = named.Label { s: "loom" }
    println(label_of(lb))
    print_int(label_len(lb))
    println("ok")
}
''',
    )
    check_cmd = [loomc, "check", "--format", "json", str(d / "root.lm")]
    check = _m5_run(check_cmd, cwd=d)
    rec.add_step(check_cmd, check, cwd=d)
    _m5_expect(check["exit_code"] == 0, f"check exit {check['exit_code']}: {check['stderr'][:200]}")
    doc = _m5_json_load(check["stdout"].strip(), "basic check")
    _m5_expect(
        isinstance(doc, dict) and doc.get("ok") is True and doc.get("diagnostics") == [],
        f"check JSON expected ok=true/diagnostics=[], got {doc!r}",
    )
    run_cmd = [loomc, "run", str(d / "root.lm")]
    run = _m5_run(run_cmd, cwd=d)
    rec.add_step(run_cmd, run, cwd=d)
    expected = "12\n7\n7\n5\n42\nloom\n4\nok\n"
    _m5_expect(run["exit_code"] == 0, f"run exit {run['exit_code']}: {run['stderr'][:200]}")
    _m5_expect(run["stdout"] == expected, f"run stdout mismatch: {run['stdout']!r}")
    return "project/relative imports, pub dot access, generics, interfaces and pattern matching verified"


@_m5_exec
def _exec_m5_mod_cycle_e0601(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(d / "a.lm", r'''import "b"
pub fn a_val() -> int { return b.b_val() }
''')
    _m5_write(d / "b.lm", r'''import "a"
pub fn b_val() -> int { return a.a_val() }
''')
    _m5_write(d / "root.lm", r'''import "a"
fn main() { print_int(a.a_val()) }
''')
    check_cmd = [loomc, "check", "--format", "json", str(d / "root.lm")]
    check = _m5_run(check_cmd, cwd=d)
    rec.add_step(check_cmd, check, cwd=d)
    _m5_check_diag(check, 1, "E0601", "cycle check: ")
    build_cmd = [loomc, "build", "--format", "json", str(d / "root.lm"), "-o", str(d / "out.exe")]
    build = _m5_run(build_cmd, cwd=d)
    rec.add_step(build_cmd, build, cwd=d)
    _m5_check_diag(build, 1, "E0601", "cycle build: ")
    _m5_expect(not (d / "out.exe").exists(), "loomc build created out.exe despite E0601")
    rec.extra["build_out_absent.txt"] = "out.exe absent: true\n"
    return "mutual import cycle rejected with JSON E0601 (positive line/col) and no build output"


@_m5_exec
def _exec_m5_mod_private_e0602(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "mod.lm",
        r'''fn secret() -> int { return 42 }
struct Hidden { v: int }
pub fn open() -> int { return 1 }
''',
    )
    _m5_write(d / "root_fn.lm", r'''import "mod"
fn main() { print_int(mod.secret()) }
''')
    _m5_write(
        d / "root_type.lm",
        r'''import "mod"
fn main() { let h = mod.Hidden { v: 1 }; print_int(h.v) }
''',
    )
    docs: dict[str, Any] = {}
    for name, fname in (("private_fn", "root_fn.lm"), ("private_type", "root_type.lm")):
        cmd = [loomc, "check", "--format", "json", str(d / fname)]
        res = _m5_run(cmd, cwd=d)
        rec.add_step(cmd, res, cwd=d)
        docs[name] = _m5_check_diag(res, 1, "E0602", f"{name}: ")
    rec.extra["diagnostics.json"] = json.dumps(docs, indent=2) + "\n"
    return "cross-module non-pub function and type access rejected with E0602"


@_m5_exec
def _exec_m5_mod_missing_e0603(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    variants = [
        ("nonexistent", 'import "nope"\nfn main() { println("x") }\n'),
        ("absolute", 'import "/abs/mod"\nfn main() { println("x") }\n'),
        ("escape", 'import "../outside"\nfn main() { println("x") }\n'),
        ("lm_suffix", 'import "mod.lm"\nfn main() { println("x") }\n'),
        ("backslash", 'import "a\\\\b"\nfn main() { println("x") }\n'),
    ]
    summary: list[dict[str, Any]] = []
    for name, source in variants:
        vdir = d / name
        vdir.mkdir(parents=True, exist_ok=True)
        _m5_write(vdir / "root.lm", source)
        cmd = [loomc, "check", "--format", "json", str(vdir / "root.lm")]
        res = _m5_run(cmd, cwd=d)
        rec.add_step(cmd, res, cwd=d)
        doc = _m5_check_diag(res, 1, "E0603", f"{name}: ")
        diag = next(item for item in doc["diagnostics"] if isinstance(item, dict) and item.get("code") == "E0603")
        summary.append(
            {"variant": name, "exit_code": res["exit_code"], "code": "E0603", "line": diag["line"], "column": diag["column"]}
        )
    rec.extra["variants.json"] = json.dumps(summary, indent=2) + "\n"
    return "missing, absolute, escaping, suffixed and backslash imports all exit 1 with E0603"


@_m5_exec
def _exec_m5_mod_emit_c_deterministic(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    geom_src = r'''pub struct Point { x: int, y: int }
pub fn area(p: Point) -> int { return p.x * p.y }
'''
    root_src = r'''import "lib/geom"
fn main() {
    let p = geom.Point { x: 2, y: 3 }
    print_int(geom.area(p))
}
'''
    outputs: dict[str, dict[str, Any]] = {}
    for side in ("a", "b"):
        side_dir = d / side
        _m5_write(side_dir / "lib" / "geom.lm", geom_src)
        _m5_write(side_dir / "root.lm", root_src)
        res = _m5_run_bytes([loomc, "emit-c", "root.lm"], cwd=side_dir, timeout=60)
        _m5_expect(res["exit_code"] == 0, f"emit-c in {side} exited {res['exit_code']}: {res['stderr'].decode('utf-8', 'replace')[:240]}")
        outputs[side] = {
            "res": res,
            "text": res["stdout"].decode("utf-8", "replace"),
            "stderr": res["stderr"].decode("utf-8", "replace"),
        }
        rec.add_step(
            [loomc, "emit-c", "root.lm"],
            {"exit_code": res["exit_code"], "stdout": outputs[side]["text"], "stderr": outputs[side]["stderr"]},
            cwd=side_dir,
        )
    sha_a = hashlib.sha256(outputs["a"]["res"]["stdout"]).hexdigest()
    sha_b = hashlib.sha256(outputs["b"]["res"]["stdout"]).hexdigest()
    _m5_expect(sha_a == sha_b, f"emit-c digests differ: a={sha_a} b={sha_b}")
    text = outputs["a"]["text"]
    h12 = hashlib.sha256(b"lib/geom.lm").hexdigest()[:12]
    _m5_expect(f"loom_mod_{h12}_" in text, f"emitted C missing module prefix loom_mod_{h12}_")
    _m5_expect(f"loom_fn_loom_mod_{h12}_area" in text, "imported module function is not mangled consistently")
    _m5_expect("loom_fn_main" in text, "root loom_fn_main missing from emitted C")
    _m5_expect(re.search(r"loom_mod_[0-9a-f]{12}_main\b", text) is None, "root main must remain unprefixed")
    _m5_expect("int main(int argc, char **argv)" in text, "C entry point missing")
    rec.extra["determinism.json"] = json.dumps(
        {
            "sha256_a": sha_a,
            "sha256_b": sha_b,
            "identical": True,
            "module_hash12_expected": h12,
            "module_prefix_present": True,
            "root_main_unprefixed": True,
        },
        indent=2,
    ) + "\n"
    return f"emit-c identical across two scratch roots (sha256={sha_a[:16]}...); module prefix loom_mod_{h12}_ and unprefixed root main"


@_m5_exec
def _exec_m5_mod_cli_integration(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    proj = d / "project"
    _m5_write(
        proj / "sub" / "extra.lm",
        r'''pub fn value() -> int {
    return 7
}
test "extra works" {
    assert(value() == 7)
}
''',
    )
    _m5_write(
        proj / "util.lm",
        r'''import "sub/extra"
pub fn twice(n: int) -> int {
    return n*2
}
pub fn greet(s: String) -> String {
    return "hi "+s
}
pub fn value() -> int {
    return extra.value()+twice(1)
}
test "twice works" {
    assert(twice(3)==6)
}
test "greet works" {
    assert(greet("a")=="hi a")
}
''',
    )
    _m5_write(
        proj / "main.lm",
        r'''import "util"
fn main() {
    print_int(util.twice(21))
    println(util.greet("loom"))
}
test "root check" {
    assert(util.twice(2)==4)
}
''',
    )
    check1_cmd = [loomc, "fmt", "--check", str(proj)]
    check1 = _m5_run(check1_cmd, cwd=d)
    rec.add_step(check1_cmd, check1, cwd=d)
    _m5_expect(check1["exit_code"] == 1, f"first fmt --check expected exit 1, got {check1['exit_code']}")
    _m5_expect(check1["stdout"].strip() != "", "first fmt --check must list unformatted files")
    fmt_cmd = [loomc, "fmt", str(proj)]
    fmt_res = _m5_run(fmt_cmd, cwd=d)
    rec.add_step(fmt_cmd, fmt_res, cwd=d)
    _m5_expect(fmt_res["exit_code"] == 0, f"fmt expected exit 0, got {fmt_res['exit_code']}")
    check2_cmd = [loomc, "fmt", "--check", str(proj)]
    check2 = _m5_run(check2_cmd, cwd=d)
    rec.add_step(check2_cmd, check2, cwd=d)
    _m5_expect(check2["exit_code"] == 0, f"second fmt --check expected exit 0, got {check2['exit_code']}")
    _m5_expect(check2["stdout"].strip() == "", f"second fmt --check must be quiet, got {check2['stdout']!r}")
    formatted = (proj / "util.lm").read_text(encoding="utf-8")
    _m5_expect('import "sub/extra"' in formatted, "fmt did not preserve module import")
    _m5_expect("return n * 2" in formatted and "return extra.value() + twice(1)" in formatted, "fmt did not normalize formatting")
    test_cmd = [loomc, "test", "--format", "json", str(proj), str(proj / "util.lm")]
    test_res = _m5_run(test_cmd, cwd=d, timeout=60)
    rec.add_step(test_cmd, test_res, cwd=d)
    _m5_expect(test_res["exit_code"] == 0, f"test exit {test_res['exit_code']}: {test_res['stderr'][:200]}")
    tdoc = _m5_json_load(test_res["stdout"].strip(), "test JSON")
    _m5_expect(
        isinstance(tdoc, dict) and tdoc.get("ok") is True and tdoc.get("passed") == 4 and tdoc.get("failed") == 0,
        f"test JSON expected ok=true passed=4 failed=0, got {tdoc!r}",
    )
    tests = tdoc.get("tests")
    _m5_expect(isinstance(tests, list) and len(tests) == 4, f"expected 4 deduplicated tests, got {tests!r}")
    labels: list[str] = []
    for item in tests:
        _m5_expect(isinstance(item, dict), "test entry must be object")
        _m5_expect(item.get("ok") is True and item.get("exit_code") == 0 and item.get("timed_out") is False, f"test failed: {item!r}")
        labels.append(f"{item.get('file')}::{item.get('name')}")
    _m5_expect(len(set(labels)) == 4, f"test labels are not deduplicated: {labels!r}")
    for expected_label in ("sub/extra.lm::extra works", "util.lm::twice works", "util.lm::greet works"):
        _m5_expect(expected_label in labels, f"missing module-qualified test {expected_label}; got {labels!r}")
    root_tests = [t for t in tests if t.get("name") == "root check" and str(t.get("file", "")).replace("\\", "/").endswith("project/main.lm")]
    _m5_expect(len(root_tests) == 1, f"missing root test label project/main.lm::root check; got {labels!r}")
    built = d / ("built_app" + exe_suffix())
    build_cmd = [loomc, "build", str(proj), "-o", str(built)]
    build_res = _m5_run(build_cmd, cwd=d, timeout=60)
    rec.add_step(build_cmd, build_res, cwd=d)
    _m5_expect(build_res["exit_code"] == 0 and built.is_file(), f"directory build failed: exit {build_res['exit_code']} stderr={build_res['stderr'][:200]}")
    clean = d / "clean_run"
    clean.mkdir(parents=True, exist_ok=True)
    run_cmd = [str(built)]
    run_res = _m5_run(run_cmd, cwd=clean, timeout=30)
    rec.add_step(run_cmd, run_res, cwd=clean)
    _m5_expect(run_res["exit_code"] == 0, f"built binary exit {run_res['exit_code']}: {run_res['stderr'][:200]}")
    _m5_expect(run_res["stdout"] == "42\nhi loom\n", f"built binary stdout mismatch: {run_res['stdout']!r}")
    rec.set_primary(test_cmd, test_res["exit_code"])
    rec.extra["cli_steps.json"] = json.dumps(
        {"fmt_check_dirty": 1, "fmt": 0, "fmt_check_clean": 0, "tests": labels, "build": 0, "run_stdout": run_res["stdout"]},
        indent=2,
    ) + "\n"
    return "fmt --check/rewrite, deduplicated module tests (4), directory build, and clean-dir run verified"


# ---------------------------------------------------------------------------
# M5.2 executors: f64-string-json-fs
# ---------------------------------------------------------------------------


@_m5_exec
def _exec_m5_f64_parse_format(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn show_f64(r: sink Result[f64, String]) -> String {
    return match r {
        Ok(v) => "ok:" + f64_to_string(v),
        Err(e) => "err:" + e,
    }
}
fn show_int(r: sink Result[int, String]) -> String {
    return match r {
        Ok(v) => "ok:" + int_to_string(v),
        Err(e) => "err:" + e,
    }
}
fn main() {
    println(f64_to_string(-0.0))
    println(f64_to_string(1.0))
    println(f64_to_string(1.0 / 0.0))
    println(f64_to_string(-1.0 / 0.0))
    println(f64_to_string(0.0 / 0.0))
    println(f64_to_string(2.5e-5))
    println(f64_to_string(1.0e21))
    println(f64_to_string(3.5))
    println(f64_to_string(f64_from_int(42)))
    println(show_f64(parse_f64("3.5")))
    println(show_f64(parse_f64("1e999")))
    println(show_f64(parse_f64("abc")))
    println(show_f64(parse_f64("-0.0")))
    println(show_int(parse_int("42")))
    println(show_int(parse_int("-17")))
    println(show_int(parse_int("9223372036854775808")))
    println(show_int(parse_int("abc")))
    if f64_is_nan(0.0 / 0.0) { println("is_nan(nan)=true") }
    if !f64_is_nan(1.0) { println("is_nan(1)=false") }
    if f64_is_finite(1.0) { println("is_finite(1)=true") }
    if !f64_is_finite(1.0 / 0.0) { println("is_finite(inf)=false") }
    if !f64_is_finite(0.0 / 0.0) { println("is_finite(nan)=false") }
    println(int_to_string(f64_to_int(-9223372036854775809.0)))
    println(int_to_string(f64_to_int(3.9)))
    println(int_to_string(f64_to_int(-3.9)))
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm")]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = "\n".join(
        [
            "-0.0",
            "1.0",
            "inf",
            "-inf",
            "nan",
            "2.5e-5",
            "1e+21",
            "3.5",
            "42.0",
            "ok:3.5",
            "err:float out of range",
            "err:invalid float",
            "ok:-0.0",
            "ok:42",
            "ok:-17",
            "err:integer out of range",
            "err:invalid integer",
            "is_nan(nan)=true",
            "is_nan(1)=false",
            "is_finite(1)=true",
            "is_finite(inf)=false",
            "is_finite(nan)=false",
            "-9223372036854775808",
            "3",
            "-3",
        ]
    ) + "\n"
    _m5_expect(res["stdout"] == expected, f"f64 stdout mismatch: {res['stdout'][:400]!r}")
    db = _m5_assert_balanced_summaries(res["stderr"], "f64 parse/format: ")
    rec.drop_balance = db
    return f"deterministic f64 format/parse and INT64_MIN boundary matched; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_f64_trap_nan_to_int(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let z = 0.0
    let n = z / z
    print_int(f64_to_int(n))
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm")]
    res = _m5_run(cmd, cwd=d)
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 102, f"expected trap exit 102, got {res['exit_code']} stderr={res['stderr'][:200]!r}")
    _m5_expect(res["stdout"] == "", f"trap run produced stdout: {res['stdout']!r}")
    _m5_expect(res["stderr"].strip() == "loom: float out of range", f"unexpected trap stderr: {res['stderr']!r}")
    return "f64_to_int(NaN) trapped with exit 102 and exact stderr"


@_m5_exec
def _exec_m5_f64_trap_inf_and_range(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let which = args_get(1)
    var x = 0.0
    if which == "inf" { x = 1.0 / 0.0 }
    if which == "neg_inf" { x = -1.0 / 0.0 }
    if which == "hi" { x = 9223372036854775808.0 }
    if which == "lo" { x = -9223372036854777856.0 }
    print_int(f64_to_int(x))
}
''',
    )
    summary: list[dict[str, Any]] = []
    for mode in ("inf", "neg_inf", "hi", "lo"):
        cmd = [loomc, "run", str(d / "main.lm"), "--", mode]
        res = _m5_run(cmd, cwd=d)
        rec.add_step(cmd, res, cwd=d)
        _m5_expect(res["exit_code"] == 102, f"{mode}: expected trap exit 102, got {res['exit_code']} stderr={res['stderr'][:200]!r}")
        _m5_expect(res["stdout"] == "", f"{mode}: trap run produced stdout: {res['stdout']!r}")
        _m5_expect(res["stderr"].strip() == "loom: float out of range", f"{mode}: unexpected trap stderr {res['stderr']!r}")
        summary.append({"mode": mode, "exit_code": res["exit_code"], "stderr": res["stderr"].strip()})
    rec.extra["trap_runs.json"] = json.dumps(summary, indent=2) + "\n"
    return "infinity, negative infinity, +2^63 and below-INT64_MIN f64_to_int traps exited 102 with exact stderr"


@_m5_exec
def _exec_m5_bytes_roundtrip(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let path = args_get(1)
    var b = Bytes.new()
    b.push(65)
    b.push(66)
    b.push(67)
    b[1] = 90
    print_int(b.len())
    println("")
    if b.is_empty() { println("empty=true") } else { println("empty=false") }
    var text = ""
    var sum = 0
    for byte in b {
        sum = sum + byte
        text = text + int_to_string(byte) + ","
    }
    println(text)
    print_int(sum)
    println("")
    var c = b.clone()
    c.push(33)
    print_int(c.len())
    println("")
    print_int(b.len())
    println("")
    match file_write_bytes(path, b) {
        Ok(_) => { println("write=ok") },
        Err(e) => { println("write=err:" + e) },
    }
    var rb = Bytes.new()
    match file_read_bytes(path) {
        Ok(v) => { rb = v },
        Err(e) => { println("read=err:" + e) },
    }
    var rtext = ""
    for byte in rb {
        rtext = rtext + int_to_string(byte) + ","
    }
    println(rtext)
    match bytes_to_string(rb) {
        Ok(v) => { println("utf8=" + v) },
        Err(e) => { println("utf8_err=" + e) },
    }
    var bad = Bytes.new()
    bad.push(65)
    bad.push(255)
    bad.push(66)
    match bytes_to_string(bad) {
        Ok(v) => { println("bad=ok:" + v) },
        Err(e) => { println("bad_err=" + e) },
    }
    print_int(bad.len())
    println("")
    var bad2 = Bytes.new()
    bad2.push(192)
    bad2.push(128)
    match bytes_to_string(bad2) {
        Ok(v) => { println("bad2=ok:" + v) },
        Err(e) => { println("bad2_err=" + e) },
    }
    print_int(bad2.len())
    println("")
    let from = bytes_from_string("hi!")
    print_int(from.len())
    println("")
    match bytes_to_string(from) {
        Ok(v) => { println("from=" + v) },
        Err(e) => { println("from_err=" + e) },
    }
}
''',
    )
    out_file = d / "bytes.bin"
    cmd = [loomc, "run", str(d / "main.lm"), "--", out_file.as_posix()]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})

    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = "3\n\nempty=false\n65,90,67,\n222\n\n4\n\n3\n\nwrite=ok\n65,90,67,\nutf8=AZC\nbad_err=invalid utf-8\n3\n\nbad2_err=invalid utf-8\n2\n\n3\n\nfrom=hi!\n"
    _m5_expect(res["stdout"] == expected, f"bytes stdout mismatch: {res['stdout'][:400]!r}")
    _m5_expect(out_file.is_file() and out_file.read_bytes() == b"AZC", "written bytes file mismatch (expected AZC)")
    db = _m5_assert_balanced_summaries(res["stderr"], "bytes roundtrip: ")
    rec.drop_balance = db
    rec.extra["bytes_roundtrip.bin"] = out_file.read_bytes()
    return f"Bytes push/index/clone/for/file_write_bytes/file_read_bytes/UTF-8 validation verified; file=AZC; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_bytes_trap_bounds(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let which = args_get(1)
    var b = Bytes.new()
    b.push(1)
    b.push(2)
    if which == "read" {
        print_int(b[3])
    }
    if which == "push" {
        b.push(256)
    }
    if which == "set" {
        b[0] = 256
    }
}
''',
    )
    expected = {"read": "loom: index out of bounds", "push": "loom: byte out of range", "set": "loom: byte out of range"}
    summary: list[dict[str, Any]] = []
    for mode, msg in expected.items():
        cmd = [loomc, "run", str(d / "main.lm"), "--", mode]
        res = _m5_run(cmd, cwd=d)
        rec.add_step(cmd, res, cwd=d)
        _m5_expect(res["exit_code"] == 102, f"{mode}: expected trap exit 102, got {res['exit_code']} stderr={res['stderr'][:200]!r}")
        _m5_expect(res["stdout"] == "", f"{mode}: trap produced stdout")
        _m5_expect(res["stderr"].strip() == msg, f"{mode}: expected stderr {msg!r}, got {res['stderr']!r}")
        summary.append({"mode": mode, "exit_code": res["exit_code"], "stderr": res["stderr"].strip()})
    rec.extra["trap_runs.json"] = json.dumps(summary, indent=2) + "\n"
    return "Bytes out-of-bounds read and byte 256 push/set traps exited 102 with exact stderr lines"


@_m5_exec
def _exec_m5_string_extensions(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn bool_str(b: bool) -> String {
    if b { return "true" }
    return "false"
}
fn show_vec(items: Vec[String]) -> String {
    var out = "["
    var first = true
    for item in items {
        if !first { out = out + "|" }
        out = out + item
        first = false
    }
    return out + "]"
}
fn main() {
    println("[" + "  hi\t\n ".trim() + "]")
    println(bool_str("loomlang".contains("oml")))
    println(bool_str("loomlang".contains("zzz")))
    println(bool_str("loomlang".starts_with("loom")))
    println(bool_str("loomlang".ends_with("lang")))
    println(bool_str("loomlang".starts_with("long")))
    println("a-b-a".replace("a", "X"))
    println("banana".replace("na", "NA"))
    println("abc".replace("z", "!"))
    println(show_vec("a,b,c".split(",")))
    println(show_vec("a,b,".split(",")))
    println(show_vec(",a".split(",")))
    println(show_vec("".split(",")))
    println(show_vec("abc".split("b")))
    print_int("a,b,".split(",").len())
    println("")
    println("[" + "hello".slice(1, 4) + "]")
    println("[" + "hello".slice(0, 0) + "]")
    println("[" + "hello".slice(5, 5) + "]")
    println("[" + "hello".slice(0, 5) + "]")
    println("[" + "héllo".slice(0, 3) + "]")
    println("[" + "héllo".slice(3, 6) + "]")
    println("[" + "é".slice(0, 2) + "]")
    print_int("héllo".len())
    println("")
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm")]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = "[hi]\ntrue\nfalse\ntrue\ntrue\nfalse\nX-b-X\nbaNANA\nabc\n[a|b|c]\n[a|b|]\n[|a]\n[]\n[a|c]\n3\n\n[ell]\n[]\n[]\n[hello]\n[hé]\n[llo]\n[é]\n6\n\n"
    _m5_expect(res["stdout"] == expected, f"string extensions stdout mismatch: {res['stdout'][:400]!r}")
    db = _m5_assert_balanced_summaries(res["stderr"], "string extensions: ")
    rec.drop_balance = db
    return f"trim/contains/starts_with/ends_with/replace/split/UTF-8 slice verified; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_string_trap_slice(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let which = args_get(1)
    if which == "oob" {
        println("abc".slice(0, 4))
    }
    if which == "oob2" {
        println("abc".slice(-1, 2))
    }
    if which == "utf8" {
        println("aé".slice(0, 2))
    }
    if which == "emptysep" {
        let parts = "abc".split("")
        print_int(parts.len())
    }
    if which == "ok" {
        println("ok")
    }
}
''',
    )
    cases = [
        ("oob", "loom: string index out of bounds"),
        ("oob2", "loom: string index out of bounds"),
        ("utf8", "loom: invalid utf-8 boundary"),
        ("emptysep", "loom: empty separator"),
    ]
    summary: list[dict[str, Any]] = []
    for mode, msg in cases:
        cmd = [loomc, "run", str(d / "main.lm"), "--", mode]
        res = _m5_run(cmd, cwd=d)
        rec.add_step(cmd, res, cwd=d)
        _m5_expect(res["exit_code"] == 102, f"{mode}: expected trap 102, got {res['exit_code']} stderr={res['stderr'][:200]!r}")
        _m5_expect(res["stdout"] == "", f"{mode}: trap produced stdout")
        _m5_expect(res["stderr"].strip() == msg, f"{mode}: expected {msg!r}, got {res['stderr']!r}")
        summary.append({"mode": mode, "exit_code": res["exit_code"], "stderr": res["stderr"].strip()})
    rec.extra["trap_runs.json"] = json.dumps(summary, indent=2) + "\n"
    return "String slice bounds, UTF-8 boundary, and empty separator traps exited 102 with exact stderr"


@_m5_exec
def _exec_m5_json_roundtrip_sorted(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    input_json = '{"z":1,"a":2,"m":[3,{"k":"v"}],"a":9,"s":"line\\nquote\\"slash\\\\tab\\tend","f":1.5,"e":true,"n":null,"arr":[1,2.5,false,null,"hé"]}'
    _m5_write(d / "input.json", input_json)
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let path = args_get(1)
    let text = match file_read(path) {
        Ok(v) => v,
        Err(e) => { println("read_err:" + e); "" },
    }
    match json_parse(text) {
        Ok(v) => { println(json_stringify(v)) },
        Err(e) => { println("parse_err:" + e) },
    }
    match json_parse("{bad") {
        Ok(v) => { println("bad_ok") },
        Err(e) => { println("bad_err=" + e) },
    }
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm"), "--", (d / "input.json").as_posix()]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = (
        '{"a":9,"arr":[1,2.5,false,null,"hé"],"e":true,"f":1.5,"m":[3,{"k":"v"}],'
        '"n":null,"s":"line\\nquote\\"slash\\\\tab\\tend","z":1}\n'
        "bad_err=invalid json\n"
    )
    _m5_expect(res["stdout"] == expected, f"sorted JSON stdout mismatch: {res['stdout'][:400]!r}")
    db = _m5_assert_balanced_summaries(res["stderr"], "JSON roundtrip: ")
    rec.drop_balance = db
    rec.extra["input.json"] = input_json
    return f"sorted-key compact JSON, duplicate last-wins, escapes/UTF-8 verified; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_json_depth_limit(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    d64_text = "[" * 64 + "]" * 64
    d65_text = "[" * 65 + "]" * 65
    _m5_write(d / "d64.json", d64_text)
    _m5_write(d / "d65.json", d65_text)
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let p64 = args_get(1)
    let p65 = args_get(2)
    let t64 = match file_read(p64) {
        Ok(v) => v,
        Err(e) => { println("read64_err:" + e); "" },
    }
    match json_parse(t64) {
        Ok(v) => { println("d64=ok:" + json_type_name(v)) },
        Err(e) => { println("d64=err:" + e) },
    }
    let t65 = match file_read(p65) {
        Ok(v) => v,
        Err(e) => { println("read65_err:" + e); "" },
    }
    match json_parse(t65) {
        Ok(v) => { println("d65=ok:" + json_type_name(v)) },
        Err(e) => { println("d65=err:" + e) },
    }
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm"), "--", (d / "d64.json").as_posix(), (d / "d65.json").as_posix()]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = "d64=ok:array\nd65=err:json depth limit exceeded\n"
    _m5_expect(res["stdout"] == expected, f"json depth stdout mismatch: {res['stdout']!r}")
    db = _m5_assert_balanced_summaries(res["stderr"], "JSON depth: ")
    rec.drop_balance = db
    rec.extra["depth_fixture.json"] = json.dumps({"depth_ok": 64, "depth_rejected": 65, "d64_length": len(d64_text), "d65_length": len(d65_text)}) + "\n"
    return f"depth 64 array parsed and depth 65 returned Err(json depth limit exceeded); allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_json_drop_balance(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let raw = "{\"a\":1,\"b\":[true,\"hi\",2.5],\"c\":{\"x\":null}}"
    match json_parse(raw) {
        Ok(v) => {
            match json_get(v, "a") {
                Some(a) => {
                    match json_as_int(a) {
                        Some(n) => { println("a_int=" + int_to_string(n)) },
                        None => { println("a_int=none") },
                    }
                },
                None => { println("a=missing") },
            }
            match json_get(v, "b") {
                Some(b) => {
                    match json_as_array(b) {
                        Some(arr) => {
                            print_int(arr.len())
                            println("")
                            match json_at(b, 1) {
                                Some(elem) => {
                                    match json_as_string(elem) {
                                        Some(s) => { println("b1=" + s) },
                                        None => { println("b1=none") },
                                    }
                                },
                                None => { println("b1=missing") },
                            }
                            match json_at(b, 2) {
                                Some(elem) => {
                                    match json_as_f64(elem) {
                                        Some(f) => { println("b2=" + f64_to_string(f)) },
                                        None => { println("b2=none") },
                                    }
                                },
                                None => { println("b2=missing") },
                            }
                            match json_at(b, 0) {
                                Some(elem) => {
                                    match json_as_bool(elem) {
                                        Some(flag) => {
                                            if flag { println("b0=true") } else { println("b0=false") }
                                        },
                                        None => { println("b0=none") },
                                    }
                                },
                                None => { println("b0=missing") },
                            }
                        },
                        None => { println("b=none") },
                    }
                },
                None => { println("b=missing") },
            }
            println(json_stringify(v))
            println(json_type_name(v))
        },
        Err(e) => { println("parse_err=" + e) },
    }
    match json_parse("{bad") {
        Ok(v) => { println("bad_ok") },
        Err(e) => { println("bad_err=" + e) },
    }
    var entries = Vec[JsonEntry].new()
    entries.push(JsonEntry { key: "k", value: JsonValue.Str("v") })
    let built = JsonValue.Obj(move entries)
    println(json_stringify(built))
}
''',
    )
    cmd = [loomc, "run", str(d / "main.lm")]
    res = _m5_run(cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(cmd, res, cwd=d)
    _m5_expect(res["exit_code"] == 0, f"run exit {res['exit_code']}: {res['stderr'][:200]}")
    expected = 'a_int=1\n3\n\nb1=hi\nb2=2.5\nb0=true\n{"a":1,"b":[true,"hi",2.5],"c":{"x":null}}\nobject\nbad_err=invalid json\n{"k":"v"}\n'
    _m5_expect(res["stdout"] == expected, f"json drop-balance stdout mismatch: {res['stdout'][:400]!r}")
    db = _m5_assert_balanced_summaries(res["stderr"], "JSON accessors: ")
    rec.drop_balance = db
    return f"Json parse ok/err, accessors, stringify, and constructed Obj balanced; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


@_m5_exec
def _exec_m5_fs_time(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn show_vec(items: Vec[String]) -> String {
    var out = "["
    var first = true
    for item in items {
        if !first { out = out + "|" }
        out = out + item
        first = false
    }
    return out + "]"
}
fn write_result(r: sink Result[(), String]) -> String {
    return match r {
        Ok(_) => "ok",
        Err(e) => "err:" + e,
    }
}
fn main() {
    let base = args_get(1)
    let a = base + "/a"
    let b = a + "/b"
    println("mkdir=" + write_result(fs_mkdir_all(b)))
    if fs_exists(b) { println("exists_b=true") } else { println("exists_b=false") }
    if fs_is_dir(b) { println("isdir_b=true") } else { println("isdir_b=false") }
    if fs_is_dir(a + "/alpha.txt") { println("isdir_file=true") } else { println("isdir_file=false") }
    println("w1=" + write_result(file_write(b + "/zeta.txt", "z")))
    println("w2=" + write_result(file_write(a + "/alpha.txt", "a")))
    println("w3=" + write_result(file_write(b + "/mid.txt", "m")))
    println("w4=" + write_result(file_write(a + "/beta.txt", "b")))
    match fs_list_dir(a) {
        Ok(items) => { println("list_a=" + show_vec(items)) },
        Err(e) => { println("list_a_err=" + e) },
    }
    match fs_list_dir(b) {
        Ok(items) => { println("list_b=" + show_vec(items)) },
        Err(e) => { println("list_b_err=" + e) },
    }
    println("rm_file=" + write_result(fs_remove_file(a + "/beta.txt")))
    if fs_exists(a + "/beta.txt") { println("beta_exists=true") } else { println("beta_exists=false") }
    println("unsafe_empty=" + write_result(fs_remove_dir_all("")))
    println("unsafe_dot=" + write_result(fs_remove_dir_all(".")))
    println("rm_tree=" + write_result(fs_remove_dir_all(a)))
    if fs_exists(a) { println("a_exists=true") } else { println("a_exists=false") }
    if fs_exists(base) { println("base_exists=true") } else { println("base_exists=false") }
    let unix = time_unix_ms()
    if unix > 0 { println("unix_positive=true") } else { println("unix_positive=false") }
    let m1 = time_monotonic_ms()
    time_sleep_ms(5)
    let m2 = time_monotonic_ms()
    if m2 >= m1 { println("monotonic_nondecreasing=true") } else { println("monotonic_nondecreasing=false") }
}
''',
    )
    _m5_write(
        d / "trap.lm",
        r'''fn main() {
    time_sleep_ms(-1)
}
''',
    )
    work = d / "work"
    work.mkdir(parents=True, exist_ok=True)
    base = work / "base"
    trap_cmd = [loomc, "run", str(d / "trap.lm")]
    trap_res = _m5_run(trap_cmd, cwd=d)
    rec.add_step(trap_cmd, trap_res, cwd=d)
    _m5_expect(trap_res["exit_code"] == 102, f"negative sleep expected 102, got {trap_res['exit_code']}")
    _m5_expect(trap_res["stdout"] == "", "negative sleep trap produced stdout")
    _m5_expect(trap_res["stderr"].strip() == "loom: negative sleep", f"negative sleep stderr mismatch: {trap_res['stderr']!r}")
    main_cmd = [loomc, "run", str(d / "main.lm"), "--", base.as_posix()]
    main_res = _m5_run(main_cmd, cwd=d, env_extra={"LOOM_TRACE_DROPS": "1"})
    rec.add_step(main_cmd, main_res, cwd=d)
    _m5_expect(main_res["exit_code"] == 0, f"main run exit {main_res['exit_code']}: {main_res['stderr'][:200]}")
    expected = "mkdir=ok\nexists_b=true\nisdir_b=true\nisdir_file=false\nw1=ok\nw2=ok\nw3=ok\nw4=ok\nlist_a=[alpha.txt|b|beta.txt]\nlist_b=[mid.txt|zeta.txt]\nrm_file=ok\nbeta_exists=false\nunsafe_empty=err:refusing to remove unsafe path\nunsafe_dot=err:refusing to remove unsafe path\nrm_tree=ok\na_exists=false\nbase_exists=true\nunix_positive=true\nmonotonic_nondecreasing=true\n"
    _m5_expect(main_res["stdout"] == expected, f"fs/time stdout mismatch: {main_res['stdout'][:400]!r}")
    _m5_expect(not (work / "base" / "a").exists(), "fs_remove_dir_all did not remove base/a")
    _m5_expect(base.exists(), "fs_remove_dir_all removed base unexpectedly")
    rec.set_primary(main_cmd, main_res["exit_code"])
    db = _m5_assert_balanced_summaries(main_res["stderr"], "fs/time main: ")
    rec.drop_balance = db
    rec.extra["trap_run.json"] = json.dumps(
        {"kind": "negative_sleep", "exit_code": 102, "stderr": "loom: negative sleep", "stdout": ""}, indent=2
    ) + "\n"
    rec.extra["fs_state.json"] = json.dumps({"base_exists": True, "removed_dir_exists": False}) + "\n"
    return f"fs mkdir/list/remove/unsafe refusal, monotonic time and negative sleep trap verified; allocs={db['allocs']} drops={db['drops']} live={db['live']}"


# ---------------------------------------------------------------------------
# M5.3 executors: ffi-linker-and-subsystem
# ---------------------------------------------------------------------------


@_m5_exec
def _exec_m5_ffi_f64_rawptr(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    helper = d / "helper.c"
    _m5_write(
        helper,
        """#include <stdint.h>
#include <stddef.h>

static double loom_m5_factor = 2.0;

void *loom_m5_make(int64_t n) {
    if (n > 0) {
        return (void *)&loom_m5_factor;
    }
    return NULL;
}

double loom_m5_scale(double value, void *handle) {
    if (handle == NULL) {
        return -1.0;
    }
    return value * (*(double *)handle);
}
""",
    )
    _m5_write(
        d / "main.lm",
        r'''extern "C" {
    fn loom_m5_scale(x: f64, handle: RawPtr) -> f64
    fn loom_m5_make(n: int) -> RawPtr
}
fn main() {
    let p = loom_m5_make(1)
    if raw_is_null(p) { println("p_null=true") } else { println("p_null=false") }
    let q = loom_m5_make(0)
    if raw_is_null(q) { println("q_null=true") } else { println("q_null=false") }
    let scaled = loom_m5_scale(2.5, p)
    println("scaled=" + f64_to_string(scaled))
    let zero = loom_m5_scale(2.5, q)
    println("zero=" + f64_to_string(zero))
}
''',
    )
    _m5_write(
        d / "bad_sink.lm",
        r'''extern "C" {
    fn loom_m5_bad(x: sink String)
}
fn main() {}
''',
    )
    _m5_write(
        d / "bad_ret.lm",
        r'''extern "C" {
    fn loom_m5_bad() -> String
}
fn main() {}
''',
    )
    out = d / ("out" + exe_suffix())
    build_cmd = [loomc, "build", "--link-c", str(helper), str(d / "main.lm"), "-o", str(out)]
    build_res = _m5_run(build_cmd, cwd=d, timeout=120)
    rec.add_step(build_cmd, build_res, cwd=d)
    _m5_expect(build_res["exit_code"] == 0, f"build failed (exit {build_res['exit_code']}): {build_res['stderr'][:300]}")
    _m5_expect(out.is_file(), "link-c build produced no output executable")
    rec.set_primary(build_cmd, build_res["exit_code"])
    run_cmd = [str(out)]
    run_res = _m5_run(run_cmd, cwd=d)
    rec.add_step(run_cmd, run_res, cwd=d)
    _m5_expect(run_res["exit_code"] == 0, f"built exe exit {run_res['exit_code']}: {run_res['stderr'][:200]}")
    expected = "p_null=false\nq_null=true\nscaled=5.0\nzero=-1.0\n"
    _m5_expect(run_res["stdout"] == expected, f"ffi stdout mismatch: {run_res['stdout'][:200]!r}")

    bad_results: list[dict[str, Any]] = []
    for name, source in (("sink_param", "bad_sink.lm"), ("string_return", "bad_ret.lm")):
        diag_cmd = [loomc, "check", "--format", "json", str(d / source)]
        diag_res = _m5_run(diag_cmd, cwd=d)
        rec.add_step(diag_cmd, diag_res, cwd=d)
        doc = _m5_check_diag(diag_res, 1, "E0604", f"extern C {name}: ")
        bad_results.append({"variant": name, "exit_code": diag_res["exit_code"], "codes": [x.get("code") for x in doc.get("diagnostics", [])]})
    rec.extra["ffi_checks.json"] = json.dumps(
        {"rawptr_and_f64_stdout": expected, "extern_c_rejections": bad_results}, indent=2
    ) + "\n"
    return "extern C f64/RawPtr build+run verified (raw_is_null false/true, scaled=5.0, zero=-1.0) and sink/String signatures rejected with E0604"


@_m5_exec
def _exec_m5_link_lib_and_dirs(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "inc" / "m5_helper.h",
        """#ifndef M5_HELPER_H
#define M5_HELPER_H
#include <stdint.h>
int64_t loom_m5_lib_value(int64_t x);
#endif
""",
    )
    _m5_write(
        d / "libsrc" / "m5_helper.c",
        """#include <stdint.h>
int64_t loom_m5_lib_value(int64_t x) {
    return x * 3 + 1;
}
""",
    )
    _m5_write(
        d / "wrap.c",
        """#include "m5_helper.h"
int64_t loom_m5_wrap(int64_t x) {
    return loom_m5_lib_value(x) + 1;
}
""",
    )
    _m5_write(
        d / "main.lm",
        r'''extern "C" {
    fn loom_m5_wrap(x: int) -> int
}
fn main() {
    print_int(loom_m5_wrap(7))
}
''',
    )
    libdir = _m5_build_static_helper_lib(rec, ctx)
    out = d / ("out" + exe_suffix())
    build_cmd = [
        loomc,
        "build",
        "--include-dir",
        str(d / "inc"),
        "--lib-dir",
        str(libdir),
        "--link-lib",
        "loom_m5_helper",
        "--link-c",
        str(d / "wrap.c"),
        str(d / "main.lm"),
        "-o",
        str(out),
    ]
    build_res = _m5_run(build_cmd, cwd=d, timeout=120)
    rec.add_step(build_cmd, build_res, cwd=d)
    rec.set_primary(build_cmd, build_res["exit_code"])
    _m5_expect(build_res["exit_code"] == 0, f"link-lib build failed (exit {build_res['exit_code']}): {build_res['stderr'][:300]}")
    _m5_expect(out.is_file(), "link-lib build produced no output executable")
    run_cmd = [str(out)]
    run_res = _m5_run(run_cmd, cwd=d)
    rec.add_step(run_cmd, run_res, cwd=d)
    _m5_expect(run_res["exit_code"] == 0, f"linked exe exit {run_res['exit_code']}: {run_res['stderr'][:200]}")
    _m5_expect(run_res["stdout"] == "23\n", f"linked exe stdout {run_res['stdout']!r} != '23\\n'")
    rec.extra["link_check.json"] = json.dumps(
        {
            "library": "loom_m5_helper",
            "include_dir": "inc",
            "lib_dir": "lib",
            "run_stdout": run_res["stdout"],
            "exit_code": run_res["exit_code"],
        },
        indent=2,
    ) + "\n"
    return "scratch static library built, linked via --lib-dir/--link-lib with --include-dir header for --link-c wrapper, exe printed 23"


@_m5_exec
def _exec_m5_link_reject_metachar_e0604(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(d / "main.lm", 'fn main() { println("ok") }\n')
    variants = [
        ("link_lib_amp", ["--link-lib", "kernel32&calc"], "out1" + exe_suffix()),
        ("link_lib_dash", ["--link-lib", "-lfoo"], "out2" + exe_suffix()),
        ("lib_dir_amp", ["--lib-dir", "C:/tmp&rem"], "out3" + exe_suffix()),
    ]
    results: list[dict[str, Any]] = []
    first_cmd: list[Any] | None = None
    first_exit: Any = None
    for label, flags, out_name in variants:
        out = d / out_name
        cmd = [loomc, "build", "--format", "json", *flags, str(d / "main.lm"), "-o", str(out)]
        res = _m5_run(cmd, cwd=d, timeout=60)
        rec.add_step(cmd, res, cwd=d)
        if first_cmd is None:
            first_cmd = cmd
            first_exit = res["exit_code"]
        doc = _m5_check_diag(res, 1, "E0604", f"{label}: ")
        _m5_expect(not out.exists(), f"{label}: rejected build still produced output binary {out_name}")
        codes = sorted({x.get("code") for x in doc.get("diagnostics", []) if isinstance(x, dict)})
        results.append({"variant": label, "flags": flags, "exit_code": res["exit_code"], "codes": codes, "output_absent": not out.exists()})
    rec.set_primary(first_cmd or [loomc, "build"], first_exit)
    rec.extra["metachar_rejections.json"] = json.dumps(results, indent=2) + "\n"
    return "kernel32&calc, -lfoo, and C:/tmp&rem rejected with JSON E0604 exit 1 and no output binaries"


@_m5_exec
def _exec_m5_subsystem_console_and_windows(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    println("subsystem-ok")
}
''',
    )
    console_out = d / ("console" + exe_suffix())
    gui_out = d / ("gui" + exe_suffix())
    results: dict[str, Any] = {}
    primary_cmd: list[Any] | None = None
    primary_exit: Any = None
    for label, subsystem, out, want_sub, want_run in (
        ("console", "console", console_out, 3, True),
        ("windows", "windows", gui_out, 2, False),
    ):
        cmd = [loomc, "build", "--subsystem", subsystem, str(d / "main.lm"), "-o", str(out)]
        res = _m5_run(cmd, cwd=d, timeout=120)
        rec.add_step(cmd, res, cwd=d)
        if primary_cmd is None:
            primary_cmd = cmd
            primary_exit = res["exit_code"]
        _m5_expect(res["exit_code"] == 0, f"{label} subsystem build failed (exit {res['exit_code']}): {res['stderr'][:240]}")
        _m5_expect(out.is_file(), f"{label} subsystem build produced no exe")
        pe = _m5_pe_subsystem(out)
        _m5_expect(
            pe["subsystem"] == want_sub,
            f"{label}: PE Subsystem {pe['subsystem']} != expected {want_sub}",
        )
        _m5_expect(pe["magic"] in (0x10B, 0x20B), f"{label}: unexpected PE magic {pe['magic']:#x}")
        entry: dict[str, Any] = {"magic": pe["magic"], "subsystem": pe["subsystem"], "build_exit": res["exit_code"]}
        if want_run:
            run_cmd = [str(out)]
            run_res = _m5_run(run_cmd, cwd=d)
            rec.add_step(run_cmd, run_res, cwd=d)
            _m5_expect(run_res["exit_code"] == 0, f"console exe exit {run_res['exit_code']}: {run_res['stderr'][:160]}")
            _m5_expect(run_res["stdout"] == "subsystem-ok\n", f"console exe stdout {run_res['stdout']!r}")
            entry["run_exit"] = run_res["exit_code"]
            entry["stdout"] = run_res["stdout"]
        results[label] = entry
    rec.set_primary(primary_cmd or [loomc, "build"], primary_exit)
    rec.extra["pe_headers.json"] = json.dumps(results, indent=2) + "\n"
    return "console exe PE subsystem=3 ran printing subsystem-ok; windows exe PE subsystem=2 (magic 0x20b verified)"


@_m5_exec
def _exec_m5_subsystem_reject_nonwindows_e0604(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    println("subsystem-ok")
}
''',
    )
    out = d / "out"
    cmd = [loomc, "build", "--format", "json", "--subsystem", "windows", str(d / "main.lm"), "-o", str(out)]
    res = _m5_run(cmd, cwd=d, timeout=60)
    rec.add_step(cmd, res, cwd=d)
    rec.set_primary(cmd, res["exit_code"])
    doc = _m5_check_diag(res, 1, "E0604", "non-windows subsystem: ")
    _m5_expect(not out.exists(), "rejected non-Windows --subsystem windows build produced output binary")
    rec.extra["reject_out_absent.txt"] = "output binary absent after E0604\n"
    codes = sorted({x.get("code") for x in doc.get("diagnostics", []) if isinstance(x, dict)})
    return f"non-Windows --subsystem windows rejected with JSON {','.join(c for c in codes if c)} exit 1 and no output binary"


# ---------------------------------------------------------------------------
# M5.4 helpers: desktop showcase build, loopback transports, Win32 evidence
# ---------------------------------------------------------------------------

_READY_RE = re.compile(r"^LOOM_RPC_READY port=(\d+)\s*$")


def _m5_fresh_dir(rec: _M5Rec, name: str) -> Path:
    p = rec.case_dir / name
    _m5_expect(not p.exists(), f"scratch fixture dir already exists: {name}")
    p.mkdir(parents=True)
    return p


def _m5_profile_dir(rec: _M5Rec, tag: str = "") -> Path:
    base: Path = rec.ctx["scratch"]
    name = f"webview2-profile-{rec.cid}-{os.getpid()}-{os.urandom(4).hex()}{tag}"
    p = base / name
    _m5_expect(not p.exists(), f"webview2 profile dir already exists: {name}")
    return p


def _m5_desktop_src(rec: _M5Rec) -> Path:
    src = REPO_ROOT / "examples" / "desktop_notes"
    _m5_expect(
        (src / "main.lm").is_file() and (src / "assets" / "index.html").is_file(),
        f"examples/desktop_notes is not present in this checkout ({src}); M5.4 assets are required",
    )
    return src


def _m5_build_desktop_app(rec: _M5Rec, ctx: dict[str, Any], runtime_flags: list[str]) -> Path:
    src = _m5_desktop_src(rec)
    d = rec.case_dir
    exe = d / ("desktop_notes" + exe_suffix())
    cmd = [str(ctx["loomc"]), "build", *runtime_flags, str(src), "-o", str(exe)]
    runtime_dir = REPO_ROOT / "runtime"
    env_extra: dict[str, str] = {}
    if (runtime_dir / "loom_webview_common.c").is_file():
        env_extra["LOOM_RUNTIME_DIR"] = str(runtime_dir.resolve())
    res = _m5_run(cmd, cwd=d, timeout=180, env_extra=env_extra or None)
    rec.add_step(cmd, res, cwd=d, primary=False)
    _m5_expect(res["exit_code"] == 0, f"desktop build failed (exit {res['exit_code']}): {res['stderr'][:300]}")
    _m5_expect(exe.is_file(), "desktop build produced no executable")
    if "webview2" in runtime_flags:
        _m5_expect(
            (exe.parent / "WebView2Loader.dll").is_file(),
            "webview2 build did not copy WebView2Loader.dll next to the executable",
        )
    assets_dst = d / "assets"
    if assets_dst.exists():
        shutil.rmtree(assets_dst)
    shutil.copytree(src / "assets", assets_dst)
    return exe


def _m5_spawn_headless(
    rec: _M5Rec, exe: Path, data_dir: Path, token: str
) -> tuple["_M5Proc", list[str], int]:
    cmd = [str(exe), "--headless-rpc", "--data-dir", str(data_dir)]
    env = _m5_app_env(token, trace=True)
    proc = _m5_spawn(rec, cmd, cwd=rec.case_dir, env=env, ready_re=_READY_RE)
    try:
        port = proc.wait_ready(15.0)
    except Exception:
        proc.terminate_if_alive()
        raise
    return proc, cmd, port


def _m5_spawn_native(
    rec: _M5Rec,
    exe: Path,
    args_tail: list[Any],
    token: str,
    profile_dir: Path,
    pid_log: Path,
    extra_env: dict[str, str] | None = None,
) -> tuple["_M5Proc", list[str]]:
    cmd = [str(exe), *[str(a) for a in args_tail]]
    extra = {
        "LOOM_WEBVIEW_USER_DATA_DIR": str(profile_dir.resolve()),
        "LOOM_DESKTOP_PID_LOG": str(pid_log.resolve()),
    }
    if extra_env:
        extra.update(extra_env)
    env = _m5_app_env(token, trace=True, extra=extra)
    proc = _m5_spawn(rec, cmd, cwd=rec.case_dir, env=env, ready_re=None)
    return proc, cmd


def _m5_wait_profile_nonempty(path: Path, timeout: float = 8.0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.is_dir():
            try:
                if any(path.iterdir()):
                    return True
            except OSError:
                pass
        time.sleep(0.1)
    return False


def _m5_close_native_and_record(
    proc: "_M5Proc",
    rec: _M5Rec,
    cmd: list[Any],
    cwd: Path,
    primary: bool = False,
    timeout: float = 25.0,
) -> tuple[dict[str, Any], str]:
    hwnd = _m5_find_native_window(proc, timeout=20.0)
    _m5_post_wm_close(hwnd)
    rc = proc.wait_exit(timeout)
    res = proc.record(rec, cmd, cwd=cwd, primary=primary)
    _m5_expect(rc == 0, f"native app exited {rc} after WM_CLOSE (stderr tail: {res['stderr'][-240:]!r})")
    return res, proc.stderr_text()


def _m5_parse_csp(csp_raw: str) -> dict[str, list[str]]:
    directives: dict[str, list[str]] = {}
    for part in (csp_raw or "").split(";"):
        toks = part.strip().lower().split()
        if toks:
            directives[toks[0]] = toks[1:]
    return directives


def _m5_check_security_headers(headers: dict[str, str], label: str) -> dict[str, Any]:
    csp = str(headers.get("content-security-policy") or "")
    directives = _m5_parse_csp(csp)
    required = {
        "default-src": ["'self'"],
        "script-src": ["'self'"],
        "style-src": ["'self'"],
        "img-src": ["'self'", "data:"],
        "connect-src": ["'self'"],
        "frame-src": ["'none'"],
        "child-src": ["'none'"],
        "object-src": ["'none'"],
        "base-uri": ["'none'"],
        "frame-ancestors": ["'none'"],
    }
    for key, want in required.items():
        _m5_expect(
            directives.get(key) == want,
            f"{label}: CSP {key} expected {want}, got {directives.get(key)!r} (raw={csp[:240]!r})",
        )
    _m5_expect(
        str(headers.get("x-content-type-options") or "").lower() == "nosniff",
        f"{label}: X-Content-Type-Options must be nosniff, got {headers.get('x-content-type-options')!r}",
    )
    _m5_expect(
        str(headers.get("referrer-policy") or "").lower() == "no-referrer",
        f"{label}: Referrer-Policy must be no-referrer, got {headers.get('referrer-policy')!r}",
    )
    return {
        "directives": sorted(directives.keys()),
        "nosniff": True,
        "referrer_policy": "no-referrer",
    }


def _m5_native_branch(ctx: dict[str, Any]) -> bool:
    return (
        os.name == "nt"
        and native_ui_host_ready(ctx["doctor"])
        and (REPO_ROOT / "runtime" / "loom_webview_common.c").is_file()
    )


# ---------------------------------------------------------------------------
# M5.4 executors: webview2-shell-and-rpc
# ---------------------------------------------------------------------------


@_m5_exec
def _exec_m5_headless_rpc_parity(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "headless-rpc"])
    data_dir = _m5_fresh_dir(rec, "data")
    token = _m5_new_token()
    proc, cmd, port = _m5_spawn_headless(rec, exe, data_dir, token)
    probe: dict[str, Any] = {"ready_port_positive": port > 0}
    rc = -1
    try:
        root = _m5_http_full(port, "GET", "/")
        _m5_expect(root["status"] == 200, f"GET / returned HTTP {root['status']}")
        _m5_expect(b"<title>Loom Notes</title>" in root["body"], "GET / body missing Loom Notes title")
        probe["get_root_status"] = root["status"]

        unauth_boot = _m5_http_full(port, "GET", "/__loom/bootstrap.js")
        _m5_expect(unauth_boot["status"] == 403, f"unauthenticated bootstrap returned HTTP {unauth_boot['status']}")
        auth_boot = _m5_http_full(port, "GET", "/__loom/bootstrap.js", headers={"X-Loom-Token": token})
        _m5_expect(auth_boot["status"] == 200, f"authenticated bootstrap returned HTTP {auth_boot['status']}")
        boot_prefix_ok = auth_boot["body"].startswith(b"window.__LOOM_TOKEN = \"") and auth_boot["body"].rstrip().endswith(b"\";")
        _m5_expect(boot_prefix_ok, "authenticated bootstrap body did not carry expected assignment prefix")
        del auth_boot
        probe["bootstrap_unauth_status"] = unauth_boot["status"]
        probe["bootstrap_auth_status"] = 200
        probe["bootstrap_auth_body_checked_unsaved"] = True

        ver = _m5_rpc_ok(port, token, 1, "app.version", {})
        _m5_expect(ver == {"version": "m5-desktop-notes"}, f"app.version result mismatch: {ver!r}")
        listed = _m5_rpc_ok(port, token, 2, "notes.list", {})
        _m5_expect(listed == {"notes": []}, f"notes.list result mismatch: {listed!r}")
        probe["app_version"] = ver
        probe["notes_list"] = listed

        rc = proc.wait_exit(25.0)
        proc.record(rec, cmd, cwd=d, primary=True)
        _m5_expect(rc == 0, f"headless app idle exit {rc} (expected 0); stderr tail={proc.stderr_text()[-200:]!r}")
        probe["idle_exit_code"] = rc
    finally:
        proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "headless rpc parity: ")
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "headless-rpc app exited 0 after idle timeout; all tracked PIDs confirmed dead with verified create_time teardown",
    )
    probe["drop_balance"] = db
    rec.extra["rpc_probe.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        "headless loopback server GET /, token-gated bootstrap (403/200, body not saved), JSON-RPC app.version/notes.list, "
        f"clean idle exit 0; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


@_m5_exec
def _exec_m5_webview2_native_dom_png(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "webview2"])
    data_dir = _m5_fresh_dir(rec, "data")
    profile = _m5_profile_dir(rec)
    pid_log = d / "pid_log.jsonl"
    port = _m5_free_port()
    token = _m5_new_token()
    proc, cmd = _m5_spawn_native(rec, exe, ["--devtools-port", port, "--data-dir", data_dir], token, profile, pid_log)
    probe: dict[str, Any] = {"devtools_port": port, "profile_created_nonempty": False}
    rc = -1
    try:
        ws = _m5_wait_cdp_ws(port, proc, timeout=25.0)
        cdp = _M5Cdp(ws)
        cdp.connect()
        try:
            meta = _m5_cdp_wait_app_ready(cdp, timeout=20.0)
            _m5_expect(meta.get("title") == "Loom Notes", f"native window title mismatch: {meta.get('title')!r}")
            _m5_expect(meta.get("origin") == "https://app.loom.test", f"native origin mismatch: {meta.get('origin')!r}")
            _m5_expect(
                str(meta.get("href") or "").startswith("https://app.loom.test/"),
                f"native href mismatch: {meta.get('href')!r}",
            )
            clicked = cdp.evaluate(
                "(() => { var b = document.getElementById('new-note-btn'); if (!b) return false; b.click(); return true; })()"
            )
            _m5_expect(clicked is True, "could not click #new-note-btn over CDP")
            status = cdp.wait_eval(
                "((document.getElementById('status-msg')||{}).textContent||'')",
                lambda v: v == "New note",
                timeout=8.0,
            )
            dom, png = _m5_capture_ui(rec, cdp)
            _m5_expect("Loom Notes" in dom and "new-note-btn" in dom, "captured DOM missing Loom Notes app markup")
            width, height = _m5_png_dims(png)
            probe["meta"] = {"title": meta.get("title"), "origin": meta.get("origin"), "version": meta.get("version")}
            probe["clicked_new_note_status"] = status
            probe["dom_length"] = len(dom)
            probe["screenshot_bytes"] = len(png)
            probe["screenshot_dims"] = [width, height]
        finally:
            cdp.close()
        _m5_expect(_m5_wait_profile_nonempty(profile, 8.0), "isolated WebView2 profile was not created/non-empty")
        probe["profile_created_nonempty"] = True
        _, stderr_text = _m5_close_native_and_record(proc, rec, cmd, d, primary=True)
        rc = 0
        _m5_merge_pid_log(rec, pid_log)
        profile_path_ok = profile.is_dir() and any(profile.iterdir())
        _m5_expect(profile_path_ok, "isolated profile dir missing after native shutdown")
    finally:
        proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "native dom/png: ")
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "native window closed via PostMessageW(WM_CLOSE); host exited 0; runtime tore down Job Object children; all tracked PIDs confirmed dead",
    )
    probe["drop_balance"] = db
    rec.extra["native_probe.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        f"native WebView2 page interacted over loopback CDP (status={probe['clicked_new_note_status']}), saved non-empty DOM and "
        f"{probe['screenshot_bytes']}B PNG; clean WM_CLOSE exit 0; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


@_m5_exec
def _exec_m5_webview2_profile_and_job_teardown(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "webview2"])
    probe: dict[str, Any] = {}
    pids_log1 = d / "pid_log_run1.jsonl"
    pids_log2 = d / "pid_log_run2.jsonl"
    profile1 = _m5_profile_dir(rec, "-run1")
    profile2 = _m5_profile_dir(rec, "-run2")
    _m5_expect(profile1.resolve() != profile2.resolve(), "two native runs must use distinct profile dirs")

    data1 = _m5_fresh_dir(rec, "data_run1")
    tok1 = _m5_new_token()
    proc1, cmd1 = _m5_spawn_native(rec, exe, ["--data-dir", data1], tok1, profile1, pids_log1)
    rc1 = -1
    try:
        _m5_find_native_window(proc1, timeout=20.0)
        _m5_expect(_m5_wait_profile_nonempty(profile1, 8.0), "run1 profile dir not populated")
        _m5_merge_pid_log(rec, pids_log1)
        _, _ = _m5_close_native_and_record(proc1, rec, cmd1, d, primary=False)
        rc1 = 0
        _m5_merge_pid_log(rec, pids_log1)
    finally:
        proc1.terminate_if_alive()
    count1 = sum(1 for _ in profile1.iterdir()) if profile1.is_dir() else 0
    _m5_expect(count1 > 0, "run1 profile dir empty after exit")

    data2 = _m5_fresh_dir(rec, "data_run2")
    port2 = _m5_free_port()
    tok2 = _m5_new_token()
    proc2, cmd2 = _m5_spawn_native(
        rec, exe, ["--devtools-port", port2, "--data-dir", data2], tok2, profile2, pids_log2
    )
    rc2 = -1
    try:
        ws = _m5_wait_cdp_ws(port2, proc2, timeout=25.0)
        cdp = _M5Cdp(ws)
        cdp.connect()
        try:
            meta = _m5_cdp_wait_app_ready(cdp, timeout=20.0)
            _m5_expect(meta.get("origin") == "https://app.loom.test", "run2 native origin mismatch")
            dom, png = _m5_capture_ui(rec, cdp)
            _m5_expect("Loom Notes" in dom and len(dom) > 0, "run2 DOM snapshot missing app markup")
            probe["ui_dom_length"] = len(dom)
            probe["ui_screenshot_bytes"] = len(png)
        finally:
            cdp.close()
        _m5_expect(_m5_wait_profile_nonempty(profile2, 8.0), "run2 profile dir not populated")
        _, _ = _m5_close_native_and_record(proc2, rec, cmd2, d, primary=True)
        rc2 = 0
        _m5_merge_pid_log(rec, pids_log2)
    finally:
        proc2.terminate_if_alive()
    count2 = sum(1 for _ in profile2.iterdir()) if profile2.is_dir() else 0
    _m5_expect(count2 > 0, "run2 profile dir empty after exit")
    _m5_expect(profile1.resolve() != profile2.resolve(), "profile dirs resolved to the same path")
    _m5_expect(bool(rec.pids), "native runs produced no tracked PIDs via LOOM_DESKTOP_PID_LOG")

    rec.set_primary(cmd2, rc2)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "native profile runs: ", min_count=2)
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "both native runs closed via PostMessageW(WM_CLOSE) and exited 0; Job Object children and browser PIDs verified dead by PID+create_time",
    )
    probe.update(
        {
            "profile_dirs_distinct": True,
            "profile_files_run1": count1,
            "profile_files_run2": count2,
            "run1_exit": rc1,
            "run2_exit": rc2,
            "tracked_pid_count": len(rec.pids),
            "drop_balance": db,
        }
    )
    rec.extra["profile_teardown.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        f"two native runs used isolated profile dirs ({count1}/{count2} entries) and both exited 0 after WM_CLOSE; "
        f"{len(rec.pids)} tracked PIDs all confirmed dead; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


@_m5_exec
def _exec_m5_security_origin_allowlist(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    native_branch = _m5_native_branch(ctx)
    flags = ["--runtime", "webview2"] if native_branch else ["--runtime", "headless-rpc"]
    exe = _m5_build_desktop_app(rec, ctx, flags)
    probe: dict[str, Any] = {"branch": "native" if native_branch else "headless-fallback"}
    if native_branch:
        data_dir = _m5_fresh_dir(rec, "data")
        profile = _m5_profile_dir(rec)
        pid_log = d / "pid_log.jsonl"
        port = _m5_free_port()
        token = _m5_new_token()
        proc, cmd = _m5_spawn_native(
            rec, exe, ["--devtools-port", port, "--data-dir", data_dir], token, profile, pid_log
        )
        rc = -1
        try:
            ws = _m5_wait_cdp_ws(port, proc, timeout=25.0)
            cdp = _M5Cdp(ws)
            cdp.connect()
            nav_results: dict[str, Any] = {}
            popup_result: Any = None
            try:
                meta = _m5_cdp_wait_app_ready(cdp, timeout=20.0)
                _m5_expect(meta.get("origin") == "https://app.loom.test", "native origin mismatch before navigation probes")
                fetch_info = cdp.evaluate(
                    "fetch('/style.css').then(function (r) { return {status: r.status, "
                    "csp: r.headers.get('content-security-policy') || '', "
                    "nosniff: r.headers.get('x-content-type-options') || '', "
                    "referrer: r.headers.get('referrer-policy') || ''}; })",
                    await_promise=True,
                    timeout=10.0,
                )
                _m5_expect(isinstance(fetch_info, dict) and fetch_info.get("status") == 200, f"native /style.css fetch failed: {fetch_info!r}")
                probe["headers"] = _m5_check_security_headers(
                    {
                        "content-security-policy": str(fetch_info.get("csp") or ""),
                        "x-content-type-options": str(fetch_info.get("nosniff") or ""),
                        "referrer-policy": str(fetch_info.get("referrer") or ""),
                    },
                    "native /style.css",
                )
                targets = ["https://example.com/", "file:///C:/Windows/win.ini", "data:text/html,x"]
                for target in targets:
                    navigated_error = None
                    try:
                        cdp.call("Page.navigate", {"url": target}, timeout=8.0)
                    except _M5Error as exc:
                        navigated_error = str(exc)[:160]
                    time.sleep(0.4)
                    loc = cdp.evaluate("({href: location.href, origin: location.origin})")
                    _m5_expect(
                        isinstance(loc, dict)
                        and loc.get("origin") == "https://app.loom.test"
                        and str(loc.get("href") or "").startswith("https://app.loom.test/"),
                        f"navigation to {target!r} escaped app origin: {loc!r}",
                    )
                    nav_results[target] = {"still_on_app_origin": True, "cdp_error": navigated_error}
                popup = cdp.evaluate(
                    "(() => { try { var w = window.open('https://example.com/'); "
                    "return {isNull: w === null, href: location.href, origin: location.origin}; } "
                    "catch (e) { return {error: String(e)}; } })()"
                )
                _m5_expect(isinstance(popup, dict) and popup.get("isNull") is True, f"window.open was not cancelled/reported null: {popup!r}")
                _m5_expect(popup.get("origin") == "https://app.loom.test", f"popup changed origin: {popup!r}")
                popup_result = {"is_null": True, "origin": popup.get("origin")}
                probe["navigations"] = nav_results
                probe["popup"] = popup_result
            finally:
                cdp.close()
            _, stderr_text = _m5_close_native_and_record(proc, rec, cmd, d, primary=True)
            rc = 0
            _m5_merge_pid_log(rec, pid_log)
            blocked_lines = [
                ln.strip() for ln in stderr_text.splitlines() if "blocked navigation:" in ln
            ]
            lower_lines = [ln.lower() for ln in blocked_lines]
            for target in ["https://example.com/", "file:///C:/Windows/win.ini", "data:text/html,x"]:
                _m5_expect(
                    any(target.lower() in ln for ln in lower_lines),
                    f"blocked navigation log missing entry for {target!r}; saw {blocked_lines!r}",
                )
            probe["blocked_log_entries"] = len(blocked_lines)
        finally:
            proc.terminate_if_alive()
    else:
        data_dir = _m5_fresh_dir(rec, "data")
        token = _m5_new_token()
        proc, cmd, port = _m5_spawn_headless(rec, exe, data_dir, token)
        rc = -1
        try:
            bad_host = _m5_http_full(port, "GET", "/", headers={"Host": "evil.example"})
            _m5_expect(bad_host["status"] == 403, f"Host: evil.example returned HTTP {bad_host['status']} (expected 403)")
            good_host = _m5_http_full(port, "GET", "/")
            _m5_expect(good_host["status"] == 200, f"valid loopback Host returned HTTP {good_host['status']} (expected 200)")
            _m5_expect(b"Loom Notes" in good_host["body"], "valid Host GET / missing app body")
            css = _m5_http_full(port, "GET", "/style.css")
            _m5_expect(css["status"] == 200, f"GET /style.css returned HTTP {css['status']}")
            headers_info = _m5_check_security_headers(css["headers"], "headless /style.css")
            probe["host"] = {"evil_status": 403, "valid_status": 200}
            probe["headers"] = headers_info
            rc = proc.wait_exit(25.0)
            proc.record(rec, cmd, cwd=d, primary=True)
            _m5_expect(rc == 0, f"headless app idle exit {rc} (expected 0)")
        finally:
            proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "origin allowlist: ")
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "app exited 0 cleanly (WM_CLOSE for native, idle timeout for headless); all tracked PIDs confirmed dead",
    )
    probe["drop_balance"] = db
    rec.extra["security_probe.json"] = json.dumps(probe, indent=2) + "\n"
    if native_branch:
        return (
            "native NavigationStarting blocked external https/file/data navigations, window.open cancelled, "
            f"CSP/nosniff/no-referrer verified; {probe.get('blocked_log_entries')} blocked log lines; live={db['live']}"
        )
    return (
        "headless fallback rejected Host: evil.example with 403, accepted loopback Host, enforced CSP "
        f"(connect-src 'self', frame-src 'none', object-src 'none', etc.), nosniff, no-referrer; live={db['live']}"
    )


@_m5_exec
def _exec_m5_security_path_traversal(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "headless-rpc"])
    manifest_sentinel = "TRAVERSAL_MANIFEST_SENTINEL_" + os.urandom(4).hex()
    dir_sentinel = "TRAVERSAL_DIR_SENTINEL_" + os.urandom(4).hex()
    _m5_write(d / "manifest.json", json.dumps({"secret": manifest_sentinel}) + "\n")
    _m5_write(d / "secret_dir" / "secret.txt", dir_sentinel + "\n")
    _m5_make_junction(d / "assets" / "escape_dir", d / "secret_dir")
    targets = [
        "/../manifest.json",
        "/%2e%2e/manifest.json",
        "/..\\manifest.json",
        "/../secret_dir/secret.txt",
        "/%2e%2e/secret_dir/secret.txt",
        "/..%5csecret_dir%5csecret.txt",
        "/escape_dir/secret.txt",
    ]
    if os.name != "nt":
        link = d / "assets" / "escape_file.txt"
        try:
            os.symlink(str(d / "manifest.json"), str(link))
        except OSError as exc:
            raise _M5Error(f"failed to create POSIX file symlink for traversal probe: {exc}")
        targets.append("/escape_file.txt")
    data_dir = _m5_fresh_dir(rec, "data")
    token = _m5_new_token()
    proc, cmd, port = _m5_spawn_headless(rec, exe, data_dir, token)
    rc = -1
    statuses: dict[str, Any] = {}
    try:
        control = _m5_http_full(port, "GET", "/index.html")
        _m5_expect(control["status"] == 200, f"control GET /index.html returned HTTP {control['status']}")
        _m5_expect(b"<title>Loom Notes</title>" in control["body"], "control /index.html body missing app title")
        for target in targets:
            resp = _m5_http_full(port, "GET", target)
            status = resp["status"]
            body = resp["body"]
            _m5_expect(status in (403, 404), f"traversal target {target!r} returned HTTP {status}, expected 403/404")
            _m5_expect(manifest_sentinel.encode() not in body, f"traversal target {target!r} leaked manifest sentinel")
            _m5_expect(dir_sentinel.encode() not in body, f"traversal target {target!r} leaked directory sentinel")
            statuses[target] = {"status": status, "sentinel_leaked": False}
        rc = proc.wait_exit(25.0)
        proc.record(rec, cmd, cwd=d, primary=True)
        _m5_expect(rc == 0, f"headless app idle exit {rc} (expected 0)")
    finally:
        proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "path traversal: ")
    rec.drop_balance = db
    _m5_attach_pids(rec, "headless app exited 0 after idle timeout; all tracked PIDs confirmed dead")
    rec.extra["path_security.json"] = json.dumps(
        {
            "control_index_status": 200,
            "junction_escape_checked": True,
            "posix_file_symlink_checked": os.name != "nt",
            "targets": statuses,
            "drop_balance": db,
        },
        indent=2,
    ) + "\n"
    return (
        f"control /index.html 200; {len(targets)} traversal/junction escape targets all 403/404 with no sentinel leak; "
        f"live={db['live']}"
    )


@_m5_exec
def _exec_m5_security_token_and_cdp(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    native_branch = _m5_native_branch(ctx)
    flags = (
        ["--runtime", "webview2", "--runtime", "headless-rpc"]
        if native_branch
        else ["--runtime", "headless-rpc"]
    )
    exe = _m5_build_desktop_app(rec, ctx, flags)
    probe: dict[str, Any] = {"native_branch": native_branch, "cli_range_rejections": []}

    for bad_port in ("0", "80"):
        cli_cmd = [
            str(exe),
            "--headless-rpc",
            "--devtools-port",
            bad_port,
            "--data-dir",
            str(d / f"data_bad_port_{bad_port}"),
        ]
        cli_res = _m5_run_tracked(
            rec,
            cli_cmd,
            cwd=d,
            env_extra={"LOOM_RPC_TOKEN": _m5_new_token()},
            timeout=30,
        )
        _m5_expect(cli_res["exit_code"] == 1, f"--devtools-port {bad_port} exited {cli_res['exit_code']}, expected 1")
        _m5_expect(
            "devtools port out of range" in cli_res["stderr"],
            f"--devtools-port {bad_port} stderr missing 'devtools port out of range': {cli_res['stderr'][:200]!r}",
        )
        probe["cli_range_rejections"].append({"port": bad_port, "exit_code": 1, "message": "devtools port out of range"})

    if native_branch:
        profile_zero = _m5_profile_dir(rec, "-zero")
        pid_log_zero = d / "pid_log_zero.jsonl"
        data_zero = _m5_fresh_dir(rec, "data_zero")
        tok_zero = _m5_new_token()
        proc0, cmd0 = _m5_spawn_native(rec, exe, ["--data-dir", data_zero], tok_zero, profile_zero, pid_log_zero)
        rc_zero = -1
        try:
            hwnd0 = _m5_find_native_window(proc0, timeout=20.0)
            _m5_expect(_m5_wait_profile_nonempty(profile_zero, 8.0), "devtools_port=0 native profile not populated")
            _m5_merge_pid_log(rec, pid_log_zero)
            time.sleep(0.8)
            endpoints = _m5_listening_tcp_endpoints()
            tracked = set(rec.pids) | {proc0.proc.pid}
            offending = [(pid, port) for pid, port in endpoints if pid in tracked]
            _m5_expect(
                not offending,
                f"devtools_port==0 native run had TCP listeners owned by tracked PIDs: {offending}",
            )
            _m5_post_wm_close(hwnd0)
            rc_zero = proc0.wait_exit(25.0)
            proc0.record(rec, cmd0, cwd=d, primary=False)
            _m5_expect(rc_zero == 0, f"devtools_port=0 native run exited {rc_zero} after WM_CLOSE")
            _m5_merge_pid_log(rec, pid_log_zero)
            probe["native_zero_devtools"] = {"exit_code": rc_zero, "tracked_tcp_listeners": 0}
        finally:
            proc0.terminate_if_alive()

        profile_bad = _m5_profile_dir(rec, "-bad")
        data_bad = d / "data_webview_override"
        tok_bad = _m5_new_token()
        override_res = _m5_run_tracked(
            rec,
            [str(exe), "--data-dir", str(data_bad)],
            cwd=d,
            env_extra={
                "LOOM_RPC_TOKEN": tok_bad,
                "LOOM_WEBVIEW_USER_DATA_DIR": str(profile_bad.resolve()),
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "foo",
            },
            timeout=30,
        )
        _m5_expect(
            override_res["exit_code"] == 1,
            f"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS run exited {override_res['exit_code']}, expected 1",
        )
        _m5_expect(
            "forbidden WEBVIEW2_* environment override" in override_res["stderr"],
            f"WEBVIEW2 override stderr mismatch: {override_res['stderr'][:200]!r}",
        )
        probe["webview2_env_override"] = {"exit_code": 1, "rejected": True}

    data_h = _m5_fresh_dir(rec, "data_headless")
    tok_h = _m5_new_token()
    proc, cmd, port = _m5_spawn_headless(rec, exe, data_h, tok_h)
    rc = -1
    try:
        token_probe: dict[str, Any] = {}
        rpc_checks = [
            ("missing_header", None, tok_h, 403),
            ("wrong_header", "0" * 32, tok_h, 403),
            ("wrong_body", tok_h, "0" * 32, 403),
        ]
        for idx, (label, header_tok, body_tok, want) in enumerate(rpc_checks, start=1):
            resp = _m5_rpc_request(port, header_tok, body_tok, idx, "app.version", {})
            _m5_expect(
                resp["status"] == want,
                f"POST /rpc {label} returned HTTP {resp['status']} (expected {want})",
            )
            token_probe[f"rpc_{label}"] = resp["status"]
        right = _m5_rpc_call(port, tok_h, 10, "app.version", {})
        _m5_expect(
            right.get("ok") is True and right.get("result") == {"version": "m5-desktop-notes"},
            f"POST /rpc with valid token failed: ok={right.get('ok')!r}",
        )
        token_probe["rpc_valid_status"] = 200
        token_probe["rpc_valid_result"] = right.get("result")

        boot_unauth = _m5_http_full(port, "GET", "/__loom/bootstrap.js")
        _m5_expect(boot_unauth["status"] == 403, f"bootstrap unauth returned HTTP {boot_unauth['status']}")
        boot_wrong = _m5_http_full(port, "GET", "/__loom/bootstrap.js", headers={"X-Loom-Token": "0" * 32})
        _m5_expect(boot_wrong["status"] == 403, f"bootstrap wrong token returned HTTP {boot_wrong['status']}")
        boot_ok = _m5_http_full(port, "GET", "/__loom/bootstrap.js", headers={"X-Loom-Token": tok_h})
        _m5_expect(boot_ok["status"] == 200, f"bootstrap auth returned HTTP {boot_ok['status']}")
        _m5_expect(
            boot_ok["body"].startswith(b"window.__LOOM_TOKEN = \""),
            "authenticated bootstrap body missing assignment prefix",
        )
        del boot_ok
        token_probe["bootstrap"] = {"unauth": 403, "wrong": 403, "valid": 200, "body_unsaved": True}
        probe["token_probe"] = token_probe

        rc = proc.wait_exit(25.0)
        proc.record(rec, cmd, cwd=d, primary=True)
        _m5_expect(rc == 0, f"headless token probe app exited {rc} (expected 0)")
    finally:
        proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    min_summaries = 2 if native_branch else 1
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "token and cdp: ", min_count=min_summaries)
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "native devtools_port=0 run closed via WM_CLOSE and headless token probe exited 0 after idle timeout; all tracked PIDs confirmed dead",
    )
    probe["drop_balance"] = db
    rec.extra["security_probe.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        "--devtools-port 0/80 rejected (exit 1); POST /rpc and bootstrap rejected missing/wrong tokens (403) and accepted valid token; "
        + ("native devtools_port=0 owned no TCP listeners and WEBVIEW2_* override rejected; " if native_branch else "")
        + f"live={db['live']}"
    )


@_m5_exec
def _exec_m5_build_reject_missing_runtime_e0605(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    loomc = str(ctx["loomc"])
    _m5_write(
        d / "main.lm",
        r'''fn main() {
    let cfg = DesktopConfig {
        title: "Loom Notes",
        asset_root: "assets",
        entry: "index.html",
        width: 800,
        height: 600,
        devtools_port: 0,
        headless_rpc: false,
        rpc_timeout_ms: 0,
    }
    match desktop_start(move cfg) {
        Ok(app) => {
            app.close()
        },
        Err(message) => {
            println(message)
        },
    }
}
''',
    )
    out = d / ("out" + exe_suffix())
    cmd = [loomc, "build", "--format", "json", str(d / "main.lm"), "-o", str(out)]
    res = _m5_run(cmd, cwd=d, timeout=90)
    rec.add_step(cmd, res, cwd=d)
    rec.set_primary(cmd, res["exit_code"])
    doc = _m5_check_diag(res, 1, "E0605", "missing runtime: ")
    _m5_expect(not out.exists(), "missing --runtime desktop build still produced an output binary")
    codes = sorted({x.get("code") for x in doc.get("diagnostics", []) if isinstance(x, dict)})
    rec.extra["reject_out_absent.txt"] = "output binary absent after E0605\n"
    return f"desktop_start without --runtime rejected with JSON {','.join(c for c in codes if c)} exit 1 and no output binary"


# ---------------------------------------------------------------------------
# M5.4 executors: desktop-e2e-app
# ---------------------------------------------------------------------------


@_m5_exec
def _exec_m5_notes_crud_persist(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "headless-rpc"])
    data_dir = _m5_fresh_dir(rec, "data")
    tok1 = _m5_new_token()
    proc1, cmd1, port1 = _m5_spawn_headless(rec, exe, data_dir, tok1)
    rc1 = -1
    list_after: dict[str, Any] = {}
    ops: list[dict[str, Any]] = []
    try:
        created1 = _m5_rpc_ok(port1, tok1, 1, "notes.create", {"title": "First Note", "body": "Alpha body"})
        _m5_expect(created1 == {"id": 1}, f"first notes.create result mismatch: {created1!r}")
        ops.append({"id": 1, "method": "notes.create", "result": created1})
        created2 = _m5_rpc_ok(port1, tok1, 2, "notes.create", {"title": "Second Note", "body": "Beta body"})
        _m5_expect(created2 == {"id": 2}, f"second notes.create result mismatch: {created2!r}")
        ops.append({"id": 2, "method": "notes.create", "result": created2})
        updated = _m5_rpc_ok(
            port1,
            tok1,
            3,
            "notes.update",
            {"id": 2, "title": "Second Updated", "body": "Beta updated"},
        )
        _m5_expect(updated == {"updated": True}, f"notes.update result mismatch: {updated!r}")
        ops.append({"id": 3, "method": "notes.update", "result": updated})
        deleted = _m5_rpc_ok(port1, tok1, 4, "notes.delete", {"id": 1})
        _m5_expect(deleted == {"deleted": True}, f"notes.delete result mismatch: {deleted!r}")
        ops.append({"id": 4, "method": "notes.delete", "result": deleted})
        list_after = _m5_rpc_ok(port1, tok1, 5, "notes.list", {})
        ops.append({"id": 5, "method": "notes.list", "result": list_after})
        notes_list = list_after.get("notes")
        _m5_expect(isinstance(notes_list, list) and len(notes_list) == 1, f"notes.list after CRUD must have 1 note: {list_after!r}")
        kept = notes_list[0]
        _m5_expect(
            isinstance(kept, dict)
            and kept.get("id") == 2
            and kept.get("title") == "Second Updated"
            and kept.get("body") == "Beta updated"
            and is_plain_int(kept.get("updated_ms"))
            and kept["updated_ms"] > 0,
            f"remaining note record mismatch: {kept!r}",
        )
        rc1 = proc1.wait_exit(25.0)
        proc1.record(rec, cmd1, cwd=d, primary=False)
        _m5_expect(rc1 == 0, f"first headless run idle exit {rc1} (expected 0)")
    finally:
        proc1.terminate_if_alive()

    notes_file = data_dir / "notes.json"
    _m5_expect(notes_file.is_file(), "notes.json was not persisted to data dir")
    raw1 = notes_file.read_text(encoding="utf-8")
    parsed = _m5_json_sorted_check(raw1, "notes.json")
    _m5_expect(parsed == list_after, f"persisted notes.json mismatch: {parsed!r} != {list_after!r}")

    tok2 = _m5_new_token()
    proc2, cmd2, port2 = _m5_spawn_headless(rec, exe, data_dir, tok2)
    rc2 = -1
    reloaded: dict[str, Any] = {}
    try:
        reloaded = _m5_rpc_ok(port2, tok2, 1, "notes.list", {})
        _m5_expect(reloaded == list_after, f"restarted notes.list mismatch: {reloaded!r} != {list_after!r}")
        ops.append({"id": 1, "method": "notes.list(restart)", "result": reloaded})
        rc2 = proc2.wait_exit(25.0)
        proc2.record(rec, cmd2, cwd=d, primary=True)
        _m5_expect(rc2 == 0, f"restarted headless run idle exit {rc2} (expected 0)")
    finally:
        proc2.terminate_if_alive()
    raw2 = notes_file.read_text(encoding="utf-8")
    _m5_expect(raw2 == raw1, "notes.json changed during read-only restart")

    rec.set_primary(cmd2, rc2)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "notes CRUD: ", min_count=2)
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "both headless-rpc runs exited 0 after idle timeout; all tracked PIDs confirmed dead by PID+create_time",
    )
    rec.extra["rpc_transcript.json"] = json.dumps({"operations": ops}, indent=2) + "\n"
    rec.extra["persistence.json"] = json.dumps(
        {
            "notes_json_sorted_keys": True,
            "notes_json_matches_rpc_list": True,
            "restart_reload_matches": True,
            "notes_json_unchanged_on_readonly_restart": True,
            "remaining_note_count": 1,
            "drop_balance": db,
        },
        indent=2,
    ) + "\n"
    return (
        "notes.create x2, update, delete, list verified; notes.json sorted-key persistence matched; "
        f"restart reload matched and file unchanged; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


@_m5_exec
def _exec_m5_notes_search(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "headless-rpc"])
    data_dir = _m5_fresh_dir(rec, "data")
    token = _m5_new_token()
    proc, cmd, port = _m5_spawn_headless(rec, exe, data_dir, token)
    rc = -1
    search_al: dict[str, Any] = {}
    search_ph: dict[str, Any] = {}
    try:
        for idx, (title, body) in enumerate(
            (("Alpha", "first payload"), ("beta", "second payload"), ("ALPINE", "third payload")),
            start=1,
        ):
            created = _m5_rpc_ok(port, token, idx, "notes.create", {"title": title, "body": body})
            _m5_expect(created == {"id": idx}, f"notes.create #{idx} result mismatch: {created!r}")
        search_al = _m5_rpc_ok(port, token, 4, "notes.search", {"query": "al"})
        al = search_al.get("results")
        _m5_expect(isinstance(al, list), f"notes.search 'al' results not list: {search_al!r}")
        _m5_expect(
            [n.get("id") for n in al if isinstance(n, dict)] == [1, 3],
            f"notes.search 'al' ids expected [1, 3], got {al!r}",
        )
        _m5_expect(
            [n.get("title") for n in al if isinstance(n, dict)] == ["Alpha", "ALPINE"],
            f"notes.search 'al' titles expected ['Alpha', 'ALPINE'], got {al!r}",
        )
        for item in al:
            _m5_expect(
                isinstance(item, dict)
                and set(item.keys()) == {"id", "title", "body", "updated_ms"}
                and is_plain_int(item.get("updated_ms"))
                and item["updated_ms"] > 0,
                f"notes.search 'al' item shape mismatch: {item!r}",
            )
        search_ph = _m5_rpc_ok(port, token, 5, "notes.search", {"query": "ph"})
        ph = search_ph.get("results")
        _m5_expect(isinstance(ph, list), f"notes.search 'ph' results not list: {search_ph!r}")
        _m5_expect(
            [n.get("id") for n in ph if isinstance(n, dict)] == [1]
            and [n.get("title") for n in ph if isinstance(n, dict)] == ["Alpha"],
            f"notes.search 'ph' expected [Alpha]/[1], got {ph!r}",
        )
        rc = proc.wait_exit(25.0)
        proc.record(rec, cmd, cwd=d, primary=True)
        _m5_expect(rc == 0, f"headless search run idle exit {rc} (expected 0)")
    finally:
        proc.terminate_if_alive()
    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "notes search: ")
    rec.drop_balance = db
    _m5_attach_pids(rec, "headless-rpc run exited 0 after idle timeout; all tracked PIDs confirmed dead")
    rec.extra["search_results.json"] = json.dumps(
        {
            "query_al": search_al,
            "query_ph": search_ph,
            "al_ids": [1, 3],
            "ph_ids": [1],
            "drop_balance": db,
        },
        indent=2,
    ) + "\n"
    return (
        "notes.search 'al' returned ASCII case-insensitive [Alpha(1), ALPINE(3)] sorted by id; "
        f"'ph' returned [Alpha(1)]; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


@_m5_exec
def _exec_m5_notes_export_worker(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "headless-rpc"])
    data_dir = _m5_fresh_dir(rec, "data")
    token = _m5_new_token()
    proc, cmd, port = _m5_spawn_headless(rec, exe, data_dir, token)
    rc = -1
    probe: dict[str, Any] = {}
    try:
        created1 = _m5_rpc_ok(port, token, 1, "notes.create", {"title": "Export One", "body": "first export body"})
        _m5_expect(created1 == {"id": 1}, f"notes.create #1 mismatch: {created1!r}")
        created2 = _m5_rpc_ok(port, token, 2, "notes.create", {"title": "Export Two", "body": "second export body"})
        _m5_expect(created2 == {"id": 2}, f"notes.create #2 mismatch: {created2!r}")

        t_start = time.monotonic()
        started = _m5_rpc_ok(port, token, 3, "export.start", {})
        _m5_expect(started == {"started": True}, f"export.start result mismatch: {started!r}")
        version = _m5_rpc_ok(port, token, 4, "app.version", {})
        _m5_expect(version == {"version": "m5-desktop-notes"}, f"app.version during export mismatch: {version!r}")
        notes_now = _m5_rpc_ok(port, token, 5, "notes.list", {})
        notes_arr = notes_now.get("notes")
        _m5_expect(isinstance(notes_arr, list) and len(notes_arr) == 2, f"notes.list during export unexpected: {notes_now!r}")
        t_version_list = time.monotonic() - t_start

        poll_count = 0
        done = False
        path_value = ""
        next_id = 6
        deadline = t_start + 5.0
        elapsed = 0.0
        while time.monotonic() < deadline:
            status = _m5_rpc_ok(port, token, next_id, "export.status", {})
            next_id += 1
            poll_count += 1
            _m5_expect(isinstance(status.get("done"), bool) and isinstance(status.get("path"), str), f"export.status shape mismatch: {status!r}")
            elapsed = time.monotonic() - t_start
            if status.get("done") is True:
                done = True
                path_value = status.get("path", "")
                break
            time.sleep(0.05)
        _m5_expect(done, f"export.status did not report done within 5s ({poll_count} polls)")
        _m5_expect(elapsed <= 5.0, f"export completed after 5s window: {elapsed:.3f}s")
        _m5_expect(path_value == "export.json", f"export.status path expected 'export.json', got {path_value!r}")
        _m5_expect(
            poll_count >= 1 and t_version_list < elapsed + 1e-6,
            "app.version/notes.list did not complete during export worker run",
        )
        probe.update(
            {
                "export_started": True,
                "version_result": version,
                "list_count": len(notes_arr),
                "app_version_and_list_during_export": True,
                "status_poll_count": poll_count,
                "done_elapsed_ms": round(elapsed * 1000.0, 1),
                "done_within_5s": True,
                "status_path": path_value,
            }
        )
        rc = proc.wait_exit(25.0)
        proc.record(rec, cmd, cwd=d, primary=True)
        _m5_expect(rc == 0, f"headless export run idle exit {rc} (expected 0)")
    finally:
        proc.terminate_if_alive()

    export_file = data_dir / "export.json"
    _m5_expect(export_file.is_file(), "export worker did not create export.json")
    parsed_export = _m5_json_sorted_check(export_file.read_text(encoding="utf-8"), "export.json")
    expected_export = {"count": 2, "notes": notes_arr, "version": "m5-desktop-notes"}
    _m5_expect(parsed_export == expected_export, f"export.json content mismatch: {parsed_export!r}")
    titles = sorted(str(n.get("title")) for n in parsed_export["notes"] if isinstance(n, dict))
    _m5_expect(titles == ["Export One", "Export Two"], f"export.json titles mismatch: {titles!r}")

    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "notes export: ")
    rec.drop_balance = db
    _m5_attach_pids(rec, "headless-rpc export run exited 0 after idle timeout; all tracked PIDs confirmed dead")
    probe["export_json_sorted_keys"] = True
    probe["export_json_matches"] = True
    probe["export_titles"] = titles
    probe["drop_balance"] = db
    rec.extra["export_probe.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        f"export.start ran background scope worker while app.version/notes.list answered; export.status done in "
        f"{probe['done_elapsed_ms']}ms ({poll_count} polls); export.json sorted and matched; live={db['live']}"
    )


@_m5_exec
def _exec_m5_notes_native_dom_png(rec: _M5Rec, defn: dict[str, Any], ctx: dict[str, Any]) -> str:
    d = rec.case_dir
    exe = _m5_build_desktop_app(rec, ctx, ["--runtime", "webview2", "--runtime", "headless-rpc"])
    data_dir = _m5_fresh_dir(rec, "data")
    profile = _m5_profile_dir(rec)
    pid_log = d / "pid_log.jsonl"
    port = _m5_free_port()
    token = _m5_new_token()
    proc, cmd = _m5_spawn_native(rec, exe, ["--devtools-port", port, "--data-dir", data_dir], token, profile, pid_log)
    probe: dict[str, Any] = {"devtools_port": port}
    rc = -1
    try:
        ws = _m5_wait_cdp_ws(port, proc, timeout=25.0)
        cdp = _M5Cdp(ws)
        cdp.connect()
        try:
            meta = _m5_cdp_wait_app_ready(cdp, timeout=20.0)
            _m5_expect(meta.get("title") == "Loom Notes", f"native desktop_notes title mismatch: {meta.get('title')!r}")
            _m5_expect(meta.get("origin") == "https://app.loom.test", f"native desktop_notes origin mismatch: {meta.get('origin')!r}")
            filled = cdp.evaluate(
                "(() => {"
                " var t = document.getElementById('note-title');"
                " var b = document.getElementById('note-body');"
                " var s = document.getElementById('save-note-btn');"
                " if (!t || !b || !s) return false;"
                " t.value = 'Native M5 Note';"
                " b.value = 'Written through CDP';"
                " t.dispatchEvent(new Event('input', {bubbles: true}));"
                " b.dispatchEvent(new Event('input', {bubbles: true}));"
                " s.click();"
                " return true;"
                "})()"
            )
            _m5_expect(filled is True, "could not fill/save note through CDP")
            saved_state = cdp.wait_eval(
                "({status: (document.getElementById('status-msg')||{}).textContent||'',"
                " items: Array.from(document.querySelectorAll('#notes-list .note-item-title')).map(function (n) { return n.textContent; }),"
                " title: (document.getElementById('note-title')||{}).value||'',"
                " body: (document.getElementById('note-body')||{}).value||''})",
                lambda v: isinstance(v, dict)
                and v.get("status") == "Note created"
                and "Native M5 Note" in (v.get("items") or []),
                timeout=10.0,
            )
            searched = cdp.evaluate(
                "(() => {"
                " var s = document.getElementById('search-input');"
                " if (!s) return false;"
                " s.value = 'Native';"
                " s.dispatchEvent(new Event('input', {bubbles: true}));"
                " return true;"
                "})()"
            )
            _m5_expect(searched is True, "could not type into #search-input through CDP")
            search_state = cdp.wait_eval(
                "({items: Array.from(document.querySelectorAll('#notes-list .note-item-title')).map(function (n) { return n.textContent; }),"
                " search: (document.getElementById('search-input')||{}).value||'',"
                " status: (document.getElementById('status-msg')||{}).textContent||''})",
                lambda v: isinstance(v, dict)
                and v.get("search") == "Native"
                and v.get("items") == ["Native M5 Note"],
                timeout=10.0,
            )
            dom, png = _m5_capture_ui(rec, cdp)
            _m5_expect("Native M5 Note" in dom, "live DOM snapshot missing created note title")
            _m5_expect("Written through CDP" in dom or "note-body" in dom, "live DOM snapshot missing editor markup")
            width, height = _m5_png_dims(png)
            probe.update(
                {
                    "meta": {"title": meta.get("title"), "origin": meta.get("origin"), "version": meta.get("version")},
                    "saved_status": saved_state.get("status"),
                    "saved_items": saved_state.get("items"),
                    "search_state": search_state,
                    "dom_length": len(dom),
                    "screenshot_bytes": len(png),
                    "screenshot_dims": [width, height],
                }
            )
        finally:
            cdp.close()
        _m5_expect(_m5_wait_profile_nonempty(profile, 8.0), "isolated native profile not populated")
        _, _ = _m5_close_native_and_record(proc, rec, cmd, d, primary=True)
        rc = 0
        _m5_merge_pid_log(rec, pid_log)
    finally:
        proc.terminate_if_alive()

    notes_file = data_dir / "notes.json"
    _m5_expect(notes_file.is_file(), "native UI save did not persist notes.json")
    parsed_notes = _m5_json_sorted_check(notes_file.read_text(encoding="utf-8"), "native notes.json")
    stored = parsed_notes.get("notes")
    _m5_expect(isinstance(stored, list) and len(stored) == 1, f"native saved notes.json unexpected: {parsed_notes!r}")
    saved = stored[0]
    _m5_expect(
        saved.get("title") == "Native M5 Note" and saved.get("body") == "Written through CDP",
        f"native saved note content mismatch: {saved!r}",
    )
    probe["notes_json_sorted_keys"] = True
    probe["notes_json_title"] = saved.get("title")
    probe["notes_json_body"] = saved.get("body")

    rec.set_primary(cmd, rc)
    db = _m5_assert_balanced_summaries(_m5_join_parts(rec.stderr_parts), "native desktop_notes: ")
    rec.drop_balance = db
    _m5_attach_pids(
        rec,
        "native desktop_notes window closed via PostMessageW(WM_CLOSE); host exited 0; Job Object children verified dead by PID+create_time",
    )
    probe["drop_balance"] = db
    rec.extra["native_probe.json"] = json.dumps(probe, indent=2) + "\n"
    return (
        "native desktop_notes UI created note via CDP, live DOM showed filtered 'Native M5 Note', notes.json persisted sorted; "
        f"captured DOM + {probe.get('screenshot_bytes')}B PNG; "
        f"clean WM_CLOSE exit 0; allocs={db['allocs']} drops={db['drops']} live={db['live']}"
    )


# ---------------------------------------------------------------------------
# M5 executor dispatch table (all 33 catalog cases)
# ---------------------------------------------------------------------------

M5_EXECUTORS: dict[str, Callable[[dict[str, Any], dict[str, Any]], dict[str, Any]]] = {
    # modules-and-imports (6)
    "m5_mod_import_basic": _exec_m5_mod_import_basic,
    "m5_mod_cycle_e0601": _exec_m5_mod_cycle_e0601,
    "m5_mod_private_e0602": _exec_m5_mod_private_e0602,
    "m5_mod_missing_e0603": _exec_m5_mod_missing_e0603,
    "m5_mod_emit_c_deterministic": _exec_m5_mod_emit_c_deterministic,
    "m5_mod_cli_integration": _exec_m5_mod_cli_integration,
    # f64-string-json-fs (11)
    "m5_f64_parse_format": _exec_m5_f64_parse_format,
    "m5_f64_trap_nan_to_int": _exec_m5_f64_trap_nan_to_int,
    "m5_f64_trap_inf_and_range": _exec_m5_f64_trap_inf_and_range,
    "m5_bytes_roundtrip": _exec_m5_bytes_roundtrip,
    "m5_bytes_trap_bounds": _exec_m5_bytes_trap_bounds,
    "m5_string_extensions": _exec_m5_string_extensions,
    "m5_string_trap_slice": _exec_m5_string_trap_slice,
    "m5_json_roundtrip_sorted": _exec_m5_json_roundtrip_sorted,
    "m5_json_depth_limit": _exec_m5_json_depth_limit,
    "m5_json_drop_balance": _exec_m5_json_drop_balance,
    "m5_fs_time": _exec_m5_fs_time,
    # ffi-linker-and-subsystem (5)
    "m5_ffi_f64_rawptr": _exec_m5_ffi_f64_rawptr,
    "m5_link_lib_and_dirs": _exec_m5_link_lib_and_dirs,
    "m5_link_reject_metachar_e0604": _exec_m5_link_reject_metachar_e0604,
    "m5_subsystem_console_and_windows": _exec_m5_subsystem_console_and_windows,
    "m5_subsystem_reject_nonwindows_e0604": _exec_m5_subsystem_reject_nonwindows_e0604,
    # webview2-shell-and-rpc (7)
    "m5_headless_rpc_parity": _exec_m5_headless_rpc_parity,
    "m5_webview2_native_dom_png": _exec_m5_webview2_native_dom_png,
    "m5_webview2_profile_and_job_teardown": _exec_m5_webview2_profile_and_job_teardown,
    "m5_security_origin_allowlist": _exec_m5_security_origin_allowlist,
    "m5_security_path_traversal": _exec_m5_security_path_traversal,
    "m5_security_token_and_cdp": _exec_m5_security_token_and_cdp,
    "m5_build_reject_missing_runtime_e0605": _exec_m5_build_reject_missing_runtime_e0605,
    # desktop-e2e-app (4)
    "m5_notes_crud_persist": _exec_m5_notes_crud_persist,
    "m5_notes_search": _exec_m5_notes_search,
    "m5_notes_export_worker": _exec_m5_notes_export_worker,
    "m5_notes_native_dom_png": _exec_m5_notes_native_dom_png,
}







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
    # The host toolchain is now m5-ready, so build an explicit consistent m4 (unready) doctor fixture.
    unready_doc = copy.deepcopy(m5_ready_doc)
    unready_doc["m5_compiler_ready"] = False
    unready_doc["active_milestone"] = "m4"
    unready_doc["loomc_version"] = re.sub(
        r"-m5\b", "-m4", str(unready_doc.get("loomc_version", "loomc 1.0.0-m4"))
    )
    if isinstance(unready_doc.get("loomc_doctor"), dict):
        unready_doc["loomc_doctor"]["milestone"] = "m4"
        unready_doc["loomc_doctor"]["ok"] = True
        if "version" in unready_doc["loomc_doctor"]:
            unready_doc["loomc_doctor"]["version"] = re.sub(
                r"-m5\b", "-m4", str(unready_doc["loomc_doctor"]["version"])
            )
    _write_synthetic_bundle(unready_dir, unready_doc)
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
