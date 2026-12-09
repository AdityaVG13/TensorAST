#!/usr/bin/env python3
"""Fail-closed workspace test latency audit for TensorAST."""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from dataclasses import dataclass

RESULT_RE = re.compile(
    r"test result:\s+\S+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored"
)


@dataclass
class BinaryRecord:
    package: str
    target: str
    executable: str
    elapsed_ms: float
    passed: int
    failed: int
    ignored: int
    returncode: int


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Fail-closed workspace test latency audit")
    parser.add_argument("--profile", default="test-fast", help="Cargo profile name")
    parser.add_argument(
        "--max-workspace-ms",
        type=float,
        default=6500.0,
        help="Maximum total execution wall time across all test binaries (ms)",
    )
    parser.add_argument(
        "--max-engine-ms",
        type=float,
        default=1200.0,
        help="Maximum wall time for any test binary targeting engine (ms)",
    )
    parser.add_argument(
        "--max-roster-ms",
        type=float,
        default=4500.0,
        help="Maximum wall time for any test binary targeting roster (ms)",
    )
    parser.add_argument(
        "--sample-per-test",
        default="",
        help="Optional target name to benchmark individually with --exact --test-threads=1",
    )
    return parser.parse_args()


def discover_binaries(profile: str) -> list[tuple[str, str, str]]:
    cmd = [
        "cargo",
        "test",
        "--workspace",
        "--profile",
        profile,
        "--no-run",
        "--message-format=json",
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        sys.stderr.write(proc.stderr)
        raise SystemExit(proc.returncode)

    seen: set[str] = set()
    binaries: list[tuple[str, str, str]] = []
    for line in proc.stdout.splitlines():
        if not line.startswith("{"):
            continue
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        if not msg.get("profile", {}).get("test", False):
            continue
        exe = msg.get("executable")
        if not exe or exe in seen:
            continue
        seen.add(exe)
        pkg_id = msg.get("package_id", "")
        pkg_name = pkg_id.split("/")[-1].split("#")[0].split("@")[0] or pkg_id
        target = msg.get("target", {}).get("name", os.path.basename(exe))
        binaries.append((pkg_name, target, exe))
    binaries.sort(key=lambda item: (item[0], item[1], item[2]))
    return binaries


def parse_counts(output: str) -> tuple[int, int, int]:
    passed = 0
    failed = 0
    ignored = 0
    for match in RESULT_RE.finditer(output):
        passed += int(match.group(1))
        failed += int(match.group(2))
        ignored += int(match.group(3))
    return passed, failed, ignored


def run_binary(package: str, target: str, exe: str) -> BinaryRecord:
    t0 = time.perf_counter_ns()
    proc = subprocess.run([exe], capture_output=True, text=True, check=False)
    t1 = time.perf_counter_ns()
    output = f"{proc.stdout}\n{proc.stderr}"
    passed, failed, ignored = parse_counts(output)
    if proc.returncode != 0:
        sys.stderr.write(f"FAIL {package}::{target} (rc={proc.returncode}):\n{output}\n")
    return BinaryRecord(
        package=package,
        target=target,
        executable=exe,
        elapsed_ms=(t1 - t0) / 1e6,
        passed=passed,
        failed=failed,
        ignored=ignored,
        returncode=proc.returncode,
    )


def measure_spawn_us(exe: str) -> tuple[int, float]:
    samples: list[float] = []
    for _ in range(3):
        t0 = time.perf_counter_ns()
        probe = subprocess.run(
            [exe, "--exact", "__latency_probe_none__", "--test-threads=1"],
            capture_output=True,
            text=True,
            check=False,
        )
        t1 = time.perf_counter_ns()
        if probe.returncode != 0:
            sys.stderr.write(probe.stderr)
            return probe.returncode, 0.0
        samples.append((t1 - t0) / 1e3)
    samples.sort()
    return 0, samples[len(samples) // 2]


def sample_per_test(exe: str, elapsed_ms: float) -> int:
    listed = subprocess.run(
        [exe, "--list", "--format=terse"], capture_output=True, text=True, check=False
    )
    if listed.returncode != 0:
        sys.stderr.write(listed.stderr)
        return listed.returncode
    names = [
        line[:-len(": test")].strip()
        for line in listed.stdout.splitlines()
        if line.endswith(": test")
    ]
    spawn_rc, spawn_us = measure_spawn_us(exe)
    if spawn_rc != 0:
        return spawn_rc
    timings_us: list[tuple[float, str]] = []
    for name in names:
        t0 = time.perf_counter_ns()
        res = subprocess.run(
            [exe, "--exact", name, "--test-threads=1"],
            capture_output=True,
            text=True,
            check=False,
        )
        t1 = time.perf_counter_ns()
        if res.returncode != 0:
            sys.stderr.write(f"FAIL sample {name}:\n{res.stdout}\n{res.stderr}\n")
            return res.returncode
        timings_us.append(((t1 - t0) / 1e3, name))
    if not timings_us:
        print("PER-TEST SAMPLE: 0 tests matched")
        return 0
    timings_us.sort(key=lambda item: item[0])
    count = len(timings_us)
    p50 = timings_us[min(count - 1, (count - 1) * 50 // 100)][0]
    p95 = timings_us[min(count - 1, (count - 1) * 95 // 100)][0]
    p99 = timings_us[min(count - 1, (count - 1) * 99 // 100)][0]
    max_us, max_name = timings_us[-1]
    min_us = timings_us[0][0]
    p50_net = max(0.0, p50 - spawn_us)
    in_proc_mean = (elapsed_ms * 1000.0) / count
    print(
        f"PER-TEST SAMPLE target={os.path.basename(exe)} count={count} "
        f"spawn_p50={spawn_us:.1f}us in_proc_mean={in_proc_mean:.1f}us "
        f"min={min_us:.1f}us p50={p50:.1f}us (net={p50_net:.1f}us) "
        f"p95={p95:.1f}us p99={p99:.1f}us max={max_us:.1f}us ({max_name})"
    )
    return 0


def main() -> int:
    args = parse_args()
    binaries = discover_binaries(args.profile)
    records: list[BinaryRecord] = []
    for package, target, exe in binaries:
        records.append(run_binary(package, target, exe))

    total_ms = sum(r.elapsed_ms for r in records)
    total_passed = sum(r.passed for r in records)
    total_failed = sum(r.failed for r in records)
    total_ignored = sum(r.ignored for r in records)

    print(f"{'PACKAGE':<20} {'TARGET':<22} {'MS':>9} {'PASS':>6} {'FAIL':>5} {'IGN':>5}")
    for r in records:
        print(
            f"{r.package:<20} {r.target:<22} {r.elapsed_ms:>9.2f} "
            f"{r.passed:>6} {r.failed:>5} {r.ignored:>5}"
        )
    print(
        f"TOTAL binaries={len(records)} wall_sum={total_ms:.2f}ms "
        f"passed={total_passed} failed={total_failed} ignored={total_ignored}"
    )

    sample_rc = 0
    if args.sample_per_test:
        matches = [r for r in records if r.target == args.sample_per_test]
        if not matches:
            sys.stderr.write(f"ERROR: no test binary matching target={args.sample_per_test}\n")
            return 2
        for match in matches:
            rc = sample_per_test(match.executable, match.elapsed_ms)
            if rc != 0:
                sample_rc = rc

    failures: list[str] = []
    for r in records:
        if r.returncode != 0 or r.failed > 0:
            failures.append(f"{r.package}::{r.target} failed (rc={r.returncode}, failed={r.failed})")
        if r.target == "engine" and r.elapsed_ms > args.max_engine_ms:
            failures.append(
                f"{r.package}::{r.target} exceeded max-engine-ms: "
                f"{r.elapsed_ms:.2f} > {args.max_engine_ms:.2f}"
            )
        if r.target == "roster" and r.elapsed_ms > args.max_roster_ms:
            failures.append(
                f"{r.package}::{r.target} exceeded max-roster-ms: "
                f"{r.elapsed_ms:.2f} > {args.max_roster_ms:.2f}"
            )
    if total_ms > args.max_workspace_ms:
        failures.append(
            f"workspace total {total_ms:.2f}ms exceeded max-workspace-ms {args.max_workspace_ms:.2f}ms"
        )
    if sample_rc != 0:
        failures.append(f"per-test sample failed with rc={sample_rc}")

    if failures:
        for err in failures:
            sys.stderr.write(f"LATENCY AUDIT FAIL: {err}\n")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
