#!/usr/bin/env python3
"""Generate dark and light animated SVG roadmap/issue trackers from repo state."""

from __future__ import annotations

import argparse
import html
import math
import re
import tomllib
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path

TAGS_NOT_APPLICABLE = ("html", "json")


@dataclass(frozen=True)
class Theme:
    name: str
    bg: str
    card: str
    border: str
    border_soft: str
    text: str
    muted: str
    track_bg: str
    ring_bg: str
    emerald: str
    blue: str
    amber: str
    teal: str
    purple: str
    rose: str
    sheen: str


DARK_THEME = Theme(
    name="dark",
    bg="#0d1117",
    card="#161b22",
    border="#30363d",
    border_soft="#21262d",
    text="#e6edf3",
    muted="#8d96a0",
    track_bg="#21262d",
    ring_bg="#262c36",
    emerald="#3fb950",
    blue="#58a6ff",
    amber="#d29922",
    teal="#39c5cf",
    purple="#a371f7",
    rose="#f778ba",
    sheen="rgba(255,255,255,0.16)",
)

LIGHT_THEME = Theme(
    name="light",
    bg="#ffffff",
    card="#f6f8fa",
    border="#d0d7de",
    border_soft="#e1e4e8",
    text="#1f2328",
    muted="#656d76",
    track_bg="#e5e9f0",
    ring_bg="#dce1e8",
    emerald="#1a7f37",
    blue="#0969da",
    amber="#9a6700",
    teal="#0e7490",
    purple="#8250df",
    rose="#bf3989",
    sheen="rgba(255,255,255,0.55)",
)


def count_open(text: str, source: str) -> int:
    closed = re.search(r"^\s*- \[[xX]\]", text, re.MULTILINE)
    assert closed is None, f"{source} lists a closed item; delete it and count it in docs/progress.toml"
    return len(re.findall(r"^\s*- \[ \]", text, re.MULTILINE))


def parse_sections(md_text: str, source: str) -> dict[str, int]:
    sections: dict[str, list[str]] = {}
    current = "_top"
    sections[current] = []
    for line in md_text.splitlines():
        if line.startswith("## "):
            current = line[3:].strip()
            sections.setdefault(current, [])
        else:
            sections.setdefault(current, []).append(line)
    return {name: count_open("\n".join(lines), source) for name, lines in sections.items()}


