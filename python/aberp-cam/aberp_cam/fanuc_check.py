"""Check a posted Fanuc program before anyone sees it (ADR-0129 D3).

FreeCAD's machine-based Fanuc post writes a broken program when it has no
machine definition (no tape marks, no O number, no M30, a bare `G43 H1`)
and still reports success. This checker is the guard that turns that kind
of silent degradation into a failed job. It reads the program as text and
knows nothing about FreeCAD, so it is unit-tested without FreeCAD.

Each rule returns a short, stable message. The wrapper surfaces them
verbatim; tests pin them.
"""

from __future__ import annotations

import re

CANNED_CYCLES = {"G73", "G74", "G76", "G81", "G82", "G83", "G84", "G85", "G86", "G87", "G88", "G89"}
_WORD = re.compile(r"([A-Z])(-?\d+(?:\.\d*)?)")
_COMMENT = re.compile(r"\([^)]*\)")


def _words(line: str) -> list[tuple[str, str]]:
    return _WORD.findall(_COMMENT.sub("", line).upper())


def _gcodes(words: list[tuple[str, str]]) -> set[str]:
    out = set()
    for letter, value in words:
        if letter == "G":
            # Normalise G0 / G00 / G0.0 alike; keep a real decimal like G54.1.
            num = float(value)
            out.add(f"G{int(num)}" if num == int(num) else f"G{value}")
    return out


def check_program(text: str, *, program_number: int) -> list[str]:
    """Return every rule the program breaks; an empty list means it passes."""
    violations: list[str] = []
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    if not lines:
        return ["program is empty"]

    if lines[0] != "%":
        violations.append("first line is not the % tape mark")
    if lines[-1] != "%":
        violations.append("last line is not the % tape mark")
    if len(lines) < 2 or not re.match(rf"^O0*{program_number}(\s|\(|$)", lines[1]):
        violations.append(f"second line is not the program number O{program_number}")

    code_lines = [ln for ln in lines if ln != "%" and _words(ln)]
    if not code_lines or not any(letter == "M" and int(float(v)) == 30 for letter, v in _words(code_lines[-1])):
        violations.append("program does not end with M30 before the closing %")

    tools_loaded: list[int] = []
    offsets_applied: set[int] = set()
    in_cycle = False
    for ln in code_lines:
        words = _words(ln)
        letters = {letter for letter, _ in words}
        gcodes = _gcodes(words)
        mcodes = {int(float(v)) for letter, v in words if letter == "M"}

        if 6 in mcodes:
            tools = [int(float(v)) for letter, v in words if letter == "T"]
            if not tools:
                violations.append(f"tool change without a T word: {ln}")
            tools_loaded.extend(tools)

        if "G43" in gcodes:
            if "Z" not in letters:
                violations.append(f"G43 without a Z word moves the axis by the offset: {ln}")
            h = [int(float(v)) for letter, v in words if letter == "H"]
            if not h:
                violations.append(f"G43 without an H word: {ln}")
            offsets_applied.update(h)

        if gcodes & {"G1", "G2", "G3"} and tools_loaded and tools_loaded[-1] not in offsets_applied:
            violations.append(f"cutting move before G43 H{tools_loaded[-1]} for tool T{tools_loaded[-1]}: {ln}")

        cycle = gcodes & CANNED_CYCLES
        if cycle:
            for needed in ("Z", "R", "F"):
                if needed not in letters:
                    violations.append(f"{sorted(cycle)[0]} block without {needed}: {ln}")
            if tools_loaded and tools_loaded[-1] not in offsets_applied:
                violations.append(f"cycle runs before G43 H{tools_loaded[-1]} for tool T{tools_loaded[-1]}: {ln}")
            in_cycle = True
        elif "G80" in gcodes:
            in_cycle = False
        elif in_cycle and (gcodes & {"G0", "G1", "G2", "G3"} or 6 in mcodes or 30 in mcodes):
            violations.append(f"motion or tool change while a canned cycle is still modal (no G80): {ln}")
            in_cycle = False

    if in_cycle:
        violations.append("canned cycle still modal at program end (no G80)")
    return violations


def check_heights(text: str, *, safe_z: float, lowest_z: float) -> list[str]:
    """Moves the part's geometry forbids (ADR-0129 D28).

    - A sideways rapid below `safe_z`: between holes or pockets there may be
      a wall. A canned-cycle block's XY move is a rapid too, made at the Z
      the cycle started from.
    - Any Z below `lowest_z`, the deepest point the job planned.

    Reads the dialect the pinned post writes: absolute, one G per block.
    """
    tol = 0.0015  # the post rounds to 0.001
    out: list[str] = []
    x = y = z = None
    mode = ""
    for ln in (ln.strip() for ln in text.splitlines()):
        words = _words(ln)
        if not words:
            continue
        gcodes = _gcodes(words)
        val = {letter: float(v) for letter, v in words}
        if "G28" in gcodes:
            z = None
            continue
        motion = gcodes & (CANNED_CYCLES | {"G0", "G1", "G2", "G3"})
        if motion:
            mode = sorted(motion)[0]
        elif "G80" in gcodes:
            mode = ""
        if not mode or not val.keys() & {"X", "Y", "Z"}:
            continue
        # A position we do not know counts as a move.
        sideways = ("X" in val and val["X"] != x) or ("Y" in val and val["Y"] != y)
        new_z = val.get("Z", z)
        if "Z" in val and val["Z"] < lowest_z - tol:
            out.append(f"goes below the deepest planned Z{lowest_z:.3f}: {ln}")
        if sideways and (mode == "G0" or mode in CANNED_CYCLES):
            # A cycle's Z is the hole bottom, reached after the XY move.
            heights = [z] if mode in CANNED_CYCLES else [z, new_z]
            if any(h is None or h < safe_z - tol for h in heights):
                out.append(f"moves sideways below the safe height Z{safe_z:.3f}: {ln}")
        x, y = val.get("X", x), val.get("Y", y)
        if mode not in CANNED_CYCLES:  # G98: a cycle ends where it began
            z = new_z
    return out
