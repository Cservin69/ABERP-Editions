# ADR-0129 — FreeCAD CAM as the Defense toolpath engine (P0: drilling, Fanuc)

- **Status:** Proposed (2026-12-09). Decisions D1, D2, D5 confirmed by Ervin
  on 2026-12-09 in the CAD/CAM design proposal; D4 delegated by Ervin the
  same day ("I accept your educated decision") and written below.
- **Deciders:** Ervin
- **Supersedes:** ADR-0112 **Part D** (in-house toolpath roadmap). Fills the
  storage half of ADR-0014 in P1 (not in this slice).
- **Related:** ADR-0093 (edition saw-off, capability-gate pattern), ADR-0083
  (CAD encryption at rest), ADR-0112 Parts A–C (STEP-only pipeline, located
  holes, drilling cost model), ADR-0117 (clearance), ADR-0077 (CUI markings),
  ADR-0073 (e-signature ceremony), ADR-0060 (MES / MTConnect).
- **Scope guard:** Defense only. Portable stays frozen and unmoved; the live
  `ABERP.git` line is never touched and never a build target.

## Context

ADR-0112 Part D sketched an in-house CAM kernel (drilling → 2.5D →
verification → per-controller posts) and asked for a dedicated ADR stating
the liability posture before anything past D-0 started. Rather than build a
CAM kernel, Ervin chose (2026-12-09) to use **FreeCAD's CAM workbench** as the
toolpath engine, with SolidCraft as the design tool and STEP as the handoff.

Facts verified on the Mac Studio, 2026-12-09, FreeCAD weekly-2026.12.09
(`27.1.0`, Git 20261209, arm64), driving `freecadcmd` headless against this
repo's `plate_4_through_holes.step` fixture:

- **F1 — Drilling works headless.** `Path.Base.Drillable.getDrillableTargets`
  finds the four Ø8 through holes; `Path.Op.Drilling` emits four `G81` cycles.
- **F2 — The machine-based `fanuc` post needs a machine definition.** Without
  one (`job.Machine` unset, the headless default) the post still "succeeds"
  but writes a program with **no `%` tape marks, no `O` number, no `M30`, and
  a bare `G43 H1` block** — a block a Fanuc executes as an incremental Z move
  by the offset. With `Machine.create_3axis_config()` + M6-T tool change the
  same job posts correctly (`%`, `O1001`, `G0 G43 Z18.000 H1`, `M30`, `%`).
  A post that degrades silently is the worst failure class for this code.
- **F3 — Through holes stop at the tip.** With `ExtraOffset = None`, a 12 mm
  through hole is drilled to `Z0.000`: the drill **point** reaches the
  bottom face, the full diameter does not. Through holes need
  `ExtraOffset = "Tool Tip"` (or more); blind holes must stay `None`.
- **F4 — The job's `PostProcessor` enum does not list the machine-based
  posts**, so the post must be resolved through `PostProcessorFactory` by
  name rather than set on the job.
- **F5 — FreeCAD's CAM API moves between weekly builds** (1.1 → dev changed
  incompatibly; the freecad-mcp project tracks the latest weekly).

The shop's machines are **DMG Mori with Fanuc controls** (chosen to match the
robots), so the first and only post in this slice is Fanuc.

## Decision

**D1 — FreeCAD CAM replaces the in-house toolpath kernel.** ABERP drives
FreeCAD; it does not generate toolpaths itself. ADR-0112 Part D is
superseded. This includes drilling cycles (no split where ABERP keeps writing
its own drilling code).

**D2 — Narrow waist, no LLM, no MCP at runtime.** The server calls
`freecadcmd` with a fixed runner script (`python/aberp-cam`), a JSON request
and an output directory. The runner writes `program.nc`, `job.FCStd` and
`result.json`. The Rust side is `crates/aberp-cam-wrapper`, the same shape as
`aberp-cad-extract-wrapper` but with files instead of stdout (no pipe-size
limit, nothing parsed from a log). The SolidCraft and FreeCAD MCPs are desk
tools for an engineer; nothing in this tree calls them.

**D3 — Fail closed on every finding above.**

- The runner **refuses to post without a machine profile** (F2) and builds
  the Fanuc machine from it; every machine value is explicit, none defaults.
- Through vs blind is decided per hole from geometry, and through holes get
  `ExtraOffset = "Tool Tip"` (F3). A hole the runner cannot classify fails
  the job; it is never guessed.
- The runner checks its own output with `aberp_cam.fanuc_check` (pure
  Python, unit-tested): `%` first and last, an `O` number, `M30` before the
  closing `%`, no `G43` without a `Z` word, every canned cycle carries
  `Z`, `R` and `F`, a `G80` closes every cycle run, every `T` used has a
  matching `H`. Any violation fails the job; the program is still written
  for diagnosis but `result.json` says `ok: false`.
