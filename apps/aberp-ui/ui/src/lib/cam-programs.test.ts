import { describe, expect, it } from "vitest";

import type { CamState } from "./api";
import {
  bytesToBase64,
  camDownloadName,
  camActions,
  drillProblems,
  dryRunMissing,
  emptyDryRun,
  isEditionRefusal,
  isProduction,
  isStepFileName,
  newDrill,
  shortSha,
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

describe("drillProblems", () => {
  it("accepts a sensible drill", () => {
    expect(drillProblems([newDrill(5)], 8000)).toEqual([]);
  });

  it("refuses an empty list, duplicates and an over-limit spindle", () => {
    expect(drillProblems([], 8000)).toEqual(["add at least one drill"]);
    const p = drillProblems(
      [newDrill(5), { ...newDrill(5), spindle_rpm: 9000 }],
      8000,
    );
    expect(p).toContain("drill 2: tool T5 is listed twice");
    expect(p).toContain("drill 2: two drills share Ø8 mm");
    expect(p).toContain("drill 2: spindle speed must be 1 to 8000 rpm");
  });

  it("allows no peck but refuses a zero peck", () => {
    expect(drillProblems([{ ...newDrill(1), peck_depth_mm: 0 }], 8000)).toEqual([
      "drill 1: peck depth must be above 0, or empty for no peck",
    ]);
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
