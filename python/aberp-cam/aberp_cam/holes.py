"""Pure hole bookkeeping: matching holes to drills and merging split faces.

FreeCAD hands back one target per cylindrical FACE. A drilled hole is often
two faces (split at a seam) or a stack of faces (a counterbore). Drilling
each face separately would drill the same hole twice; drilling a stepped
hole with one drill would leave the step undone. P0 merges faces that share
an axis and diameter, and refuses a hole that steps (ADR-0129 D3: never
guess). Kept free of FreeCAD so it is unit-tested directly.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

from aberp_cam.request import Drill

# Positions and diameters coming out of OCCT are floats; anything closer
# than this is the same hole / the same size.
POSITION_TOL_MM = 0.01
DIAMETER_TOL_MM = 0.01


class HoleError(ValueError):
    """The part has a hole this slice must not drill. Never retried."""


@dataclass(frozen=True)
class HoleFace:
    face: str  # FreeCAD sub-element name, e.g. "Face7"
    x: float
    y: float
    diameter_mm: float
    z_top: float
    z_bottom: float
    through: bool


@dataclass(frozen=True)
class Hole:
    faces: tuple[str, ...]
    x: float
    y: float
    diameter_mm: float
    z_top: float
    z_bottom: float
    through: bool


def merge_faces(faces: list[HoleFace]) -> list[Hole]:
    """Group faces by XY axis position. Same axis, same diameter => one hole.
    Same axis, different diameters => a stepped hole => HoleError."""
    groups: list[list[HoleFace]] = []
    for f in faces:
        for g in groups:
            if abs(g[0].x - f.x) <= POSITION_TOL_MM and abs(g[0].y - f.y) <= POSITION_TOL_MM:
                g.append(f)
                break
        else:
            groups.append([f])

    holes = []
    for g in groups:
        sizes = sorted({round(f.diameter_mm, 3) for f in g})
        if sizes[-1] - sizes[0] > DIAMETER_TOL_MM:
            raise HoleError(
                f"stepped hole at X{g[0].x:.3f} Y{g[0].y:.3f} (diameters {sizes}); "
                "counterbores and steps are not drilled in this slice"
            )
        holes.append(
            Hole(
                faces=tuple(f.face for f in g),
                x=g[0].x,
                y=g[0].y,
                diameter_mm=g[0].diameter_mm,
                z_top=max(f.z_top for f in g),
                z_bottom=min(f.z_bottom for f in g),
                through=_one_verdict(g),
            )
        )
    # Deterministic order, independent of OCCT's face order.
    holes.sort(key=lambda h: (round(h.x, 3), round(h.y, 3)))
    return holes


def _one_verdict(group: list[HoleFace]) -> bool:
    verdicts = {f.through for f in group}
    if len(verdicts) != 1:
        raise HoleError(
            f"hole at X{group[0].x:.3f} Y{group[0].y:.3f}: its faces disagree on through vs blind"
        )
    return verdicts.pop()


def assign_drills(holes: list[Hole], drills: tuple[Drill, ...]) -> dict[int, list[Hole]]:
    """Each hole needs a drill of its exact diameter. No nearest-size guess:
    an 8.5 hole drilled with an 8.0 drill is a scrapped part."""
    by_tool: dict[int, list[Hole]] = {}
    missing = []
    for h in holes:
        match = [d for d in drills if abs(d.diameter_mm - h.diameter_mm) <= DIAMETER_TOL_MM]
        if not match:
            missing.append(round(h.diameter_mm, 3))
            continue
        by_tool.setdefault(match[0].tool_number, []).append(h)
    if missing:
        raise HoleError(f"no drill in the request for hole diameter(s) {sorted(set(missing))} mm")
    return by_tool


def tip_length_mm(diameter_mm: float, point_angle_deg: float) -> float:
    """Axial length of a drill's point: (d/2) / tan(angle/2). 0 for a flat
    (180 degree) drill."""
    if point_angle_deg >= 180.0:
        return 0.0
    return (diameter_mm / 2.0) / math.tan(math.radians(point_angle_deg / 2.0))


def tip_z(*, hole_bottom_z: float, through: bool, diameter_mm: float, point_angle_deg: float,
          breakthrough_mm: float) -> float:
    """Z of the drill TIP at full depth (what a Fanuc G81/G83 Z word means).

    - Blind: the full diameter reaches the modelled bottom of the bore, so
      the tip sits one tip length lower (the cone the drill leaves).
    - Through: the full diameter clears the bottom face by breakthrough_mm.

    FreeCAD's default puts the tip at the bottom face, which leaves a through
    hole un-broken-through by a full tip length (ADR-0129 F3).
    """
    tip = tip_length_mm(diameter_mm, point_angle_deg)
    if through:
        return hole_bottom_z - breakthrough_mm - tip
    return hole_bottom_z - tip