- The wrapper **re-hashes `program.nc`** and refuses a result whose SHA-256
  differs from the runner's, and refuses any result whose FreeCAD version is
  not the pinned one (F5). Upgrading FreeCAD is a deliberate change of the
  pin plus a re-run of the golden test.

**D4 — Draft until signed, then proven on the first part (built in P1).**
Every program the runner makes is a **draft**. Nothing in this slice can
release, store or send a program. The release rule P1 builds:

1. **Who signs.** A named person whose `DigitalId.scope` holds the new
   clearance token `cam-release`, checked through ADR-0117 `authorize`. In
   the single-operator pilot that is Ervin. No service identity
   (ADR-0088) ever holds it: a program is never released by software.
2. **What they sign.** The ADR-0073 e-signature ceremony over one record:
   program SHA-256, part revision, machine, FreeCAD build, tool list with
   T/H numbers, and the dry-run record below. Any change to the program,
   however small, is a new SHA-256 and therefore a new draft and a new
   signature; a release never carries over.
3. **Dry run before signing.** Recorded on the target machine by the
   signer: program checked in the control's graphic simulation, then run
   with the work offset raised (air cut) in single block with rapid and
   feed override reduced, tool lengths verified against the tool list.
   The record names who did it, when, and on which machine.
4. **First article before production.** A released program is
   `released-first-article` until the first part passes inspection (the
   existing QC / probe path, ADR-0092 / ADR-0199). Only then is it
   `released`. A failed first article returns it to draft.
5. **Second person when there is one.** Once a tenant has a second
   `cam-release` holder, the person who ran the dry run may not be the
   only signer: release then needs both. Until then one signature is
   allowed and the record says so.

The ceremony is the control; no automated check (D3) replaces it, and the
D3 checks run again at release time against the stored bytes.

**D5 — CUI and export-controlled parts never go through Claude or the
MCPs.** They use the headless path only, under the ADR-0117 clearance check.

**D6 — Defense-only gate.** `build_profile::cam_toolpaths_allowed_for`
(Defense ⇒ true, Portable/Prod ⇒ false) plus
`assert_cam_toolpaths_allowed(intent)` as the runtime backstop at every
call site that makes G-code, in the exact shape of the ADR-0112 Part C gate.
Nothing calls the wrapper from `serve` in this slice; the gate lands now so
the first call site in P1 has it.

## Phases

| Phase | Scope | State |
|---|---|---|
| P0 | This ADR, `python/aberp-cam`, `crates/aberp-cam-wrapper`, Defense gate, drilling on one flat top setup, Fanuc post, golden test | merged (PR 65) |
| P1 | Encrypted content-addressed program store, release ceremony and first-article state (D4), API (P1a, D7–D14, PR 66); CNC programs screen (P1b, D15–D18) | in progress |
| P2 | P2a: tool library, drafts from it, cycle-time estimate (D19–D22). P2b: pocket / outline milling (D25–D30) | built |
| P3 | MTConnect confirms the running program is the released one; probe results link to the program | later |

## P1 decision log (2026-12-09)

Ervin handed P1 over with "when at a decision point you'll make an educated
decision, log it then execute". Each decision below was taken that way; any
of them can be overturned at review.

**D7 — Storage.** The program bytes and the STEP they came from are stored
under the tenant's data directory, `cam/blobs/<sha256>.<ext>.enc`, AES-256-GCM
with the tenant's existing CAD key (ADR-0083, keychain item
`cad_blob_key`). Content-addressed: the file name is the SHA-256 of the
plaintext, so a stored program cannot be swapped without the name and the
recorded hash both disagreeing. One DuckDB table `cam_programs` holds the
record; `cam_program_events` holds every state change. Rows are never
updated except `state`; history is the events table plus the ledger. Why not
ADR-0014's artifact store: it is still a stub, and building it in general is
a larger job than this needs.

**D8 — States.** `draft → dry_run_recorded → released_first_article →
released`, plus `draft`-returning edges: a failed first article, or a
`withdraw` from any released state, returns the program to `draft` and
clears nothing (the history stays). A program in `draft` needs a new dry run
and a new signature before it can be released again. There is no delete.

**D9 — Ledger.** Two new `EventKind`s, `cam.program_drafted` and
`cam.program_state_changed` (ADR-0128 D4 precedent: a release folded into an
existing kind would be indistinguishable from something else in the chain).
The signature itself reuses `personnel.signature_applied` with
`signed_record_kind = "cam_program"` and the record id
`<program_id>@<sha256>`, so the signature covers the exact bytes. Release is
ledger-first (the QUALITY waiver rule): a failed append leaves the program
unreleased.

**D10 — Clearance.** New scope `cam-release` in `aberp-compliance`, checked
with ADR-0117 `authorize` for the dry run, the release and the first-article
decision. The pilot mock operator carries it (it is Ervin). A denial is
recorded as `personnel.access_denied`, like the e-signature route.

