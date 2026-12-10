"""The request a caller hands the runner, parsed and checked before FreeCAD
is touched. Standard library only: this module is imported by FreeCAD's
bundled Python.

Every machine and tool value is explicit. A missing or null value is an
error, never a default (ADR-0129 D3). The machine profile shipped in
`machines/` holds placeholder values marked unverified (D12); keys the
runner does not use (verified, rapid_mm_min, tool_change_s) are ignored.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from aberp_cam import SCHEMA_VERSION

# Fanuc O numbers are 1..9999 on the controls in scope (0i/30i without the
# 8-digit option). 8000-9999 are commonly edit-protected by parameter; that
# is a shop rule, not a range check, so it is not enforced here.
O_NUMBER_MIN = 1
O_NUMBER_MAX = 9999

SUPPORTED_CONTROLS = ("fanuc",)


class RequestError(ValueError):
    """The request is incomplete or out of range. Never retried."""


@dataclass(frozen=True)
class MachineProfile:
    name: str
    control: str
    max_spindle_rpm: int
    # How far above the part's top the tool rapids between holes (mm).
    clearance_above_part_mm: float


@dataclass(frozen=True)
class Drill:
    tool_number: int
    diameter_mm: float
    point_angle_deg: float
    spindle_rpm: int
    feed_mm_min: float
    # None => G81 straight drilling; a value => G83 peck drilling.
    peck_depth_mm: float | None


@dataclass(frozen=True)
class Mill:
    """A CENTRE-CUTTING end mill: the programs plunge straight down."""

    tool_number: int
    diameter_mm: float
    spindle_rpm: int
    feed_mm_min: float
    plunge_feed_mm_min: float
    step_down_mm: float
    # How deep below the part's top it may go before the holder is at risk.
    max_depth_mm: float


@dataclass(frozen=True)
class CamRequest:
    step_path: Path
    program_number: int
    # How far the full drill diameter goes past the bottom of a through hole.
    through_breakthrough_mm: float
    machine: MachineProfile
    drills: tuple[Drill, ...]
    mills: tuple[Mill, ...] = ()
    mill_pockets: bool = False
    mill_outline: bool = False
    # The person asking says nothing holds the part by its sides.
    outline_clear_of_clamps: bool = False


def _require(obj: dict, key: str, where: str):
    if key not in obj or obj[key] is None:
        raise RequestError(f"{where}.{key} is required and must not be null")
    return obj[key]


def _number(obj: dict, key: str, where: str, *, minimum: float, maximum: float | None = None) -> float:
    value = _require(obj, key, where)
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise RequestError(f"{where}.{key} must be a number, got {value!r}")
    if value < minimum or (maximum is not None and value > maximum):
        bound = f">= {minimum}" if maximum is None else f"in {minimum}..{maximum}"
        raise RequestError(f"{where}.{key} must be {bound}, got {value!r}")
    return float(value)


def _integer(obj: dict, key: str, where: str, *, minimum: int, maximum: int | None = None) -> int:
    value = _require(obj, key, where)
    if isinstance(value, bool) or not isinstance(value, int):
        raise RequestError(f"{where}.{key} must be an integer, got {value!r}")
    if value < minimum or (maximum is not None and value > maximum):
        bound = f">= {minimum}" if maximum is None else f"in {minimum}..{maximum}"
        raise RequestError(f"{where}.{key} must be {bound}, got {value!r}")
    return value


def parse_machine(raw: dict) -> MachineProfile:
    where = "machine"
    if not isinstance(raw, dict):
        raise RequestError("machine must be an object")
    name = _require(raw, "name", where)
    if not isinstance(name, str) or not name.strip():
        raise RequestError("machine.name must be a non-empty string")
    if "(" in name or ")" in name:
        # Fanuc comments are parenthesised; the post mangles nested parens.
        raise RequestError("machine.name must not contain parentheses")
    control = _require(raw, "control", where)
    if control not in SUPPORTED_CONTROLS:
        raise RequestError(f"machine.control must be one of {SUPPORTED_CONTROLS}, got {control!r}")
    return MachineProfile(
        name=name,
        control=control,
        max_spindle_rpm=_integer(raw, "max_spindle_rpm", where, minimum=1),
        clearance_above_part_mm=_number(raw, "clearance_above_part_mm", where, minimum=2.0),
    )


def parse_drill(raw: dict, index: int, machine: MachineProfile) -> Drill:
    where = f"drills[{index}]"
    if not isinstance(raw, dict):
        raise RequestError(f"{where} must be an object")
    peck = raw.get("peck_depth_mm")
    if peck is not None:
        if isinstance(peck, bool) or not isinstance(peck, (int, float)) or peck <= 0:
            raise RequestError(f"{where}.peck_depth_mm must be > 0 or null, got {peck!r}")
        peck = float(peck)
    rpm = _integer(raw, "spindle_rpm", where, minimum=1)
    if rpm > machine.max_spindle_rpm:
        raise RequestError(
            f"{where}.spindle_rpm {rpm} exceeds machine.max_spindle_rpm {machine.max_spindle_rpm}"
        )
    return Drill(
        tool_number=_integer(raw, "tool_number", where, minimum=1, maximum=999),
        diameter_mm=_number(raw, "diameter_mm", where, minimum=0.1),
        point_angle_deg=_number(raw, "point_angle_deg", where, minimum=60.0, maximum=180.0),
        spindle_rpm=rpm,
        feed_mm_min=_number(raw, "feed_mm_min", where, minimum=0.1),
        peck_depth_mm=peck,
    )


def parse_mill(raw: dict, index: int, machine: MachineProfile) -> Mill:
    where = f"mills[{index}]"
    if not isinstance(raw, dict):
        raise RequestError(f"{where} must be an object")
    rpm = _integer(raw, "spindle_rpm", where, minimum=1)
    if rpm > machine.max_spindle_rpm:
        raise RequestError(
            f"{where}.spindle_rpm {rpm} exceeds machine.max_spindle_rpm {machine.max_spindle_rpm}"
        )
    return Mill(
        tool_number=_integer(raw, "tool_number", where, minimum=1, maximum=999),
        diameter_mm=_number(raw, "diameter_mm", where, minimum=0.1),
        spindle_rpm=rpm,
        feed_mm_min=_number(raw, "feed_mm_min", where, minimum=0.1),
        plunge_feed_mm_min=_number(raw, "plunge_feed_mm_min", where, minimum=0.1),
        step_down_mm=_number(raw, "step_down_mm", where, minimum=0.05),
        max_depth_mm=_number(raw, "max_depth_mm", where, minimum=0.1),
    )


def _flag(raw: dict, key: str) -> bool:
    value = raw.get(key, False)
    if not isinstance(value, bool):
        raise RequestError(f"request.{key} must be true or false, got {value!r}")
    return value


def parse_request(raw: dict) -> CamRequest:
    if not isinstance(raw, dict):
        raise RequestError("request must be a JSON object")
    version = raw.get("schema_version")
    if version != SCHEMA_VERSION:
        raise RequestError(f"schema_version must be {SCHEMA_VERSION}, got {version!r}")
    step = _require(raw, "step_path", "request")
    if not isinstance(step, str) or not step.lower().endswith((".step", ".stp")):
        raise RequestError("request.step_path must be a .step or .stp path")
    machine = parse_machine(_require(raw, "machine", "request"))
    pockets, outline = _flag(raw, "mill_pockets"), _flag(raw, "mill_outline")
    clear = _flag(raw, "outline_clear_of_clamps")
    milling = pockets or outline
    drills_raw = _require(raw, "drills", "request")
    if not isinstance(drills_raw, list) or not (drills_raw or milling):
        raise RequestError("request.drills must be a non-empty list")
    mills_raw = raw.get("mills", [])
    if not isinstance(mills_raw, list):
        raise RequestError("request.mills must be a list")
    if milling and not mills_raw:
        raise RequestError("milling was asked for, but request.mills is empty")
    if outline and not clear:
        raise RequestError("the outline can be milled only when outline_clear_of_clamps is confirmed")
    mills = tuple(parse_mill(m, i, machine) for i, m in enumerate(mills_raw))
    drills = tuple(parse_drill(d, i, machine) for i, d in enumerate(drills_raw))
    numbers = [t.tool_number for t in (*drills, *mills)]
    if len(set(numbers)) != len(numbers):
        raise RequestError("request: tool_number values must be unique")
    diameters = [round(d.diameter_mm, 3) for d in drills]
    if len(set(diameters)) != len(diameters):
        raise RequestError("request.drills: two drills share a diameter; the match would be ambiguous")
    return CamRequest(
        step_path=Path(step),
        program_number=_integer(raw, "program_number", "request", minimum=O_NUMBER_MIN, maximum=O_NUMBER_MAX),
        through_breakthrough_mm=_number(raw, "through_breakthrough_mm", "request", minimum=0.2, maximum=5.0),
        machine=machine,
        drills=drills,
        mills=mills,
        mill_pockets=pockets,
        mill_outline=outline,
        outline_clear_of_clamps=clear,
    )
