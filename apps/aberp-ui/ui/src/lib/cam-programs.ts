// ADR-0129 P1b — pure helpers for the CNC programs screen.
//
// D16: the server decides. `camActions` is a copy of the backend's D8
// `next_state` table, used only to choose which buttons to show; the server
// refuses anything else, and its message is what the screen displays.

import type { CamDrill, CamDryRunBody, CamProgram, CamState } from "./api";

export type CamAction =
  | "dry-run"
  | "release"
  | "first-article"
  | "withdraw";

/** Steps the D8 state machine allows from `state`, in display order. */
export function camActions(state: CamState): CamAction[] {
  switch (state) {
    case "draft":
      return ["dry-run"];
    case "dry_run_recorded":
      return ["release", "withdraw"];
    case "released_first_article":
      return ["first-article", "withdraw"];
    case "released":
      return ["withdraw"];
  }
}

export function camStateLabel(state: CamState): string {
  switch (state) {
    case "draft":
      return "Draft";
    case "dry_run_recorded":
      return "Dry run recorded";
    case "released_first_article":
      return "Released for first article";
    case "released":
      return "Released";
  }
}

/** Only a fully released program may run production. */
export function isProduction(p: Pick<CamProgram, "state">): boolean {
  return p.state === "released";
}

/** `abcdef01…` — enough to recognise, never to sign against. */
export function shortSha(sha: string): string {
  return sha.length > 8 ? `${sha.slice(0, 8)}…` : sha;
}

/** Why the dry-run form cannot be sent yet; empty when it can. Mirrors
 * `validate_dry_run` so the operator sees it before the round trip. */
export function dryRunMissing(
  d: CamDryRunBody,
  machineVerified: boolean,
): string[] {
  const missing: string[] = [];
  if (!d.machine.trim()) missing.push("machine name");
  if (!d.graphic_check) missing.push("graphic check");
  if (!d.air_cut) missing.push("air cut");
  if (!d.single_block_reduced_overrides)
    missing.push("single block with reduced overrides");
  if (!d.tool_lengths_checked) missing.push("tool lengths checked");
  if (!machineVerified && !d.machine_limits_checked)
    missing.push("machine limits checked on the control");
  return missing;
}

export function emptyDryRun(): CamDryRunBody {
  return {
    machine: "",
    graphic_check: false,
    air_cut: false,
    single_block_reduced_overrides: false,
    tool_lengths_checked: false,
    machine_limits_checked: false,
    notes: "",
  };
}

/** Problems with the drill list before it goes to FreeCAD; empty when fine.
 * The runner checks all of this too; this only saves a FreeCAD run. */
export function drillProblems(drills: CamDrill[], maxRpm: number): string[] {
  const out: string[] = [];
  if (drills.length === 0) out.push("add at least one drill");
  const tools = new Set<number>();
  const diameters = new Set<number>();
  drills.forEach((d, i) => {
    const n = `drill ${i + 1}`;
    if (!Number.isInteger(d.tool_number) || d.tool_number < 1)
      out.push(`${n}: tool number must be a whole number from 1`);
    if (tools.has(d.tool_number)) out.push(`${n}: tool T${d.tool_number} is listed twice`);
    tools.add(d.tool_number);
    if (!(d.diameter_mm > 0)) out.push(`${n}: diameter must be above 0`);
    if (diameters.has(d.diameter_mm))
      out.push(`${n}: two drills share Ø${d.diameter_mm} mm`);
    diameters.add(d.diameter_mm);
    if (!(d.point_angle_deg > 0 && d.point_angle_deg < 180))
      out.push(`${n}: point angle must be between 0 and 180°`);
    if (!(d.spindle_rpm > 0) || d.spindle_rpm > maxRpm)
      out.push(`${n}: spindle speed must be 1 to ${maxRpm} rpm`);
    if (!(d.feed_mm_min > 0)) out.push(`${n}: feed must be above 0`);
    if (d.peck_depth_mm !== null && !(d.peck_depth_mm > 0))
      out.push(`${n}: peck depth must be above 0, or empty for no peck`);
  });
  return out;
}

export function newDrill(toolNumber: number): CamDrill {
  return {
    tool_number: toolNumber,
    diameter_mm: 8,
    point_angle_deg: 118,
    spindle_rpm: 2000,
    feed_mm_min: 120,
    peck_depth_mm: null,
  };
}

/** Base64 of a file's bytes, chunked so a large STEP does not blow the
 * argument limit of `String.fromCharCode`. */
export function bytesToBase64(bytes: Uint8Array): string {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

export const MAX_STEP_BYTES = 64 * 1024 * 1024;

export function isStepFileName(name: string): boolean {
  const n = name.toLowerCase();
  return n.endsWith(".step") || n.endsWith(".stp");
}

/** The serve.rs Defense gate's 403 text (`assert_cam_toolpaths_allowed`). */
export function isEditionRefusal(message: string): boolean {
  return message.includes("Defense-only capability");
}

/** Same name the server's `download_name` gives: `O1001_DRAFT_1a2b3c4d.nc`. */
export function camDownloadName(
  p: Pick<CamProgram, "program_number" | "program_sha256" | "state">,
): string {
  const tag =
    p.state === "released"
      ? "RELEASED"
      : p.state === "released_first_article"
        ? "FIRST-ARTICLE"
        : "DRAFT";
  return `O${p.program_number}_${tag}_${p.program_sha256.slice(0, 8)}.nc`;
}
