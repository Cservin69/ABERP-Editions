# aberp-cam — FreeCAD CAM runner (ADR-0129)

Turns a STEP part and a request into a **draft** Fanuc drilling program,
using FreeCAD's CAM workbench headless. Defense edition only. Called from
Rust through `crates/aberp-cam-wrapper`; nothing here talks to an LLM or an
MCP server.

```text
request.json ─▶ freecadcmd freecad_entry.py ─▶ result.json + program.nc + job.FCStd
```

| Module | Runs under | What it does |
|---|---|---|
| `aberp_cam/request.py` | any Python | parses and checks the request; every machine and tool value is required |
| `aberp_cam/holes.py` | any Python | merges split bore faces, refuses stepped holes, matches drills by exact diameter, computes the drill-tip Z |
| `aberp_cam/fanuc_check.py` | any Python | checks the posted program (`%`, O number, `M30`, `G43` with Z and H, cycles with Z/R/F, `G80`) |
| `aberp_cam/fc_runner.py` | FreeCAD only | loads the STEP, finds top-side holes, builds one drilling op per tool and depth, posts with a Fanuc machine definition |
| `freecad_entry.py` | FreeCAD only | the script `freecadcmd` runs |

P0 drills holes on one flat top setup. It **refuses** rather than guesses:
a hole with no drill of its exact size, a stepped hole, a countersink or
chamfer, a hole it cannot classify as through or blind, a blind hole whose
drill point would break through. Bores it does not drill are listed in
`result.json` under `bores_not_drilled`.

The DMG Mori profile in `machines/` holds conservative placeholder values
marked `"verified": false` (ADR-0129 D12): 8 000 rpm and 25 mm clearance.
While it is unverified, every dry run must confirm the limits on the
control before a program can be released. Enter the real values and set
`verified` to true together. The runner still refuses a null.

## Tests

```bash
python3 -m venv .venv && .venv/bin/pip install -e '.[dev]'
.venv/bin/python -m pytest -rs
```

`test_freecad_golden.py` runs the real FreeCAD build when installed
(`ABERP_FREECAD_CMD`, else the default macOS path) and checks the program
for `plate_4_through_holes.step` byte for byte against the reviewed golden.
A different FreeCAD build fails it on purpose: review the new program, then
move the pin here and in `crates/aberp-cam-wrapper/tests/runner.rs`.
