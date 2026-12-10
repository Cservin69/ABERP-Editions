"""Runs INSIDE FreeCAD (`freecadcmd freecad_entry.py`), never under a
plain Python. ADR-0129 P0: STEP -> drilling job -> Fanuc program.

Inputs come from the environment, not argv: freecadcmd treats every extra
argument as a file to open.

    ABERP_CAM_REQUEST   path to request.json (see aberp_cam.request)
    ABERP_CAM_OUT_DIR   existing, empty directory for the outputs

Outputs, all in ABERP_CAM_OUT_DIR:

    result.json   always written (ok true/false, schema_version, ...)
    program.nc    the posted program, when posting got that far
    job.FCStd     the FreeCAD job, for an engineer to open and inspect

The wrapper must start freecadcmd with FREECAD_USER_HOME pointing at a
directory of its own, so user add-ons and preferences cannot change the
output (an add-on in the user Mod folder is loaded by freecadcmd too).
"""

import hashlib
import json
import os
import sys
import traceback

from aberp_cam import SCHEMA_VERSION
from aberp_cam.fanuc_check import check_program
from aberp_cam.holes import HoleError, HoleFace, assign_drills, merge_faces, tip_z
from aberp_cam.request import RequestError, parse_request

# Probe this far below a bore's lowest point to ask "is there material
# under it?" Larger than any drill-point cone in scope (<= radius) + 1 mm.
_PROBE_EXTRA_MM = 1.0
_INSIDE_TOL = 1e-6


def _write_result(out_dir, payload):
    payload = {"schema_version": SCHEMA_VERSION, **payload}
    with open(os.path.join(out_dir, "result.json"), "w", encoding="utf-8") as f:
        json.dump(payload, f, indent=2, sort_keys=True)


def _freecad_version():
    import FreeCAD

    v = FreeCAD.Version()
    return f"{v[0]}.{v[1]}.{v[2]} {v[3]}".strip()


def _classify_through(shape, face, model_obj, face_name):
    """Two independent answers; disagreement fails the job (never guess)."""
    import FreeCAD
    from Path.Base import Drillable

    surf = face.Surface
    bottom = face.BoundBox.ZMin
    probe = FreeCAD.Vector(surf.Center.x, surf.Center.y, bottom - surf.Radius - _PROBE_EXTRA_MM)
    material_below = shape.isInside(probe, _INSIDE_TOL, True)
    ours = not material_below
    theirs_blind = Drillable.isBlind(model_obj, face_name)
    if theirs_blind is None:
        raise HoleError(f"{face_name}: FreeCAD could not classify the hole")
    if ours == bool(theirs_blind):
        raise HoleError(
            f"{face_name} at X{surf.Center.x:.3f} Y{surf.Center.y:.3f}: cannot tell through from blind "
            "(geometry and FreeCAD disagree, e.g. a hole that exits into a pocket)"
        )
    return ours


def _refuse_countersinks(shape, holes):
    """A cone on a hole's axis is a countersink or chamfer this slice does
    not cut. Drilling the bore alone would hand the operator a program
    that looks complete and is not, so the job fails instead."""
    from aberp_cam.holes import POSITION_TOL_MM

    for face in shape.Faces:
        if type(face.Surface).__name__ != "Cone":
            continue
        apex = face.Surface.Apex
        axis = face.Surface.Axis
        if abs(abs(axis.z) - 1.0) > 1e-6:
            continue
        for h in holes:
            if abs(apex.x - h.x) <= POSITION_TOL_MM and abs(apex.y - h.y) <= POSITION_TOL_MM:
                raise HoleError(
                    f"hole at X{h.x:.3f} Y{h.y:.3f} has a countersink or chamfer; "
                    "that is not machined in this slice"
                )


def _bores_not_drilled(shape, drilled_faces):
    """Concave cylinders (bores) that are NOT drilled from the top: side
    holes, holes from below, pockets with round walls. Reported in
    result.json so nobody mistakes the program for the whole part."""
    out = []
    for i, face in enumerate(shape.Faces):
        name = f"Face{i + 1}"
        if name in drilled_faces or type(face.Surface).__name__ != "Cylinder":
            continue
        if face.Volume > 0:  # convex: an outside diameter, not a bore
            continue
        c, a = face.Surface.Center, face.Surface.Axis
        out.append(
            {
                "face": name,
                "diameter_mm": round(face.Surface.Radius * 2.0, 4),
                "x": round(c.x, 4),
                "y": round(c.y, 4),
                "z": round(c.z, 4),
                "axis": [round(a.x, 4), round(a.y, 4), round(a.z, 4)],
            }
        )
    return out


