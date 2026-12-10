"""P2b milling through the real FreeCAD build. Skips without FreeCAD."""

import os
import re
import subprocess

import pytest

from aberp_cam.tests.test_freecad_golden import freecadcmd, request, run

# Parts are built by FreeCAD so each one is readable here.
PRELUDE = """
import os, Part
from FreeCAD import Vector as V
def rounded(x, y, w, l, h, z, r):
    b = Part.makeBox(w, l, h, V(x, y, z))
    return b.makeFillet(r, [e for e in b.Edges if abs(e.BoundBox.ZLength - h) < 1e-6])
part = Part.makeBox(100, 60, 20)
"""
FINISH = """
part.exportStep(os.environ["ABERP_TEST_STEP"])
os._exit(0)
"""
POCKET = "part = part.cut(rounded(30, 15, 40, 30, 8, 12, 5))\n"


def make(tmp_path, body):
    script, step, home = tmp_path / "make.py", tmp_path / "part.step", tmp_path / "mkhome"
    script.write_text(PRELUDE + body + FINISH)
    home.mkdir()
    env = {**os.environ, "FREECAD_USER_HOME": str(home), "ABERP_TEST_STEP": str(step)}
    subprocess.run([freecadcmd(), str(script)], env=env, capture_output=True, timeout=300, check=True)
    return step


def mill(n=3, d=8.0, depth=25.0):
    return {"tool_number": n, "diameter_mm": d, "spindle_rpm": 4000, "feed_mm_min": 600,
            "plunge_feed_mm_min": 180, "step_down_mm": 4, "max_depth_mm": depth}


def go(tmp_path, body, **kw):
    base = {"drills": [], "mills": [mill()], "mill_pockets": True}
    code, result, out = run(tmp_path, request(step_path=str(make(tmp_path, body)), **{**base, **kw}))
    nc = out / "program.nc"
    return code, result, nc.read_text() if nc.exists() else ""


def cut_points(nc):
    """(x, y, z) of every cutting block's end point."""
    out = []
    for ln in nc.splitlines():
        if re.match(r"G[123] ", ln):
            w = {a: float(b) for a, b in re.findall(r"([XYZ])(-?[\d.]+)", ln)}
            if {"X", "Y", "Z"} <= w.keys():
                out.append((w["X"], w["Y"], w["Z"]))
    return out


def test_pocket_is_cleared_to_its_floor_and_never_past_its_walls(tmp_path):
    code, result, nc = go(tmp_path, POCKET)
    assert code == 0 and result["ok"], result
    assert [(m["kind"], m["tool_number"], m["z_bottom"]) for m in result["milled"]] == [("pocket", 3, 12.0)]
    assert result["not_milled"] == [] and result["bores_not_drilled"] == []
    pts = cut_points(nc)
    assert min(p[2] for p in pts) == 12.0
    # D8 in a 30..70 x 15..45 pocket: the centre stays 4 mm inside.
    assert min(p[0] for p in pts) >= 33.999 and max(p[0] for p in pts) <= 66.001
    assert min(p[1] for p in pts) >= 18.999 and max(p[1] for p in pts) <= 41.001


def test_a_hole_in_the_floor_is_drilled_after_the_pocket(tmp_path):
    drills = request()["drills"]
    code, result, nc = go(tmp_path, POCKET + "part = part.cut(Part.makeCylinder(4, 30, V(50, 30, -5)))\n", drills=drills)
    assert code == 0 and result["ok"], result
    assert len(result["milled"]) == 1 and len(result["holes"]) == 1
    assert nc.index("M6 T3") < nc.index("M6 T5")
    assert "R22.000" in nc


def test_counterbore_is_milled_then_drilled(tmp_path):
    body = ("part = part.cut(Part.makeCylinder(15, 10, V(50, 30, 14)))\n"
            "part = part.cut(Part.makeCylinder(4, 30, V(50, 30, -5)))\n")
    code, result, _ = go(tmp_path, body, drills=request()["drills"])
    assert code == 0 and result["ok"], result
    assert [m["z_bottom"] for m in result["milled"]] == [14.0] and len(result["holes"]) == 1


@pytest.mark.parametrize(
    "body,kw,reason",
    [
        ("part = part.cut(Part.makeBox(40, 30, 8, V(30, 15, 12)))\n", {}, "no end mill"),  # sharp corners
        (POCKET, {"mills": [mill(d=12.0)]}, "no end mill"),  # bigger than the corners
        (POCKET, {"mills": [mill(depth=7.0)]}, "no end mill"),  # too short
        ("part = part.cut(Part.makeBox(40, 60, 8, V(30, 0, 12)))\n", {}, "open at the side"),
        (POCKET + "part = part.fuse(Part.makeCylinder(5, 8, V(50, 30, 12)))\n", {}, "above its floor"),
        (POCKET, {"mill_pockets": False}, "not chosen"),
    ],
    ids=["sharp-corners", "cutter-too-big", "cutter-too-short", "open-slot", "island", "not-asked"],
)
def test_recesses_it_must_not_mill_are_reported(tmp_path, body, kw, reason):
    # One ordinary hole, so there is something to make a program of.
    hole = "part = part.cut(Part.makeCylinder(4, 30, V(10, 10, -5)))\n"
    code, result, _ = go(tmp_path, body + hole, drills=request()["drills"], **kw)
    assert code == 0 and result["ok"], result
    assert result["milled"] == []
    assert any(reason in n["reason"] for n in result["not_milled"]), result["not_milled"]


def test_outline_stays_outside_the_part_and_stops_at_its_bottom(tmp_path):
    code, result, nc = go(tmp_path, "", mill_pockets=False, mill_outline=True, outline_clear_of_clamps=True)
    assert code == 0 and result["ok"], result
    assert [m["kind"] for m in result["milled"]] == ["outline"]
    pts = cut_points(nc)
    assert min(p[2] for p in pts) == 0.0
    assert all(not (-3.99 < x < 103.99 and -3.99 < y < 63.99) or (x <= 0 or x >= 100 or y <= 0 or y >= 60) for x, y, _ in pts)
    assert min(p[0] for p in pts) == -4.0 and max(p[1] for p in pts) == 64.0


def test_outline_refuses_a_cutter_shorter_than_the_part(tmp_path):
    code, result, _ = go(tmp_path, "", mills=[mill(depth=19.0)], mill_outline=True, outline_clear_of_clamps=True)
    assert code == 2 and "outline: no end mill" in result["error"]


def test_nothing_to_cut_is_refused(tmp_path):
    code, result, _ = go(tmp_path, "")
    assert code == 2 and "nothing to drill or mill" in result["error"]
