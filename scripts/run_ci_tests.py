#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Unified local & CI regression test runner for QuteBee-Debug (Rust + cbindgen + Python).

Runs:
  1. Build `qutebee-ffi` (and `qutebee-gui` unless `--skip-gui` / `--no-build`)
  2. `cargo test --workspace`
  3. `cbindgen` header freshness check (`src-ffi/include/qutebee_ffi.h`)
  4. Python regression suite (`unittest discover` or `--pytest`)

Usage:
    python3 scripts/run_ci_tests.py
    python3 scripts/run_ci_tests.py --release --skip-gui
    python3 scripts/run_ci_tests.py --update-header
"""
from __future__ import annotations

import argparse
import difflib
import os
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
FFI_DIR = REPO_ROOT / "src-ffi"
FFI_HEADER = FFI_DIR / "include" / "qutebee_ffi.h"
CBINDGEN_TOML = FFI_DIR / "cbindgen.toml"
PYTHON_DIR = REPO_ROOT / "python"
PYTHON_TESTS_DIR = PYTHON_DIR / "tests"


@dataclass
class StepResult:
    name: str
    status: str  # "PASS", "FAIL", "SKIP"
    elapsed_sec: float
    detail: str = ""


def _ffi_lib_filename() -> str:
    if sys.platform == "darwin":
        return "libqutebee_ffi.dylib"
    if sys.platform == "win32":
        return "qutebee_ffi.dll"
    return "libqutebee_ffi.so"


def _gui_exe_filename() -> str:
    return "qutebee-debug.exe" if sys.platform == "win32" else "qutebee-debug"


def _run_cmd(
    cmd: list[str],
    *,
    cwd: Path = REPO_ROOT,
    env: dict[str, str] | None = None,
) -> int:
    print(f"$ {' '.join(cmd)}", flush=True)
    proc = subprocess.run(cmd, cwd=str(cwd), env=env, check=False)
    return int(proc.returncode)


def _step_build_rust(*, release: bool, with_gui: bool) -> StepResult:
    t0 = time.perf_counter()
    cmd = ["cargo", "build", "-p", "qutebee-ffi"]
    if with_gui:
        cmd.extend(["-p", "qutebee-gui"])
    if release:
        cmd.append("--release")
    rc = _run_cmd(cmd)
    elapsed = time.perf_counter() - t0
    if rc != 0:
        return StepResult("Rust build", "FAIL", elapsed, f"exit code {rc}")
    return StepResult("Rust build", "PASS", elapsed, "release" if release else "debug")


def _step_cargo_test(*, release: bool) -> StepResult:
    t0 = time.perf_counter()
    cmd = ["cargo", "test", "--workspace"]
    if release:
        cmd.append("--release")
    rc = _run_cmd(cmd)
    elapsed = time.perf_counter() - t0
    if rc != 0:
        return StepResult("Rust tests", "FAIL", elapsed, f"exit code {rc}")
    return StepResult("Rust tests", "PASS", elapsed)


def _normalize_newlines(text: str) -> str:
    return text.replace("\r\n", "\n").replace("\r", "\n")


def _step_cbindgen_check(*, update_header: bool, allow_missing: bool) -> StepResult:
    t0 = time.perf_counter()
    cbindgen_bin = shutil.which("cbindgen")
    if cbindgen_bin is None:
        msg = "cbindgen not found in PATH (install with `cargo install --locked cbindgen`)"
        if allow_missing:
            print(f"[SKIP] {msg}", flush=True)
            return StepResult("cbindgen check", "SKIP", time.perf_counter() - t0, msg)
        print(f"[FAIL] {msg}", file=sys.stderr, flush=True)
        return StepResult("cbindgen check", "FAIL", time.perf_counter() - t0, msg)

    with tempfile.TemporaryDirectory(prefix="qb_cbindgen_") as tmp:
        generated_path = Path(tmp) / "qutebee_ffi.h"
        cmd = [
            cbindgen_bin,
            "--config",
            str(CBINDGEN_TOML),
            "--crate",
            "qutebee-ffi",
            "--output",
            str(generated_path),
            str(FFI_DIR),
        ]
        print(f"$ {' '.join(cmd)}", flush=True)
        proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            if proc.stderr:
                print(proc.stderr, file=sys.stderr, flush=True)
            return StepResult(
                "cbindgen check",
                "FAIL",
                time.perf_counter() - t0,
                f"cbindgen failed (exit code {proc.returncode})",
            )

        gen_text = _normalize_newlines(generated_path.read_text(encoding="utf-8"))
        if update_header:
            FFI_HEADER.parent.mkdir(parents=True, exist_ok=True)
            FFI_HEADER.write_text(gen_text, encoding="utf-8", newline="\n")
            return StepResult(
                "cbindgen check",
                "PASS",
                time.perf_counter() - t0,
                f"updated {FFI_HEADER.relative_to(REPO_ROOT)}",
            )

        if not FFI_HEADER.exists():
            return StepResult(
                "cbindgen check",
                "FAIL",
                time.perf_counter() - t0,
                f"missing {FFI_HEADER.relative_to(REPO_ROOT)}",
            )

        cur_text = _normalize_newlines(FFI_HEADER.read_text(encoding="utf-8"))
        if cur_text != gen_text:
            diff = list(
                difflib.unified_diff(
                    cur_text.splitlines(),
                    gen_text.splitlines(),
                    fromfile=str(FFI_HEADER.relative_to(REPO_ROOT)),
                    tofile="generated (cbindgen)",
                    lineterm="",
                )
            )
            print("ERROR: src-ffi/include/qutebee_ffi.h is out of date!", file=sys.stderr)
            for line in diff[:80]:
                print(line, file=sys.stderr)
            if len(diff) > 80:
                print(f"... ({len(diff) - 80} more diff lines)", file=sys.stderr)
            print(
                "Hint: run `python3 scripts/run_ci_tests.py --update-header` to regenerate.",
                file=sys.stderr,
            )
            return StepResult(
                "cbindgen check",
                "FAIL",
                time.perf_counter() - t0,
                "header drift detected",
            )

    return StepResult("cbindgen check", "PASS", time.perf_counter() - t0, "up to date")


def _step_python_tests(
    *,
    release: bool,
    skip_gui: bool,
    use_pytest: bool,
    pattern: str,
) -> StepResult:
    t0 = time.perf_counter()
    profile_dir = REPO_ROOT / "target" / ("release" if release else "debug")
    ffi_lib = profile_dir / _ffi_lib_filename()
    gui_exe = profile_dir / _gui_exe_filename()

    env = dict(os.environ)
    existing_py = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = (
        f"{PYTHON_DIR}{os.pathsep}{existing_py}" if existing_py else str(PYTHON_DIR)
    )
    if ffi_lib.exists():
        env["QUTEBEE_FFI_LIB"] = str(ffi_lib)
    if gui_exe.exists():
        env["QUTEBEE_GUI_PATH"] = str(gui_exe)
    if skip_gui:
        env["QUTEBEE_SKIP_GUI_TESTS"] = "1"

    if use_pytest:
        cmd = [sys.executable, "-m", "pytest", "-v", str(PYTHON_TESTS_DIR)]
    else:
        cmd = [
            sys.executable,
            "-m",
            "unittest",
            "discover",
            "-s",
            str(PYTHON_TESTS_DIR),
            "-p",
            pattern,
            "-v",
        ]

    rc = _run_cmd(cmd, env=env)
    elapsed = time.perf_counter() - t0
    runner = "pytest" if use_pytest else "unittest"
    if rc != 0:
        return StepResult("Python tests", "FAIL", elapsed, f"{runner} exit code {rc}")
    return StepResult("Python tests", "PASS", elapsed, runner)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run QuteBee-Debug Rust + cbindgen + Python regression suite."
    )
    parser.add_argument(
        "--release",
        action="store_true",
        help="Build and test using Cargo release profile (default: debug)",
    )
    parser.add_argument(
        "--no-build",
        action="store_true",
        help="Skip initial `cargo build` step",
    )
    parser.add_argument(
        "--skip-rust",
        action="store_true",
        help="Skip `cargo test --workspace`",
    )
    parser.add_argument(
        "--skip-cbindgen",
        action="store_true",
        help="Skip `cbindgen` header freshness check",
    )
    parser.add_argument(
        "--allow-missing-cbindgen",
        action="store_true",
        help="Treat missing `cbindgen` binary as SKIP instead of FAIL",
    )
    parser.add_argument(
        "--update-header",
        action="store_true",
        help="Overwrite `src-ffi/include/qutebee_ffi.h` with fresh `cbindgen` output",
    )
    parser.add_argument(
        "--skip-python",
        action="store_true",
        help="Skip Python regression tests",
    )
    parser.add_argument(
        "--skip-gui",
        action="store_true",
        help="Set QUTEBEE_SKIP_GUI_TESTS=1 and skip building `qutebee-gui`",
    )
    parser.add_argument(
        "--pytest",
        action="store_true",
        help="Use `pytest` instead of stdlib `unittest discover`",
    )
    parser.add_argument(
        "--pattern",
        default="test_*.py",
        help="unittest discovery filename pattern (default: test_*.py)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    results: list[StepResult] = []
    t_total = time.perf_counter()

    def run_step(title: str, fn) -> bool:
        print(f"\n=== {title} ===", flush=True)
        res = fn()
        results.append(res)
        return res.status != "FAIL"

    ok = True
    if not args.no_build:
        ok = run_step(
            "Step 1/4: Build Rust FFI" + ("" if args.skip_gui else " & GUI"),
            lambda: _step_build_rust(release=args.release, with_gui=not args.skip_gui),
        )
    else:
        results.append(StepResult("Rust build", "SKIP", 0.0, "--no-build"))

    if ok and not args.skip_rust:
        ok = run_step(
            "Step 2/4: Rust workspace tests",
            lambda: _step_cargo_test(release=args.release),
        )
    elif args.skip_rust:
        results.append(StepResult("Rust tests", "SKIP", 0.0, "--skip-rust"))

    if ok and not args.skip_cbindgen:
        ok = run_step(
            "Step 3/4: cbindgen C header freshness check",
            lambda: _step_cbindgen_check(
                update_header=args.update_header,
                allow_missing=args.allow_missing_cbindgen,
            ),
        )
    elif args.skip_cbindgen:
        results.append(StepResult("cbindgen check", "SKIP", 0.0, "--skip-cbindgen"))

    if ok and not args.skip_python:
        ok = run_step(
            "Step 4/4: Python regression tests",
            lambda: _step_python_tests(
                release=args.release,
                skip_gui=args.skip_gui,
                use_pytest=args.pytest,
                pattern=args.pattern,
            ),
        )
    elif args.skip_python:
        results.append(StepResult("Python tests", "SKIP", 0.0, "--skip-python"))

    total_sec = time.perf_counter() - t_total
    print("\n================ CI REGRESSION SUMMARY ================", flush=True)
    for r in results:
        detail = f" ({r.detail})" if r.detail else ""
        print(f"  [{r.status:4s}] {r.name:<16s} {r.elapsed_sec:6.2f}s{detail}", flush=True)
    print(f"-------------------------------------------------------", flush=True)
    print(f"  Overall: {'PASS' if ok else 'FAIL'} (total {total_sec:.2f}s)", flush=True)
    print("=======================================================", flush=True)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())