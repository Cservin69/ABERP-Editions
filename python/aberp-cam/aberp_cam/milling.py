"""Pocket and outline milling (ADR-0129 P2b). Runs INSIDE FreeCAD.

Two fixed, reviewed operations and nothing else. A recess is milled only if
its geometry is exactly the kind this module understands: flat floor facing
+Z, vertical walls all the way round, nothing above the floor, and an end
mill that reaches every corner of it. Anything else is REPORTED as not
milled, with the reason. It never mills part of a feature (D3: never guess).
"""

from __future__ import annotations

# Area (mm2) a cutter may leave behind before we say it does not fit. Well
# under anything visible; above OCCT's offset noise.
_LEFT_BEHIND_MM2 = 0.05
_STEP_MM = 0.05
_TOL = 1e-6


def _is_vertical_wall(face):
    import Part

    s = face.Surface
    if isinstance(s, Part.Plane):
        return abs(s.Axis.z) < _TOL
    if isinstance(s, Part.Cylinder):
        return abs(abs(s.Axis.z) - 1.0) < _TOL
    return False


def left_behind_mm2(face, radius):
    """Area of `face` a cutter of this radius cannot reach when it stays
    inside the face: shrink by the radius, grow back, compare. Infinity when
    the cutter does not go in at all."""
    try:
        inner = face.makeOffset2D(-radius)
        back = inner.makeOffset2D(radius)
        return max(0.0, face.Area - back.Area)
    except Exception:  # OCCT: the offset collapsed
        return float("inf")


def left_outside_mm2(face, radius):
    """The same from outside: what a cutter going round `face` cannot reach."""
    try:
        back = face.makeOffset2D(radius).makeOffset2D(-radius)
        return max(0.0, back.Area - face.Area)
    except Exception:
        return float("inf")


class Recess:
    def __init__(self, name, index, floor, outline, walls, reason):
        self.name = name
        self.index = index
        self.floor = floor
        self.outline = outline  # floor with its inner wires filled
        self.walls = walls  # face names
        self.reason = reason  # None => a pocket we may mill

    @property
    def z(self):
        return self.floor.BoundBox.ZMax


def find_recesses(shape):
    """Every flat +Z face below the part top, with why it is not a pocket."""
    import FreeCAD
    import Part

    top = shape.BoundBox.ZMax
    out = []
    for i, f in enumerate(shape.Faces):
        if not isinstance(f.Surface, Part.Plane) or top - f.BoundBox.ZMax < 0.01:
            continue
        u0, u1, v0, v1 = f.ParameterRange
        if f.normalAt((u0 + u1) / 2, (v0 + v1) / 2).z < 1.0 - _TOL:
            continue
        outline = Part.Face(f.OuterWire)
        z = f.BoundBox.ZMax
        walls, reason = set(), None

        lifted = outline.copy()
        lifted.translate(FreeCAD.Vector(0, 0, 0.01))
        column = lifted.extrude(FreeCAD.Vector(0, 0, top - z + 1.0))
        if column.common(shape).Volume > 1e-3:
            reason = "there is material above its floor (an island or an overhang)"

        for edge in f.OuterWire.Edges:
            others = [g for g in shape.ancestorsOfType(edge, Part.Face) if not g.isSame(f)]
            if len(others) != 1 or not _is_vertical_wall(others[0]):
                reason = reason or "its walls are not vertical all round"
                continue
            walls.add(next(f"Face{j + 1}" for j, g in enumerate(shape.Faces) if g.isSame(others[0])))
            mid = (edge.FirstParameter + edge.LastParameter) / 2
            p, t = edge.valueAt(mid), edge.tangentAt(mid)
            side = FreeCAD.Vector(-t.y, t.x, 0) * _STEP_MM
            outs = [q for q in (p + side, p - side) if not outline.isInside(q, _TOL, True)]
            up = FreeCAD.Vector(0, 0, _STEP_MM)
            if not outs or not all(shape.isInside(q + up, _TOL, True) for q in outs):
                reason = reason or "it is open at the side"
        out.append(Recess(f"Face{i + 1}", i, f, outline, walls, reason))
    out.sort(key=lambda r: (-r.z, round(r.outline.CenterOfMass.x, 3), round(r.outline.CenterOfMass.y, 3)))
    return out


def choose_mill(mills, depth, left_behind):
    """The biggest end mill that is long enough and reaches everything."""
    for m in sorted(mills, key=lambda m: -m.diameter_mm):
        if m.max_depth_mm + _TOL >= depth and left_behind(m.diameter_mm / 2) <= _LEFT_BEHIND_MM2:
            return m
    return None


def round_diameter(shape, recess):
    """Diameter when every wall is one round bore, else None."""
    sizes = set()
    for w in recess.walls:
        s = shape.getElement(w).Surface
        if type(s).__name__ != "Cylinder":
            return None
        sizes.add((round(s.Radius * 2, 3), round(s.Center.x, 2), round(s.Center.y, 2)))
    return sizes.pop()[0] if len(sizes) == 1 else None


def plan_pockets(shape, mills, drill_diameters, enabled):
    """-> ([(recess, mill)], [not-milled report])."""
    top = shape.BoundBox.ZMax
    todo, skipped = [], []
    for r in find_recesses(shape):
        d = round_diameter(shape, r)
        if d is not None and r.reason is None and any(abs(d - x) <= 0.01 for x in drill_diameters):
            continue  # a flat-bottomed hole with a drill of its size: drilled
        mill, reason = None, r.reason
        if reason is None and not enabled:
            reason = "pocket milling was not chosen"
        if reason is None:
            mill = choose_mill(mills, top - r.z, lambda rad, r=r: left_behind_mm2(r.outline, rad))
            if mill is None:
                reason = "no end mill is long enough and small enough to clear its corners"
        if reason is None:
            todo.append((r, mill))
        else:
            c = r.outline.CenterOfMass
            skipped.append({"face": r.name, "x": round(c.x, 4), "y": round(c.y, 4), "z": round(r.z, 4), "reason": reason})
    return todo, skipped


def plan_outline(shape, mills):
    """-> the mill for the outside, or raises ValueError with the reason."""
    import FreeCAD
    import Part
    import TechDraw

    wire = TechDraw.findShapeOutline(shape, 1, FreeCAD.Vector(0, 0, 1))
    if wire is None or not wire.isClosed():
        raise ValueError("cannot find the part's outline")
    face = Part.Face(wire)
    mill = choose_mill(mills, shape.BoundBox.ZLength, lambda rad: left_outside_mm2(face, rad))
    if mill is None:
        raise ValueError("no end mill is long enough for the part's height and small enough for the outline's inside corners")
    return mill


def set_heights(op, *, start, final, safe, clearance, step_down, clear_expr):
    for prop in ("FinalDepth", "StartDepth", "ClearanceHeight", "SafeHeight", "StepDown"):
        clear_expr(op, prop)
    op.StartDepth = start
    op.FinalDepth = final
    op.ClearanceHeight = clearance
    op.SafeHeight = safe
    op.StepDown = step_down
