"""End-to-end through the real FreeCAD build (ADR-0129 D3, F5).

Skips when no FreeCAD is installed (CI). Where it runs, the program for the
four-hole plate must be byte-identical to the reviewed golden for the pinned
FreeCAD build. A different build is a FAILURE, not a skip: upgrading FreeCAD
means re-running this, reviewing the new program, and moving the pin.
"""

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

PKG = Path(__file__).resolve().parents[2]
FIXTURE = PKG.parent / "aberp-cad-extract" / "aberp_cad_extract" / "tests" / "fixtures" / "plate_4_through_holes.step"
DEFAULT_FREECAD = "/Applications/FreeCAD.app/Contents/Resources/bin/freecadcmd"

PINNED_FREECAD = "27.1.0 20261209 (Git shallow)"
GOLDEN_SHA256 = "751e548140a43734959c22ee2e7137a31ce81eb7e23c80bdafe426b76e12d4a8"


def freecadcmd():
    path = os.environ.get("ABERP_FREECAD_CMD") or (DEFAULT_FREECAD if os.path.exists(DEFAULT_FREECAD) else shutil.which("freecadcmd"))
    if not path:
        pytest.skip("no FreeCAD installed (set ABERP_FREECAD_CMD)")
    return path


def run(tmp_path, request):
    out = tmp_path / "out"
    home = tmp_path / "fchome"
    out.mkdir()
    home.mkdir()
    req = tmp_path / "request.json"
    req.write_text(json.dumps(request))
    env = {**os.environ, "FREECAD_USER_HOME": str(home), "ABERP_CAM_REQUEST": str(req), "ABERP_CAM_OUT_DIR": str(out)}
    proc = subprocess.run([freecadcmd(), str(PKG / "freecad_entry.py")], env=env, capture_output=True, text=True, timeout=300)
    result = json.loads((out / "result.json").read_text())
    return proc.returncode, result, out


def request(**overrides):
    return {
        "schema_version": 1,
        "step_path": str(FIXTURE),
        "program_number": 1001,
        "through_breakthrough_mm": 1.0,
        "machine": {"name": "TEST FANUC 3AX", "control": "fanuc", "max_spindle_rpm": 12000, "clearance_above_part_mm": 10},
        "drills": [{"tool_number": 5, "diameter_mm": 8.0, "point_angle_deg": 118, "spindle_rpm": 2000, "feed_mm_min": 120, "peck_depth_mm": None}],
        **overrides,
    }


def test_plate_matches_the_reviewed_golden(tmp_path):
    code, result, out = run(tmp_path, request())
    assert result["freecad_version"] == PINNED_FREECAD, "FreeCAD build changed: review the new program and move the pin"
    assert code == 0 and result["ok"], result
    assert result["violations"] == []
    assert len(result["holes"]) == 4 and all(h["through"] for h in result["holes"])
    program = (out / "program.nc").read_text()
    assert "G81 X20.000 Y20.000 Z-3.403 F120.000 R14.000" in program
    assert result["program_sha256"] == GOLDEN_SHA256


def test_missing_drill_size_fails_the_job(tmp_path):
    drills = [{"tool_number": 5, "diameter_mm": 6.0, "point_angle_deg": 118, "spindle_rpm": 2000, "feed_mm_min": 120, "peck_depth_mm": None}]
    code, result, out = run(tmp_path, request(drills=drills))
    assert code == 2 and result["ok"] is False
    assert "no drill in the request for hole diameter(s) [8.0]" in result["error"]
    assert not (out / "program.nc").exists()


# Built by FreeCAD itself so the fixture is readable here: a 100x60x20 plate
# with two 8 mm deep recesses and a wall between them, one hole per recess.
TWO_RECESSES = """
import os
import Part
from FreeCAD import Vector as V

part = Part.makeBox(100, 60, 20)
for x in (10, 60):
    part = part.cut(Part.makeBox(30, 40, 8, V(x, 10, 12)))
    part = part.cut(Part.makeCylinder(4, 30, V(x + 15, 30, -5)))
part.exportStep(os.environ["ABERP_TEST_STEP"])
os._exit(0)
"""


def test_rapids_between_recessed_holes_clear_the_part_top(tmp_path):
    """The travel and R height is measured from the PART's top, not the
    hole's: holes in two recesses have a wall between them."""
    script, step = tmp_path / "make.py", tmp_path / "two.step"
    script.write_text(TWO_RECESSES)
    home = tmp_path / "mkhome"
    home.mkdir()
    env = {**os.environ, "FREECAD_USER_HOME": str(home), "ABERP_TEST_STEP": str(step)}
    subprocess.run([freecadcmd(), str(script)], env=env, capture_output=True, timeout=300, check=True)

    code, result, out = run(tmp_path, request(step_path=str(step)))
    assert code == 0 and result["ok"], result
    assert [h["z_top"] for h in result["holes"]] == [12.0, 12.0]
    program = (out / "program.nc").read_text()
    cycles = [ln for ln in program.splitlines() if ln.startswith("G81")]
    assert len(cycles) == 2 and all("R22.000" in ln for ln in cycles), program
    rapids = [float(w[1:]) for ln in program.splitlines() if ln.startswith("G0 ") for w in ln.split() if w[0] == "Z"]
    assert rapids and min(rapids) >= 22.0, program
