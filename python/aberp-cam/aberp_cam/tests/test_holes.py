import math

import pytest

from aberp_cam.holes import HoleError, HoleFace, assign_drills, merge_faces, tip_length_mm, tip_z
from aberp_cam.request import Drill


def face(name, x, y, d=8.0, top=12.0, bottom=0.0, through=True):
    return HoleFace(face=name, x=x, y=y, diameter_mm=d, z_top=top, z_bottom=bottom, through=through)


def drill(n, d):
    return Drill(tool_number=n, diameter_mm=d, point_angle_deg=118, spindle_rpm=2000, feed_mm_min=120, peck_depth_mm=None)


def test_split_faces_of_one_bore_merge_into_one_hole():
    holes = merge_faces([face("Face7", 20, 20, top=12, bottom=6), face("Face8", 20, 20, top=6, bottom=0)])
    assert len(holes) == 1
    assert holes[0].faces == ("Face7", "Face8")
    assert (holes[0].z_top, holes[0].z_bottom) == (12, 0)


def test_stepped_hole_is_refused():
    with pytest.raises(HoleError, match="stepped hole"):
        merge_faces([face("Face7", 20, 20, d=12), face("Face8", 20, 20, d=8)])


def test_faces_disagreeing_on_through_are_refused():
    with pytest.raises(HoleError, match="disagree"):
        merge_faces([face("Face7", 20, 20, through=True), face("Face8", 20, 20, through=False)])


def test_hole_order_is_independent_of_face_order():
    a = merge_faces([face("Face1", 80, 20), face("Face2", 20, 40), face("Face3", 20, 20)])
    b = merge_faces([face("Face3", 20, 20), face("Face1", 80, 20), face("Face2", 20, 40)])
    assert [(h.x, h.y) for h in a] == [(h.x, h.y) for h in b] == [(20, 20), (20, 40), (80, 20)]


def test_no_nearest_size_drill():
    holes = merge_faces([face("Face1", 0, 0, d=8.5)])
    with pytest.raises(HoleError, match=r"no drill in the request for hole diameter\(s\) \[8.5\]"):
        assign_drills(holes, (drill(1, 8.0),))


def test_drills_assigned_by_exact_diameter():
    holes = merge_faces([face("Face1", 0, 0, d=8.0), face("Face2", 10, 0, d=5.0)])
    by_tool = assign_drills(holes, (drill(1, 8.0), drill(2, 5.0)))
    assert [h.x for h in by_tool[1]] == [0] and [h.x for h in by_tool[2]] == [10]


def test_tip_length_118_degree_drill():
    assert tip_length_mm(8.0, 118) == pytest.approx(4.0 / math.tan(math.radians(59)))
    assert tip_length_mm(8.0, 180) == 0.0


def test_through_hole_breaks_through_by_full_diameter():
    """ADR-0129 F3: FreeCAD's default stops the tip at the bottom face."""
    z = tip_z(hole_bottom_z=0.0, through=True, diameter_mm=8.0, point_angle_deg=118, breakthrough_mm=1.0)
    assert z == pytest.approx(-1.0 - tip_length_mm(8.0, 118))
    assert round(z, 3) == -3.403


def test_blind_hole_full_diameter_reaches_the_bottom():
    z = tip_z(hole_bottom_z=15.0, through=False, diameter_mm=8.0, point_angle_deg=118, breakthrough_mm=1.0)
    assert z == pytest.approx(15.0 - tip_length_mm(8.0, 118))
