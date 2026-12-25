#!/usr/bin/env python3
"""Executable verification harness for the Loom compiler (loomc).

Uses Python 3 standard library only. Drives the compiled loomc binary as an
external process, captures verifiable transcripts and emitted C11 artifacts,
validates evidence integrity, and preserves proof bundles across cleanup.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import shutil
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

MILESTONE_ORDER = {"m0": 0, "m1": 1, "m2": 2, "m3": 3, "m4": 4}
VALID_STATUSES = {"PASS", "FAIL", "SKIPPED_ENV", "UNMET_PRECONDITION"}
DEFAULT_TIMEOUT_SEC = 30
REQUIRED_FEATURE_H2 = [
    "Sub-features",
    "How to get to it (user POV)",
    "Driving it with loom_verify",
    "Gotchas",
]
SAFE_RUN_ID_RE = re.compile(r"^[A-Za-z0-9._-]+$")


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


def check_stale_binary(loomc_path: Path) -> bool:
    if not loomc_path.is_file():
        return True
    bin_mtime = loomc_path.stat().st_mtime
    watch_paths = list((REPO_ROOT / "crates" / "loomc" / "src").glob("*.rs"))
    cargo_toml = REPO_ROOT / "crates" / "loomc" / "Cargo.toml"
    if cargo_toml.is_file():
        watch_paths.append(cargo_toml)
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
        "m0_ok_nonzero_exit.lm",
        "m0_fail_use_after_move.lm",
        "m0_fail_loop_move.lm",
        "m0_fail_exclusivity_inout_inout.lm",
        "m0_fail_exclusivity_in_inout.lm",
        "m0_fail_borrow_escape_move.lm",
        "m0_fail_immutable_inout.lm",
        "m0_fail_missing_call_marker.lm",
        "m0_fail_type_mismatch.lm",
        "m0_fail_future_milestone_struct.lm",
        "m0_fuzz_deep_nesting.lm",
    ]
    for fx in required_fixtures:
        if not (FIXTURES_DIR / fx).is_file():
            errors.append(f"missing fixture: fixtures/{fx}")

    return {"ok": len(errors) == 0, "errors": errors}


def run_subprocess(
    cmd: list[str],
    cwd: Path | None = None,
    timeout: int = DEFAULT_TIMEOUT_SEC,
) -> dict[str, Any]:
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd or REPO_ROOT,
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

    loomc_exists = loomc_path.is_file()
    stale = check_stale_binary(loomc_path) if loomc_exists else True
    version_str = ""
    loomc_doc: dict[str, Any] = {
        "ok": False,
        "milestone": "m0",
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

    ok = (
        loomc_exists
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
    if not isinstance(code, int):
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
) -> dict[str, Any]:
    cmd = [str(loomc), "run"] + (extra_args or []) + [str(fixture)]
    res = run_subprocess(cmd)
    ev_dir, artifacts = write_case_evidence(run_dir, case_id, cmd, res)

    if has_compiler_panic(res):
        status, reason = "FAIL", "compiler panicked during run"
    elif res["timed_out"]:
        status, reason = "FAIL", "process timed out"
    elif res["exit_code"] != expected_exit:
        status, reason = "FAIL", f"expected exit code {expected_exit}, got {res['exit_code']}"
    elif res["stdout"].strip() != expected_stdout.strip():
        status, reason = "FAIL", f"expected stdout {expected_stdout!r}, got {res['stdout'].strip()!r}"
    else:
        status, reason = "PASS", "compiled and executed with matching stdout and exit code"

    return {
        "id": case_id,
        "feature": feature,
        "entry_point": entry_point,
        "milestone": "m0",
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
) -> dict[str, Any]:
    cmd = [str(loomc), "check", "--format", "json", str(fixture)]
    res = run_subprocess(cmd)
    ev_dir, artifacts = write_case_evidence(run_dir, case_id, cmd, res)
    codes, diags, parse_err = parse_diag_codes(res["stdout"])

    if has_compiler_panic(res):
        status, reason = "FAIL", "compiler panicked on negative input"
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
        "milestone": "m0",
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
            ok = res["exit_code"] == 0 and res["stdout"].strip().startswith("loomc 0.1.0-m0")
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
                "reason": "printed version" if ok else f"unexpected version output: {res['stdout']!r}",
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
                    ok = bool(d.get("ok")) and bool(d.get("c_compiler", {}).get("c11_strict")) and has_keys
                    reason = "doctor JSON healthy with C11 strict probe" if ok else f"doctor fields unhealthy: {d}"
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
            ok = res["exit_code"] == 0 and all(w in usage for w in ("doctor", "check", "emit-c", "build", "run"))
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
            # compile-check-valid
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

            # compile-emit-c-deterministic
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

            # compile-build-and-exec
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

            # compile-run-direct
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

            # compile-run-exit-code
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
                    "loomc run (MVS borrow/inout/move/reinit)",
                    FIXTURES_DIR / "m0_ok_borrow_and_move.lm",
                    expected_stdout="42",
                    expected_exit=0,
                )
            )
            neg_matrix = [
                ("mvs-reject-use-after-move", "m0_fail_use_after_move.lm", "E0201"),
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

            # mvs-no-binary-on-reject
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
            cases.append(
                make_gated_case(
                    run_dir,
                    "mvs-m1-struct-disjoint-and-escape",
                    feature,
                    "loomc check/run (M1 struct & defer)",
                    "m1",
                    f"active compiler milestone is {active_m}; M1 struct/defer not yet implemented",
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
                    FIXTURES_DIR / "m0_fail_future_milestone_struct.lm",
                    "E0501",
                )
            )
        if include("m2"):
            for cid in ("types-m2-adt-and-match", "types-m2-result-and-try", "types-m2-generics"):
                cases.append(
                    make_gated_case(
                        run_dir,
                        cid,
                        feature,
                        f"loomc check/run ({cid})",
                        "m2",
                        f"active compiler milestone is {active_m}; M2 ADTs/Result/generics not yet implemented",
                    )
                )

    elif feature == "concurrency-and-races":
        for cid in (
            "conc-m3-chan-ownership",
            "conc-m3-scope-read-borrow",
            "conc-m3-reject-race-capture",
            "conc-m3-select-and-close",
            "conc-m3-tsan-stress",
        ):
            cases.append(
                make_gated_case(
                    run_dir,
                    cid,
                    feature,
                    f"loomc check/run ({cid})",
                    "m3",
                    f"active compiler milestone is {active_m}; M3 scope/spawn/chan/select not yet implemented",
                )
            )

    elif feature == "c11-sanitizers-and-ub":
        if include("m0"):
            fx_box = FIXTURES_DIR / "m0_ok_borrow_and_move.lm"
            # Strict C11 build
            strict_bin = scratch_dir / f"strict_box{exe_suffix()}"
            bcmd = [str(loomc), "build", str(fx_box), "-o", str(strict_bin)]
            bres = run_subprocess(bcmd)
            if bres["exit_code"] == 0 and strict_bin.is_file():
                eres = run_subprocess([str(strict_bin)], cwd=scratch_dir)
                combined = {
                    "exit_code": eres["exit_code"],
                    "stdout": eres["stdout"],
                    "stderr": bres["stderr"] + eres["stderr"],
                    "timed_out": eres["timed_out"],
                }
                ok = eres["exit_code"] == 0 and eres["stdout"].strip() == "42"
                reason = "strict C11 build passed with zero warnings and output 42" if ok else "strict binary mismatch"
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

            # Capability-aware sanitizer checks: address, undefined, rtc
            for san_mode in ("address", "undefined", "rtc"):
                cid = f"c11-sanitize-{san_mode}"
                if sanitizers.get(san_mode):
                    cases.append(
                        eval_positive_run(
                            loomc,
                            run_dir,
                            cid,
                            feature,
                            f"loomc run --sanitize {san_mode}",
                            fx_box,
                            expected_stdout="42",
                            expected_exit=0,
                            extra_args=["--sanitize", san_mode],
                        )
                    )
                else:
                    cmd = [str(loomc), "run", "--sanitize", san_mode, str(fx_box)]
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

            # Crash-freedom: deep nesting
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

            # Crash-freedom: invalid UTF-8 bytes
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


def validate_evidence_dir(run_dir: Path) -> tuple[bool, list[str]]:
    errors: list[str] = []
    manifest_path = run_dir / "manifest.json"
    if not manifest_path.is_file():
        return False, [f"missing manifest.json in {run_dir}"]

    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        return False, [f"corrupt manifest.json: {exc}"]

    required_top = [
        "schema_version",
        "run_id",
        "timestamp_utc",
        "git_commit",
        "loomc_version",
        "milestone",
        "status",
        "summary",
        "cases",
    ]
    for k in required_top:
        if k not in manifest:
            errors.append(f"manifest missing required key '{k}'")

    if manifest.get("schema_version") != "verify-loom/v1":
        errors.append(f"unexpected schema_version: {manifest.get('schema_version')!r}")

    doc_rel = manifest.get("doctor_artifact", "doctor.json")
    doc_path = run_dir / doc_rel
    if not doc_path.is_file():
        errors.append(f"missing doctor artifact: {doc_rel}")
    else:
        try:
            json.loads(doc_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            errors.append(f"corrupt doctor artifact: {exc}")

    cases = manifest.get("cases", [])
    if not isinstance(cases, list) or not cases:
        errors.append("manifest cases must be a non-empty list")
        cases = []

    counted = {"passed": 0, "failed": 0, "skipped_env": 0, "unmet_precondition": 0}
    for c in cases:
        cid = c.get("id", "<unknown>")
        st = c.get("status")
        if st not in VALID_STATUSES:
            errors.append(f"case {cid} has invalid status {st!r}")
        else:
            key = {
                "PASS": "passed",
                "FAIL": "failed",
                "SKIPPED_ENV": "skipped_env",
                "UNMET_PRECONDITION": "unmet_precondition",
            }[st]
            counted[key] += 1

        if is_crash_exit_code(c.get("exit_code")):
            errors.append(f"case {cid} recorded compiler crash/panic exit code {c.get('exit_code')}")

        artifacts = c.get("artifacts", {})
        for req_f in ("cmd.txt", "stdout.txt", "stderr.txt", "exit_code.txt"):
            if req_f not in artifacts:
                errors.append(f"case {cid} missing artifact key {req_f}")
        for aname, rel in artifacts.items():
            ap = run_dir / rel
            if not ap.is_file():
                errors.append(f"case {cid} missing artifact file {rel}")
            elif aname == "stderr.txt":
                err_text = ap.read_text(encoding="utf-8", errors="replace").lower()
                if "panicked at" in err_text:
                    errors.append(f"case {cid} stderr contains Rust panic output")
            elif aname == "exit_code.txt":
                raw_ec = ap.read_text(encoding="utf-8").strip()
                expected_str = str(c.get("exit_code"))
                if raw_ec != expected_str:
                    errors.append(f"case {cid} exit_code.txt ({raw_ec}) != manifest exit_code ({expected_str})")

    summary = manifest.get("summary", {})
    for k, v in counted.items():
        if summary.get(k) != v:
            errors.append(f"summary.{k} ({summary.get(k)}) != counted cases ({v})")

    return len(errors) == 0, errors


def cmd_doctor(args: argparse.Namespace) -> int:
    data = run_doctor_probe(args.loomc)
    if args.json:
        print(json.dumps(data, indent=2))
    else:
        print(f"verify-loom doctor: {'OK' if data['ok'] else 'FAILED'}")
        print(f"  git: {data['git']['commit']} (dirty={data['git']['dirty']})")
        print(f"  loomc: {data['loomc_path']} (exists={data['loomc_exists']}, stale={data['stale_binary']})")
        print(f"  version: {data['loomc_version'] or 'n/a'} (milestone={data['active_milestone']})")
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
        ]

    all_cases: list[dict[str, Any]] = []
    for feat in features:
        all_cases.extend(run_feature_cases(feat, milestone, loomc, doctor_data, run_dir, scratch_dir))

    manifest = build_manifest(run_id, doctor_data, milestone, all_cases)
    (run_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print_summary(manifest, run_dir)
    return 0 if manifest["status"] == "PASS" else 1


def cmd_self_check_negative(args: argparse.Namespace) -> int:
    run_id, run_dir, scratch_dir, loomc, doctor_data = prepare_run(args.run_id, args.loomc)
    if not doctor_data["ok"]:
        print("verify-loom: doctor check failed; cannot run negative-control self-check.", file=sys.stderr)
        return 1

    probe_dir = scratch_dir / "neg_probes"
    probe_dir.mkdir(parents=True, exist_ok=True)
    meta_cases: list[dict[str, Any]] = []

    # Probe 1: wrong stdout oracle must FAIL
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
    caught1 = p1["status"] == "FAIL"
    ev1, art1 = write_case_evidence(
        run_dir,
        "meta-catch-wrong-stdout",
        p1["command"],
        {"exit_code": 0 if caught1 else 1, "stdout": json.dumps(p1, indent=2), "stderr": ""},
    )
    meta_cases.append({
        "id": "meta-catch-wrong-stdout",
        "feature": "c11-sanitizers-and-ub",
        "entry_point": "self-check-negative (stdout oracle)",
        "milestone": "m0",
        "status": "PASS" if caught1 else "FAIL",
        "command": p1["command"],
        "exit_code": 0 if caught1 else 1,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": f"verifier caught injected stdout mismatch ({p1['reason']})" if caught1 else "verifier missed stdout mismatch",
        "evidence_dir": ev1,
        "artifacts": art1,
    })

    # Probe 2: expecting E0201 on a valid file must FAIL
    p2 = eval_negative_check(
        loomc,
        probe_dir,
        "probe-missing-error",
        "c11-sanitizers-and-ub",
        "self-check missing error",
        FIXTURES_DIR / "m0_ok_basic.lm",
        "E0201",
    )
    caught2 = p2["status"] == "FAIL"
    ev2, art2 = write_case_evidence(
        run_dir,
        "meta-catch-missing-diagnostic",
        p2["command"],
        {"exit_code": 0 if caught2 else 1, "stdout": json.dumps(p2, indent=2), "stderr": ""},
    )
    meta_cases.append({
        "id": "meta-catch-missing-diagnostic",
        "feature": "c11-sanitizers-and-ub",
        "entry_point": "self-check-negative (missing error)",
        "milestone": "m0",
        "status": "PASS" if caught2 else "FAIL",
        "command": p2["command"],
        "exit_code": 0 if caught2 else 1,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": f"verifier caught valid file passing where E0201 expected ({p2['reason']})" if caught2 else "verifier missed missing error",
        "evidence_dir": ev2,
        "artifacts": art2,
    })

    # Probe 3: expecting E0201 on an E0101 file must FAIL (cannot pass on wrong error code)
    p3 = eval_negative_check(
        loomc,
        probe_dir,
        "probe-wrong-error-code",
        "c11-sanitizers-and-ub",
        "self-check wrong error code",
        FIXTURES_DIR / "m0_fail_type_mismatch.lm",
        "E0201",
    )
    caught3 = p3["status"] == "FAIL"
    ev3, art3 = write_case_evidence(
        run_dir,
        "meta-catch-wrong-error-code",
        p3["command"],
        {"exit_code": 0 if caught3 else 1, "stdout": json.dumps(p3, indent=2), "stderr": ""},
    )
    meta_cases.append({
        "id": "meta-catch-wrong-error-code",
        "feature": "c11-sanitizers-and-ub",
        "entry_point": "self-check-negative (error code mismatch)",
        "milestone": "m0",
        "status": "PASS" if caught3 else "FAIL",
        "command": p3["command"],
        "exit_code": 0 if caught3 else 1,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": p3["observed_error_codes"],
        "reason": f"verifier rejected E0101 when E0201 expected ({p3['reason']})" if caught3 else "verifier accepted wrong error code",
        "evidence_dir": ev3,
        "artifacts": art3,
    })

    # Probe 4: corrupt evidence bundle missing stdout.txt must be caught by check-evidence
    corrupt_dir = scratch_dir / "corrupt_bundle"
    corrupt_dir.mkdir(parents=True, exist_ok=True)
    (corrupt_dir / "doctor.json").write_text("{}\n", encoding="utf-8")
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
    ok_corrupt, corrupt_errs = validate_evidence_dir(corrupt_dir)
    caught4 = not ok_corrupt and len(corrupt_errs) > 0
    ev4, art4 = write_case_evidence(
        run_dir,
        "meta-catch-corrupt-evidence",
        ["validate_evidence_dir", str(corrupt_dir)],
        {"exit_code": 0 if caught4 else 1, "stdout": "\n".join(corrupt_errs) + "\n", "stderr": ""},
    )
    meta_cases.append({
        "id": "meta-catch-corrupt-evidence",
        "feature": "c11-sanitizers-and-ub",
        "entry_point": "self-check-negative (evidence integrity)",
        "milestone": "m0",
        "status": "PASS" if caught4 else "FAIL",
        "command": ["validate_evidence_dir", str(corrupt_dir)],
        "exit_code": 0 if caught4 else 1,
        "expected_exit_code": 0,
        "expected_error_code": None,
        "observed_error_codes": [],
        "reason": f"evidence checker caught {len(corrupt_errs)} missing files" if caught4 else "evidence checker missed corrupt bundle",
        "evidence_dir": ev4,
        "artifacts": art4,
    })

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

    p_doc = sub.add_parser("doctor", help="Read-only check of toolchain, loomc freshness, and skill integrity")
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
    ])
    p_feat.add_argument("--milestone", choices=["m0", "m1", "m2", "m3", "m4", "all"], default=None)
    p_feat.add_argument("--run-id", default=None)
    p_feat.add_argument("--loomc", default=None)
    p_feat.set_defaults(func=cmd_run_feature)

    p_suite = sub.add_parser("run-suite", help="Run all mapped features for a milestone")
    p_suite.add_argument("--milestone", choices=["m0", "m1", "m2", "m3", "m4", "all"], default="m0")
    p_suite.add_argument("--run-id", default=None)
    p_suite.add_argument("--loomc", default=None)
    p_suite.set_defaults(func=cmd_run_suite)

    p_neg = sub.add_parser("self-check-negative", help="Prove the verifier catches injected failures")
    p_neg.add_argument("--run-id", default=None)
    p_neg.add_argument("--loomc", default=None)
    p_neg.set_defaults(func=cmd_self_check_negative)

    p_chk = sub.add_parser("check-evidence", help="Validate an evidence directory against schema and files")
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
