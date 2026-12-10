// ADR-0129 P1b — pure helpers for the CNC programs screen.
//
// D16: the server decides. `camActions` is a copy of the backend's D8
// `next_state` table, used only to choose which buttons to show; the server
// refuses anything else, and its message is what the screen displays.

import type {
  CamDryRunBody,
  CamProgram,
  CamState,
  CamTool,
  CamToolInput,
} from "./api";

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

/** P2b. Centre-cutting is in the name because the programs plunge. */
export const KIND_MILL = "centre_cutting_end_mill";

/** The same input with the fields its kind needs filled and the others cleared. */
export function asKind(t: CamToolInput, kind: string): CamToolInput {
  return kind === KIND_MILL
    ? { ...t, kind, point_angle_deg: 180, peck_depth_mm: null,
        plunge_feed_mm_min: t.plunge_feed_mm_min ?? 100,
        step_down_mm: t.step_down_mm ?? 1, max_depth_mm: t.max_depth_mm ?? 10 }
    : { ...t, kind, point_angle_deg: t.kind === KIND_MILL ? 118 : t.point_angle_deg,
        plunge_feed_mm_min: null, step_down_mm: null, max_depth_mm: null };
}

/** Problems with a tool before it is saved; empty when fine. Mirrors
 * `cam_tools::validate` (the server checks again). */
export function toolProblems(t: CamToolInput, maxRpm: number): string[] {
  const out: string[] = [];
  if (!Number.isInteger(t.tool_number) || t.tool_number < 1 || t.tool_number > 999)
    out.push("tool number must be 1 to 999");
  if (!(t.diameter_mm >= 0.1 && t.diameter_mm <= 100))
    out.push("diameter must be 0.1 to 100 mm");
  if (t.kind === KIND_MILL) {
    const atLeast = (v: number | null, min: number) => v !== null && v >= min;
    if (
      !atLeast(t.plunge_feed_mm_min, 0.1) ||
      !atLeast(t.step_down_mm, 0.05) ||
      !atLeast(t.max_depth_mm, 0.1)
    )
      out.push("an end mill needs a plunge feed, a step down and a maximum depth");
  } else if (!(t.point_angle_deg >= 60 && t.point_angle_deg <= 180)) {
    out.push("point angle must be 60 to 180°");
  }
  if (!(t.spindle_rpm > 0) || t.spindle_rpm > maxRpm)
    out.push(`spindle speed must be 1 to ${maxRpm} rpm (the machine limit)`);
  if (!(t.feed_mm_min > 0)) out.push("feed must be above 0");
  if (t.peck_depth_mm !== null && !(t.peck_depth_mm > 0))
    out.push("peck depth must be above 0, or empty for no peck");
  if (t.description.length > 200 || /[()]/.test(t.description))
    out.push("description: at most 200 characters, no parentheses");
  return out;
}

export function newTool(toolNumber: number): CamToolInput {
  return {
    tool_number: toolNumber,
    kind: "drill",
    diameter_mm: 8,
    point_angle_deg: 118,
    spindle_rpm: 2000,
    feed_mm_min: 120,
    peck_depth_mm: null,
    description: "",
    active: true,
    plunge_feed_mm_min: null,
    step_down_mm: null,
    max_depth_mm: null,
  };
}

/** D31: a common set of drills and end mills, as a starting point. Aluminium,
 * cautious: drills 70 m/min and 0.02 x D per rev; two-flute end mills
 * 150 m/min and 0.01 x D per tooth; nothing above 8000 rpm. T numbers are
 * made up, so a person must match them to the machine. */
export function templateTools(): CamToolInput[] {
  const drills = [2.5, 3.3, 4.2, 5, 6, 6.8, 8, 8.5, 10, 10.2, 12];
  const mills = [4, 6, 8, 10, 12, 16];
  const rpm = (vc: number, d: number) =>
    Math.min(8000, Math.floor((vc * 1000) / (Math.PI * d) / 10) * 10);
  return [
    ...drills.map((d, i) => {
      const s = rpm(70, d);
      return {
        ...newTool(i + 1), diameter_mm: d, spindle_rpm: s,
        feed_mm_min: Math.floor(s * 0.02 * d), peck_depth_mm: d,
        description: `TEMPLATE drill ${d} mm, check T number and values`,
      };
    }),
    ...mills.map((d, i) => {
      const s = rpm(150, d);
      const feed = Math.floor(s * 2 * 0.01 * d);
      return {
        ...asKind(newTool(drills.length + i + 1), KIND_MILL), diameter_mm: d,
        spindle_rpm: s, feed_mm_min: feed, plunge_feed_mm_min: Math.floor(feed / 4),
        step_down_mm: d / 4, max_depth_mm: d * 2,
        description: `TEMPLATE end mill ${d} mm, check T number and values`,
      };
    }),
  ];
}

/** Active drills whose diameters repeat: the runner refuses a request that
 * offers two drills of one size, so the picker warns first. */
export function duplicateDiameters(tools: CamTool[]): number[] {
  const seen = new Map<number, number>();
  for (const t of tools) seen.set(t.diameter_mm, (seen.get(t.diameter_mm) ?? 0) + 1);
  return [...seen.entries()].filter(([, n]) => n > 1).map(([d]) => d).sort((x, y) => x - y);
}

/** `1 min 05 s`, `42 s` — for an estimate, whole seconds are enough. */
export function formatDuration(totalSeconds: number): string {
  const s = Math.max(0, Math.round(totalSeconds));
  const m = Math.floor(s / 60);
  const rest = s % 60;
  return m === 0 ? `${rest} s` : `${m} min ${String(rest).padStart(2, "0")} s`;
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