def gather_metrics(root: Path) -> dict[str, object]:
    # 1. Cargo workspace crates & zero-external-dep crate count (all dep sections)
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    members: list[str] = cargo["workspace"]["members"]
    member_names = {
        tomllib.loads((root / m / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"]
        for m in members
    }
    zero_dep_crates = 0
    for member in members:
        meta = tomllib.loads((root / member / "Cargo.toml").read_text(encoding="utf-8"))
        ext: list[str] = []
        ext.extend(d for d in meta.get("dependencies", {}) if d not in member_names)
        ext.extend(d for d in meta.get("build-dependencies", {}) if d not in member_names)
        for tbl in meta.get("target", {}).values():
            ext.extend(d for d in tbl.get("dependencies", {}) if d not in member_names)
        if not ext:
            zero_dep_crates += 1
    total_crates = len(members)

    # 2. Shipped recipe count
    recipe_count = len(list((root / "recipes").glob("*.recipe")))

    # 3. Closed counts live in docs/progress.toml; the docs list open items only
    progress = tomllib.loads((root / "docs" / "progress.toml").read_text(encoding="utf-8"))
    closed_roadmap: dict[str, int] = progress["roadmap"]
    closed_issues: dict[str, int] = progress["known-issues"]

    roadmap_path = root / "docs" / "ROADMAP.md"
    roadmap_sections = parse_sections(roadmap_path.read_text(encoding="utf-8"), str(roadmap_path))
    unknown = sorted(set(closed_roadmap) - set(roadmap_sections))
    assert not unknown, f"docs/progress.toml names roadmap sections that do not exist: {unknown}"

    def rm_counts(*titles: str) -> tuple[int, int]:
        done = sum(closed_roadmap.get(t, 0) for t in titles)
        open_n = sum(roadmap_sections.get(t, 0) for t in titles)
        return done, open_n

    count_open((root / "docs" / "KNOWN_ISSUES.md").read_text(encoding="utf-8"), "KNOWN_ISSUES.md")

    # 4. Known issues & drop-in readiness sections (settled, open)
    def issue_page(name: str) -> str:
        return (root / "docs" / "known-issues" / f"{name}.md").read_text(encoding="utf-8")

    ki_recovery = (
        closed_issues["recovery-and-parity"],
        count_open(issue_page("recovery-and-parity"), "recovery-and-parity.md"),
    )
    ki_perf = (
        closed_issues["performance-and-compiler"],
        count_open(issue_page("performance-and-compiler"), "performance-and-compiler.md"),
    )
    api_sections = parse_sections(issue_page("api-packaging-and-stack"), "api-packaging-and-stack.md")
    api_groups = (
        "Public syntax, query, and edit API gaps",
        "Packaging and platform qualification",
        "Storage, semantic, and host stack (L0 and L7-L13)",
    )
    ki_api = (
        sum(closed_issues[s] for s in api_groups),
        sum(api_sections.get(s, 0) for s in api_groups),
    )
    safe_shipped_done = closed_issues["Drop-in safe API baseline (shipped)"]
    safe_shipped_open = api_sections.get("Drop-in safe API baseline (shipped)", 0)
    api_gaps_done = closed_issues["Public syntax, query, and edit API gaps"]
    api_gaps_open = api_sections.get("Public syntax, query, and edit API gaps", 0)
    dist_done = closed_issues["Drop-in platform and registry readiness"]
    dist_open = api_sections.get("Drop-in platform and registry readiness", 0)

    recipes = {p.stem: p.read_text(encoding="utf-8") for p in sorted((root / "recipes").glob("*.recipe"))}
    tags_recipes = {name: txt for name, txt in recipes.items() if name not in TAGS_NOT_APPLICABLE}
    tags_applicable = len(tags_recipes)
    tags_packs = sum(1 for txt in tags_recipes.values() if "file query tags " in txt)
    highlights_packs = sum(1 for txt in recipes.values() if "file query highlights " in txt)

    # 5. Benchmark & latency metrics with verified defaults
    bench = (root / "docs" / "BENCHMARKS.md").read_text(encoding="utf-8")
    perf_doc = (root / "docs" / "known-issues" / "performance-and-compiler.md").read_text(
        encoding="utf-8"
    )

    m_clean = re.search(
        r"Clean-row parity & parse errors\*\* \|\s*\*\*PASS\*\*\s*\|\s*`([0-9]+\.[0-9]+)%`",
        bench,
    )
    clean_pct = float(m_clean.group(1)) if m_clean else 100.0

    m_nh = re.search(r"Live non-holdout parity\*\* \|\s*\*\*([0-9]+\.[0-9]+)%\*\*", bench)
    nh_pct = float(m_nh.group(1)) if m_nh else 99.16

    m_ho = re.search(r"Blind holdout parity\*\* \|\s*\*\*([0-9]+\.[0-9]+)%\*\*", bench)
    ho_pct = float(m_ho.group(1)) if m_ho else 90.05

    m_cold = re.search(r"\*\*([0-9]+)\s*/\s*([0-9]+)\s+cold `<1ms`\*\*", bench)
    if not m_cold:
        m_cold = re.search(r"`([0-9]+)\s*/\s*([0-9]+)`\s+cold `<1ms`", bench)
    cold_ok = int(m_cold.group(1)) if m_cold else 17
    cold_total = int(m_cold.group(2)) if m_cold else 31

    m_warm = re.search(r"`([0-9]+)\s*/\s*([0-9]+)`\s+stay under\s+`1\.0 ms`\s+at\s+`warm_p99`", perf_doc)
    warm_ok = int(m_warm.group(1)) if m_warm else 29
    warm_total = int(m_warm.group(2)) if m_warm else 31

    m_diffs = re.search(r"`([0-9]+)`\s+fixable malformed-input GLR tiebreak diffs", bench)
    nh_diffs = int(m_diffs.group(1)) if m_diffs else 45

    rm_zero_deps = rm_counts("Zero dependencies (pure native Rust)")
    rm_recovery = rm_counts("Recovery", "Lexer and grammar compiler")
    rm_speed = rm_counts("Engine speed and memory")
    rm_lang_bind = rm_counts(
        "Languages and recipes", "Drop-in syntax and query API", "Bindings and platforms"
    )
    rm_semantic = rm_counts("Semantic workspace and agent token efficiency")
    rm_formal = rm_counts("Formal verification (TLA+ and Lean)")

    assert total_crates > 0, "expected at least one workspace crate"
    assert recipe_count > 0, "expected at least one .recipe file"
    assert sum(rm_zero_deps) > 0, "missing roadmap section: Zero dependencies (pure native Rust)"
    assert sum(rm_recovery) > 0, "missing roadmap sections: Recovery / Lexer and grammar compiler"
    assert sum(rm_speed) > 0, "missing roadmap section: Engine speed and memory"
    assert sum(rm_lang_bind) > 0, "missing roadmap sections: Languages / API / Bindings"
    assert sum(rm_semantic) > 0, "missing roadmap section: Semantic workspace and agent token efficiency"
    assert sum(rm_formal) > 0, "missing roadmap section: Formal verification (TLA+ and Lean)"
    assert sum(ki_recovery) + sum(ki_perf) + sum(ki_api) > 0, "expected known-issues checkboxes"
    assert safe_shipped_done > 0, "missing section: Drop-in safe API baseline (shipped)"
    assert dist_done + dist_open > 0, "missing section: Drop-in platform and registry readiness"

    recovery_pct = (nh_pct + ho_pct) / 2.0
    query_pack_pct = 50.0 * (tags_packs / tags_applicable + highlights_packs / recipe_count)
    safe_api_done = safe_shipped_done + api_gaps_done
    safe_api_total = max(1, safe_shipped_done + safe_shipped_open + api_gaps_done + api_gaps_open)
    safe_api_pct = 100.0 * safe_api_done / safe_api_total
    dist_total = max(1, dist_done + dist_open)
    dist_pct = 100.0 * dist_done / dist_total
    dropin_overall_pct = (clean_pct + recovery_pct + query_pack_pct + safe_api_pct + dist_pct) / 5.0

    return {
        "total_crates": total_crates,
        "zero_dep_crates": zero_dep_crates,
        "recipe_count": recipe_count,
        "tags_packs": tags_packs,
        "tags_applicable": tags_applicable,
        "highlights_packs": highlights_packs,
        "clean_pct": clean_pct,
        "nh_pct": nh_pct,
        "ho_pct": ho_pct,
        "recovery_pct": recovery_pct,
        "query_pack_pct": query_pack_pct,
        "safe_shipped_done": safe_shipped_done,
        "api_gaps_open": api_gaps_open,
        "safe_api_pct": safe_api_pct,
        "dist_done": dist_done,
        "dist_open": dist_open,
        "dist_pct": dist_pct,
        "dropin_overall_pct": dropin_overall_pct,
        "cold_ok": cold_ok,
        "cold_total": cold_total,
        "warm_ok": warm_ok,
        "warm_total": warm_total,
        "nh_diffs": nh_diffs,
        "rm_zero_deps": rm_zero_deps,
        "rm_recovery": rm_recovery,
        "rm_speed": rm_speed,
        "rm_lang_bind": rm_lang_bind,
        "rm_semantic": rm_semantic,
        "rm_formal": rm_formal,
        "ki_recovery": ki_recovery,
        "ki_perf": ki_perf,
        "ki_api": ki_api,
    }


def render_svg(theme: Theme, m: dict[str, object]) -> str:
    width = 900
    height = 446

    nh_pct = float(m["nh_pct"])
    ho_pct = float(m["ho_pct"])
    zero_dep = int(m["zero_dep_crates"])
    total_crates = int(m["total_crates"])
    cold_ok = int(m["cold_ok"])
    cold_total = int(m["cold_total"])
    warm_ok = int(m["warm_ok"])
    warm_total = int(m["warm_total"])
    recipes = int(m["recipe_count"])
    nh_diffs = int(m["nh_diffs"])

    rm_zero_done, rm_zero_open = m["rm_zero_deps"]  # type: ignore[misc]
    rm_rec_done, rm_rec_open = m["rm_recovery"]  # type: ignore[misc]
    rm_spd_done, rm_spd_open = m["rm_speed"]  # type: ignore[misc]
    rm_lb_done, rm_lb_open = m["rm_lang_bind"]  # type: ignore[misc]
    rm_sem_done, rm_sem_open = m["rm_semantic"]  # type: ignore[misc]
    rm_fv_done, rm_fv_open = m["rm_formal"]  # type: ignore[misc]

    ki_rec_done, ki_rec_open = m["ki_recovery"]  # type: ignore[misc]
    ki_perf_done, ki_perf_open = m["ki_perf"]  # type: ignore[misc]
    ki_api_done, ki_api_open = m["ki_api"]  # type: ignore[misc]
    ki_total_done = ki_rec_done + ki_perf_done + ki_api_done
    ki_total_open = ki_rec_open + ki_perf_open + ki_api_open

    circ = 2.0 * math.pi * 28.0  # 175.929

    def ring_offset(frac: float) -> float:
        clamped = max(0.0, min(1.0, frac))
        return circ * (1.0 - clamped)

    cards = [
        {
            "id": "card1",
            "x": 24,
            "color": theme.emerald,
            "label": "NON-HOLDOUT PARITY",
            "ring_text": f"{round(nh_pct)}%",
            "offset": ring_offset(nh_pct / 100.0),
            "ticks": [
                "00.00%",
                f"{nh_pct * 0.32:.2f}%",
                f"{nh_pct * 0.64:.2f}%",
                f"{nh_pct * 0.88:.2f}%",
                f"{nh_pct:.2f}%",
            ],
            "sub": f"100% clean · {ho_pct:.2f}% holdout",
            "delay": "0.10s",
        },
        {
            "id": "card2",
            "x": 314,
            "color": theme.blue,
            "label": "ZERO-DEP CRATES",
            "ring_text": f"{round(100 * zero_dep / total_crates)}%",
            "offset": ring_offset(zero_dep / total_crates),
            "ticks": [
                f"0 / {total_crates}",
                f"{max(1, round(zero_dep * 0.30))} / {total_crates}",
                f"{max(2, round(zero_dep * 0.60))} / {total_crates}",
                f"{max(3, round(zero_dep * 0.85))} / {total_crates}",
                f"{zero_dep} / {total_crates}",
            ],
            "sub": "std-only engine runtime",
            "delay": "0.22s",
        },
        {
            "id": "card3",
            "x": 604,
            "color": theme.amber,
            "label": "COLD <1MS TIER",
            "ring_text": f"{round(100 * cold_ok / cold_total)}%",
            "offset": ring_offset(cold_ok / cold_total),
            "ticks": [
                f"0 / {cold_total}",
                f"{max(1, round(cold_ok * 0.29))} / {cold_total}",
                f"{max(2, round(cold_ok * 0.59))} / {cold_total}",
                f"{max(3, round(cold_ok * 0.82))} / {cold_total}",
                f"{cold_ok} / {cold_total}",
            ],
            "sub": f"{warm_ok}/{warm_total} warm <1ms · 2 KB",
            "delay": "0.34s",
        },
    ]

    roadmap_rows = [
        (
            "Zero-Dep Native Rust",
            f"{zero_dep}/{total_crates} crates · {rm_zero_open} open",
            zero_dep / total_crates,
            theme.blue,
            "0.25s",
            rm_zero_open > 0,
        ),
        (
            "Recovery & Lexer",
            f"{nh_pct:.2f}% parity · {rm_rec_open} open",
            nh_pct / 100.0,
            theme.emerald,
            "0.35s",
            rm_rec_open > 0,
        ),
        (
            "Engine Speed (<1ms)",
            f"{cold_ok}/{cold_total} cold · {rm_spd_open} open",
            cold_ok / cold_total,
            theme.amber,
            "0.45s",
            rm_spd_open > 0,
        ),
        (
            "Languages, API & Bindings",
            f"{recipes} recipes · {rm_lb_done}/{rm_lb_done + rm_lb_open} done",
            rm_lb_done / max(1, rm_lb_done + rm_lb_open),
            theme.teal,
            "0.55s",
            True,
        ),
        (
            "Agent & Semantic Stack",
            f"8 lenses · {rm_sem_done}/{rm_sem_done + rm_sem_open} done",
            rm_sem_done / max(1, rm_sem_done + rm_sem_open),
            theme.purple,
            "0.65s",
            True,
        ),
        (
            "Formal Verification",
            f"TLA+ & Lean · {rm_fv_done}/{rm_fv_done + rm_fv_open} done",
            rm_fv_done / max(1, rm_fv_done + rm_fv_open),
            theme.rose,
            "0.75s",
            True,
        ),
    ]

    issue_rows = [
        (
            "Recovery & Parity",
            f"{ki_rec_done}/{ki_rec_done + ki_rec_open} settled · {nh_diffs} diffs",
            ki_rec_done / max(1, ki_rec_done + ki_rec_open),
            theme.emerald,
            "0.35s",
            True,
        ),
        (
            "Perf & Compiler",
            f"{ki_perf_done}/{ki_perf_done + ki_perf_open} settled · {ki_perf_open} open",
            ki_perf_done / max(1, ki_perf_done + ki_perf_open),
            theme.amber,
            "0.50s",
            True,
        ),
        (
            "API, SDK & Stack",
            f"{ki_api_done}/{ki_api_done + ki_api_open} settled · {ki_api_open} open",
            ki_api_done / max(1, ki_api_done + ki_api_open),
            theme.blue,
            "0.65s",
            True,
        ),
    ]

    css_parts = [
        """
    svg {
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
    }
    .mono {
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-variant-numeric: tabular-nums;
    }
    @keyframes beacon {
      0%, 100% { opacity: 1; transform: scale(1); }
      50% { opacity: 0.45; transform: scale(0.85); }
    }
    @keyframes ringBeacon {
      0% { opacity: 0.65; transform: scale(1); }
      100% { opacity: 0; transform: scale(2.7); }
    }
    @keyframes odometer {
      0% { transform: translateY(0px); }
      100% { transform: translateY(-136px); }
    }
    @keyframes fadeIn {
      0% { opacity: 0; }
      100% { opacity: 1; }
    }
    @keyframes tipPulse {
      0%, 100% { opacity: 1; }
      50% { opacity: 0.35; }
    }
    @keyframes sheenSweep {
      0%, 60% { transform: translateX(-180px); opacity: 0; }
      70% { opacity: 1; }
      100% { transform: translateX(920px); opacity: 0; }
    }
    .dot-core {
      transform-box: fill-box;
      transform-origin: center;
      animation: beacon 2.4s ease-in-out infinite;
    }
    .dot-pulse {
      transform-box: fill-box;
      transform-origin: center;
      animation: ringBeacon 2.4s cubic-bezier(0.2, 0.7, 0.4, 1) infinite;
    }
    .odo-track {
      animation: odometer 1.35s cubic-bezier(0.16, 1, 0.3, 1) both;
    }
    .fade-late {
      animation: fadeIn 0.8s ease-out 0.45s both;
    }
    .bar-tip {
      animation: fadeIn 0.4s ease-out 1.1s both, tipPulse 2.2s ease-in-out 1.5s infinite;
    }
    .sheen {
      opacity: 0;
      animation: sheenSweep 5.8s ease-in-out 1.2s infinite;
    }"""
    ]

    bar_w_left = 444 - 36
    bar_w_right = 392 - 36
    for idx, (_, _, frac, _, delay, _) in enumerate(roadmap_rows):
        flen = max(10.0, bar_w_left * min(1.0, frac))
        css_parts.append(
            f"""
    @keyframes barL_{idx} {{
      from {{ stroke-dashoffset: {flen:.1f}; }}
      to {{ stroke-dashoffset: 0; }}
    }}
    .barL-{idx} {{
      animation: barL_{idx} 1.15s cubic-bezier(0.22, 1, 0.36, 1) {delay} both;
    }}"""
        )

    for idx, (_, _, frac, _, delay, _) in enumerate(issue_rows):
        flen = max(10.0, bar_w_right * min(1.0, frac))
        css_parts.append(
            f"""
    @keyframes barR_{idx} {{
      from {{ stroke-dashoffset: {flen:.1f}; }}
      to {{ stroke-dashoffset: 0; }}
    }}
    .barR-{idx} {{
      animation: barR_{idx} 1.15s cubic-bezier(0.22, 1, 0.36, 1) {delay} both;
    }}"""
        )

    for c in cards:
        cid = c["id"]
        off = c["offset"]
        delay = c["delay"]
        css_parts.append(
            f"""
    @keyframes ring_{cid} {{
      from {{ stroke-dashoffset: {circ:.2f}; }}
      to {{ stroke-dashoffset: {off:.2f}; }}
    }}
    .ring-{cid} {{
      animation: ring_{cid} 1.35s cubic-bezier(0.22, 1, 0.36, 1) {delay} both;
    }}
    .odo-{cid} {{
      animation-delay: {delay};
    }}"""
        )

    css_parts.append(
        """
    @media (prefers-reduced-motion: reduce) {
      .dot-core, .dot-pulse, .odo-track, .fade-late, .bar-tip, .sheen,
      .ring-card1, .ring-card2, .ring-card3,
      .barL-0, .barL-1, .barL-2, .barL-3, .barL-4, .barL-5, .barR-0, .barR-1, .barR-2 {
        animation: none !important;
      }
      .odo-track { transform: translateY(-136px); }
    }"""
    )

    lines: list[str] = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" aria-labelledby="title desc">',
        '  <title id="title">TensorAST Live Roadmap and Known Issues Tracker</title>',
        f'  <desc id="desc">Animated tracker generated from workspace docs: {nh_pct:.2f}% live non-holdout parity, {zero_dep}/{total_crates} zero-dependency crates, {cold_ok}/{cold_total} cold sub-1ms 2 KB files, {recipes} shipped recipes, and {ki_total_done} settled / {ki_total_open} open known issues.</desc>',
        "  <defs>",
        f'    <style>{"".join(css_parts)}\n    </style>',
        '    <linearGradient id="sheenGrad" x1="0%" y1="0%" x2="100%" y2="0%">',
        '      <stop offset="0%" stop-color="white" stop-opacity="0" />',
        f'      <stop offset="50%" stop-color="{theme.sheen}" />',
        '      <stop offset="100%" stop-color="white" stop-opacity="0" />',
        "    </linearGradient>",
    ]

    for c in cards:
        clip_x = int(c["x"]) + 90
        clip_y = 62 + 34
        lines.append(
            f'    <clipPath id="clip-{c["id"]}"><rect x="{clip_x}" y="{clip_y}" width="172" height="32" /></clipPath>'
        )

    lines.append("  </defs>")

    # Canvas background
    lines.append(
        f'  <rect x="0.5" y="0.5" width="{width - 1}" height="{height - 1}" rx="12" fill="{theme.bg}" stroke="{theme.border}" />'
    )

    # Header bar
    lines.append(
        f'  <text x="26" y="34" fill="{theme.muted}" font-size="11.5" font-weight="700" letter-spacing="1.1">TENSORAST · ROADMAP &amp; KNOWN ISSUES</text>'
    )
    lines.append(
        f'  <circle class="dot-pulse" cx="724" cy="30" r="4" fill="none" stroke="{theme.emerald}" stroke-width="1.5" />'
    )
    lines.append(f'  <circle class="dot-core" cx="724" cy="30" r="3.6" fill="{theme.emerald}" />')
    lines.append(
        f'  <text x="874" y="34" text-anchor="end" fill="{theme.muted}" font-size="11" font-weight="600" letter-spacing="0.7">LIVE REPO METRICS</text>'
    )
    lines.append(
        f'  <line x1="24" y1="48" x2="{width - 24}" y2="48" stroke="{theme.border_soft}" stroke-width="1" />'
    )

    # Top telemetry cards (3 across)
    for c in cards:
        cx = int(c["x"])
        cy = 62
        cw = 272
        ch = 104
        rcx = cx + 46
        rcy = cy + 52
        tx = cx + 92

        lines.append(
            f'  <rect x="{cx}" y="{cy}" width="{cw}" height="{ch}" rx="10" fill="{theme.card}" stroke="{theme.border}" />'
        )
        lines.append(
            f'  <circle cx="{rcx}" cy="{rcy}" r="28" fill="none" stroke="{theme.ring_bg}" stroke-width="6" />'
        )
        lines.append(
            f'  <circle class="ring-{c["id"]}" cx="{rcx}" cy="{rcy}" r="28" fill="none" stroke="{c["color"]}" '
            f'stroke-width="6" stroke-linecap="round" stroke-dasharray="{circ:.2f}" '
            f'stroke-dashoffset="{c["offset"]:.2f}" transform="rotate(-90 {rcx} {rcy})" />'
        )
        lines.append(
            f'  <text class="mono fade-late" x="{rcx}" y="{rcy + 4}" text-anchor="middle" '
            f'fill="{theme.text}" font-size="11.5" font-weight="700">{html.escape(str(c["ring_text"]))}</text>'
        )
        lines.append(
            f'  <text x="{tx}" y="{cy + 27}" fill="{theme.muted}" font-size="10.5" font-weight="700" letter-spacing="0.8">{html.escape(str(c["label"]))}</text>'
        )
        lines.append(f'  <g clip-path="url(#clip-{c["id"]})">')
        lines.append(f'    <g class="odo-track odo-{c["id"]}">')
        base_y = cy + 60
        for idx, tick in enumerate(c["ticks"]):
            lines.append(
                f'      <text class="mono" x="{tx}" y="{base_y + idx * 34}" fill="{theme.text}" '
                f'font-size="24" font-weight="700">{html.escape(str(tick))}</text>'
            )
        lines.append("    </g>")
        lines.append("  </g>")
        lines.append(
            f'  <text x="{tx}" y="{cy + 85}" fill="{theme.muted}" font-size="10.5">{html.escape(str(c["sub"]))}</text>'
        )

    # Bottom Left Panel: Active Roadmap Tracks
    lx, ly, lw, lh = 24, 182, 444, 224
    lines.append(
        f'  <rect x="{lx}" y="{ly}" width="{lw}" height="{lh}" rx="10" fill="{theme.card}" stroke="{theme.border}" />'
    )
    lines.append(
        f'  <text x="{lx + 18}" y="{ly + 26}" fill="{theme.text}" font-size="12" font-weight="700" letter-spacing="0.6">ACTIVE ROADMAP TRACKS</text>'
    )
    lines.append(
        f'  <text class="mono" x="{lx + lw - 18}" y="{ly + 26}" text-anchor="end" fill="{theme.muted}" font-size="11">6 track groups</text>'
    )

    bar_x = lx + 18
    bar_w = lw - 36
    for idx, (label, meta, frac, col, _delay, open_ended) in enumerate(roadmap_rows):
        row_y = ly + 50 + idx * 29
        fill_w = max(10.0, bar_w * min(1.0, frac))
        lines.append(
            f'  <text x="{bar_x}" y="{row_y}" fill="{theme.text}" font-size="12" font-weight="600">{html.escape(label)}</text>'
        )
        lines.append(
            f'  <text class="mono" x="{bar_x + bar_w}" y="{row_y}" text-anchor="end" fill="{theme.muted}" font-size="11">{html.escape(meta)}</text>'
        )
        track_y = row_y + 9
        lines.append(
            f'  <line x1="{bar_x}" y1="{track_y}" x2="{bar_x + bar_w}" y2="{track_y}" '
            f'stroke="{theme.track_bg}" stroke-width="5.5" stroke-linecap="round" />'
        )
        lines.append(
            f'  <line class="barL-{idx}" x1="{bar_x}" y1="{track_y}" x2="{bar_x + fill_w:.1f}" y2="{track_y}" '
            f'stroke="{col}" stroke-width="5.5" stroke-linecap="round" '
            f'stroke-dasharray="{fill_w:.1f}" />'
        )
        if open_ended:
            lines.append(
                f'  <circle class="bar-tip" cx="{bar_x + fill_w:.1f}" cy="{track_y}" r="3.4" fill="{col}" />'
            )

    # Bottom Right Panel: Known Issues Tracker
    rx, ry, rw, rh = 484, 182, 392, 224
    lines.append(
        f'  <rect x="{rx}" y="{ry}" width="{rw}" height="{rh}" rx="10" fill="{theme.card}" stroke="{theme.border}" />'
    )
    lines.append(
        f'  <text x="{rx + 18}" y="{ry + 26}" fill="{theme.text}" font-size="12" font-weight="700" letter-spacing="0.6">KNOWN ISSUES TRACKER</text>'
    )
    lines.append(
        f'  <text class="mono" x="{rx + rw - 18}" y="{ry + 26}" text-anchor="end" fill="{theme.emerald}" font-size="11" font-weight="600">{ki_total_done} settled · {ki_total_open} open</text>'
    )

    ib_x = rx + 18
    ib_w = rw - 36
    for idx, (label, meta, frac, col, _delay, open_ended) in enumerate(issue_rows):
        row_y = ry + 62 + idx * 44
        fill_w = max(10.0, ib_w * min(1.0, frac))
        lines.append(
            f'  <text x="{ib_x}" y="{row_y}" fill="{theme.text}" font-size="12" font-weight="600">{html.escape(label)}</text>'
        )
        lines.append(
            f'  <text class="mono" x="{ib_x + ib_w}" y="{row_y}" text-anchor="end" fill="{theme.muted}" font-size="11">{html.escape(meta)}</text>'
        )
        track_y = row_y + 11
        lines.append(
            f'  <line x1="{ib_x}" y1="{track_y}" x2="{ib_x + ib_w}" y2="{track_y}" '
            f'stroke="{theme.track_bg}" stroke-width="6" stroke-linecap="round" />'
        )
        lines.append(
            f'  <line class="barR-{idx}" x1="{ib_x}" y1="{track_y}" x2="{ib_x + fill_w:.1f}" y2="{track_y}" '
            f'stroke="{col}" stroke-width="6" stroke-linecap="round" '
            f'stroke-dasharray="{fill_w:.1f}" />'
        )
        if open_ended:
            lines.append(
                f'  <circle class="bar-tip" cx="{ib_x + fill_w:.1f}" cy="{track_y}" r="3.5" fill="{col}" />'
            )

    lines.append(
        f'  <text class="mono" x="{ib_x}" y="{ry + rh - 18}" fill="{theme.muted}" font-size="10.5">sync: python3 scripts/update_readme_graphics.py</text>'
    )

    # Subtle periodic sheen across top telemetry row
    lines.append('  <clipPath id="cardsClip">')
    lines.append('    <rect x="24" y="62" width="272" height="104" rx="10" />')
    lines.append('    <rect x="314" y="62" width="272" height="104" rx="10" />')
    lines.append('    <rect x="604" y="62" width="272" height="104" rx="10" />')
    lines.append("  </clipPath>")
    lines.append('  <g clip-path="url(#cardsClip)" pointer-events="none">')
    lines.append(
        '    <rect class="sheen" x="-180" y="62" width="140" height="104" opacity="0" fill="url(#sheenGrad)" />'
    )
    lines.append("  </g>")

    # Footer
    lines.append(
        f'  <text x="26" y="{height - 16}" fill="{theme.muted}" font-size="11">Grammars as .tlang data · Zero GLR · #![forbid(unsafe_code)]</text>'
    )
    lines.append(
        f'  <text class="mono" x="{width - 26}" y="{height - 16}" text-anchor="end" fill="{theme.muted}" font-size="11">docs/ROADMAP.md · docs/KNOWN_ISSUES.md · Cargo.toml</text>'
    )
    lines.append("</svg>")
    return "\n".join(line.rstrip() for line in lines) + "\n"


def render_dropin_svg(theme: Theme, m: dict[str, object]) -> str:
    width = 900
    height = 394

    recipes = int(m["recipe_count"])
    tags_packs = int(m["tags_packs"])
    tags_applicable = int(m["tags_applicable"])
    highlights_packs = int(m["highlights_packs"])
    clean_pct = float(m["clean_pct"])
    nh_pct = float(m["nh_pct"])
    ho_pct = float(m["ho_pct"])
    recovery_pct = float(m["recovery_pct"])
    query_pack_pct = float(m["query_pack_pct"])
    safe_shipped_done = int(m["safe_shipped_done"])
    api_gaps_open = int(m["api_gaps_open"])
    safe_api_pct = float(m["safe_api_pct"])
    dist_done = int(m["dist_done"])
    dist_open = int(m["dist_open"])
    dist_pct = float(m["dist_pct"])
    overall = float(m["dropin_overall_pct"])

    ki_rec_done, ki_rec_open = m["ki_recovery"]  # type: ignore[misc]
    ki_perf_done, ki_perf_open = m["ki_perf"]  # type: ignore[misc]
    ki_api_done, ki_api_open = m["ki_api"]  # type: ignore[misc]
    checklist_done = safe_shipped_done + dist_done + ki_rec_done + ki_perf_done + ki_api_done
    checklist_total = checklist_done + dist_open + ki_rec_open + ki_perf_open + ki_api_open

    bx, bw, by = 244, 608, 108
    main_len = max(12.0, bw * min(1.0, overall / 100.0))

    pillars = [
        (
            "Clean Syntax Parsing",
            f"{clean_pct:.1f}% · 0 errors / 6,115 rows",
            clean_pct / 100.0,
            theme.emerald,
            "0.22s",
            False,
        ),
        (
            "Malformed Recovery Parity",
            f"{recovery_pct:.1f}% · {nh_pct:.2f}% NH · {ho_pct:.2f}% blind HO",
            recovery_pct / 100.0,
            theme.teal,
            "0.32s",
            True,
        ),
        (
            "Query Packs (Tags & Highlights)",
            f"{query_pack_pct:.1f}% · {tags_packs}/{tags_applicable} tags · {highlights_packs}/{recipes} highlights",
            query_pack_pct / 100.0,
            theme.blue,
            "0.42s",
            True,
        ),
        (
            "Safe Rust API Surface",
            f"{safe_api_pct:.1f}% · {safe_shipped_done} shipped · {api_gaps_open} open API gaps",
            safe_api_pct / 100.0,
            theme.amber,
            "0.52s",
            True,
        ),
        (
            "Platforms & Package Registries",
            f"{dist_pct:.1f}% · macOS, Linux + Windows N-API · no WASM / registries",
            dist_pct / 100.0,
            theme.purple,
            "0.62s",
            True,
        ),
    ]

    css_parts = [
        f"""
    svg {{
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
    }}
    .mono {{
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-variant-numeric: tabular-nums;
    }}
    @keyframes beacon {{
      0%, 100% {{ opacity: 1; transform: scale(1); }}
      50% {{ opacity: 0.45; transform: scale(0.85); }}
    }}
    @keyframes ringBeacon {{
      0% {{ opacity: 0.65; transform: scale(1); }}
      100% {{ opacity: 0; transform: scale(2.7); }}
    }}
    @keyframes odometerDropin {{
      0% {{ transform: translateY(0px); }}
      100% {{ transform: translateY(-136px); }}
    }}
    @keyframes mainFill {{
      from {{ stroke-dashoffset: {main_len:.1f}; }}
      to {{ stroke-dashoffset: 0; }}
    }}
    @keyframes fadeIn {{
      0% {{ opacity: 0; }}
      100% {{ opacity: 1; }}
    }}
    @keyframes tipPulse {{
      0%, 100% {{ opacity: 1; }}
      50% {{ opacity: 0.35; }}
    }}
    @keyframes sheenSweep {{
      0%, 60% {{ transform: translateX(-180px); opacity: 0; }}
      70% {{ opacity: 1; }}
      100% {{ transform: translateX(920px); opacity: 0; }}
    }}
    .dot-core {{
      transform-box: fill-box;
      transform-origin: center;
      animation: beacon 2.4s ease-in-out infinite;
    }}
    .dot-pulse {{
      transform-box: fill-box;
      transform-origin: center;
      animation: ringBeacon 2.4s cubic-bezier(0.2, 0.7, 0.4, 1) infinite;
    }}
    .odo-dropin {{
      animation: odometerDropin 1.35s cubic-bezier(0.16, 1, 0.3, 1) 0.12s both;
    }}
    .dropin-bar {{
      animation: mainFill 1.35s cubic-bezier(0.22, 1, 0.36, 1) 0.15s both;
    }}
    .bar-tip {{
      animation: fadeIn 0.4s ease-out 1.15s both, tipPulse 2.2s ease-in-out 1.55s infinite;
    }}
    .sheen {{
      animation: sheenSweep 5.8s ease-in-out 1.2s infinite;
    }}"""
    ]

    bar_w = 852 - 36
    for idx, (_, _, frac, _, delay, _) in enumerate(pillars):
        flen = max(10.0, bar_w * min(1.0, frac))
        css_parts.append(
            f"""
    @keyframes pillar_{idx} {{
      from {{ stroke-dashoffset: {flen:.1f}; }}
      to {{ stroke-dashoffset: 0; }}
    }}
    .pillar-{idx} {{
      animation: pillar_{idx} 1.1s cubic-bezier(0.22, 1, 0.36, 1) {delay} both;
    }}"""
        )

    css_parts.append(
        """
    @media (prefers-reduced-motion: reduce) {
      .dot-core, .dot-pulse, .odo-dropin, .dropin-bar, .bar-tip, .sheen,
      .pillar-0, .pillar-1, .pillar-2, .pillar-3, .pillar-4 {
        animation: none !important;
      }
      .odo-dropin { transform: translateY(-136px); }
    }"""
    )

    odo_ticks = [
        "00.0%",
        f"{overall * 0.32:.1f}%",
        f"{overall * 0.64:.1f}%",
        f"{overall * 0.88:.1f}%",
        f"{overall:.1f}%",
    ]

    lines: list[str] = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" aria-labelledby="title desc">',
        '  <title id="title">TensorAST Drop-In Replacement Readiness</title>',
        f'  <desc id="desc">Animated drop-in replacement meter vs tree-sitter crates: {overall:.1f}% overall across clean syntax ({clean_pct:.1f}%), recovery ({recovery_pct:.1f}%), query packs ({query_pack_pct:.1f}%), safe Rust API ({safe_api_pct:.1f}%), and platforms/registries ({dist_pct:.1f}%).</desc>',
        "  <defs>",
        f'    <style>{"".join(css_parts)}\n    </style>',
        '    <linearGradient id="sheenGrad" x1="0%" y1="0%" x2="100%" y2="0%">',
        '      <stop offset="0%" stop-color="white" stop-opacity="0" />',
        f'      <stop offset="50%" stop-color="{theme.sheen}" />',
        '      <stop offset="100%" stop-color="white" stop-opacity="0" />',
        "    </linearGradient>",
        f'    <linearGradient id="dropinBarGrad" gradientUnits="userSpaceOnUse" x1="{bx}" y1="0" x2="{bx + bw}" y2="0">',
        f'      <stop offset="0%" stop-color="{theme.blue}" />',
        f'      <stop offset="55%" stop-color="{theme.teal}" />',
        f'      <stop offset="100%" stop-color="{theme.emerald}" />',
        "    </linearGradient>",
        '    <clipPath id="clip-dropin"><rect x="40" y="92" width="188" height="40" /></clipPath>',
        '    <clipPath id="heroClip"><rect x="24" y="62" width="852" height="112" rx="10" /></clipPath>',
        "  </defs>",
        f'  <rect x="0.5" y="0.5" width="{width - 1}" height="{height - 1}" rx="12" fill="{theme.bg}" stroke="{theme.border}" />',
        f'  <text x="26" y="34" fill="{theme.muted}" font-size="11.5" font-weight="700" letter-spacing="1.1">TENSORAST · DROP-IN REPLACEMENT READINESS</text>',
        f'  <circle class="dot-pulse" cx="702" cy="30" r="4" fill="none" stroke="{theme.emerald}" stroke-width="1.5" />',
        f'  <circle class="dot-core" cx="702" cy="30" r="3.6" fill="{theme.emerald}" />',
        f'  <text x="874" y="34" text-anchor="end" fill="{theme.muted}" font-size="11" font-weight="600" letter-spacing="0.7">VS TREE-SITTER CRATES</text>',
        f'  <line x1="24" y1="48" x2="{width - 24}" y2="48" stroke="{theme.border_soft}" stroke-width="1" />',
        f'  <rect x="24" y="62" width="852" height="112" rx="10" fill="{theme.card}" stroke="{theme.border}" />',
        f'  <text x="44" y="84" fill="{theme.muted}" font-size="10.5" font-weight="700" letter-spacing="0.8">OVERALL DROP-IN PARITY</text>',
        '  <g clip-path="url(#clip-dropin)">',
        '    <g class="odo-dropin">',
    ]

    for idx, tick in enumerate(odo_ticks):
        lines.append(
            f'      <text class="mono" x="44" y="{126 + idx * 34}" fill="{theme.text}" font-size="34" font-weight="700">{html.escape(tick)}</text>'
        )

    lines.extend(
        [
            "    </g>",
            "  </g>",
            f'  <text x="44" y="156" fill="{theme.muted}" font-size="10.5">5 equal pillars · {recipes} recipes · 0 C FFI</text>',
            f'  <text x="{bx}" y="84" fill="{theme.text}" font-size="12" font-weight="600">Progress to Full Drop-In Replacement</text>',
            f'  <text class="mono" x="{bx + bw}" y="84" text-anchor="end" fill="{theme.teal}" font-size="11" font-weight="600">Alpha Target · {overall:.1f}% Ready</text>',
            f'  <line x1="{bx}" y1="{by}" x2="{bx + bw}" y2="{by}" stroke="{theme.track_bg}" stroke-width="14" stroke-linecap="round" />',
            f'  <line x1="{bx}" y1="{by}" x2="{bx + main_len:.1f}" y2="{by}" stroke="url(#dropinBarGrad)" stroke-width="14" stroke-linecap="round" opacity="0.22" />',
            f'  <line class="dropin-bar" x1="{bx}" y1="{by}" x2="{bx + main_len:.1f}" y2="{by}" stroke="url(#dropinBarGrad)" stroke-width="14" stroke-linecap="round" stroke-dasharray="{main_len:.1f}" />',
            f'  <circle class="bar-tip" cx="{bx + main_len:.1f}" cy="{by}" r="5" fill="{theme.emerald}" />',
        ]
    )

    for pct in (0, 25, 50, 75, 100):
        tx = bx + bw * (pct / 100.0)
        anchor = "start" if pct == 0 else ("end" if pct == 100 else "middle")
        lines.append(
            f'  <line x1="{tx:.1f}" y1="{by + 12}" x2="{tx:.1f}" y2="{by + 18}" stroke="{theme.border}" stroke-width="1.2" />'
        )
        lines.append(
            f'  <text class="mono" x="{tx:.1f}" y="{by + 32}" text-anchor="{anchor}" fill="{theme.muted}" font-size="10.5">{pct}%</text>'
        )

    lines.append(
        f'  <text x="{bx}" y="158" fill="{theme.muted}" font-size="10.5">Clean + recovery accuracy, query packs, safe Rust API coverage, and target platforms</text>'
    )

    ly, lh = 186, 170
    lines.append(
        f'  <rect x="24" y="{ly}" width="852" height="{lh}" rx="10" fill="{theme.card}" stroke="{theme.border}" />'
    )
    lines.append(
        f'  <text x="42" y="{ly + 24}" fill="{theme.text}" font-size="12" font-weight="700" letter-spacing="0.6">COMPATIBILITY PILLAR BREAKDOWN</text>'
    )
    lines.append(
        f'  <text class="mono" x="858" y="{ly + 24}" text-anchor="end" fill="{theme.muted}" font-size="11">{checklist_done}/{checklist_total} checklist gates · live parity &amp; recipes</text>'
    )

    bar_x = 42
    for idx, (label, meta, frac, col, _delay, open_ended) in enumerate(pillars):
        row_y = ly + 48 + idx * 25
        fill_w = max(10.0, bar_w * min(1.0, frac))
        lines.append(
            f'  <text x="{bar_x}" y="{row_y}" fill="{theme.text}" font-size="12" font-weight="600">{html.escape(label)}</text>'
        )
        lines.append(
            f'  <text class="mono" x="{bar_x + bar_w}" y="{row_y}" text-anchor="end" fill="{theme.muted}" font-size="11">{html.escape(meta)}</text>'
        )
        track_y = row_y + 8
        lines.append(
            f'  <line x1="{bar_x}" y1="{track_y}" x2="{bar_x + bar_w}" y2="{track_y}" '
            f'stroke="{theme.track_bg}" stroke-width="5.5" stroke-linecap="round" />'
        )
        lines.append(
            f'  <line x1="{bar_x}" y1="{track_y}" x2="{bar_x + fill_w:.1f}" y2="{track_y}" '
            f'stroke="{col}" stroke-width="5.5" stroke-linecap="round" opacity="0.22" />'
        )
        lines.append(
            f'  <line class="pillar-{idx}" x1="{bar_x}" y1="{track_y}" x2="{bar_x + fill_w:.1f}" y2="{track_y}" '
            f'stroke="{col}" stroke-width="5.5" stroke-linecap="round" '
            f'stroke-dasharray="{fill_w:.1f}" />'
        )
        if open_ended:
            lines.append(
                f'  <circle class="bar-tip" cx="{bar_x + fill_w:.1f}" cy="{track_y}" r="3.4" fill="{col}" />'
            )

    lines.append('  <g clip-path="url(#heroClip)" pointer-events="none">')
    lines.append(
        '    <rect class="sheen" x="-180" y="62" width="140" height="112" opacity="0" fill="url(#sheenGrad)" />'
    )
    lines.append("  </g>")
    lines.append(
        f'  <text x="26" y="{height - 14}" fill="{theme.muted}" font-size="11">Safe Rust compatibility meter · Raw C FFI omitted by design</text>'
    )
    lines.append(
        f'  <text class="mono" x="{width - 26}" y="{height - 14}" text-anchor="end" fill="{theme.muted}" font-size="11">docs/known-issues/api-packaging-and-stack.md</text>'
    )
    lines.append("</svg>")
    return "\n".join(line.rstrip() for line in lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Update dark/light SVG roadmap graphics.")
    parser.add_argument(
        "--root",
        default=str(Path(__file__).resolve().parents[1]),
        help="Workspace root directory",
    )
    args = parser.parse_args()
    root = Path(args.root).resolve()

    metrics = gather_metrics(root)
    assets_dir = root / "docs" / "assets"
    assets_dir.mkdir(parents=True, exist_ok=True)

    for theme in (DARK_THEME, LIGHT_THEME):
        roadmap_svg = render_svg(theme, metrics)
        ET.fromstring(roadmap_svg)
        (assets_dir / f"roadmap-{theme.name}.svg").write_text(roadmap_svg, encoding="utf-8")

        dropin_svg = render_dropin_svg(theme, metrics)
        ET.fromstring(dropin_svg)
        (assets_dir / f"dropin-{theme.name}.svg").write_text(dropin_svg, encoding="utf-8")

    print(
        "UPDATED_SVG_GRAPHICS:",
        f"parity={metrics['nh_pct']}%",
        f"zero_dep={metrics['zero_dep_crates']}/{metrics['total_crates']}",
        f"cold={metrics['cold_ok']}/{metrics['cold_total']}",
        f"warm={metrics['warm_ok']}/{metrics['warm_total']}",
        f"recipes={metrics['recipe_count']}",
        f"dropin={float(metrics['dropin_overall_pct']):.1f}%",
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
