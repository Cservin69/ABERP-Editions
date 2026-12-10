import copy
import json
from pathlib import Path

import pytest

from aberp_cam import SCHEMA_VERSION
from aberp_cam.request import RequestError, parse_request

MACHINES = Path(__file__).resolve().parents[2] / "machines"

GOOD = {
    "schema_version": 2,
    "step_path": "/parts/plate.step",
    "program_number": 1001,
    "through_breakthrough_mm": 1.0,
    "machine": {"name": "TEST FANUC 3AX", "control": "fanuc", "max_spindle_rpm": 12000, "clearance_above_part_mm": 10},
    "drills": [
        {"tool_number": 5, "diameter_mm": 8.0, "point_angle_deg": 118, "spindle_rpm": 2000, "feed_mm_min": 120, "peck_depth_mm": None}
    ],
}


def bad(path, value):
    raw = copy.deepcopy(GOOD)
    node = raw
    for key in path[:-1]:
        node = node[key]
    node[path[-1]] = value
    return raw


def test_schema_version_literal_is_pinned():
    # Pinned on both sides of the wire; the Rust wrapper pins 1 too.
    assert SCHEMA_VERSION == 2


def test_good_request_parses():
    req = parse_request(GOOD)
    assert req.program_number == 1001
    assert req.drills[0].peck_depth_mm is None
    assert req.machine.max_spindle_rpm == 12000


@pytest.mark.parametrize(
    "path,value,message",
    [
        (("schema_version",), 1, "schema_version must be 2"),
        (("step_path",), "/parts/plate.stl", ".step or .stp"),
        (("program_number",), 0, "program_number must be in 1..9999"),
        (("program_number",), 10000, "program_number must be in 1..9999"),
        (("through_breakthrough_mm",), None, "through_breakthrough_mm is required"),
        (("machine", "control"), "haas", "machine.control must be one of"),
        (("machine", "max_spindle_rpm"), None, "max_spindle_rpm is required"),
        (("machine", "name"), "DMG (5X)", "must not contain parentheses"),
        (("drills",), [], "non-empty list"),
        (("drills", 0, "spindle_rpm"), 20000, "exceeds machine.max_spindle_rpm"),
        (("drills", 0, "peck_depth_mm"), 0, "peck_depth_mm must be > 0"),
        (("drills", 0, "tool_number"), True, "must be an integer"),
    ],
)
def test_bad_requests_are_refused(path, value, message):
    with pytest.raises(RequestError, match=message):
        parse_request(bad(path, value))


def test_duplicate_drill_diameter_is_ambiguous():
    raw = copy.deepcopy(GOOD)
    raw["drills"].append({**raw["drills"][0], "tool_number": 6})
    with pytest.raises(RequestError, match="share a diameter"):
        parse_request(raw)


def test_shipped_machine_profile_is_an_unverified_placeholder():
    """ADR-0129 D12: the DMG Mori profile ships conservative placeholder
    values marked unverified. Requests can be built from it; the release
    ceremony makes the dry run confirm the limits while it is unverified."""
    profile = json.loads((MACHINES / "dmg_mori_fanuc.json").read_text())
    assert profile.pop("verified") is False
    profile.pop("_comment")
    assert profile["max_spindle_rpm"] <= 12000
    assert profile["clearance_above_part_mm"] >= 25.0
    req = parse_request({**GOOD, "machine": profile})
    assert req.machine.max_spindle_rpm == profile["max_spindle_rpm"]
