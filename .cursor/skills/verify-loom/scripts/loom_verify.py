#!/usr/bin/env python3
"""Executable verification harness for the Loom compiler (loomc).

Uses Python 3 standard library only. Drives the compiled loomc binary as an
external process, verifies content-based build freshness, enforces behavioral
drop-order and checked-arithmetic oracles, validates full evidence schema and
path confinement, and preserves proof bundles across cleanup.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
SKILL_DIR = SCRIPT_DIR.parent
REPO_ROOT = SKILL_DIR.parents[2]
FIXTURES_DIR = SKILL_DIR / "fixtures"
FEATURES_DIR = SKILL_DIR / "features"
REFERENCES_DIR = SKILL_DIR / "references"
ARTIFACTS_ROOT = REPO_ROOT / "artifacts" / "verify-loom"

MILESTONE_ORDER = {"m0": 0, "m1": 1, "m2": 2, "m3": 3, "m4": 4, "m5": 5}
VALID_MILESTONES = {"m0", "m1", "m2", "m3", "m4", "m5", "all"}
VALID_CASE_MILESTONES = {"m0", "m1", "m2", "m3", "m4", "m5"}
VALID_STATUSES = {"PASS", "FAIL", "SKIPPED_ENV", "UNMET_PRECONDITION"}
DEFAULT_TIMEOUT_SEC = 30
REQUIRED_FEATURE_H2 = [
    "Sub-features",
    "How to get to it (user POV)",
    "Driving it with loom_verify",
    "Gotchas",
]
SAFE_RUN_ID_RE = re.compile(r"^[A-Za-z0-9._-]+$")
DROP_LINE_RE = re.compile(r"^\[loom-trace\] drop #(\d+) val=(-?\d+)$")
ALLOC_LINE_RE = re.compile(r"^\[loom-trace\] alloc #(\d+) val=(-?\d+)$")
SUMMARY_LINE_RE = re.compile(r"^\[loom-trace\] summary allocs=(\d+) drops=(\d+) live=(-?\d+)$")


def utc_now() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def default_run_id() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ") + f"-{os.getpid()}"


def validate_run_id(run_id: str) -> str:
    if not run_id or not SAFE_RUN_ID_RE.match(run_id) or ".." in run_id:
        raise ValueError(f"invalid run-id '{run_id}': allowed characters are [A-Za-z0-9._-] without '..'")
    return run_id


def scratch_dir_for(run_id: str) -> Path:
    root = os.environ.get("LOOM_VERIFY_SCRATCH_ROOT", "").strip()
    base = Path(root) if root else Path(tempfile.gettempdir())
    return base / f"loom-verify-{run_id}"


def exe_suffix() -> str:
    return ".exe" if os.name == "nt" else ""


def resolve_loomc(override: str | None) -> Path:
    if override:
        return Path(override).resolve()
    env_bin = os.environ.get("LOOM_BIN", "").strip()
    if env_bin:
        return Path(env_bin).resolve()
    return REPO_ROOT / "target" / "debug" / f"loomc{exe_suffix()}"


def compute_checkout_source_fingerprint() -> str:
    """Compute canonical LF-normalized SHA-256 matching crates/loomc/build.rs."""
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
    h = hashlib.sha256()
    for rel, path in inputs:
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
    crate_dir = REPO_ROOT / "crates" / "loomc"
    watch_paths = list((crate_dir / "src").glob("*.rs"))
    for extra in (crate_dir / "Cargo.toml", crate_dir / "build.rs"):
        if extra.is_file():
            watch_paths.append(extra)
    for src in watch_paths:
        if src.stat().st_mtime > bin_mtime:
            return True
    return False


def check_skill_structure() -> dict[str, Any]:
    errors: list[str] = []
    skill_md = SKILL_DIR / "SKILL.md"
    if not skill_md.is_file():
        errors.append("missing SKILL.md")
    else:
        text = skill_md.read_text(encoding="utf-8")
        if not text.startswith("---\n") or "name: verify-loom" not in text or "description:" not in text:
            errors.append("SKILL.md missing required YAML frontmatter (name, description)")
        for s_link in re.findall(r"\]\(\./features/([^)]+\.md)\)", text):
            if not (FEATURES_DIR / s_link).is_file():
                errors.append(f"SKILL.md broken feature link: ./features/{s_link}")

    readme = FEATURES_DIR / "README.md"
    if not readme.is_file():
        errors.append("missing features/README.md")
    else:
        rtext = readme.read_text(encoding="utf-8")
        links = re.findall(r"\]\(\./([^/)]+\.md)\)", rtext)
        if not links:
            errors.append("features/README.md lists no feature links")
        for fname in links:
            fpath = FEATURES_DIR / fname
            if not fpath.is_file():
                errors.append(f"broken feature link: features/{fname}")
                continue
            ftext = fpath.read_text(encoding="utf-8")
            h2s = re.findall(r"^##\s+(.+?)\s*$", ftext, flags=re.MULTILINE)
            if h2s != REQUIRED_FEATURE_H2:
                errors.append(
                    f"features/{fname} H2 headings {h2s} do not match contract {REQUIRED_FEATURE_H2}"
                )

    schema_path = REFERENCES_DIR / "evidence-schema.json"
    if not schema_path.is_file():
        errors.append("missing references/evidence-schema.json")
    else:
        try:
            json.loads(schema_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            errors.append(f"invalid references/evidence-schema.json: {exc}")

    err_codes = REFERENCES_DIR / "error-codes.md"
    if not err_codes.is_file():
        errors.append("missing references/error-codes.md")

    required_fixtures = [
        "m0_ok_basic.lm",
        "m0_ok_borrow_and_move.lm",
        "m0_ok_drop_order_and_reinit.lm",
        "m0_ok_nonzero_exit.lm",
        "m0_fail_use_after_move.lm",
        "m0_fail_branch_partial_move.lm",
        "m0_fail_loop_move.lm",
        "m0_fail_exclusivity_inout_inout.lm",
        "m0_fail_exclusivity_in_inout.lm",
        "m0_fail_borrow_escape_move.lm",
        "m0_fail_immutable_inout.lm",
        "m0_fail_missing_call_marker.lm",
        "m0_fail_type_mismatch.lm",
        "m0_fail_future_milestone_async.lm",
        "m3_chan.lm",
        "m3_select.lm",
        "m3_read.lm",
        "m3_stress.lm",
        "m3_static.lm",
        "m3_dynamic.lm",
        "m3_fail_missing.lm",
        "m3_fail_mode.lm",
        "m3_fail_escape.lm",
        "m3_fail_move.lm",
        "m3_fail_race.lm",
        "m3_fail_var.lm",
        "m2_fail_binding.lm",
        "m2_fail_borrow.lm",
        "m2_fail_duplicate.lm",
        "m2_fail_exclusive.lm",
        "m2_fail_generic.lm",
        "m2_fail_missing.lm",
        "m2_fail_move.lm",
        "m2_fail_try.lm",
        "m2_fail_wild.lm",
        "m2_ok_adt.lm",
        "m2_ok_generics.lm",
        "m2_ok_nested_try.lm",
        "m2_ok_owned_enum.lm",
        "m2_ok_try.lm",
        "m0_fuzz_deep_nesting.lm",
        "m0_trap_signed_overflow.lm",
        "m0_trap_div_by_zero.lm",
        "m0_trap_int_min_neg.lm",
        "m1_ok_struct_disjoint.lm",
        "m1_ok_nested_drop.lm",
        "m1_ok_definite_init.lm",
        "m1_ok_defer_lifo.lm",
        "m1_ok_defer_return.lm",
        "m1_ok_defer_break_continue.lm",
        "m1_ok_while_cond_temp.lm",
        "m1_ok_string_ops.lm",
        "m1_ok_vec_int.lm",
        "m1_ok_vec_bool.lm",
        "m1_ok_vec_string.lm",
        "m1_ok_vec_box.lm",
        "m1_ok_vec_struct.lm",
        "m1_trap_vec_oob_index.lm",
        "m1_trap_vec_oob_negative.lm",
        "m1_fail_excl_whole_field.lm",
        "m1_fail_excl_same_field.lm",
        "m1_fail_excl_in_whole_inout_field.lm",
        "m1_fail_excl_in_field_inout_whole.lm",
        "m1_fail_method_inout_excl.lm",
        "m1_fail_for_push.lm",
        "m1_fail_for_move.lm",
        "m1_fail_for_assign.lm",
        "m1_fail_escape_struct_field.lm",
        "m1_fail_escape_return_in.lm",
        "m1_fail_escape_return_inout.lm",
        "m1_fail_escape_move_field_in.lm",
        "m1_fail_escape_move_field_inout.lm",
        "m1_fail_immutable_field_assign.lm",
        "m1_fail_immutable_inout_self.lm",
        "m1_fail_nested_index.lm",
        "m1_fail_nested_receiver.lm",
        "m1_fail_nested_method.lm",
        "m1_fail_nested_move.lm",
        "m1_fail_defer_move.lm",
        "m1_fail_defer_init.lm",
        "m1_fail_loop_move.lm",
        "m1_fail_cond_move.lm",
        "m1_trap_vec_box_negative.lm",
        "m1_fail_continue_move.lm",
        "m1_fail_init_read.lm",
        "m1_fail_init_borrow.lm",
        "m1_fail_init_move.lm",
        "m1_fail_init_one_branch.lm",
        "m1_fail_break_outside_loop.lm",
        "m1_fail_continue_outside_loop.lm",
    ]
    for fx in required_fixtures:
        if not (FIXTURES_DIR / fx).is_file():
            errors.append(f"missing fixture: fixtures/{fx}")

    return {"ok": len(errors) == 0, "errors": errors}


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
        return {
            "exit_code": proc.returncode,
            "stdout": proc.stdout,
            "stderr": proc.stderr,
            "timed_out": False,
        }
    except subprocess.TimeoutExpired as exc:
        out = exc.stdout.decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        err = exc.stderr.decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        return {
            "exit_code": -1,
            "stdout": out,
            "stderr": err + f"\n[verify-loom] process timed out after {timeout}s",
            "timed_out": True,
        }
    except OSError as exc:
        return {
            "exit_code": -1,
            "stdout": "",
            "stderr": f"[verify-loom] failed to spawn process: {exc}",
            "timed_out": False,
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
        "milestone": "m5",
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
                loomc_doc = json.loads(dr["stdout"].strip())
            except json.JSONDecodeError:
                loomc_doc["parse_error"] = dr["stdout"].strip()

    binary_fp = str(loomc_doc.get("source_fingerprint", ""))
    fp_match = bool(binary_fp) and binary_fp == checkout_fp
    stale = (not fp_match) or mtime_stale

    ok = (
        loomc_exists
        and fp_match
        and not stale
        and bool(loomc_doc.get("ok"))
        and bool(loomc_doc.get("c_compiler", {}).get("c11_strict"))
        and structure["ok"]
    )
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
        "loomc_version": version_str,
        "active_milestone": str(loomc_doc.get("milestone", "m0")),
        "loomc_doctor": loomc_doc,
        "skill_structure": structure,
    }


def write_case_evidence(
    run_dir: Path,
    case_id: str,
    cmd: list[str],
    res: dict[str, Any],
    extra_files: dict[str, str] | None = None,
) -> tuple[str, dict[str, str]]:
    case_dir = run_dir / "cases" / case_id
    case_dir.mkdir(parents=True, exist_ok=True)

    files: dict[str, str] = {}
    entries = {
        "cmd.txt": " ".join(cmd) + "\n",
        "stdout.txt": res.get("stdout", ""),
        "stderr.txt": res.get("stderr", ""),
        "exit_code.txt": f"{res.get('exit_code')}\n",
    }
    if extra_files:
        entries.update(extra_files)

    for name, content in entries.items():
        p = case_dir / name
        p.write_text(content, encoding="utf-8")
        files[name] = str(p.relative_to(run_dir).as_posix())

    return str(case_dir.relative_to(run_dir).as_posix()), files


def is_crash_exit_code(code: Any) -> bool:
    if isinstance(code, bool) or not isinstance(code, int):
        return False
    return code == 101 or code < 0 or code >= 0xC0000000


def has_compiler_panic(res: dict[str, Any]) -> bool:
    if is_crash_exit_code(res.get("exit_code")):
        return True
    combined = (res.get("stderr", "") + "\n" + res.get("stdout", "")).lower()
    return "panicked at" in combined or "rust_backtrace" in combined


def parse_diag_codes(stdout: str) -> tuple[list[str], list[dict[str, Any]], str | None]:
    try:
        payload = json.loads(stdout.strip())
    except json.JSONDecodeError as exc:
        return [], [], f"invalid diagnostic JSON: {exc}"
    diags = payload.get("diagnostics", [])
    if not isinstance(diags, list):
        return [], [], "diagnostic JSON missing list 'diagnostics'"
    codes = [str(d.get("code", "")) for d in diags if isinstance(d, dict)]
    return codes, diags, None


def verify_drop_trace(
    stderr: str,
    expected_allocs: int,
    expected_drop_order: list[int] | None = None,
) -> tuple[bool, str]:
    alloc_ids: list[int] = []
    drop_ids: list[int] = []
    summary: tuple[int, int, int] | None = None

    for raw in stderr.splitlines():
        line = raw.strip()
        m_alloc = ALLOC_LINE_RE.match(line)
        if m_alloc:
            alloc_ids.append(int(m_alloc.group(1)))
            continue
        m_drop = DROP_LINE_RE.match(line)
        if m_drop:
            drop_ids.append(int(m_drop.group(1)))
            continue
        m_sum = SUMMARY_LINE_RE.match(line)
        if m_sum:
            summary = (int(m_sum.group(1)), int(m_sum.group(2)), int(m_sum.group(3)))

    if summary is None:
        return False, "missing [loom-trace] summary line on stderr"
    allocs, drops, live = summary
    if live != 0 or allocs != drops:
        return False, f"allocation/drop imbalance: allocs={allocs} drops={drops} live={live}"
    if allocs != expected_allocs:
        return False, f"expected {expected_allocs} allocations, observed {allocs}"
    if len(drop_ids) != len(set(drop_ids)):
        return False, f"duplicate drop ID detected in {drop_ids}"
    if set(alloc_ids) != set(drop_ids):
        return False, f"dropped IDs {drop_ids} do not match allocated IDs {alloc_ids}"
    if expected_drop_order is not None and drop_ids != expected_drop_order:
        return False, f"expected drop order {expected_drop_order}, observed {drop_ids}"
    return True, f"drop trace verified: order={drop_ids}, allocs={allocs}, drops={drops}, live=0"


def attach(run_dir: Path, case: dict[str, Any], name: str, data: bytes) -> None:
    path = run_dir / case["evidence_dir"] / name
    path.write_bytes(data)
    case["artifacts"][name] = path.relative_to(run_dir).as_posix()


def record_step(run_dir: Path, case: dict[str, Any], name: str,
                cmd: list[str], result: dict[str, Any]) -> None:
    data = {"command": cmd, **result}
    attach(run_dir, case, f"{name}.json", json.dumps(data, indent=2).encode())


def eval_positive_run(
    loomc: Path,
    run_dir: Path,
    case_id: str,
    feature: str,
    entry_point: str,
    fixture: Path,
    expected_stdout: str,
    expected_exit: int = 0,
    extra_args: list[str] | None = None,
    extra_env: dict[str, str] | None = None,
    expected_stderr_substr: str | None = None,
    drop_expect: tuple[int, list[int] | None] | None = None,
    milestone: str = "m0",
) -> dict[str, Any]:
    cmd = [str(loomc), "run"] + (extra_args or []) + [str(fixture)]
    res = run_subprocess(cmd, extra_env=extra_env)
    ev_dir, artifacts = write_case_evidence(run_dir, case_id, cmd, res)

    if has_compiler_panic(res):
        status, reason = "FAIL", "compiler crashed or panicked during run"
    elif res["timed_out"]:
        status, reason = "FAIL", "process timed out"
    elif res["exit_code"] != expected_exit:
        status, reason = "FAIL", f"expected exit code {expected_exit}, got {res['exit_code']}"
    elif res["stdout"].strip() != expected_stdout.strip():
        status, reason = "FAIL", f"expected stdout {expected_stdout!r}, got {res['stdout'].strip()!r}"
    elif expected_stderr_substr and expected_stderr_substr not in res["stderr"]:
        status, reason = "FAIL", f"stderr missing expected {expected_stderr_substr!r}"
    elif drop_expect is not None:
        d_ok, d_reason = verify_drop_trace(res["stderr"], drop_expect[0], drop_expect[1])
        status = "PASS" if d_ok else "FAIL"
        reason = d_reason
    else:
        status, reason = "PASS", "compiled and executed with matching stdout, stderr, and exit code"

    return {
        "id": case_id,
        "feature": feature,
        "entry_point": entry_point,
        "milestone": milestone,
        "status": status,
        "command": cmd,
        "exit_code": res["exit_code"],
        "expected_exit_code": expected_exit,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": reason,
        "evidence_dir": ev_dir,
        "artifacts": artifacts,
    }


def eval_negative_check(
    loomc: Path,
    run_dir: Path,
    case_id: str,
    feature: str,
    entry_point: str,
    fixture: Path,
    expected_code: str,
    milestone: str = "m0",
) -> dict[str, Any]:
    cmd = [str(loomc), "check", "--format", "json", str(fixture)]
    res = run_subprocess(cmd, timeout=15 if milestone == "m3" else DEFAULT_TIMEOUT_SEC)
    ev_dir, artifacts = write_case_evidence(run_dir, case_id, cmd, res)
    codes, diags, parse_err = parse_diag_codes(res["stdout"])

    if has_compiler_panic(res):
        status, reason = "FAIL", "compiler crashed or panicked on negative input"
    elif res["exit_code"] != 1:
        status, reason = "FAIL", f"expected exit code 1, got {res['exit_code']}"
    elif parse_err:
        status, reason = "FAIL", parse_err
    elif expected_code not in codes:
        status, reason = "FAIL", f"expected diagnostic {expected_code}, got {codes}"
    elif not any(
        isinstance(d, dict)
        and d.get("code") == expected_code
        and int(d.get("line", 0)) > 0
        and int(d.get("column", 0)) > 0
        for d in diags
    ):
        status, reason = "FAIL", f"diagnostic {expected_code} missing positive line/column span"
    else:
        status, reason = "PASS", f"rejected with expected diagnostic {expected_code} and valid span"

    return {
        "id": case_id,
        "feature": feature,
        "entry_point": entry_point,
        "milestone": milestone,
        "status": status,
        "command": cmd,
        "exit_code": res["exit_code"],
        "expected_exit_code": 1,
        "expected_error_code": expected_code,
        "observed_error_codes": codes,
        "reason": reason,
        "evidence_dir": ev_dir,
        "artifacts": artifacts,
    }


def make_gated_case(
    run_dir: Path,
    case_id: str,
    feature: str,
    entry_point: str,
    milestone: str,
    reason: str,
) -> dict[str, Any]:
    cmd = ["[gated]", f"milestone={milestone}", case_id]
    res = {"exit_code": None, "stdout": "", "stderr": reason + "\n", "timed_out": False}
    ev_dir, artifacts = write_case_evidence(run_dir, case_id, cmd, res)
    return {
        "id": case_id,
        "feature": feature,
        "entry_point": entry_point,
        "milestone": milestone,
        "status": "UNMET_PRECONDITION",
        "command": cmd,
        "exit_code": None,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": reason,
        "evidence_dir": ev_dir,
        "artifacts": artifacts,
    }


def m3_native(loomc: Path, run_dir: Path, scratch: Path, cid: str, feature: str,
              stem: str, stdout: str, allocations: int | None = None) -> dict[str, Any]:
    """Execute the binary directly so a timeout kills the worker process too."""
    fixture = FIXTURES_DIR / f"m3_{stem}.lm"
    binary = scratch / (cid + exe_suffix())
    source = scratch / (cid + ".c")
    build = [str(loomc), "build", str(fixture), "-o", str(binary)]
    built = run_subprocess(build, timeout=15)
    cmd = [str(binary)]
    res = run_subprocess(cmd, cwd=scratch, timeout=15, extra_env={"LOOM_TRACE_DROPS": "1"}) \
        if built["exit_code"] == 0 and binary.is_file() else built
    directory, files = write_case_evidence(run_dir, cid, cmd, res)
    case = dict(id=cid, feature=feature, entry_point="loomc build and native execution",
                milestone="m3", status="PASS", command=cmd, exit_code=res["exit_code"],
                expected_exit_code=0, expected_error_code=None, observed_error_codes=[],
                reason="native output matched within 15s", evidence_dir=directory, artifacts=files)
    record_step(run_dir, case, "build", build, built)
    if (built["exit_code"] or not binary.is_file() or has_compiler_panic(built)
            or res["exit_code"] or res["timed_out"] or res["stdout"].strip() != stdout):
        case.update(status="FAIL", reason=f"build, timeout or native output mismatch, expected {stdout!r}")
        return case
    if allocations is not None:
        ok, reason = verify_drop_trace(res["stderr"], allocations)
        case.update(status="PASS" if ok else "FAIL", reason=reason if not ok else f"{allocations} drops, live=0")
    emit = [str(loomc), "emit-c", str(fixture), "-o", str(source)]
    emitted = run_subprocess(emit, timeout=15)
    record_step(run_dir, case, "emit", emit, emitted)
    if emitted["exit_code"] or has_compiler_panic(emitted) or not source.is_file():
        case.update(status="FAIL", reason="emit-c failed")
        return case
    data = source.read_bytes()
    attach(run_dir, case, "emitted.c", data)
    attach(run_dir, case, "emitted.sha256", hashlib.sha256(data).hexdigest().encode())
    if stem == "static" and (b"loom_fn_LoomGen3_get_6_s_Item(" not in data or b"->vtable->" in data):
        case.update(status="FAIL", reason="missing direct specialization")
    if stem == "dynamic" and (not all(t in data for t in (
            b"void *data;", b"const struct loom_vt_Counter *vtable;", b"->vtable->m_add(",
            b"->vtable->m_get(")) or re.search(rb"\b(?:malloc|calloc|realloc)\s*\(", data)):
        case.update(status="FAIL", reason="expected allocation-free fat pointer dispatch")
    return case


def m3_reject(loomc: Path, run_dir: Path, scratch: Path, cid: str,
              feature: str, stem: str, code: str) -> dict[str, Any]:
    fixture = FIXTURES_DIR / f"m3_fail_{stem}.lm"
    case = eval_negative_check(loomc, run_dir, cid, feature, "loomc check --format json",
                               fixture, code, milestone="m3")
    binary = scratch / (cid + exe_suffix())
    cmd = [str(loomc), "build", "--format", "json", str(fixture), "-o", str(binary)]
    res = run_subprocess(cmd, timeout=15)
    record_step(run_dir, case, "build", cmd, res)
    if (res["exit_code"] != 1 or binary.exists() or has_compiler_panic(res)
            or code not in parse_diag_codes(res["stdout"])[0]):
        case.update(status="FAIL", reason="build did not reject cleanly")
    return case


def m3_sanitizers(case: dict[str, Any], run_dir: Path, scratch: Path,
                  loomc: Path, sanitizers: dict[str, bool]) -> None:
    if case["status"] != "PASS":
        return

    def step(label: str, command: list[str]) -> dict[str, Any]:
        result = run_subprocess(command, cwd=scratch, timeout=15)
        record_step(run_dir, case, label, command, result)
        return result

    windows = os.name == "nt"
    wsl = ["wsl.exe", "-e"]
    if windows:
        if step("wsl-gcc", wsl + ["gcc", "--version"])["exit_code"] != 0:
            case.update(status="SKIPPED_ENV", reason="WSL GCC unavailable, native stress passed")
            return
        (scratch / "probe.c").write_text("int main(void) { return 0; }\n", encoding="ascii")
        probe = wsl + ["gcc", "-pthread", "-fsanitize=thread", "probe.c", "-o", "probe-tsan"]
        if step("wsl-tsan-link", probe)["exit_code"] != 0:
            case.update(status="SKIPPED_ENV", reason="WSL GCC cannot link TSan")
            return
    elif not sanitizers.get("thread"):
        case.update(status="SKIPPED_ENV", reason="doctor reports sanitizers.thread=false")
        return

    for mode in ("thread", "address"):
        if windows:
            build = wsl + ["gcc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic-errors",
                           "-pthread", "-no-pie", "-g", "-fno-omit-frame-pointer", f"-fsanitize={mode}",
                           case["id"] + ".c", "-o", "stress-" + mode]
            # WSL kernels with high mmap entropy break TSan unless ASLR is disabled.
            if mode == "thread":
                run = wsl + ["sh", "-c", "timeout -k 1 13 setarch $(uname -m) -R ./stress-thread"]
            else:
                run = wsl + ["timeout", "-k", "1", "13", "./stress-" + mode]
        else:
            binary = scratch / ("stress-" + mode)
            build = [str(loomc), "build", "--sanitize", mode, str(FIXTURES_DIR / "m3_stress.lm"),
                     "-o", str(binary)]
            run = [str(binary)]
        result = step(mode + "-build", build)
        if result["exit_code"] or has_compiler_panic(result):
            case.update(status="FAIL", reason=f"{mode} sanitizer build failed")
            return
        result = step(mode + "-run", run)
        if (result["exit_code"] or result["timed_out"] or result["stdout"].strip() != "3000"
                or re.search(r"Sanitizer|runtime error:|WARNING:", result["stderr"])):
            case.update(status="FAIL", reason=f"{mode} sanitizer stress failed")
            return
    case["reason"] += ", TSan and ASan clean"



def m4_trace_summary_ok(stderr: str) -> tuple[bool, str]:
    summary = None
    for raw in stderr.splitlines():
        m = SUMMARY_LINE_RE.match(raw.strip())
        if m:
            summary = (int(m.group(1)), int(m.group(2)), int(m.group(3)))
    if summary is None:
        return False, "missing [loom-trace] summary line on stderr"
    allocs, drops, live = summary
    if allocs <= 0 or allocs != drops or live != 0:
        return False, f"unbalanced trace: allocs={allocs} drops={drops} live={live}"
    return True, f"allocs={allocs} drops={drops} live=0"


def m4_begin(run_dir: Path, cid: str, feature: str, entry_point: str,
             cmd: list[str], res: dict[str, Any]) -> dict[str, Any]:
    ev, art = write_case_evidence(run_dir, cid, cmd, res)
    return {
        "id": cid,
        "feature": feature,
        "entry_point": entry_point,
        "milestone": "m4",
        "status": "PASS",
        "command": cmd,
        "exit_code": res["exit_code"],
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": "",
        "evidence_dir": ev,
        "artifacts": art,
    }


def m4_step(run_dir: Path, case: dict[str, Any], name: str, cmd: list[str],
            cwd: Path | None = None, timeout: int = DEFAULT_TIMEOUT_SEC,
            extra_env: dict[str, str] | None = None) -> dict[str, Any]:
    res = run_subprocess(cmd, cwd=cwd, timeout=timeout, extra_env=extra_env)
    record_step(run_dir, case, name, cmd, res)
    return res


def m4_expect(fails: list[str], res: dict[str, Any], label: str,
              exit_code: int | None = 0, stdout: str | None = None,
              stderr_contains: str | None = None,
              stdout_contains: str | None = None) -> None:
    if has_compiler_panic(res):
        fails.append(f"{label}: compiler crash/panic")
        return
    if res.get("timed_out"):
        fails.append(f"{label}: timed out")
        return
    if exit_code is not None and res["exit_code"] != exit_code:
        fails.append(f"{label}: exit {res['exit_code']} != {exit_code}")
    if stdout is not None and res["stdout"].strip() != stdout.strip():
        fails.append(f"{label}: stdout {res['stdout'].strip()!r} != {stdout.strip()!r}")
    if stderr_contains is not None and stderr_contains not in res["stderr"]:
        fails.append(f"{label}: stderr missing {stderr_contains!r}")
    if stdout_contains is not None and stdout_contains not in res["stdout"]:
        fails.append(f"{label}: stdout missing {stdout_contains!r}")


def m4_finish(case: dict[str, Any], fails: list[str], ok_reason: str) -> dict[str, Any]:
    if fails:
        case["status"] = "FAIL"
        case["reason"] = "; ".join(fails)
    else:
        case["status"] = "PASS"
        case["reason"] = ok_reason
    return case


def run_feature_cases(
    feature: str,
    milestone_filter: str,
    loomc: Path,
    doctor_data: dict[str, Any],
    run_dir: Path,
    scratch_dir: Path,
) -> list[dict[str, Any]]:
    cases: list[dict[str, Any]] = []
    active_m = doctor_data.get("active_milestone", "m0")
    sanitizers = doctor_data.get("loomc_doctor", {}).get("sanitizers", {})
    checkout_fp = doctor_data.get("checkout_source_fingerprint", "")

    def include(case_m: str) -> bool:
        if milestone_filter == "all":
            return True
        return MILESTONE_ORDER.get(case_m, 99) <= MILESTONE_ORDER.get(milestone_filter, 0)

    if feature == "cli-and-doctor":
        if include("m0"):
            # cli-version
            cmd = [str(loomc), "--version"]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "cli-version", cmd, res)
            ver_out = res["stdout"].strip()
            short_fp = checkout_fp[:16]
            ok = (
                res["exit_code"] == 0
                and ver_out.startswith("loomc 1.1.0-m5 (rev ")
                and f"fp {short_fp})" in ver_out
            )
            cases.append({
                "id": "cli-version",
                "feature": feature,
                "entry_point": "loomc --version",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": f"printed version with matching fp {short_fp}" if ok else f"unexpected version output: {ver_out!r}",
                "evidence_dir": ev,
                "artifacts": art,
            })

            # cli-doctor-json
            cmd = [str(loomc), "doctor", "--json"]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "cli-doctor-json", cmd, res)
            ok = False
            reason = "invalid doctor JSON"
            if res["exit_code"] == 0:
                try:
                    d = json.loads(res["stdout"].strip())
                    san = d.get("sanitizers", {})
                    has_keys = all(isinstance(san.get(k), bool) for k in ("address", "undefined", "thread", "rtc"))
                    fp_ok = d.get("source_fingerprint") == checkout_fp and bool(d.get("git_rev"))
                    ok = bool(d.get("ok")) and bool(d.get("c_compiler", {}).get("c11_strict")) and has_keys and fp_ok and d.get("milestone") == "m5"
                    reason = "doctor JSON healthy with C11 strict probe and matching fingerprint" if ok else f"doctor mismatch: {d}"
                except json.JSONDecodeError as exc:
                    reason = f"doctor JSON parse error: {exc}"
            else:
                reason = f"expected exit 0, got {res['exit_code']}"
            cases.append({
                "id": "cli-doctor-json",
                "feature": feature,
                "entry_point": "loomc doctor --json",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": reason,
                "evidence_dir": ev,
                "artifacts": art,
            })

            # cli-help
            cmd = [str(loomc), "--help"]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "cli-help", cmd, res)
            usage = res["stderr"] + res["stdout"]
            ok = res["exit_code"] == 0 and all(w in usage for w in ("doctor", "check", "emit-c", "build", "run", "fmt", "test"))
            cases.append({
                "id": "cli-help",
                "feature": feature,
                "entry_point": "loomc --help",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": "usage lists all subcommands" if ok else "usage missing required subcommands",
                "evidence_dir": ev,
                "artifacts": art,
            })

            # cli-unknown-command
            cmd = [str(loomc), "nope-unknown-cmd"]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "cli-unknown-command", cmd, res)
            ok = res["exit_code"] == 2 and "unknown command" in res["stderr"]
            cases.append({
                "id": "cli-unknown-command",
                "feature": feature,
                "entry_point": "loomc <unknown>",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 2,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": "unknown subcommand exited 2" if ok else f"got exit {res['exit_code']} stderr={res['stderr']!r}",
                "evidence_dir": ev,
                "artifacts": art,
            })

            # cli-missing-file
            missing = scratch_dir / "does_not_exist_12345.lm"
            cmd = [str(loomc), "check", str(missing)]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "cli-missing-file", cmd, res)
            ok = res["exit_code"] == 2 and not has_compiler_panic(res) and "failed to read" in res["stderr"]
            cases.append({
                "id": "cli-missing-file",
                "feature": feature,
                "entry_point": "loomc check <missing.lm>",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 2,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": "missing file exited 2 without panic" if ok else f"got exit {res['exit_code']}",
                "evidence_dir": ev,
                "artifacts": art,
            })

    elif feature == "compile-and-run":
        if include("m0"):
            fx_basic = FIXTURES_DIR / "m0_ok_basic.lm"
            cmd = [str(loomc), "check", "--format", "json", str(fx_basic)]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "compile-check-valid", cmd, res)
            codes, _, parse_err = parse_diag_codes(res["stdout"])
            ok = res["exit_code"] == 0 and parse_err is None and len(codes) == 0
            cases.append({
                "id": "compile-check-valid",
                "feature": feature,
                "entry_point": "loomc check --format json",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": codes,
                "reason": "valid JSON check passed" if ok else (parse_err or f"unexpected codes {codes}"),
                "evidence_dir": ev,
                "artifacts": art,
            })

            fx_box = FIXTURES_DIR / "m0_ok_borrow_and_move.lm"
            c1 = scratch_dir / "det1" / "out.c"
            c2 = scratch_dir / "det2" / "out.c"
            cmd1 = [str(loomc), "emit-c", str(fx_box), "-o", str(c1)]
            cmd2 = [str(loomc), "emit-c", str(fx_box), "-o", str(c2)]
            r1 = run_subprocess(cmd1)
            r2 = run_subprocess(cmd2)
            extra: dict[str, str] = {}
            ok = False
            reason = "emit-c failed"
            if r1["exit_code"] == 0 and r2["exit_code"] == 0 and c1.is_file() and c2.is_file():
                b1 = c1.read_bytes()
                b2 = c2.read_bytes()
                h1 = hashlib.sha256(b1).hexdigest()
                h2 = hashlib.sha256(b2).hexdigest()
                text1 = b1.decode("utf-8", errors="replace")
                extra["emitted.c"] = text1
                extra["emitted.sha256"] = f"run1={h1}\nrun2={h2}\n"
                if h1 != h2:
                    reason = f"non-deterministic C11 emission: {h1} != {h2}"
                elif "#include <stdint.h>" not in text1 or "loom_box_int_drop" not in text1:
                    reason = "emitted C11 missing expected stdint header or drop helper"
                else:
                    ok = True
                    reason = f"byte-identical C11 emission across two runs (sha256={h1[:16]})"
            else:
                reason = f"emit-c exit codes: run1={r1['exit_code']}, run2={r2['exit_code']}"
            ev, art = write_case_evidence(run_dir, "compile-emit-c-deterministic", cmd1, r1, extra)
            cases.append({
                "id": "compile-emit-c-deterministic",
                "feature": feature,
                "entry_point": "loomc emit-c -o",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd1,
                "exit_code": r1["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": reason,
                "evidence_dir": ev,
                "artifacts": art,
            })

            out_bin = scratch_dir / f"basic_bin{exe_suffix()}"
            bcmd = [str(loomc), "build", str(fx_basic), "-o", str(out_bin)]
            bres = run_subprocess(bcmd)
            if bres["exit_code"] == 0 and out_bin.is_file():
                eres = run_subprocess([str(out_bin)], cwd=scratch_dir)
                combined = {
                    "exit_code": eres["exit_code"],
                    "stdout": eres["stdout"],
                    "stderr": bres["stderr"] + eres["stderr"],
                    "timed_out": eres["timed_out"],
                }
                ok = eres["exit_code"] == 0 and eres["stdout"].strip() == "55"
                reason = "native binary built and produced 55" if ok else f"binary exit={eres['exit_code']} stdout={eres['stdout']!r}"
            else:
                combined = bres
                ok = False
                reason = f"build failed (exit={bres['exit_code']}, bin_exists={out_bin.is_file()})"
            ev, art = write_case_evidence(run_dir, "compile-build-and-exec", bcmd, combined)
            cases.append({
                "id": "compile-build-and-exec",
                "feature": feature,
                "entry_point": "loomc build -o && exec",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": bcmd,
                "exit_code": combined["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": reason,
                "evidence_dir": ev,
                "artifacts": art,
            })

            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "compile-run-direct",
                    feature,
                    "loomc run",
                    fx_box,
                    expected_stdout="42",
                    expected_exit=0,
                )
            )
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "compile-run-exit-code",
                    feature,
                    "loomc run (non-zero exit)",
                    FIXTURES_DIR / "m0_ok_nonzero_exit.lm",
                    expected_stdout="7",
                    expected_exit=7,
                )
            )

    elif feature == "memory-safety-mvs":
        if include("m0"):
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "mvs-valid-lifecycle",
                    feature,
                    "LOOM_TRACE_DROPS=1 loomc run (MVS borrow/inout/move/reinit)",
                    FIXTURES_DIR / "m0_ok_borrow_and_move.lm",
                    expected_stdout="42",
                    expected_exit=0,
                    extra_env={"LOOM_TRACE_DROPS": "1"},
                    drop_expect=(2, [1, 2]),
                )
            )
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "mvs-drop-order-and-leak-balance",
                    feature,
                    "LOOM_TRACE_DROPS=1 loomc run (exact LIFO drop order & owned return)",
                    FIXTURES_DIR / "m0_ok_drop_order_and_reinit.lm",
                    expected_stdout="50\n130",
                    expected_exit=0,
                    extra_env={"LOOM_TRACE_DROPS": "1"},
                    drop_expect=(6, [2, 1, 5, 6, 3, 4]),
                )
            )
            neg_matrix = [
                ("mvs-reject-use-after-move", "m0_fail_use_after_move.lm", "E0201"),
                ("mvs-reject-branch-partial-move", "m0_fail_branch_partial_move.lm", "E0201"),
                ("mvs-reject-loop-move", "m0_fail_loop_move.lm", "E0201"),
                ("mvs-reject-exclusivity-inout-inout", "m0_fail_exclusivity_inout_inout.lm", "E0202"),
                ("mvs-reject-exclusivity-in-inout", "m0_fail_exclusivity_in_inout.lm", "E0202"),
                ("mvs-reject-borrow-escape-move", "m0_fail_borrow_escape_move.lm", "E0203"),
                ("mvs-reject-immutable-inout", "m0_fail_immutable_inout.lm", "E0205"),
                ("mvs-reject-missing-marker", "m0_fail_missing_call_marker.lm", "E0206"),
            ]
            for cid, fx_name, code in neg_matrix:
                cases.append(
                    eval_negative_check(
                        loomc,
                        run_dir,
                        cid,
                        feature,
                        f"loomc check --format json ({code})",
                        FIXTURES_DIR / fx_name,
                        code,
                    )
                )

            rej_bin = scratch_dir / f"rejected_mvs{exe_suffix()}"
            cmd = [
                str(loomc),
                "build",
                "--format",
                "json",
                str(FIXTURES_DIR / "m0_fail_use_after_move.lm"),
                "-o",
                str(rej_bin),
            ]
            res = run_subprocess(cmd)
            ev, art = write_case_evidence(run_dir, "mvs-no-binary-on-reject", cmd, res)
            codes, _, _ = parse_diag_codes(res["stdout"])
            ok = res["exit_code"] == 1 and "E0201" in codes and not rej_bin.exists()
            cases.append({
                "id": "mvs-no-binary-on-reject",
                "feature": feature,
                "entry_point": "loomc build (safety rejection)",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": cmd,
                "exit_code": res["exit_code"],
                "expected_exit_code": 1,
                "expected_error_code": "E0201",
                "observed_error_codes": codes,
                "reason": "build aborted on E0201 with no binary created"
                if ok
                else f"exit={res['exit_code']} codes={codes} bin_exists={rej_bin.exists()}",
                "evidence_dir": ev,
                "artifacts": art,
            })

        if include("m1"):
            m1_positive = [
                (
                    "mvs-m1-struct-disjoint-and-escape",
                    "LOOM_TRACE_DROPS=1 loomc run (M1 structs, methods, disjoint path fields, move path)",
                    "m1_ok_struct_disjoint.lm",
                    "9\n16\n25\n2\n2\n4\n2\n30\n40\n26",
                    (4, [2, 1, 3, 4]),
                ),
                (
                    "mvs-m1-nested-drop-order",
                    "LOOM_TRACE_DROPS=1 loomc run (recursive reverse-field drop order)",
                    "m1_ok_nested_drop.lm",
                    "7\n3\ndeep\n5",
                    (3, [1, 3, 2]),
                ),
                (
                    "mvs-m1-definite-init",
                    "LOOM_TRACE_DROPS=1 loomc run (definite init both branches & deferred let)",
                    "m1_ok_definite_init.lm",
                    "11\n7\n9",
                    (1, [1]),
                ),
                (
                    "mvs-m1-defer-lifo",
                    "LOOM_TRACE_DROPS=1 loomc run (defer LIFO before owned drops)",
                    "m1_ok_defer_lifo.lm",
                    "101\n101\n202\n99\n3",
                    (3, [1, 2, 3]),
                ),
                (
                    "mvs-m1-defer-return",
                    "LOOM_TRACE_DROPS=1 loomc run (defer on early return before drops)",
                    "m1_ok_defer_return.lm",
                    "55\n5\n7",
                    (1, [1]),
                ),
                (
                    "mvs-m1-defer-break-continue",
                    "LOOM_TRACE_DROPS=1 loomc run (defer & drops on break/continue)",
                    "m1_ok_defer_break_continue.lm",
                    "11\n22\n0",
                    (3, [1, 2, 3]),
                ),
                (
                    "mvs-m1-while-cond-temp",
                    "LOOM_TRACE_DROPS=1 loomc run (while condition temp per iteration)",
                    "m1_ok_while_cond_temp.lm",
                    "0\n1\n2\n9",
                    (4, [1, 2, 3, 4]),
                ),
                (
                    "mvs-m1-string-ops",
                    "LOOM_TRACE_DROPS=1 loomc run (String literal/escapes/methods/+ /== /println)",
                    "m1_ok_string_ops.lm",
                    "Hello, there\nhi there\nhi\nesc:\n\t\"\\\n\n5\n1\n2\n3\n8",
                    (11, [5, 7, 9, 10, 11, 8, 6, 4, 3, 2, 1]),
                ),
                (
                    "mvs-m1-vec-int",
                    "LOOM_TRACE_DROPS=1 loomc run (Vec[int] push/index/set/for/drop)",
                    "m1_ok_vec_int.lm",
                    "3\n240\n240\n0",
                    (1, [1]),
                ),
                (
                    "mvs-m1-vec-bool",
                    "LOOM_TRACE_DROPS=1 loomc run (Vec[bool] push/index/set/for/drop)",
                    "m1_ok_vec_bool.lm",
                    "2\n1\n3\n2",
                    (1, [1]),
                ),
                (
                    "mvs-m1-vec-string",
                    "LOOM_TRACE_DROPS=1 loomc run (Vec[String] move push, reverse element drop)",
                    "m1_ok_vec_string.lm",
                    "2\nalpha\n9",
                    (3, [3, 2, 1]),
                ),
                (
                    "mvs-m1-vec-box",
                    "LOOM_TRACE_DROPS=1 loomc run (Vec[BoxInt] push/index set old-element drop)",
                    "m1_ok_vec_box.lm",
                    "2\n1\n2\n7\n9",
                    (4, [2, 3, 4, 1]),
                ),
                (
                    "mvs-m1-vec-struct",
                    "LOOM_TRACE_DROPS=1 loomc run (Vec[struct] with String field reverse drop)",
                    "m1_ok_vec_struct.lm",
                    "2\none\ntwo\n3",
                    (3, [3, 2, 1]),
                ),
            ]
            for cid, entry, fx_name, out, drop_expect in m1_positive:
                cases.append(
                    eval_positive_run(
                        loomc,
                        run_dir,
                        cid,
                        feature,
                        entry,
                        FIXTURES_DIR / fx_name,
                        expected_stdout=out,
                        expected_exit=0,
                        extra_env={"LOOM_TRACE_DROPS": "1"},
                        drop_expect=drop_expect,
                        milestone="m1",
                    )
                )
            for cid, fx_name in (
                ("mvs-m1-trap-vec-box-negative", "m1_trap_vec_box_negative.lm"),
                ("mvs-m1-trap-vec-oob-index", "m1_trap_vec_oob_index.lm"),
                ("mvs-m1-trap-vec-oob-negative", "m1_trap_vec_oob_negative.lm"),
            ):
                cases.append(
                    eval_positive_run(
                        loomc,
                        run_dir,
                        cid,
                        feature,
                        "loomc run (Vec bounds trap exit 102)",
                        FIXTURES_DIR / fx_name,
                        expected_stdout="",
                        expected_exit=102,
                        expected_stderr_substr="loom: index out of bounds",
                        milestone="m1",
                    )
                )
            m1_negative = [
                ("mvs-m1-reject-excl-whole-field", "m1_fail_excl_whole_field.lm", "E0202"),
                ("mvs-m1-reject-excl-same-field", "m1_fail_excl_same_field.lm", "E0202"),
                (
                    "mvs-m1-reject-excl-in-whole-inout-field",
                    "m1_fail_excl_in_whole_inout_field.lm",
                    "E0202",
                ),
                (
                    "mvs-m1-reject-excl-in-field-inout-whole",
                    "m1_fail_excl_in_field_inout_whole.lm",
                    "E0202",
                ),
                ("mvs-m1-reject-method-inout-excl", "m1_fail_method_inout_excl.lm", "E0202"),
                ("mvs-m1-reject-for-push", "m1_fail_for_push.lm", "E0202"),
                ("mvs-m1-reject-for-move", "m1_fail_for_move.lm", "E0202"),
                ("mvs-m1-reject-for-assign", "m1_fail_for_assign.lm", "E0202"),
                ("mvs-m1-reject-escape-struct-field", "m1_fail_escape_struct_field.lm", "E0203"),
                ("mvs-m1-reject-escape-return-in", "m1_fail_escape_return_in.lm", "E0203"),
                ("mvs-m1-reject-escape-return-inout", "m1_fail_escape_return_inout.lm", "E0203"),
                (
                    "mvs-m1-reject-escape-move-field-in",
                    "m1_fail_escape_move_field_in.lm",
                    "E0203",
                ),
                (
                    "mvs-m1-reject-escape-move-field-inout",
                    "m1_fail_escape_move_field_inout.lm",
                    "E0203",
                ),
                (
                    "mvs-m1-reject-immutable-field-assign",
                    "m1_fail_immutable_field_assign.lm",
                    "E0205",
                ),
                (
                    "mvs-m1-reject-immutable-inout-self",
                    "m1_fail_immutable_inout_self.lm",
                    "E0205",
                ),
                ("mvs-m1-reject-nested-index", "m1_fail_nested_index.lm", "E0202"),
                ("mvs-m1-reject-nested-receiver", "m1_fail_nested_receiver.lm", "E0202"),
                ("mvs-m1-reject-nested-method", "m1_fail_nested_method.lm", "E0202"),
                ("mvs-m1-reject-nested-move", "m1_fail_nested_move.lm", "E0202"),
                ("mvs-m1-reject-defer-move", "m1_fail_defer_move.lm", "E0201"),
                ("mvs-m1-reject-defer-init", "m1_fail_defer_init.lm", "E0204"),
                ("mvs-m1-reject-loop-move", "m1_fail_loop_move.lm", "E0201"),
                ("mvs-m1-reject-cond-move", "m1_fail_cond_move.lm", "E0201"),
                ("mvs-m1-reject-continue-move", "m1_fail_continue_move.lm", "E0201"),
                ("mvs-m1-reject-init-read", "m1_fail_init_read.lm", "E0204"),
                ("mvs-m1-reject-init-borrow", "m1_fail_init_borrow.lm", "E0204"),
                ("mvs-m1-reject-init-move", "m1_fail_init_move.lm", "E0204"),
                ("mvs-m1-reject-init-one-branch", "m1_fail_init_one_branch.lm", "E0204"),
                ("mvs-m1-reject-break-outside-loop", "m1_fail_break_outside_loop.lm", "E0002"),
                (
                    "mvs-m1-reject-continue-outside-loop",
                    "m1_fail_continue_outside_loop.lm",
                    "E0002",
                ),
            ]
            for cid, fx_name, code in m1_negative:
                cases.append(
                    eval_negative_check(
                        loomc,
                        run_dir,
                        cid,
                        feature,
                        f"loomc check --format json ({code})",
                        FIXTURES_DIR / fx_name,
                        code,
                        milestone="m1",
                    )
                )

    elif feature == "types-and-errors":
        if include("m0"):
            cases.append(
                eval_negative_check(
                    loomc,
                    run_dir,
                    "types-reject-mismatch",
                    feature,
                    "loomc check --format json (E0101)",
                    FIXTURES_DIR / "m0_fail_type_mismatch.lm",
                    "E0101",
                )
            )
            cases.append(
                eval_negative_check(
                    loomc,
                    run_dir,
                    "types-honest-milestone-gate",
                    feature,
                    "loomc check --format json (E0501)",
                    FIXTURES_DIR / "m0_fail_future_milestone_async.lm",
                    "E0501",
                )
            )
        if include("m2"):
            positives = [
                ("adt-and-match", "adt", "0\n25\n7\n12", None),
                ("owned-enum", "owned_enum", "11\nloom\n9\n22\n77", (8, [4, 1, 3, 2, 8, 5, 7, 6])),
                ("result-and-try", "try", "3\n2\n1\nbad\n3\n2\n1\n42\n4\n0\n8", (7, [2, 1, 3, 6, 5, 4, 7])),
                ("nested-try", "nested_try", "99\n1\n99\n2\n99\n15", (3, [1, 2, 3])),
                ("generics", "generics", "12\n5\n23\n34", None),
            ]
            for name, stem, stdout, trace in positives:
                cid = f"types-m2-{name}"
                if MILESTONE_ORDER.get(active_m, -1) < 2:
                    cases.append(make_gated_case(run_dir, cid, feature, "loomc run", "m2",
                                                 f"M2 required, compiler reports {active_m}"))
                    continue
                fixture = FIXTURES_DIR / f"m2_ok_{stem}.lm"
                case = eval_positive_run(
                    loomc, run_dir, cid, feature, f"loomc run {fixture.name}", fixture,
                    expected_stdout=stdout, extra_env={"LOOM_TRACE_DROPS": "1"},
                    drop_expect=trace, milestone="m2",
                )
                cases.append(case)
                emitted = []
                for n in (1, 2):
                    path = scratch_dir / f"det{n}" / f"{stem}.c"
                    cmd = [str(loomc), "emit-c", str(fixture), "-o", str(path)]
                    res = run_subprocess(cmd)
                    record_step(run_dir, case, f"emit{n}", cmd, res)
                    if res["exit_code"] != 0 or has_compiler_panic(res) or not path.is_file():
                        case.update(status="FAIL", reason=f"emit-c run {n} failed")
                        break
                    emitted.append(path.read_bytes())
                if len(emitted) == 2:
                    hashes = [hashlib.sha256(data).hexdigest() for data in emitted]
                    attach(run_dir, case, "emitted.c", emitted[0])
                    attach(run_dir, case, "emitted.sha256",
                           f"run1={hashes[0]}\nrun2={hashes[1]}\n".encode())
                    if hashes[0] != hashes[1]:
                        case.update(status="FAIL", reason="non-deterministic C11")
                    if stem == "generics" and not all(token in emitted[0] for token in (
                        b"int64_t loom_fn_LoomGen2_id_3_int(", b"bool loom_fn_LoomGen2_id_4_bool(",
                    )):
                        case.update(status="FAIL", reason="missing concrete int/bool specializations")
                    if stem == "owned_enum" and not all(token in emitted[0] for token in (
                        b"union {", b"switch (v->f_tag)", b"loom_s_Packet_move(",
                    )):
                        case.update(status="FAIL", reason="missing union or tagged ownership helpers")

            if MILESTONE_ORDER.get(active_m, -1) >= 2:
                for stem, code in (
                    ("missing", "E0301"), ("duplicate", "E0302"), ("wild", "E0302"),
                    ("move", "E0201"), ("binding", "E0201"), ("borrow", "E0203"),
                    ("exclusive", "E0202"), ("try", "E0101"), ("generic", "E0101"),
                ):
                    cid = f"types-m2-reject-{stem}"
                    fixture = FIXTURES_DIR / f"m2_fail_{stem}.lm"
                    case = eval_negative_check(loomc, run_dir, cid, feature,
                                               f"loomc check --format json ({code})",
                                               fixture, code, milestone="m2")
                    cases.append(case)
                    binary = scratch_dir / f"{cid}.exe"
                    cmd = [str(loomc), "build", "--format", "json", str(fixture), "-o", str(binary)]
                    res = run_subprocess(cmd)
                    record_step(run_dir, case, "build", cmd, res)
                    if res["exit_code"] != 1 or binary.exists() or has_compiler_panic(res):
                        case.update(status="FAIL", reason="build did not reject cleanly")

        if include("m3"):
            for label, stem, output in (
                ("static-bound", "static", "42\n42"), ("fat-pointer", "dynamic", "40\n42\n42"),
            ):
                cases.append(m3_native(loomc, run_dir, scratch_dir, "types-m3-" + label,
                                       feature, stem, output))
            for stem, code in (("missing", "E0303"), ("mode", "E0303"), ("escape", "E0203")):
                cases.append(m3_reject(loomc, run_dir, scratch_dir, "types-m3-reject-" + stem,
                                       feature, stem, code))

    elif feature == "concurrency-and-races":
        if include("m3"):
            for label, stem, stdout, count in (
                ("chan-ownership", "chan", "42\n0\n8\n1", 3),
                ("scope-read-borrow", "read", "joined\n1", 1),
                ("select-and-close", "select", "0\n42\n1\n100", None),
                ("tsan-stress", "stress", "3000", 2000),
            ):
                case = m3_native(loomc, run_dir, scratch_dir, "conc-m3-" + label,
                                 feature, stem, stdout, count)
                if stem == "stress":
                    m3_sanitizers(case, run_dir, scratch_dir, loomc, sanitizers)
                cases.append(case)
            for label, stem, code in (
                ("reject-race-capture", "race", "E0401"), ("reject-var", "var", "E0401"),
                ("reject-after-send", "move", "E0201"),
            ):
                cases.append(m3_reject(loomc, run_dir, scratch_dir, "conc-m3-" + label,
                                       feature, stem, code))

    elif feature == "c11-sanitizers-and-ub":
        if include("m0"):
            fx_drop = FIXTURES_DIR / "m0_ok_drop_order_and_reinit.lm"
            strict_bin = scratch_dir / f"strict_box{exe_suffix()}"
            bcmd = [str(loomc), "build", str(fx_drop), "-o", str(strict_bin)]
            bres = run_subprocess(bcmd)
            if bres["exit_code"] == 0 and strict_bin.is_file():
                eres = run_subprocess([str(strict_bin)], cwd=scratch_dir)
                combined = {
                    "exit_code": eres["exit_code"],
                    "stdout": eres["stdout"],
                    "stderr": bres["stderr"] + eres["stderr"],
                    "timed_out": eres["timed_out"],
                }
                ok = eres["exit_code"] == 0 and eres["stdout"].strip() == "50\n130"
                reason = "strict C11 build passed with zero warnings and output 50/130" if ok else "strict binary mismatch"
            else:
                combined = bres
                ok = False
                reason = f"strict C11 build failed: exit={bres['exit_code']}"
            ev, art = write_case_evidence(run_dir, "c11-strict-warnings-as-errors", bcmd, combined)
            cases.append({
                "id": "c11-strict-warnings-as-errors",
                "feature": feature,
                "entry_point": "loomc build (strict C11)",
                "milestone": "m0",
                "status": "PASS" if ok else "FAIL",
                "command": bcmd,
                "exit_code": combined["exit_code"],
                "expected_exit_code": 0,
                "expected_error_code": None,
                "observed_error_codes": [],
                "reason": reason,
                "evidence_dir": ev,
                "artifacts": art,
            })

            # Runtime UB-free checked arithmetic traps
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "c11-trap-signed-overflow",
                    feature,
                    "loomc run (runtime INT64_MAX + 1 trap)",
                    FIXTURES_DIR / "m0_trap_signed_overflow.lm",
                    expected_stdout="",
                    expected_exit=102,
                    expected_stderr_substr="loom: integer overflow",
                )
            )
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "c11-trap-div-by-zero",
                    feature,
                    "loomc run (runtime 10 / 0 trap)",
                    FIXTURES_DIR / "m0_trap_div_by_zero.lm",
                    expected_stdout="",
                    expected_exit=102,
                    expected_stderr_substr="loom: division by zero",
                )
            )
            cases.append(
                eval_positive_run(
                    loomc,
                    run_dir,
                    "c11-trap-int-min-neg",
                    feature,
                    "loomc run (runtime -INT64_MIN trap)",
                    FIXTURES_DIR / "m0_trap_int_min_neg.lm",
                    expected_stdout="",
                    expected_exit=102,
                    expected_stderr_substr="loom: integer overflow",
                )
            )

            # Capability-aware sanitizer checks: address, undefined, rtc
            for san_mode in ("address", "undefined", "rtc"):
                cid = f"c11-sanitize-{san_mode}"
                if sanitizers.get(san_mode):
                    case = eval_positive_run(
                        loomc,
                        run_dir,
                        cid,
                        feature,
                        f"loomc run --sanitize {san_mode}",
                        fx_drop,
                        expected_stdout="50\n130",
                        expected_exit=0,
                        extra_args=["--sanitize", san_mode],
                        extra_env={"LOOM_TRACE_DROPS": "1"},
                        drop_expect=(6, [2, 1, 5, 6, 3, 4]),
                    )
                    if san_mode == "undefined" and case["status"] == "PASS":
                        # Also verify runtime overflow fixture traps cleanly under UBSan with zero UBSan UB error.
                        ub_probe = run_subprocess([str(loomc), "run", "--sanitize", "undefined", str(FIXTURES_DIR / "m0_trap_signed_overflow.lm")])
                        if ub_probe["exit_code"] != 102 or "runtime error:" in ub_probe["stderr"]:
                            case["status"] = "FAIL"
                            case["reason"] = f"UBSan overflow probe failed: exit={ub_probe['exit_code']} stderr={ub_probe['stderr']!r}"
                    cases.append(case)
                else:
                    cmd = [str(loomc), "run", "--sanitize", san_mode, str(fx_drop)]
                    skip_res = {
                        "exit_code": None,
                        "stdout": "",
                        "stderr": f"SKIPPED_ENV: host C compiler reports sanitizers.{san_mode}=false in doctor.json\n",
                        "timed_out": False,
                    }
                    ev, art = write_case_evidence(run_dir, cid, cmd, skip_res)
                    cases.append({
                        "id": cid,
                        "feature": feature,
                        "entry_point": f"loomc run --sanitize {san_mode}",
                        "milestone": "m0",
                        "status": "SKIPPED_ENV",
                        "command": cmd,
                        "exit_code": None,
                        "expected_exit_code": 0,
                        "expected_error_code": None,
                        "observed_error_codes": [],
                        "reason": f"host C compiler lacks sanitizer '{san_mode}' (doctor.json sanitizers.{san_mode}=false)",
                        "evidence_dir": ev,
                        "artifacts": art,
                    })

            # No silent sanitizer downgrade
            unsupported = next((m for m in ("undefined", "thread", "address", "rtc") if not sanitizers.get(m)), None)
            if unsupported is not None:
                bad_bin = scratch_dir / f"bad_san{exe_suffix()}"
                cmd = [
                    str(loomc),
                    "build",
                    "--sanitize",
                    unsupported,
                    str(FIXTURES_DIR / "m0_ok_basic.lm"),
                    "-o",
                    str(bad_bin),
                ]
                res = run_subprocess(cmd)
                ev, art = write_case_evidence(run_dir, "c11-no-silent-sanitizer-downgrade", cmd, res)
                ok = res["exit_code"] == 2 and not bad_bin.exists()
                cases.append({
                    "id": "c11-no-silent-sanitizer-downgrade",
                    "feature": feature,
                    "entry_point": f"loomc build --sanitize {unsupported}",
                    "milestone": "m0",
                    "status": "PASS" if ok else "FAIL",
                    "command": cmd,
                    "exit_code": res["exit_code"],
                    "expected_exit_code": 2,
                    "expected_error_code": None,
                    "observed_error_codes": [],
                    "reason": f"unsupported sanitizer '{unsupported}' exited 2 with no binary"
                    if ok
                    else f"expected exit 2 and no binary; got exit={res['exit_code']} exists={bad_bin.exists()}",
                    "evidence_dir": ev,
                    "artifacts": art,
                })
            else:
                cmd = [str(loomc), "build", "--sanitize", "invalid_mode"]
                res = run_subprocess(cmd)
                ev, art = write_case_evidence(run_dir, "c11-no-silent-sanitizer-downgrade", cmd, res)
                ok = res["exit_code"] == 2
                cases.append({
                    "id": "c11-no-silent-sanitizer-downgrade",
                    "feature": feature,
                    "entry_point": "loomc build --sanitize invalid_mode",
                    "milestone": "m0",
                    "status": "PASS" if ok else "FAIL",
                    "command": cmd,
                    "exit_code": res["exit_code"],
                    "expected_exit_code": 2,
                    "expected_error_code": None,
                    "observed_error_codes": [],
                    "reason": "invalid sanitizer exited 2" if ok else f"unexpected exit {res['exit_code']}",
                    "evidence_dir": ev,
                    "artifacts": art,
                })

            cases.append(
                eval_negative_check(
                    loomc,
                    run_dir,
                    "c11-fuzz-deep-nesting",
                    feature,
                    "loomc check (nesting depth guard)",
                    FIXTURES_DIR / "m0_fuzz_deep_nesting.lm",
                    "E0002",
                )
            )

            bad_utf8 = scratch_dir / "invalid_utf8.lm"
            bad_utf8.parent.mkdir(parents=True, exist_ok=True)
            bad_utf8.write_bytes(b"\xff\xfe\xfd\x00fn main() {}")
            cases.append(
                eval_negative_check(
                    loomc,
                    run_dir,
                    "c11-fuzz-invalid-utf8",
                    feature,
                    "loomc check (invalid UTF-8)",
                    bad_utf8,
                    "E0001",
                )
            )

    elif feature == "tooling-and-stdlib":
        if include("m4"):
            examples_dir = REPO_ROOT / "examples"
            kv_cli = examples_dir / "kv_cli.lm"
            ffi_demo = examples_dir / "ffi_demo.lm"
            ffi_helper = examples_dir / "ffi_helper.c"
            graph_pool = examples_dir / "graph_pool.lm"
            math_tests = examples_dir / "math_tests.lm"
            pipeline = examples_dir / "concurrent_pipeline.lm"
            m4_ids = [
                ("m4-map-lifecycle", "loomc run examples/kv_cli.lm"),
                ("m4-pool-generational-safety", "loomc run examples/graph_pool.lm"),
                ("m4-extern-c-ffi", "loomc run --link-c examples/ffi_helper.c examples/ffi_demo.lm"),
                ("m4-file-io-and-args", "loomc run examples/kv_cli.lm -- <prefix> set/get/has/del"),
                ("m4-fmt-idempotent", "loomc fmt [--check] <file.lm>"),
                ("m4-test-runner", "loomc test <file.lm>"),
                ("m4-showcase-examples", "loomc check/run examples/*.lm"),
            ]
            if MILESTONE_ORDER.get(active_m, -1) < 4:
                for cid, ep in m4_ids:
                    cases.append(make_gated_case(run_dir, cid, feature, ep, "m4",
                                                 f"M4 required, compiler reports {active_m}"))
            else:
                # 1. Map lifecycle
                cmd = [str(loomc), "run", str(kv_cli)]
                res = run_subprocess(cmd)
                case = m4_begin(run_dir, "m4-map-lifecycle", feature,
                                "loomc run examples/kv_cli.lm", cmd, res)
                fails: list[str] = []
                kv_demo_out = (
                    "stored 2 entries\ncached: one\nfile roundtrip ok\nremoved: one\n"
                    "disk delete ok\nalpha is gone\nsecond remove: None\nbeta = two\n"
                    "persisted beta = two\n[kv] demo finished\n[kv] done"
                )
                m4_expect(fails, res, "demo", exit_code=0, stdout=kv_demo_out)
                for ext in ("alpha", "beta"):
                    (REPO_ROOT / "target" / f"kv_demo_store.{ext}.val").unlink(missing_ok=True)
                seed_prefix = scratch_dir / "kv_map"
                cmd = [str(loomc), "run", str(kv_cli), "--", str(seed_prefix), "seed"]
                res = m4_step(run_dir, case, "seed", cmd)
                m4_expect(fails, res, "seed", exit_code=0, stdout="host = localhost\nseeded 3 entries")
                for ext, want in (("host", "localhost"), ("port", "8080"), ("mode", "readonly")):
                    f = Path(f"{seed_prefix}.{ext}.val")
                    if not f.is_file():
                        fails.append(f"seed: missing {f.name}")
                    elif f.read_text(encoding="utf-8") != want:
                        fails.append(f"seed: {f.name} content mismatch")
                cases.append(m4_finish(case, fails, "Map lifecycle demo and seed passed"))

                # 2. Pool generational safety
                cmd = [str(loomc), "run", str(graph_pool)]
                res = run_subprocess(cmd, extra_env={"LOOM_TRACE_DROPS": "1"})
                case = m4_begin(run_dir, "m4-pool-generational-safety", feature,
                                "loomc run examples/graph_pool.lm", cmd, res)
                fails = []
                pool_out = (
                    "walk cycle\n10\n20\n30\n10\n20\ncycle total\n90\n"
                    "removed node 2 weight 20\nstale handle b: None\n"
                    "stale handle b after slot reuse: None\nnew node 4 weight 40\n"
                    "dangling edge stopped safely\n1\ngraph: done"
                )
                m4_expect(fails, res, "graph_pool", exit_code=0, stdout=pool_out)
                if not has_compiler_panic(res) and res["exit_code"] == 0:
                    ok_t, msg_t = m4_trace_summary_ok(res["stderr"])
                    if not ok_t:
                        fails.append(f"graph_pool trace: {msg_t}")
                cases.append(m4_finish(case, fails,
                                       "Pool generational safety and drop trace live=0 passed"))

                # 3. Extern C FFI
                cmd = [str(loomc), "run", "--link-c", str(ffi_helper), str(ffi_demo)]
                res = run_subprocess(cmd, extra_env={"LOOM_TRACE_DROPS": "1"})
                case = m4_begin(run_dir, "m4-extern-c-ffi", feature,
                                "loomc run --link-c examples/ffi_helper.c examples/ffi_demo.lm",
                                cmd, res)
                fails = []
                m4_expect(fails, res, "ffi run", exit_code=0, stdout="47\n9")
                if not has_compiler_panic(res) and res["exit_code"] == 0:
                    ok_t, msg_t = m4_trace_summary_ok(res["stderr"])
                    if not ok_t:
                        fails.append(f"ffi trace: {msg_t}")
                ffi_bin = scratch_dir / f"ffi_demo{exe_suffix()}"
                cmd = [str(loomc), "build", "--link-c", str(ffi_helper), str(ffi_demo),
                       "-o", str(ffi_bin)]
                res_b = m4_step(run_dir, case, "build_linked", cmd)
                m4_expect(fails, res_b, "ffi build", exit_code=0)
                if not ffi_bin.is_file():
                    fails.append("ffi build: output binary missing")
                else:
                    res_r = m4_step(run_dir, case, "run_built", [str(ffi_bin)], cwd=scratch_dir)
                    m4_expect(fails, res_r, "ffi built run", exit_code=0, stdout="47\n9")
                unlinked_bin = scratch_dir / f"ffi_unlinked{exe_suffix()}"
                cmd = [str(loomc), "build", str(ffi_demo), "-o", str(unlinked_bin)]
                res_u = m4_step(run_dir, case, "build_without_link_c", cmd)
                m4_expect(fails, res_u, "ffi unlinked", exit_code=2)
                if "error" not in (res_u["stderr"] + res_u["stdout"]).lower():
                    fails.append("ffi unlinked: missing linker error text")
                if unlinked_bin.exists():
                    fails.append("ffi unlinked: binary must not be created")
                cases.append(m4_finish(case, fails,
                                       "extern C FFI linked run/build and unlinked rejection passed"))

                # 4. File I/O and args
                prefix = scratch_dir / "kv_test"

                def kv_cmd(*rest: str) -> list[str]:
                    return [str(loomc), "run", str(kv_cli), "--", str(prefix), *rest]

                cmd = kv_cmd("set", "greeting", "hello")
                res = run_subprocess(cmd)
                case = m4_begin(run_dir, "m4-file-io-and-args", feature,
                                "loomc run examples/kv_cli.lm -- <scratch>/kv_test set/get/has/del",
                                cmd, res)
                fails = []
                m4_expect(fails, res, "set", exit_code=0, stdout="ok")
                val_file = Path(f"{prefix}.greeting.val")
                if not val_file.is_file() or val_file.read_text(encoding="utf-8") != "hello":
                    fails.append("set: greeting value file missing or wrong content")
                for step_name, args_list, want in (
                    ("get", ("get", "greeting"), "hello"),
                    ("has", ("has", "greeting"), "true"),
                    ("del", ("del", "greeting"), "deleted"),
                    ("get_after_del", ("get", "greeting"), "(missing)"),
                    ("has_after_del", ("has", "greeting"), "false"),
                ):
                    res = m4_step(run_dir, case, step_name, kv_cmd(*args_list))
                    m4_expect(fails, res, step_name, exit_code=0, stdout=want)
                res = m4_step(run_dir, case, "missing_operand", kv_cmd("set", "onlykey"))
                m4_expect(fails, res, "missing_operand", exit_code=2)
                if not res["stdout"].startswith("error:") or "usage:" not in res["stdout"]:
                    fails.append("missing_operand: expected stdout error: followed by usage lines")
                cases.append(m4_finish(case, fails, "file I/O, args, and usage errors passed"))

                # 5. Formatter idempotence
                fmt_case = scratch_dir / "fmt_case.lm"
                shutil.copyfile(kv_cli, fmt_case)
                cmd = [str(loomc), "fmt", str(fmt_case)]
                res = run_subprocess(cmd)
                case = m4_begin(run_dir, "m4-fmt-idempotent", feature,
                                "loomc fmt [--check] <file.lm>", cmd, res)
                fails = []
                m4_expect(fails, res, "fmt1", exit_code=0)
                res = m4_step(run_dir, case, "check_after_fmt1",
                              [str(loomc), "fmt", "--check", str(fmt_case)])
                m4_expect(fails, res, "check1", exit_code=0)
                sha1 = hashlib.sha256(fmt_case.read_bytes()).hexdigest()
                res = m4_step(run_dir, case, "fmt2", [str(loomc), "fmt", str(fmt_case)])
                m4_expect(fails, res, "fmt2", exit_code=0)
                sha2 = hashlib.sha256(fmt_case.read_bytes()).hexdigest()
                if sha1 != sha2:
                    fails.append("fmt: second pass changed bytes")
                dirty = scratch_dir / "fmt_dirty.lm"
                dirty.write_text("fn main(){print_int(1)}", encoding="utf-8")
                res = m4_step(run_dir, case, "check_dirty",
                              [str(loomc), "fmt", "--check", str(dirty)])
                if has_compiler_panic(res) or res["timed_out"] or res["exit_code"] == 0:
                    fails.append(f"check_dirty: expected non-zero exit, got {res['exit_code']}")
                res = m4_step(run_dir, case, "fmt_dirty", [str(loomc), "fmt", str(dirty)])
                m4_expect(fails, res, "fmt_dirty", exit_code=0)
                res = m4_step(run_dir, case, "check_dirty_clean",
                              [str(loomc), "fmt", "--check", str(dirty)])
                m4_expect(fails, res, "check_dirty_clean", exit_code=0)
                res = m4_step(run_dir, case, "run_dirty", [str(loomc), "run", str(dirty)])
                m4_expect(fails, res, "run_dirty", exit_code=0, stdout="1")
                for lm in sorted(examples_dir.glob("*.lm")):
                    res = m4_step(run_dir, case, f"check_examples_{lm.stem}",
                                  [str(loomc), "fmt", "--check", str(lm)])
                    m4_expect(fails, res, f"check {lm.name}", exit_code=0)
                cases.append(m4_finish(case, fails,
                                       "formatter idempotence and --check modes passed"))

                # 6. Test runner
                cmd = [str(loomc), "test", str(math_tests)]
                res = run_subprocess(cmd)
                case = m4_begin(run_dir, "m4-test-runner", feature,
                                "loomc test <file.lm>", cmd, res)
                fails = []
                m4_expect(fails, res, "math_tests", exit_code=0)
                for tname in ("addition", "fibonacci sequence", "gcd of positive integers",
                              "string equality and length", "vec push, index and length",
                              "struct method"):
                    if tname not in res["stdout"]:
                        fails.append(f"math_tests: missing test name {tname!r}")
                fail_tests = scratch_dir / "fail_tests.lm"
                fail_tests.write_text('test "must fail" { assert(1 == 2) }\n', encoding="utf-8")
                res = m4_step(run_dir, case, "failing_test",
                              [str(loomc), "test", str(fail_tests)])
                if has_compiler_panic(res) or res["timed_out"] or res["exit_code"] == 0:
                    fails.append(f"failing_test: expected non-zero clean exit, got {res['exit_code']}")
                if "must fail" not in (res["stdout"] + res["stderr"]):
                    fails.append("failing_test: failing test name missing from output")
                cases.append(m4_finish(case, fails,
                                       "test runner passed six tests and failed a failing test"))

                # 7. Showcase examples
                cmd = [str(loomc), "check", str(pipeline)]
                res = run_subprocess(cmd)
                case = m4_begin(run_dir, "m4-showcase-examples", feature,
                                "loomc check/run examples/*.lm", cmd, res)
                fails = []
                m4_expect(fails, res, "check concurrent_pipeline", exit_code=0)
                for label, fx in (("check_kv_cli", kv_cli), ("check_graph_pool", graph_pool),
                                  ("check_ffi_demo", ffi_demo)):
                    res = m4_step(run_dir, case, label, [str(loomc), "check", str(fx)])
                    m4_expect(fails, res, label, exit_code=0)
                res = m4_step(run_dir, case, "test_math_tests",
                              [str(loomc), "test", str(math_tests)])
                m4_expect(fails, res, "test math_tests", exit_code=0)
                res = m4_step(run_dir, case, "run_pipeline",
                              [str(loomc), "run", str(pipeline)],
                              extra_env={"LOOM_TRACE_DROPS": "1"})
                m4_expect(fails, res, "run pipeline", exit_code=0,
                          stdout="pipeline: alpha\npipeline: beta\npipeline: gamma\n272\npipeline: done")
                if not res["stderr"].strip().endswith(
                        "[loom-trace] summary allocs=21 drops=21 live=0"):
                    fails.append("run pipeline: stderr missing allocs=21 drops=21 live=0 summary")
                cases.append(m4_finish(case, fails,
                                       "all showcase examples check, test, and run cleanly"))

    else:
        raise ValueError(f"unknown feature '{feature}'")

    return cases


def build_manifest(
    run_id: str,
    doctor_data: dict[str, Any],
    milestone: str,
    cases: list[dict[str, Any]],
) -> dict[str, Any]:
    counts = {
        "passed": sum(1 for c in cases if c["status"] == "PASS"),
        "failed": sum(1 for c in cases if c["status"] == "FAIL"),
        "skipped_env": sum(1 for c in cases if c["status"] == "SKIPPED_ENV"),
        "unmet_precondition": sum(1 for c in cases if c["status"] == "UNMET_PRECONDITION"),
    }
    overall = (
        "PASS"
        if counts["failed"] == 0 and counts["unmet_precondition"] == 0 and counts["passed"] > 0
        else "FAIL"
    )
    return {
        "schema_version": "verify-loom/v1",
        "run_id": run_id,
        "timestamp_utc": utc_now(),
        "git_commit": doctor_data["git"]["commit"],
        "loomc_version": doctor_data["loomc_version"] or "unknown",
        "milestone": milestone,
        "status": overall,
        "doctor_artifact": "doctor.json",
        "summary": counts,
        "cases": cases,
    }


def is_non_empty_str(val: Any) -> bool:
    return isinstance(val, str) and len(val) > 0


def is_plain_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def is_str_in(val: Any, allowed: set[str] | tuple[str, ...]) -> bool:
    return isinstance(val, str) and val in allowed


def resolve_confined_path(base_dir: Path, rel_str: Any, label: str) -> tuple[Path | None, str | None]:
    if not is_non_empty_str(rel_str):
        return None, f"{label} must be a non-empty relative path string"
    if rel_str.startswith(("/", "\\")) or re.match(r"^[A-Za-z]:", rel_str):
        return None, f"{label} ({rel_str!r}) must be relative, not absolute"
    rel_path = Path(rel_str)
    if rel_path.is_absolute() or ".." in rel_path.parts:
        return None, f"{label} ({rel_str!r}) escapes bundle via absolute path or '..'"
    base_resolved = base_dir.resolve()
    candidate = (base_resolved / rel_path).resolve()
    try:
        candidate.relative_to(base_resolved)
    except ValueError:
        return None, f"{label} ({rel_str!r}) resolves outside bundle root {base_resolved}"
    return candidate, None


def validate_evidence_dir(run_dir: Path) -> tuple[bool, list[str]]:
    errors: list[str] = []
    run_dir_resolved = run_dir.resolve()
    manifest_path = run_dir_resolved / "manifest.json"
    if not manifest_path.is_file():
        return False, [f"missing manifest.json in {run_dir_resolved}"]

    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return False, [f"corrupt manifest.json: {exc}"]

    if not isinstance(manifest, dict):
        return False, ["manifest root must be a JSON object"]

    # Top-level schema checks matching references/evidence-schema.json
    for k in ("run_id", "timestamp_utc", "git_commit", "loomc_version", "doctor_artifact"):
        if not is_non_empty_str(manifest.get(k)):
            errors.append(f"manifest.{k} must be a non-empty string")

    if manifest.get("schema_version") != "verify-loom/v1":
        errors.append(f"manifest.schema_version must equal 'verify-loom/v1', got {manifest.get('schema_version')!r}")

    if not is_str_in(manifest.get("milestone"), VALID_MILESTONES):
        errors.append(f"manifest.milestone must be a valid milestone string, got {manifest.get('milestone')!r}")

    if not is_str_in(manifest.get("status"), ("PASS", "FAIL")):
        errors.append(f"manifest.status must be 'PASS' or 'FAIL', got {manifest.get('status')!r}")

    doc_obj: dict[str, Any] | None = None
    doc_path, doc_err = resolve_confined_path(run_dir_resolved, manifest.get("doctor_artifact"), "manifest.doctor_artifact")
    if doc_err:
        errors.append(doc_err)
    elif doc_path is None or not doc_path.is_file():
        errors.append(f"missing doctor artifact: {manifest.get('doctor_artifact')}")
    else:
        try:
            parsed_doc = json.loads(doc_path.read_text(encoding="utf-8"))
            if not isinstance(parsed_doc, dict):
                errors.append("doctor artifact must be a JSON object")
            else:
                doc_obj = parsed_doc
        except json.JSONDecodeError as exc:
            errors.append(f"corrupt doctor artifact: {exc}")

    if doc_obj is not None and manifest.get("status") == "PASS":
        if doc_obj.get("ok") is not True:
            errors.append(f"PASS manifest requires doctor.ok == true, got {doc_obj.get('ok')!r}")
        if doc_obj.get("stale_binary") is not False:
            errors.append(f"PASS manifest requires doctor.stale_binary == false, got {doc_obj.get('stale_binary')!r}")
        if doc_obj.get("fingerprint_match") is not True:
            errors.append(f"PASS manifest requires doctor.fingerprint_match == true, got {doc_obj.get('fingerprint_match')!r}")
        chk_fp = doc_obj.get("checkout_source_fingerprint")
        bin_fp = doc_obj.get("binary_source_fingerprint")
        if not is_non_empty_str(chk_fp) or not is_non_empty_str(bin_fp) or chk_fp != bin_fp:
            errors.append("PASS manifest requires matching non-empty doctor checkout_source_fingerprint and binary_source_fingerprint")
        cc_doc = doc_obj.get("loomc_doctor", {})
        c11_ok = isinstance(cc_doc, dict) and isinstance(cc_doc.get("c_compiler"), dict) and cc_doc["c_compiler"].get("c11_strict") is True
        if not c11_ok:
            errors.append("PASS manifest requires doctor.loomc_doctor.c_compiler.c11_strict == true")

    summary = manifest.get("summary")
    if not isinstance(summary, dict):
        errors.append("manifest.summary must be an object")
        summary = {}
    else:
        for sk in ("passed", "failed", "skipped_env", "unmet_precondition"):
            sv = summary.get(sk)
            if not is_plain_int(sv) or sv < 0:
                errors.append(f"manifest.summary.{sk} must be a non-negative integer")

    cases = manifest.get("cases")
    if not isinstance(cases, list) or len(cases) == 0:
        errors.append("manifest.cases must be a non-empty array")
        cases = []

    counted = {"passed": 0, "failed": 0, "skipped_env": 0, "unmet_precondition": 0}
    seen_ids: set[str] = set()
    for idx, c in enumerate(cases):
        if not isinstance(c, dict):
            errors.append(f"cases[{idx}] must be an object")
            continue
        cid = c.get("id")
        label = cid if is_non_empty_str(cid) else f"cases[{idx}]"
        if not is_non_empty_str(cid):
            errors.append(f"{label}.id must be a non-empty string")
        elif cid in seen_ids:
            errors.append(f"duplicate case id {cid!r}")
        else:
            seen_ids.add(cid)

        for req_str in ("feature", "entry_point"):
            if not is_non_empty_str(c.get(req_str)):
                errors.append(f"case {label} missing required non-empty string '{req_str}'")

        if not is_str_in(c.get("milestone"), VALID_CASE_MILESTONES):
            errors.append(f"case {label} has invalid milestone {c.get('milestone')!r}")

        st = c.get("status")
        if not is_str_in(st, VALID_STATUSES):
            errors.append(f"case {label} has invalid status {st!r}")
        else:
            key = {
                "PASS": "passed",
                "FAIL": "failed",
                "SKIPPED_ENV": "skipped_env",
                "UNMET_PRECONDITION": "unmet_precondition",
            }[st]
            counted[key] += 1

        cmd_val = c.get("command")
        if not isinstance(cmd_val, list) or len(cmd_val) == 0 or not all(is_non_empty_str(x) for x in cmd_val):
            errors.append(f"case {label}.command must be a non-empty array of strings")

        if "exit_code" not in c:
            errors.append(f"case {label} missing required 'exit_code'")
        else:
            ec = c["exit_code"]
            if ec is not None and not is_plain_int(ec):
                errors.append(f"case {label}.exit_code must be integer or null")
            elif is_crash_exit_code(ec):
                errors.append(f"case {label} recorded compiler crash/panic exit code {ec}")

        if "expected_exit_code" in c and c["expected_exit_code"] is not None and not is_plain_int(c["expected_exit_code"]):
            errors.append(f"case {label}.expected_exit_code must be integer or null")
        if "expected_error_code" in c and c["expected_error_code"] is not None and not isinstance(c["expected_error_code"], str):
            errors.append(f"case {label}.expected_error_code must be string or null")
        if "observed_error_codes" in c:
            oec = c["observed_error_codes"]
            if not isinstance(oec, list) or not all(isinstance(x, str) for x in oec):
                errors.append(f"case {label}.observed_error_codes must be an array of strings")
        if "reason" in c and not isinstance(c["reason"], str):
            errors.append(f"case {label}.reason must be a string")

        # PASS-case oracle consistency checks (R2-1)
        if st == "PASS":
            exp_ec = c.get("expected_exit_code")
            if is_plain_int(exp_ec) and c.get("exit_code") != exp_ec:
                errors.append(
                    f"PASS case {label} exit_code ({c.get('exit_code')}) contradicts expected_exit_code ({exp_ec})"
                )
            exp_err = c.get("expected_error_code")
            obs_errs = c.get("observed_error_codes")
            if is_non_empty_str(exp_err):
                if not isinstance(obs_errs, list) or exp_err not in obs_errs:
                    errors.append(
                        f"PASS case {label} expected_error_code ({exp_err!r}) missing from observed_error_codes ({obs_errs!r})"
                    )

        ev_dir_path, ev_err = resolve_confined_path(run_dir_resolved, c.get("evidence_dir"), f"case {label}.evidence_dir")
        if ev_err:
            errors.append(ev_err)
        elif ev_dir_path is None or not ev_dir_path.is_dir():
            errors.append(f"case {label} evidence_dir does not exist: {c.get('evidence_dir')!r}")

        artifacts = c.get("artifacts")
        if not isinstance(artifacts, dict):
            errors.append(f"case {label}.artifacts must be an object")
            continue
        for req_f in ("cmd.txt", "stdout.txt", "stderr.txt", "exit_code.txt"):
            if req_f not in artifacts:
                errors.append(f"case {label} missing required artifact key '{req_f}'")
        for aname, rel in artifacts.items():
            ap, aerr = resolve_confined_path(run_dir_resolved, rel, f"case {label}.artifacts[{aname!r}]")
            if aerr:
                errors.append(aerr)
                continue
            assert ap is not None
            if ev_dir_path is not None and ev_dir_path.is_dir():
                try:
                    ap.relative_to(ev_dir_path)
                except ValueError:
                    errors.append(f"case {label}.artifacts[{aname!r}] ({rel!r}) lies outside evidence_dir {c.get('evidence_dir')!r}")
            if not ap.is_file():
                errors.append(f"case {label} missing artifact file {rel}")
                continue
            if aname == "stderr.txt":
                err_text = ap.read_text(encoding="utf-8", errors="replace").lower()
                if "panicked at" in err_text:
                    errors.append(f"case {label} stderr contains Rust panic output")
            elif aname == "exit_code.txt" and "exit_code" in c:
                raw_ec = ap.read_text(encoding="utf-8").strip()
                expected_str = str(c.get("exit_code"))
                if raw_ec != expected_str:
                    errors.append(f"case {label} exit_code.txt ({raw_ec}) != manifest exit_code ({expected_str})")

    for k, v in counted.items():
        if summary.get(k) != v:
            errors.append(f"summary.{k} ({summary.get(k)}) != counted cases ({v})")

    expected_status = (
        "PASS"
        if counted["failed"] == 0 and counted["unmet_precondition"] == 0 and counted["passed"] > 0
        else "FAIL"
    )
    if manifest.get("status") != expected_status:
        errors.append(f"manifest.status ({manifest.get('status')!r}) inconsistent with case counts (expected {expected_status!r})")

    return len(errors) == 0, errors


def compile_raw_c_for_self_check(doctor_data: dict[str, Any], c_path: Path, out_bin: Path, scratch: Path) -> bool:
    cc = doctor_data.get("loomc_doctor", {}).get("c_compiler", {})
    kind = cc.get("kind")
    cc_path = cc.get("path", "")
    if kind == "msvc-cl" and cc_path:
        bat = scratch / "sabotage_build.cmd"
        obj = scratch / "sabotage.obj"
        bat.write_text(
            f'@echo off\r\ncall "{cc_path}" >nul\r\nif errorlevel 1 exit /b %errorlevel%\r\n'
            f'cl /nologo /std:c11 /W4 /WX /O2 "/Fe:{out_bin}" "/Fo:{obj}" "{c_path}"\r\n',
            encoding="utf-8",
        )
        res = run_subprocess(["cmd", "/C", str(bat)])
        return res["exit_code"] == 0 and out_bin.is_file()
    if cc_path:
        parts = cc_path.split() + ["-std=c11", "-Wall", "-Wextra", "-Werror", str(c_path), "-o", str(out_bin)]
        res = run_subprocess(parts)
        return res["exit_code"] == 0 and out_bin.is_file()
    return False


def make_stale_fingerprint_shim(scratch: Path, doctor_data: dict[str, Any]) -> Path:
    fake_doc = dict(doctor_data["loomc_doctor"])
    fake_doc["source_fingerprint"] = "0" * 48 + "deadbeefcafebabe"
    doc_json = json.dumps(fake_doc)

    if os.name == "nt":
        py_helper = scratch / "fake_loomc_impl.py"
        py_helper.write_text(
            "import sys\n"
            "if '--version' in sys.argv:\n"
            "    print('loomc 1.0.0-m4 (rev fake, fp 0000000000000000)')\n"
            "elif 'doctor' in sys.argv:\n"
            f"    print({doc_json!r})\n",
            encoding="utf-8",
        )
        shim = scratch / "fake_loomc.cmd"
        shim.write_text(f'@echo off\r\n"{sys.executable}" "{py_helper}" %*\r\n', encoding="utf-8")
    else:
        shim = scratch / "fake_loomc"
        shim.write_text(
            f"#!{sys.executable}\n"
            "import sys\n"
            "if '--version' in sys.argv:\n"
            "    print('loomc 1.0.0-m4 (rev fake, fp 0000000000000000)')\n"
            "elif 'doctor' in sys.argv:\n"
            f"    print({doc_json!r})\n",
            encoding="utf-8",
        )
        shim.chmod(shim.stat().st_mode | stat.S_IEXEC)

    # Set mtime strictly in the future so an mtime-only check would falsely pass.
    future = dt.datetime.now(dt.timezone.utc).timestamp() + 3600.0
    os.utime(shim, (future, future))
    return shim


def cmd_doctor(args: argparse.Namespace) -> int:
    data = run_doctor_probe(args.loomc)
    if args.json:
        print(json.dumps(data, indent=2))
    else:
        print(f"verify-loom doctor: {'OK' if data['ok'] else 'FAILED'}")
        print(f"  git: {data['git']['commit']} (dirty={data['git']['dirty']})")
        print(
            f"  loomc: {data['loomc_path']} (exists={data['loomc_exists']}, "
            f"stale={data['stale_binary']}, fingerprint_match={data['fingerprint_match']})"
        )
        print(f"  version: {data['loomc_version'] or 'n/a'} (milestone={data['active_milestone']})")
        print(f"  checkout_fp: {data['checkout_source_fingerprint'][:16]}  binary_fp: {data['binary_source_fingerprint'][:16] or 'none'}")
        cc = data["loomc_doctor"].get("c_compiler", {})
        san = data["loomc_doctor"].get("sanitizers", {})
        print(f"  c_compiler: {cc.get('kind')} ({cc.get('path')}) c11_strict={cc.get('c11_strict')}")
        print(f"  sanitizers: address={san.get('address')} undefined={san.get('undefined')} thread={san.get('thread')} rtc={san.get('rtc')}")
        print(f"  skill_structure: ok={data['skill_structure']['ok']}")
        for err in data["skill_structure"]["errors"]:
            print(f"    - {err}")
    return 0 if data["ok"] else 1


def prepare_run(run_id_raw: str | None, loomc_override: str | None) -> tuple[str, Path, Path, Path, dict[str, Any]]:
    run_id = validate_run_id(run_id_raw or default_run_id())
    run_dir = ARTIFACTS_ROOT / run_id
    run_dir.mkdir(parents=True, exist_ok=True)
    scratch_dir = scratch_dir_for(run_id)
    scratch_dir.mkdir(parents=True, exist_ok=True)
    doctor_data = run_doctor_probe(loomc_override)
    (run_dir / "doctor.json").write_text(json.dumps(doctor_data, indent=2) + "\n", encoding="utf-8")
    loomc_path = resolve_loomc(loomc_override)
    return run_id, run_dir, scratch_dir, loomc_path, doctor_data


def print_summary(manifest: dict[str, Any], run_dir: Path) -> None:
    s = manifest["summary"]
    print(
        f"verify-loom [{manifest['status']}] run_id={manifest['run_id']} milestone={manifest['milestone']} "
        f"passed={s['passed']} failed={s['failed']} skipped_env={s['skipped_env']} unmet={s['unmet_precondition']}"
    )
    for c in manifest["cases"]:
        print(f"  [{c['status']:18}] {c['id']} -- {c['reason']}")
    print(f"  evidence: {run_dir}")


def cmd_run_feature(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom: doctor check failed; run `loom_verify.py doctor` for details.", file=sys.stderr)
        return 1

    milestone = args.milestone or doctor_data["active_milestone"]
    cases = run_feature_cases(args.feature, milestone, loomc, doctor_data, run_dir, scratch_dir)
    if not cases:
        cases = run_feature_cases(args.feature, "all", loomc, doctor_data, run_dir, scratch_dir)

    manifest = build_manifest(run_id, doctor_data, milestone, cases)
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


def cmd_run_suite(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom: doctor check failed; run `loom_verify.py doctor` for details.", file=sys.stderr)
        return 1

    milestone = args.milestone or doctor_data["active_milestone"]
    if milestone == "m0":
        features = ["cli-and-doctor", "compile-and-run", "memory-safety-mvs", "types-and-errors", "c11-sanitizers-and-ub"]
    else:
        features = [
            "cli-and-doctor",
            "compile-and-run",
            "memory-safety-mvs",
            "types-and-errors",
            "concurrency-and-races",
            "c11-sanitizers-and-ub",
            "tooling-and-stdlib",
        ]

    all_cases: list[dict[str, Any]] = []
    for feat in features:
        all_cases.extend(run_feature_cases(feat, milestone, loomc, doctor_data, run_dir, scratch_dir))

    manifest = build_manifest(run_id, doctor_data, milestone, all_cases)
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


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
        "feature": "c11-sanitizers-and-ub",
        "entry_point": entry_point,
        "milestone": "m0",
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


def cmd_self_check_negative(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom: doctor check failed; cannot run negative-control self-check.", file=sys.stderr)
        return 1

    probe_dir = scratch_dir / "neg_probes"
    probe_dir.mkdir(parents=True, exist_ok=True)
    meta_cases: list[dict[str, Any]] = []

    # 1. Wrong stdout oracle must FAIL
    p1 = eval_positive_run(
        loomc,
        probe_dir,
        "probe-wrong-stdout",
        "c11-sanitizers-and-ub",
        "self-check wrong stdout",
        FIXTURES_DIR / "m0_ok_basic.lm",
        expected_stdout="999999",
        expected_exit=0,
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-wrong-stdout",
            "self-check-negative (stdout oracle)",
            p1["command"],
            p1["status"] == "FAIL",
            f"verifier caught injected stdout mismatch ({p1['reason']})" if p1["status"] == "FAIL" else "verifier missed stdout mismatch",
            json.dumps(p1, indent=2),
        )
    )

    # 2. Expecting E0201 on valid file must FAIL
    p2 = eval_negative_check(
        loomc,
        probe_dir,
        "probe-missing-error",
        "c11-sanitizers-and-ub",
        "self-check missing error",
        FIXTURES_DIR / "m0_ok_basic.lm",
        "E0201",
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-missing-diagnostic",
            "self-check-negative (missing error)",
            p2["command"],
            p2["status"] == "FAIL",
            f"verifier caught valid file passing where E0201 expected ({p2['reason']})" if p2["status"] == "FAIL" else "verifier missed missing error",
            json.dumps(p2, indent=2),
        )
    )

    # 3. Expecting E0201 on E0101 file must FAIL
    p3 = eval_negative_check(
        loomc,
        probe_dir,
        "probe-wrong-error-code",
        "c11-sanitizers-and-ub",
        "self-check wrong error code",
        FIXTURES_DIR / "m0_fail_type_mismatch.lm",
        "E0201",
    )
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-wrong-error-code",
            "self-check-negative (error code mismatch)",
            p3["command"],
            p3["status"] == "FAIL",
            f"verifier rejected E0101 when E0201 expected ({p3['reason']})" if p3["status"] == "FAIL" else "verifier accepted wrong error code",
            json.dumps(p3, indent=2),
            p3["observed_error_codes"],
        )
    )

    healthy_doc_text = json.dumps(doctor_data, indent=2) + "\n"

    # 4. Missing artifact files must fail check-evidence
    corrupt_dir = scratch_dir / "corrupt_bundle"
    corrupt_dir.mkdir(parents=True, exist_ok=True)
    (corrupt_dir / "doctor.json").write_text(healthy_doc_text, encoding="utf-8")
    (corrupt_dir / "manifest.json").write_text(
        json.dumps(
            {
                "schema_version": "verify-loom/v1",
                "run_id": "corrupt",
                "timestamp_utc": utc_now(),
                "git_commit": "test",
                "loomc_version": "0.1.0-m0",
                "milestone": "m0",
                "status": "PASS",
                "doctor_artifact": "doctor.json",
                "summary": {"passed": 1, "failed": 0, "skipped_env": 0, "unmet_precondition": 0},
                "cases": [
                    {
                        "id": "fake",
                        "feature": "cli-and-doctor",
                        "entry_point": "fake",
                        "milestone": "m0",
                        "status": "PASS",
                        "command": ["fake"],
                        "exit_code": 0,
                        "evidence_dir": "cases/fake",
                        "artifacts": {
                            "cmd.txt": "cases/fake/cmd.txt",
                            "stdout.txt": "cases/fake/stdout.txt",
                            "stderr.txt": "cases/fake/stderr.txt",
                            "exit_code.txt": "cases/fake/exit_code.txt",
                        },
                    }
                ],
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    ok_c, errs_c = validate_evidence_dir(corrupt_dir)
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-corrupt-evidence",
            "self-check-negative (missing artifact files)",
            ["validate_evidence_dir", str(corrupt_dir)],
            not ok_c and len(errs_c) > 0,
            f"evidence checker caught {len(errs_c)} missing file errors" if not ok_c else "evidence checker missed corrupt bundle",
            "\n".join(errs_c) + "\n",
        )
    )

    # 5. Schema-incomplete case object (missing feature/entry_point/milestone/command/evidence_dir) must FAIL
    incomplete_dir = scratch_dir / "schema_incomplete_bundle"
    (incomplete_dir / "cases" / "only").mkdir(parents=True, exist_ok=True)
    (incomplete_dir / "doctor.json").write_text(healthy_doc_text, encoding="utf-8")
    for fname, body in [("cmd.txt", "x\n"), ("stdout.txt", "\n"), ("stderr.txt", "\n"), ("exit_code.txt", "0\n")]:
        (incomplete_dir / "cases" / "only" / fname).write_text(body, encoding="utf-8")
    (incomplete_dir / "manifest.json").write_text(
        json.dumps(
            {
                "schema_version": "verify-loom/v1",
                "run_id": "incomplete",
                "timestamp_utc": utc_now(),
                "git_commit": "test",
                "loomc_version": "0.1.0-m0",
                "milestone": "m0",
                "status": "PASS",
                "doctor_artifact": "doctor.json",
                "summary": {"passed": 1, "failed": 0, "skipped_env": 0, "unmet_precondition": 0},
                "cases": [
                    {
                        "id": "only",
                        "status": "PASS",
                        "exit_code": 0,
                        "artifacts": {
                            "cmd.txt": "cases/only/cmd.txt",
                            "stdout.txt": "cases/only/stdout.txt",
                            "stderr.txt": "cases/only/stderr.txt",
                            "exit_code.txt": "cases/only/exit_code.txt",
                        },
                    }
                ],
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    ok_inc, errs_inc = validate_evidence_dir(incomplete_dir)
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-schema-incomplete-bundle",
            "self-check-negative (R1-1 schema completeness)",
            ["validate_evidence_dir", str(incomplete_dir)],
            not ok_inc and len(errs_inc) >= 5,
            f"evidence checker rejected schema-incomplete case with {len(errs_inc)} errors" if not ok_inc else "evidence checker accepted incomplete schema",
            "\n".join(errs_inc) + "\n",
        )
    )

    # 6. Artifact path escaping outside bundle (both absolute path and '..') must FAIL
    outside_file = scratch_dir / "outside_secret.txt"
    outside_file.write_text("0\n", encoding="utf-8")
    escape_dir = scratch_dir / "path_escape_bundle"
    (escape_dir / "cases" / "esc").mkdir(parents=True, exist_ok=True)
    (escape_dir / "doctor.json").write_text(healthy_doc_text, encoding="utf-8")
    (escape_dir / "manifest.json").write_text(
        json.dumps(
            {
                "schema_version": "verify-loom/v1",
                "run_id": "escape",
                "timestamp_utc": utc_now(),
                "git_commit": "test",
                "loomc_version": "0.1.0-m0",
                "milestone": "m0",
                "status": "PASS",
                "doctor_artifact": "doctor.json",
                "summary": {"passed": 1, "failed": 0, "skipped_env": 0, "unmet_precondition": 0},
                "cases": [
                    {
                        "id": "esc",
                        "feature": "cli-and-doctor",
                        "entry_point": "esc",
                        "milestone": "m0",
                        "status": "PASS",
                        "command": ["esc"],
                        "exit_code": 0,
                        "evidence_dir": "cases/esc",
                        "artifacts": {
                            "cmd.txt": str(outside_file.resolve()),
                            "stdout.txt": "../outside_secret.txt",
                            "stderr.txt": "../outside_secret.txt",
                            "exit_code.txt": str(outside_file.resolve()),
                        },
                    }
                ],
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    ok_esc, errs_esc = validate_evidence_dir(escape_dir)
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-artifact-path-escape",
            "self-check-negative (R1-1 path confinement)",
            ["validate_evidence_dir", str(escape_dir)],
            not ok_esc and len(errs_esc) >= 4,
            f"evidence checker blocked external/escaping artifact paths ({len(errs_esc)} errors)" if not ok_esc else "evidence checker allowed path escape",
            "\n".join(errs_esc) + "\n",
        )
    )

    # 7. Stripping one drop call from emitted C must FAIL the behavioral drop oracle (R1-3)
    sabotage_dir = scratch_dir / "drop_sabotage"
    sabotage_dir.mkdir(parents=True, exist_ok=True)
    sab_c = sabotage_dir / "sabotaged.c"
    emit_res = run_subprocess([str(loomc), "emit-c", str(FIXTURES_DIR / "m0_ok_drop_order_and_reinit.lm"), "-o", str(sab_c)])
    sab_caught = False
    sab_detail = "failed to run drop sabotage probe"
    sab_stdout = ""
    if emit_res["exit_code"] == 0 and sab_c.is_file():
        c_src = sab_c.read_text(encoding="utf-8")
        needle_match = re.search(r"loom_box_int_drop\(&loom_v_c(?:_\d+)?\);", c_src)
        needle = needle_match.group(0) if needle_match else "loom_box_int_drop(&loom_v_c);"
        if needle_match:
            sab_c.write_text(
                c_src[: needle_match.start()] + "/* sabotaged missing drop */" + c_src[needle_match.end() :],
                encoding="utf-8",
            )
            sab_bin = sabotage_dir / f"sabotaged{exe_suffix()}"
            if compile_raw_c_for_self_check(doctor_data, sab_c, sab_bin, sabotage_dir):
                run_res = run_subprocess([str(sab_bin)], cwd=sabotage_dir, extra_env={"LOOM_TRACE_DROPS": "1"})
                drop_ok, drop_msg = verify_drop_trace(run_res["stderr"], 6, [2, 1, 5, 6, 3, 4])
                sab_caught = (run_res["exit_code"] == 0) and (not drop_ok)
                sab_detail = f"drop oracle caught sabotaged missing drop ({drop_msg})" if sab_caught else f"drop oracle missed missing drop: {drop_msg}"
                sab_stdout = f"stdout:\n{run_res['stdout']}\nstderr:\n{run_res['stderr']}\noracle: {drop_msg}\n"
            else:
                sab_detail = "failed to compile sabotaged C file"
        else:
            sab_detail = f"expected needle {needle!r} not found in emitted C"
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-missing-drop-sabotage",
            "self-check-negative (R1-3 drop oracle sensitivity)",
            ["sabotage-emitted-c", str(sab_c)],
            sab_caught,
            sab_detail,
            sab_stdout,
        )
    )

    # 8. Newer-mtime binary with mismatched source_fingerprint must FAIL doctor (R1-4)
    stale_shim = make_stale_fingerprint_shim(scratch_dir, doctor_data)
    stale_doc = run_doctor_probe(str(stale_shim))
    caught_stale = (not stale_doc["ok"]) and (not stale_doc["fingerprint_match"]) and stale_doc["stale_binary"] and (not stale_doc["mtime_stale"])
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-stale-fingerprint-newer-mtime",
            "self-check-negative (R1-4 content-based freshness)",
            ["run_doctor_probe", str(stale_shim)],
            caught_stale,
            "doctor rejected newer-mtime binary with mismatched source_fingerprint"
            if caught_stale
            else f"doctor failed to reject mismatched fingerprint: ok={stale_doc['ok']} mtime_stale={stale_doc['mtime_stale']} fp_match={stale_doc['fingerprint_match']}",
            json.dumps(stale_doc, indent=2),
        )
    )

    # Helper to construct a baseline valid PASS bundle in scratch for R2-1/R2-2/R2-3 tamper probes.
    def write_valid_pass_bundle(target_dir: Path, case_exit: int = 102, expected_exit: int = 102, doc_payload: dict[str, Any] | None = None, milestone_val: Any = "m0") -> None:
        cdir = target_dir / "cases" / "trap-case"
        cdir.mkdir(parents=True, exist_ok=True)
        (target_dir / "doctor.json").write_text(json.dumps(doc_payload if doc_payload is not None else doctor_data, indent=2) + "\n", encoding="utf-8")
        (cdir / "cmd.txt").write_text("loomc run trap.lm\n", encoding="utf-8")
        (cdir / "stdout.txt").write_text("\n", encoding="utf-8")
        (cdir / "stderr.txt").write_text("loom: integer overflow\n", encoding="utf-8")
        (cdir / "exit_code.txt").write_text(f"{case_exit}\n", encoding="utf-8")
        (target_dir / "manifest.json").write_text(
            json.dumps(
                {
                    "schema_version": "verify-loom/v1",
                    "run_id": target_dir.name,
                    "timestamp_utc": utc_now(),
                    "git_commit": doctor_data["git"]["commit"],
                    "loomc_version": doctor_data["loomc_version"] or "1.0.0-m4",
                    "milestone": milestone_val,
                    "status": "PASS",
                    "doctor_artifact": "doctor.json",
                    "summary": {"passed": 1, "failed": 0, "skipped_env": 0, "unmet_precondition": 0},
                    "cases": [
                        {
                            "id": "trap-case",
                            "feature": "c11-sanitizers-and-ub",
                            "entry_point": "loomc run (overflow trap)",
                            "milestone": "m0",
                            "status": "PASS",
                            "command": ["loomc", "run", "trap.lm"],
                            "exit_code": case_exit,
                            "expected_exit_code": expected_exit,
                            "expected_error_code": None,
                            "observed_error_codes": [],
                            "reason": "tampered control",
                            "evidence_dir": "cases/trap-case",
                            "artifacts": {
                                "cmd.txt": "cases/trap-case/cmd.txt",
                                "stdout.txt": "cases/trap-case/stdout.txt",
                                "stderr.txt": "cases/trap-case/stderr.txt",
                                "exit_code.txt": "cases/trap-case/exit_code.txt",
                            },
                        }
                    ],
                },
                indent=2,
            ),
            encoding="utf-8",
        )

    # Verify unmodified control bundle passes before applying R2-1/R2-2/R2-3 mutations.
    ctrl_dir = scratch_dir / "r2_valid_control"
    write_valid_pass_bundle(ctrl_dir)
    ctrl_ok, ctrl_errs = validate_evidence_dir(ctrl_dir)

    # 9. PASS case contradicting expected_exit_code (both manifest and exit_code.txt set to 0 vs expected 102) must FAIL (R2-1)
    contra_dir = scratch_dir / "r2_pass_exit_contradiction"
    write_valid_pass_bundle(contra_dir, case_exit=0, expected_exit=102)
    ok_contra, errs_contra = validate_evidence_dir(contra_dir)
    caught_contra = ctrl_ok and (not ok_contra) and any("contradicts expected_exit_code" in e for e in errs_contra)
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-pass-exit-contradiction",
            "self-check-negative (R2-1 PASS oracle contradiction)",
            ["validate_evidence_dir", str(contra_dir)],
            caught_contra,
            f"evidence checker rejected PASS case with exit_code=0 vs expected_exit_code=102 ({errs_contra[0]})"
            if caught_contra
            else f"failed R2-1 control: ctrl_ok={ctrl_ok} ctrl_errs={ctrl_errs} ok_contra={ok_contra} errs={errs_contra}",
            "\n".join(errs_contra) + "\n",
        )
    )

    # 10. Failed/stale doctor report inside a PASS bundle must FAIL (R2-2)
    bad_doc_dir = scratch_dir / "r2_failed_doctor_pass_bundle"
    write_valid_pass_bundle(bad_doc_dir, doc_payload=stale_doc)
    ok_bdoc, errs_bdoc = validate_evidence_dir(bad_doc_dir)
    caught_bdoc = ctrl_ok and (not ok_bdoc) and len(errs_bdoc) >= 3
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-failed-doctor-in-pass-bundle",
            "self-check-negative (R2-2 doctor prerequisite enforcement)",
            ["validate_evidence_dir", str(bad_doc_dir)],
            caught_bdoc,
            f"evidence checker rejected PASS bundle carrying failed/stale doctor.json ({len(errs_bdoc)} errors)"
            if caught_bdoc
            else f"failed R2-2 control: ctrl_ok={ctrl_ok} ok_bdoc={ok_bdoc} errs={errs_bdoc}",
            "\n".join(errs_bdoc) + "\n",
        )
    )

    # 11. Unhashable enum value (list/dict milestone) must return structured error without TypeError traceback (R2-3)
    unhash_dir = scratch_dir / "r2_unhashable_enum"
    write_valid_pass_bundle(unhash_dir, milestone_val=["m0"])
    try:
        ok_unh, errs_unh = validate_evidence_dir(unhash_dir)
        caught_unh = ctrl_ok and (not ok_unh) and any("manifest.milestone" in e for e in errs_unh)
        unh_out = "\n".join(errs_unh) + "\n"
    except Exception as exc:
        caught_unh = False
        unh_out = f"unhandled exception: {type(exc).__name__}: {exc}\n"
    meta_cases.append(
        record_meta_case(
            run_dir,
            "meta-catch-unhashable-enum-no-traceback",
            "self-check-negative (R2-3 unhashable enum safety)",
            ["validate_evidence_dir", str(unhash_dir)],
            caught_unh,
            "evidence checker rejected list-valued milestone cleanly without traceback"
            if caught_unh
            else f"failed R2-3 control: {unh_out.strip()}",
            unh_out,
        )
    )

    manifest = build_manifest(run_id, doctor_data, "m0", meta_cases)
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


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
    run_id = validate_run_id(args.run_id)
    sdir = scratch_dir_for(run_id)
    if sdir.exists():
        shutil.rmtree(sdir)
        print(f"cleanup: removed scratch dir {sdir}")
    else:
        print(f"cleanup: scratch dir already absent ({sdir})")

    ev_manifest = ARTIFACTS_ROOT / run_id / "manifest.json"
    if not ev_manifest.is_file():
        print(f"cleanup [FAIL]: evidence manifest missing at {ev_manifest}", file=sys.stderr)
        return 1
    print(f"cleanup [OK]: evidence preserved at {ev_manifest}")
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="loom_verify.py", description="Loom end-to-end verification runner")
    sub = p.add_subparsers(dest="command", required=True)

    p_doc = sub.add_parser("doctor", help="Read-only check of toolchain, source-fingerprint freshness, and skill integrity")
    p_doc.add_argument("--json", action="store_true", help="Emit JSON output")
    p_doc.add_argument("--loomc", default=None, help="Explicit path to loomc binary")
    p_doc.set_defaults(func=cmd_doctor)

    p_feat = sub.add_parser("run-feature", help="Run one mapped feature and record evidence")
    p_feat.add_argument("feature", choices=[
        "cli-and-doctor",
        "compile-and-run",
        "memory-safety-mvs",
        "types-and-errors",
        "concurrency-and-races",
        "c11-sanitizers-and-ub",
        "tooling-and-stdlib",
    ])
    p_feat.add_argument("--milestone", choices=["m0", "m1", "m2", "m3", "m4", "m5", "all"], default=None)
    p_feat.add_argument("--run-id", default=None)
    p_feat.add_argument("--loomc", default=None)
    p_feat.set_defaults(func=cmd_run_feature)

    p_suite = sub.add_parser("run-suite", help="Run all mapped features for a milestone")
    p_suite.add_argument("--milestone", choices=["m0", "m1", "m2", "m3", "m4", "m5", "all"], default=None)
    p_suite.add_argument("--run-id", default=None)
    p_suite.add_argument("--loomc", default=None)
    p_suite.set_defaults(func=cmd_run_suite)

    p_neg = sub.add_parser("self-check-negative", help="Prove the verifier catches 11 injected failures")
    p_neg.add_argument("--run-id", default=None)
    p_neg.add_argument("--loomc", default=None)
    p_neg.set_defaults(func=cmd_self_check_negative)

    p_chk = sub.add_parser("check-evidence", help="Validate an evidence directory against schema, confinement, and files")
    p_chk.add_argument("run_dir", help="Path to artifacts/verify-loom/<run-id>")
    p_chk.set_defaults(func=cmd_check_evidence)

    p_cln = sub.add_parser("cleanup", help="Remove disposable scratch files while preserving evidence")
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
