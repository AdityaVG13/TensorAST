"""Freeze a public API observation to a fresh output directory.

Usage: python3 freeze_public_states.py OBSERVER LANGUAGE OUTPUT_PREFIX
The observer calls parse_state_count, lookahead_iterator and next_state. No
reference implementation or generated parser table is an input to this tool.
"""
from pathlib import Path
import subprocess
import sys


PART_LINES = 1400


def main(observer, language, prefix):
    run = subprocess.run([observer, language, "--state-graph"], stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE, check=True, timeout=120)
    header, *rows = run.stdout.decode("ascii").splitlines()
    tag, count = header.split("\t")
    if tag != "G" or not 0 < int(count) == len(rows) < 65536:
        raise ValueError("incomplete reference state graph")
    lines = [header]
    for index, row in enumerate(rows):
        state, *cells = row.split("\t")
        edges = [tuple(map(int, cell.split(":"))) for cell in cells]
        if (int(state) != index or any(not (0 <= symbol < 65535 and 0 <= target < len(rows))
                                        for symbol, target in edges)
                or len({symbol for symbol, _ in edges}) != len(edges)):
            raise ValueError(f"invalid reference row {index}")
        lines.append("\t".join([state, *(f"{s}:{t}" for s, t in sorted(edges))]))
    for offset in range(0, len(lines), PART_LINES):
        suffix = f".{offset // PART_LINES + 1}" if offset else ""
        with Path(f"{prefix}{suffix}.states").open("x", encoding="ascii", newline="\n") as output:
            output.write("\n".join(lines[offset:offset + PART_LINES]) + "\n")


if __name__ == "__main__":
    main(*sys.argv[1:])