def _fanuc_machine(profile):
    import Constants
    from Machine.models.machine import Machine, OutputUnits, Toolhead, ToolheadType

    m = Machine.create_3axis_config()
    m.name = profile.name
    m.output.units = OutputUnits.METRIC
    # No wall-clock header: the same request must give the same bytes.
    m.output.output_header = False
    m.output.comments.enabled = True
    m.processing.tool_change_format = Constants.ToolChangeFormat.M6_T
    m.toolheads = [
        Toolhead(
            name="Spindle",
            toolhead_type=ToolheadType.ROTARY,
            min_rpm=0,
            max_rpm=profile.max_spindle_rpm,
            max_power_kw=1.0,  # not used by the post; the API requires a value
        )
    ]
    return m


def _clear_expr(obj, prop):
    try:
        obj.setExpression(prop, None)
    except Exception:
        pass


def run(request_path, out_dir):
    import FreeCAD
    import Part
    from Path.Base import Drillable
    from Path.Main.Job import Create as CreateJob
    from Path.Op.Drilling import Create as CreateDrilling
    from Path.Post.Processor import PostProcessorFactory
    from Path.Tool.Bit import ToolBit
    from Path.Tool.Controller import Create as CreateTC

    with open(request_path, encoding="utf-8") as f:
        req = parse_request(json.load(f))
    if not req.step_path.is_file():
        raise RequestError(f"step_path does not exist: {req.step_path}")

    doc = FreeCAD.newDocument("AberpCam")
    shape = Part.read(str(req.step_path))
    if len(shape.Solids) != 1:
        raise HoleError(f"the STEP file holds {len(shape.Solids)} solids; exactly one is required")
    part = doc.addObject("Part::Feature", "Part")
    part.Shape = shape
    doc.recompute()

    job = CreateJob("Job", [part], None)
    doc.recompute()
    model = job.Model.Group[0]
    mshape = model.Shape

    # One flat top setup: holes whose axis is +Z only. Anything else on the
    # part is reported, not drilled.
    targets = Drillable.getDrillableTargets(model, None, FreeCAD.Vector(0, 0, 1))
    faces = []
    for _, name in targets:
        face = mshape.getElement(name)
        faces.append(
            HoleFace(
                face=name,
                x=face.Surface.Center.x,
                y=face.Surface.Center.y,
                diameter_mm=face.Surface.Radius * 2.0,
                z_top=face.BoundBox.ZMax,
                z_bottom=face.BoundBox.ZMin,
                through=_classify_through(mshape, face, model, name),
            )
        )
    holes = merge_faces(faces)
    _refuse_countersinks(mshape, holes)
    not_drilled = _bores_not_drilled(mshape, {f.face for f in faces})
    if not holes:
        raise HoleError("no holes drillable from the top (+Z) were found")
    by_tool = assign_drills(holes, req.drills)
    drills = {d.tool_number: d for d in req.drills}

    part_top = mshape.BoundBox.ZMax
    controllers = []
    report = []
    for tool_number in sorted(by_tool):
        d = drills[tool_number]
        bit = ToolBit.from_dict(
            {
                "version": 2,
                "name": f"Drill D{d.diameter_mm:g}",
                "shape": "drill",
                "attribute": {},
                "parameter": {"Diameter": f"{d.diameter_mm} mm", "TipAngle": f"{d.point_angle_deg} deg"},
            }
        )
        tool = bit.attach_to_doc(doc=doc)
        tc = CreateTC(f"TC_T{tool_number}")
        tc.Tool = tool
        tc.ToolNumber = tool_number
        tc.SpindleSpeed = float(d.spindle_rpm)
        tc.HorizFeed = d.feed_mm_min / 60.0  # FreeCAD stores mm/s
        tc.VertFeed = d.feed_mm_min / 60.0
        controllers.append(tc)

        # One operation per distinct final depth: a Drilling op has ONE
        # FinalDepth, so holes of different depths must never share one.
        groups = {}
        for h in by_tool[tool_number]:
            z = tip_z(
                hole_bottom_z=h.z_bottom,
                through=h.through,
                diameter_mm=d.diameter_mm,
                point_angle_deg=d.point_angle_deg,
                breakthrough_mm=req.through_breakthrough_mm,
            )
            if not h.through:
                below = FreeCAD.Vector(h.x, h.y, z - _PROBE_EXTRA_MM)
                if not mshape.isInside(below, _INSIDE_TOL, True):
                    raise HoleError(
                        f"blind hole at X{h.x:.3f} Y{h.y:.3f}: the drill point would break through "
                        "(less than a tip length + 1 mm of material under it)"
                    )
            groups.setdefault((round(z, 4), round(h.z_top, 4)), []).append(h)

        for (z, top), group in sorted(groups.items()):
            op = CreateDrilling(f"Drill_T{tool_number}_Z{z:g}", parentJob=job)
            op.ToolController = tc
            op.Base = [(model, [name for h in group for name in h.faces])]
            op.ExtraOffset = "None"  # depth is ours, in FinalDepth (tip_z)
            for prop in ("FinalDepth", "StartDepth", "ClearanceHeight", "SafeHeight"):
                _clear_expr(op, prop)
            op.StartDepth = top
            op.FinalDepth = z
            op.ClearanceHeight = part_top + req.machine.clearance_above_part_mm
            # Travel and R height come from the PART's top, never the hole's:
            # FreeCAD does not check the traverse between holes, and two holes
            # in separate recesses have a wall between them (ADR-0129 D24).
            op.SafeHeight = min(part_top + 2.0, op.ClearanceHeight.Value)
            if d.peck_depth_mm is not None:
                op.PeckEnabled = True
                op.PeckDepth = d.peck_depth_mm
            for h in group:
                report.append(
                    {
                        "x": round(h.x, 4),
                        "y": round(h.y, 4),
                        "diameter_mm": round(h.diameter_mm, 4),
                        "through": h.through,
                        "tool_number": tool_number,
                        "z_top": round(h.z_top, 4),
                        "tip_z": z,
                    }
                )
    job.Tools.Group = controllers
    doc.recompute()

    post = PostProcessorFactory.get_post_processor(job, req.machine.control)
    if not hasattr(post, "apply_configuration_bundle"):
        raise RuntimeError(f"the '{req.machine.control}' post did not load: {post!r}")
    machine = _fanuc_machine(req.machine)
    machine.postprocessor_properties["program_number"] = req.program_number
    post._machine = machine
    post.apply_configuration_bundle()
    sections = post.export2()
    program = "".join(g for _, g in sections if g)

    program_path = os.path.join(out_dir, "program.nc")
    with open(program_path, "w", encoding="ascii", newline="\n") as f:
        f.write(program)
    doc.saveAs(os.path.join(out_dir, "job.FCStd"))

    violations = check_program(program, program_number=req.program_number)
    report.sort(key=lambda r: (r["tool_number"], r["x"], r["y"]))
    _write_result(
        out_dir,
        {
            "ok": not violations,
            "error": None,
            "freecad_version": _freecad_version(),
            "program_number": req.program_number,
            "program_file": "program.nc",
            "program_sha256": hashlib.sha256(program.encode("ascii")).hexdigest(),
            "holes": report,
            "bores_not_drilled": not_drilled,
            "violations": violations,
        },
    )
    return 0 if not violations else 3


def main():
    out_dir = os.environ.get("ABERP_CAM_OUT_DIR")
    request_path = os.environ.get("ABERP_CAM_REQUEST")
    if not out_dir or not os.path.isdir(out_dir) or not request_path:
        sys.stderr.write("ABERP_CAM_OUT_DIR (existing dir) and ABERP_CAM_REQUEST are required\n")
        return 64
    try:
        return run(request_path, out_dir)
    except (RequestError, HoleError) as e:
        _write_result(out_dir, {"ok": False, "error": f"{type(e).__name__}: {e}", "violations": []})
        return 2
    except Exception as e:  # FreeCAD / OCCT failure: keep the traceback for the engineer
        _write_result(
            out_dir,
            {"ok": False, "error": f"{type(e).__name__}: {e}", "traceback": traceback.format_exc(), "violations": []},
        )
        return 1


# freecadcmd runs this file as a script; os._exit so the exit code reaches
# the caller (freecadcmd otherwise exits 0 after the script).
def entrypoint():
    """Called by `freecad_entry.py`. freecadcmd does not run a script as
    `__main__`, and exits 0 after it, so the exit code is forced here."""
    code = main()
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(code)