**D11 — Two people.** The identity layer cannot list how many people hold a
scope today, so P1 cannot know when a second holder exists. P1 records
`single_person: true` on a release whose signer also ran the dry run, and a
tenant setting `[cam] require_two_person = true` in seller.toml (default
false) refuses that case. Turning it on is the switch D4.5 describes.

**D12 — Unverified machine values.** The DMG Mori / Fanuc profile ships with
conservative placeholders, marked `"verified": false`: max spindle
8 000 rpm (below every current DMG Mori vertical, so a request can never ask
more than any of them can turn) and 25 mm clearance above the part. Drafts
can be made against it. The dry-run record must carry
`machine_limits_checked: true`, the signer's statement that spindle limit
and clearance were checked on the control; release refuses without it while
the profile is unverified. When real values are entered, `verified` goes
true and the statement is still recorded, just no longer required.

**D13 — Re-check at release.** Release decrypts the stored program,
re-hashes it and runs the Fanuc checker again, ported to Rust in
`aberp-cam-wrapper::fanuc_check` so it needs no Python. The Rust and Python
checkers share their test programs.

**D14 — Making a draft from the app.** `POST /api/cam/programs` takes the
STEP bytes (base64) plus program number and drill list; the machine profile
is the shipped one (D12). FreeCAD is `ABERP_FREECAD_CMD` or the default
macOS path; the runner script is `ABERP_CAM_ENTRY` or the repository path.
FreeCAD runs off the request thread with the P0 wrapper. The STEP is stored
encrypted (D7) and decrypted only into the wrapper's private work directory,
which is deleted after the run. Every CAM route calls
`assert_cam_toolpaths_allowed` (D6) first.

## P1b decision log (2026-12-09)

**D15 — Where it lives.** One screen, "CNC programs", under Production
(operational area), route `#/cnc-programs`, next to Work orders. On a
Portable build every `/api/cam` route answers 403 and the screen shows a
calm Defense-only notice, the same as the drilling-rates screen.

**D16 — The server decides.** The screen holds no rule of its own. It shows
the buttons the D8 state machine allows (a pure, tested copy of
`next_state`), and every refusal it shows is the server's message. A stale
screen can offer a step the server then refuses; it can never perform one.

