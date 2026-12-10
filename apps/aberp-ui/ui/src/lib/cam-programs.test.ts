import { describe, expect, it } from "vitest";

import type { CamState } from "./api";
import {
  bytesToBase64,
  camDownloadName,
  camActions,
  KIND_MILL,
  asKind,
  duplicateDiameters,
  dryRunMissing,
  emptyDryRun,
  isEditionRefusal,
  isProduction,
  isStepFileName,
  formatDuration,
  newTool,
  shortSha,
  templateTools,
  toolProblems,
} from "./cam-programs";

describe("camActions mirrors the D8 state machine", () => {
  it("offers exactly the backend's allowed steps", () => {
    const table: Record<CamState, string[]> = {
      draft: ["dry-run"],
      dry_run_recorded: ["release", "withdraw"],
      released_first_article: ["first-article", "withdraw"],
      released: ["withdraw"],
    };
    for (const [state, actions] of Object.entries(table)) {
      expect(camActions(state as CamState)).toEqual(actions);
    }
  });

  it("never offers release from a draft", () => {
    expect(camActions("draft")).not.toContain("release");
  });

  it("treats only released as production", () => {
    expect(isProduction({ state: "released" })).toBe(true);
    expect(isProduction({ state: "released_first_article" })).toBe(false);
  });
});

describe("dryRunMissing", () => {
  const full = {
    ...emptyDryRun(),
    machine: "DMG MORI #1",
    graphic_check: true,
    air_cut: true,
    single_block_reduced_overrides: true,
    tool_lengths_checked: true,
    machine_limits_checked: true,
  };

  it("passes a complete record", () => {
    expect(dryRunMissing(full, false)).toEqual([]);
  });

  it("requires the machine-limits check only while unverified", () => {
    const d = { ...full, machine_limits_checked: false };
    expect(dryRunMissing(d, false)).toEqual([
      "machine limits checked on the control",
    ]);
    expect(dryRunMissing(d, true)).toEqual([]);
  });

  it("lists every missing check of an empty form", () => {
    expect(dryRunMissing(emptyDryRun(), false)).toHaveLength(6);
  });
});

describe("toolProblems", () => {
  it("accepts a sensible drill", () => {
    expect(toolProblems(newTool(5), 8000)).toEqual([]);
  });

  it("refuses an over-limit spindle, a zero peck and parentheses", () => {
    expect(toolProblems({ ...newTool(5), spindle_rpm: 9000 }, 8000)).toEqual([
      "spindle speed must be 1 to 8000 rpm (the machine limit)",
    ]);
    expect(toolProblems({ ...newTool(1), peck_depth_mm: 0 }, 8000)).toEqual([
      "peck depth must be above 0, or empty for no peck",
    ]);
    expect(toolProblems({ ...newTool(1), description: "a (b)" }, 8000)).toHaveLength(1);
    expect(toolProblems({ ...newTool(0) }, 8000)).toEqual(["tool number must be 1 to 999"]);
  });
});

describe("asKind", () => {
  it("an end mill needs its own values and drops the drill's", () => {
    const m = asKind({ ...newTool(3), peck_depth_mm: 2 }, KIND_MILL);
    expect(m.peck_depth_mm).toBeNull();
    expect(toolProblems(m, 8000)).toEqual([]);
    expect(toolProblems({ ...m, max_depth_mm: null }, 8000)).toHaveLength(1);
    const d = asKind(m, "drill");
    expect(d.max_depth_mm).toBeNull();
    expect(d.point_angle_deg).toBe(118);
    expect(toolProblems(d, 8000)).toEqual([]);
  });
});

describe("templateTools", () => {
  it("every tool is valid, numbered once, and marked as a template", () => {
    const all = templateTools();
    for (const t of all) {
      expect(toolProblems(t, 8000), t.description).toEqual([]);
      expect(t.description).toMatch(/^TEMPLATE /);
    }
    expect(new Set(all.map((t) => t.tool_number)).size).toBe(all.length);
    const drills = all.filter((t) => t.kind === "drill").map((t) => t.diameter_mm);
    expect(new Set(drills).size).toBe(drills.length);
  });
});

describe("duplicateDiameters", () => {
  it("finds repeated diameters", () => {
    const t = (n: number, d: number) =>
      ({ ...newTool(n), diameter_mm: d, tool_id: `t${n}`, updated_by: "", updated_at_utc: "" });
    expect(duplicateDiameters([t(1, 8), t(2, 6), t(3, 8)])).toEqual([8]);
    expect(duplicateDiameters([t(1, 8), t(2, 6)])).toEqual([]);
  });
});

describe("formatDuration", () => {
  it("formats seconds and minutes", () => {
    expect(formatDuration(42.4)).toBe("42 s");
    expect(formatDuration(65)).toBe("1 min 05 s");
    expect(formatDuration(-3)).toBe("0 s");
  });
});

describe("small helpers", () => {
  it("base64-encodes bytes like btoa", () => {
    const bytes = new TextEncoder().encode("ISO-10303-21;");
    expect(bytesToBase64(bytes)).toBe(btoa("ISO-10303-21;"));
  });

  it("encodes a buffer larger than one chunk", () => {
    const bytes = new Uint8Array(0x8000 * 2 + 3).fill(65);
    expect(atob(bytesToBase64(bytes))).toHaveLength(bytes.length);
  });

  it("accepts only STEP file names", () => {
    expect(isStepFileName("Part.STEP")).toBe(true);
    expect(isStepFileName("part.stp")).toBe(true);
    expect(isStepFileName("part.stl")).toBe(false);
  });

  it("shortens hashes for display", () => {
    expect(shortSha("abcdef0123456789")).toBe("abcdef01…");
  });

  it("recognises the serve.rs edition refusal", () => {
    expect(
      isEditionRefusal(
        "ADR-0129 edition isolation: the Portable edition refuses CNC program generation (list CNC programs) — FreeCAD CAM toolpaths are a Defense-only capability.",
      ),
    ).toBe(true);
    expect(isEditionRefusal("network down")).toBe(false);
  });
});

describe("camDownloadName matches the server's download_name", () => {
  it("names every state", () => {
    const p = { program_number: 1001, program_sha256: "abcdef0123456789" };
    expect(camDownloadName({ ...p, state: "draft" })).toBe("O1001_DRAFT_abcdef01.nc");
    expect(camDownloadName({ ...p, state: "dry_run_recorded" })).toBe("O1001_DRAFT_abcdef01.nc");
    expect(camDownloadName({ ...p, state: "released_first_article" })).toBe(
      "O1001_FIRST-ARTICLE_abcdef01.nc",
    );
    expect(camDownloadName({ ...p, state: "released" })).toBe("O1001_RELEASED_abcdef01.nc");
  });
});