**D17 — You sign what you saw.** Release opens the stored program text and
its SHA-256 in a confirmation panel; the hash sent back is the one that
panel displayed. The dry-run form is one checkbox per D4.3 check, with the
machine-limits box marked required while the profile is unverified. The
STEP upload is read in the browser and sent as base64 (64 MB limit, the
server's). Downloads keep the server's file name, so a draft always saves as
`…_DRAFT_….nc`.

**D18 — Delivery.** P1b is a PR stacked on P1a (PR 66), so it can be
reviewed on its own and merged after it.

## P2 decision log (2026-12-09)

P2 is split. **P2a**: the tool library and a cycle-time estimate. **P2b**:
milling (profile, pocket) from reviewed FreeCAD job templates. P2a lands
first because milling needs end mills from the same library.

**D19 — One tool library, in ABERP.** Table `cam_tools`: the T number on the
machine (unique per tenant), kind (`drill` in P2a; end mills come with P2b),
diameter, point angle, spindle speed, feed, peck depth, a description and an
`active` flag. Tools are never deleted: a program records the tools it was
made with, so a tool is deactivated instead. Validation is the runner's
(rpm within the machine limit, positive feed, point angle 0–180°), run
in Rust before the row is written.

**D20 — Drafts take their tools from the library.** `POST /api/cam/programs`
names tool numbers instead of carrying drill data; the server reads the
active tools and sends them to FreeCAD, which builds one tool controller per
tool (`TC_T<n>`). A request naming an unknown or inactive tool is refused.
An empty list means every active drill. Ad-hoc drills from the browser are
gone: the shop's tools have one source.

**D21 — Tool edits are audited, without a new kind.** Following the
drilling-rates precedent, tool create/update reuses `quote.parameters_changed`
with a self-describing payload (`"catalogue": "cam_tools"`, op, row
snapshot), so a later dedicated kind is a relabel.

**D22 — Cycle time is an estimate, kept apart from actuals.** The Rust
estimator reads the posted program: rapid moves at the machine's rapid rate,
feed moves at their F, G81/G82/G83 cycles expanded (R plane, depth, pecks
with a full retract each peck, G98/G99 return), dwell P, and a fixed time per
tool change. Rapid rate and tool-change time are added to the machine profile
as placeholders (24 000 mm/min, 8 s; conservative, i.e. slower than a DMG
Mori vertical). The estimate is stored with each draft and shown on screen.
It is **never** written into quote calibration, which learns only from
recorded actual times (S429); feeding it estimates would teach the quote
engine its own guesses.

**D23 — The tool library sits on the CNC programs screen.** A panel under
the program list, not a separate route: the person making a draft is the
person keeping the tools right, and the draft form points at the panel when
no drill is active. Ticking tools for a draft starts with every active drill;
two ticked drills of one diameter are refused before FreeCAD (the runner
would refuse them too).

**D24 — Collision fix: drilling travels above the part, not the hole.** P0
set the travel and R height to 2 mm above each hole's own top. FreeCAD does
not check the traverse between holes, so two holes in separate recesses got
a rapid move through the wall between them, and no check caught it. The
height is now 2 mm above the part's top for every hole. A recessed hole is
fed through air for the depth of its recess: slower, and safe even when the
recess has not been cut yet. Programs drafted before this fix on parts with
recessed holes must be drafted again.

## P2b decision log (2026-12-10)

**D25 — "Reviewed template" means code, not a file.** The two milling
operations, closed pocket and outside outline, are fixed in
`aberp_cam/milling.py` and reviewed in the PR: climb cut, 40% step-over, full
depth in the tool's step-downs. A FreeCAD template file would be a second,
unreviewed source of cutting parameters. Adaptive clearing is left out.

**D26 — Mill a recess only when all of it can be milled.** A recess is a
pocket when it has a flat floor facing up, vertical walls all round, and
nothing above the floor. The end mill is the largest in the draft that
reaches every corner and is long enough, measured from the part's top.
Anything else (open slots, islands, sharp corners, too-short tools) is
listed on the program with the reason. A round recess with a drill of its
size is drilled as before.

**D27 — The outline needs a person's word about clamps.** FreeCAD does not
know the vice. The outline is off by default, and the runner refuses it
unless the person asking confirmed nothing holds the part by its sides. It
stops at the part's bottom face.

**D28 — Posted heights are checked against the part.** The runner refuses a
program that rapids sideways lower than 2 mm above the part, or goes below
the deepest planned cut. This check would have caught D24. Both checkers
(Python and Rust) also refuse a cutting move before the tool's length
offset.

**D29 — End mills in the library must be centre-cutting**, and the kind says
so (`centre_cutting_end_mill`), because the programs plunge straight down.
Each carries a plunge feed, a step down and a maximum depth.

**D30 — Request/result schema 2.** An old runner would have ignored the
milling fields without a word, so the version moves and the two sides refuse
each other. Drafts already stored are unaffected.

**D31 — Standard templates until the real values arrive** (Ervin,
2026-12-10: "use industry standard setups as mock or template"). Nobody has
named the model, so the machine is a CMX 600 V with Fanuc, chosen as a
common 3-axis DMG Mori: 12 000 rpm and 30 m/min are published figures; the
8 s tool change is a guess. A button adds 11 drills and 6 end mills with
cautious aluminium values; each is marked TEMPLATE and its T number is made
up. A standard vice setup is shown as text and is not checked. The profile
stays `verified: false`, so every dry run still confirms the limits.

**D32 — The first machine is a DMU 60 with Fanuc** (Ervin, 2026-12-10). The
template moves from the CMX 600 V to it. It is a 5-axis machine, run here
as a 3-axis one with the table flat; the program neither moves nor checks
the rotary axes, so the setup text says to zero and clamp them. The exact
variant is unknown: the limits stay below DMG MORI's published eVo figures.
DMG MORI lists the current eVo with Siemens or Heidenhain only, so the
control must be confirmed on the order before any program is loaded.

Not modelled, so for the dry run to find: the blank's real size, the vice
and clamps, and the tool holder beyond the maximum depth.

## Consequences

**Easier.** No CAM kernel to write; FreeCAD already has drilling, 2.5D and a
Fanuc post with rigid tapping and tilted planes. The runner is small and
replaceable.

**Harder.** A dependency on a weekly development build with a single-maintainer
MCP beside it (desk only). The FreeCAD pin and the golden test are the
controls. A FreeCAD install is now required on any Defense host that makes
programs; the wrapper's integration test skips without one, the unit tests do
not.

**Liability.** Unchanged from ADR-0112 D.3(5): wrong output can crash a
spindle. D3 and D4 are the posture: nothing is released without a person,
and nothing leaves the runner that fails its own checks.

## Open questions

- **Q1 (D4).** Closed 2026-12-09: rule written in D4.
- **Q2.** (Placeholders in place, D12.) The real DMG Mori / Fanuc machine values (model, control series,
  max spindle RPM, program-number range, safe park, tool-length-offset
  convention). The profile in `python/aberp-cam/machines/` holds `null` for
  each until they are filled from the machines; the runner refuses `null`.
- **Q3.** Drill tool data (point angle, preferred feeds per material). P0
  takes them from the request; P2 moves them into the ABERP tool library.
