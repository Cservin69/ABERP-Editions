<script lang="ts">
  // ADR-0129 P1b — CNC programs screen (Production → CNC programs).
  // Defense-only: on a Portable build every /api/cam route answers 403 and
  // this screen shows a notice instead.
  //
  //   1. "+ New draft": pick a STEP file, list the drills on the machine,
  //      FreeCAD makes a DRAFT Fanuc drilling program.
  //   2. Select a program: its holes, the bores it does NOT drill, its
  //      history, and the steps the D8 state machine allows next.
  //   3. Dry run → Release (shows the stored program and its SHA-256; the
  //      hash shown is the hash signed, D17) → First article → Released.
  //
  // D16: nothing is decided here. Buttons follow `camActions`; every
  // refusal shown is the server's own message.

  import CamToolLibrary from "./CamToolLibrary.svelte";
  import { onMount } from "svelte";
  import {
    camProgramStep,
    downloadCamProgramText,
    generateCamProgram,
    getCamMachine,
    getCamProgram,
    listCamPrograms,
    listCamTools,
    type CamTool,
    type CamDryRunBody,
    type CamMachineInfo,
    type CamProgram,
    type CamProgramDetail,
  } from "../lib/api";
  import {
    MAX_STEP_BYTES,
    bytesToBase64,
    camActions,
    camDownloadName,
    camStateLabel,
    KIND_MILL,
    duplicateDiameters,
    dryRunMissing,
    emptyDryRun,
    isEditionRefusal,
    isStepFileName,
    formatDuration,
    shortSha,
    type CamAction,
  } from "../lib/cam-programs";

  let rows: CamProgram[] = $state([]);
  let machine = $state<CamMachineInfo | null>(null);
  let loadState: "loading" | "loaded" | "error" | "unavailable" = $state("loading");
  let loadError: string | null = $state(null);

  let selected = $state<CamProgramDetail | null>(null);
  let detailError: string | null = $state(null);

  // ── New draft ──
  let creating = $state(false);
  let stepFile: File | null = $state(null);
  let programNumber = $state(1001);
  let breakthrough = $state(1.0);
  let workOrderId = $state("");
  let tools: CamTool[] = $state([]);
  // T numbers ticked for the draft (D20); starts as every active drill.
  let chosen: number[] = $state([]);
  let millPockets = $state(false);
  let millOutline = $state(false);
  let outlineClear = $state(false);
  let generating = $state(false);
  let generateError: string | null = $state(null);

  // ── Ceremony step ──
  let activeStep: CamAction | null = $state(null);
  let stepBusy = $state(false);
  let stepError: string | null = $state(null);
  let dryRun: CamDryRunBody = $state(emptyDryRun());
  let programText: string | null = $state(null);
  let faPassed = $state(true);
  let faRef = $state("");
  let faNotes = $state("");
  let withdrawReason = $state("");

  const activeDrills = $derived(tools.filter((t) => t.active && t.kind === "drill"));
  const activeMills = $derived(tools.filter((t) => t.active && t.kind === KIND_MILL));
  const milling = $derived(millPockets || millOutline);
  // End mills are offered only when the draft mills something.
  const offered = $derived(milling ? [...activeDrills, ...activeMills] : activeDrills);
  const chosenTools = $derived(offered.filter((t) => chosen.includes(t.tool_number)));
  const sameSize = $derived(duplicateDiameters(chosenTools.filter((t) => t.kind === "drill")));
  const dryRunGaps = $derived(
    selected ? dryRunMissing(dryRun, selected.machine_verified) : [],
  );

  onMount(() => {
    void load();
  });

  function message(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  async function load() {
    loadState = "loading";
    loadError = null;
    try {
      [machine, rows, tools] = await Promise.all([
        getCamMachine(),
        listCamPrograms(),
        listCamTools(),
      ]);
      loadState = "loaded";
    } catch (err: unknown) {
      const m = message(err);
      if (isEditionRefusal(m)) {
        loadState = "unavailable";
      } else {
        loadState = "error";
        loadError = m;
      }
    }
  }

  async function select(id: string) {
    detailError = null;
    closeStep();
    try {
      selected = await getCamProgram(id);
    } catch (err: unknown) {
      detailError = message(err);
    }
  }

  // ── New draft ──

  function openCreate() {
    creating = true;
    chosen = [...activeDrills, ...activeMills].map((t) => t.tool_number);
    millPockets = false;
    millOutline = false;
    outlineClear = false;
    selected = null;
    generateError = null;
  }

  function onFile(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    stepFile = input.files?.[0] ?? null;
  }

  function toggleTool(n: number) {
    chosen = chosen.includes(n) ? chosen.filter((x) => x !== n) : [...chosen, n];
  }

  async function generate(event: SubmitEvent) {
    event.preventDefault();
    generateError = null;
    if (!stepFile) {
      generateError = "choose a STEP file";
      return;
    }
    if (!isStepFileName(stepFile.name)) {
      generateError = "the part must be a STEP file (.step or .stp)";
      return;
    }
    if (stepFile.size > MAX_STEP_BYTES) {
      generateError = "the STEP file is larger than 64 MB";
      return;
    }
    if (chosenTools.length === 0) {
      generateError = "tick at least one tool from the tool library";
      return;
    }
    if (milling && !chosenTools.some((t) => t.kind === KIND_MILL)) {
      generateError = "milling needs an end mill; tick one or add one to the tool library";
      return;
    }
    if (millOutline && !outlineClear) {
      generateError = "confirm that nothing holds the part by its sides, or untick the outline";
      return;
    }
    if (sameSize.length > 0) {
      generateError = `two ticked drills share Ø${sameSize.join(", Ø")} mm; untick one`;
      return;
    }
    generating = true;
    try {
      const bytes = new Uint8Array(await stepFile.arrayBuffer());
      const p = await generateCamProgram({
        step_filename: stepFile.name,
        step_base64: bytesToBase64(bytes),
        program_number: programNumber,
        through_breakthrough_mm: breakthrough,
        tool_numbers: chosenTools.map((t) => t.tool_number),
        mill_pockets: millPockets,
        mill_outline: millOutline,
        outline_clear_of_clamps: millOutline && outlineClear,
        work_order_id: workOrderId.trim() || null,
      });
      creating = false;
      await load();
      await select(p.program_id);
    } catch (err: unknown) {
      generateError = message(err);
    } finally {
      generating = false;
    }
  }

  // ── Ceremony ──

  async function openStep(step: CamAction) {
    stepError = null;
    activeStep = step;
    if (step === "dry-run") {
      dryRun = emptyDryRun();
    } else if (step === "release" && selected) {
      programText = null;
      try {
        programText = await downloadCamProgramText(selected.program_id);
      } catch (err: unknown) {
        stepError = message(err);
      }
    } else if (step === "first-article") {
      faPassed = true;
      faRef = "";
      faNotes = "";
    } else if (step === "withdraw") {
      withdrawReason = "";
    }
  }

  function closeStep() {
    activeStep = null;
    stepError = null;
    programText = null;
  }

  async function runStep() {
    if (!selected || activeStep === null) return;
    const id = selected.program_id;
    stepBusy = true;
    stepError = null;
    try {
      if (activeStep === "dry-run") {
        await camProgramStep(id, { step: "dry-run", body: { ...dryRun } });
      } else if (activeStep === "release") {
        // D17 — sign the hash this panel showed, not a fresh read.
        await camProgramStep(id, {
          step: "release",
          body: { program_sha256: selected.program_sha256 },
        });
      } else if (activeStep === "first-article") {
        await camProgramStep(id, {
          step: "first-article",
          body: { passed: faPassed, inspection_ref: faRef, notes: faNotes },
        });
      } else {
        await camProgramStep(id, {
          step: "withdraw",
          body: { reason: withdrawReason },
        });
      }
      closeStep();
      await load();
      await select(id);
    } catch (err: unknown) {
      stepError = message(err);
    } finally {
      stepBusy = false;
    }
  }

  async function saveProgram() {
    if (!selected) return;
    try {
      const text = await downloadCamProgramText(selected.program_id);
      const name = camDownloadName(selected);
      const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    } catch (err: unknown) {
      detailError = message(err);
    }
  }

  const stepLabels: Record<CamAction, string> = {
    "dry-run": "Record dry run",
    release: "Sign release",
    "first-article": "Record first article",
    withdraw: "Withdraw",
  };
</script>

<section class="page" aria-labelledby="page-title">
  <header class="page__head">
    <div class="page__head-row">
      <h2 id="page-title" class="page__title">CNC programs</h2>
      {#if loadState === "loaded"}
        <button type="button" class="page__primary" onclick={openCreate}>
          + New draft
        </button>
      {/if}
    </div>
    <p class="page__lede">
      Drilling and milling programs made by FreeCAD from a STEP part. A new program is a
      <strong>draft</strong> and must not run on a machine. It becomes
      <strong>released</strong> only after a recorded dry run, a signed release
      and a first article that passed inspection (ADR-0129).
    </p>
    {#if machine && !machine.machine.verified}
      <p class="state state--warn" role="note">
        The machine profile <strong>{machine.machine.name}</strong> holds
        template limits ({machine.machine.max_spindle_rpm} rpm,
        {machine.machine.clearance_above_part_mm} mm clearance) that were not
        read off the real machine. Every dry run must confirm the limits on the
        control.
      </p>
    {/if}
    {#if machine && machine.machine.setup_template.length > 0}
      <details class="small">
        <summary>Standard setup this expects</summary>
        <ul>
          {#each machine.machine.setup_template as line (line)}<li>{line}</li>{/each}
        </ul>
      </details>
    {/if}
  </header>

  {#if loadState === "loading"}
    <p class="state">Loading…</p>
  {:else if loadState === "unavailable"}
    <p class="state state--muted">
      CNC program generation is a Defense-only capability and is not part of
      this edition.
    </p>
  {:else if loadState === "error"}
    <p class="state state--error">Could not load programs: {loadError}</p>
  {:else}
    {#if creating}
      <form class="panel" onsubmit={generate} aria-label="New draft program">
        <h3>New draft</h3>
        <label class="field">
          STEP file
          <input type="file" accept=".step,.stp" onchange={onFile} />
        </label>
        <div class="row">
          <label class="field">
            Program number (O)
            <input type="number" min="1" max="9999" bind:value={programNumber} />
          </label>
          <label class="field">
            Through-hole breakthrough (mm)
            <input type="number" min="0.2" max="5" step="0.1" bind:value={breakthrough} />
          </label>
          <label class="field">
            Work order (optional)
            <input type="text" bind:value={workOrderId} />
          </label>
        </div>
        <h4>Milling</h4>
        <label><input type="checkbox" bind:checked={millPockets} /> Mill closed pockets</label>
        <label><input type="checkbox" bind:checked={millOutline} /> Mill the outline, down to the bottom of the part</label>
        {#if millOutline}
          <label>
            <input type="checkbox" bind:checked={outlineClear} />
            Nothing holds the part by its sides: no vice jaws or clamps in the cutter's way
          </label>
        {/if}

        <h4>Tools from the library</h4>
        {#if offered.length === 0}
          <p class="state state--warn">
            The tool library has no active tool for this. Add the tools on the machine to
            the tool library below first.
          </p>
        {:else}
          <table class="grid">
            <thead>
              <tr>
                <th></th>
                <th class="num">T</th>
                <th>Kind</th>
                <th class="num">Ø mm</th>
                <th class="num">rpm</th>
                <th class="num">Feed mm/min</th>
                <th>Description</th>
              </tr>
            </thead>
            <tbody>
              {#each offered as t (t.tool_id)}
                <tr>
                  <td>
                    <input
                      type="checkbox"
                      checked={chosen.includes(t.tool_number)}
                      onchange={() => toggleTool(t.tool_number)}
                      aria-label={`Use T${t.tool_number}`}
                    />
                  </td>
                  <td class="num">T{t.tool_number}</td>
                  <td>{t.kind === KIND_MILL ? "End mill" : "Drill"}</td>
                  <td class="num">{t.diameter_mm}</td>
                  <td class="num">{t.spindle_rpm}</td>
                  <td class="num">{t.feed_mm_min}</td>
                  <td>{t.description}</td>
                </tr>
              {/each}
            </tbody>
          </table>
          <p class="small muted">
            FreeCAD drills a hole only with a drill of exactly its diameter; a hole
            with no matching drill stops the draft.
          </p>
        {/if}
        {#if sameSize.length > 0}
          <p class="state state--warn">Two ticked drills share Ø{sameSize.join(", Ø")} mm; untick one.</p>
        {/if}
        {#if generateError !== null}
          <p class="state state--error">{generateError}</p>
        {/if}
        <div class="buttons">
          <button type="submit" class="page__primary" disabled={generating}>
            {generating ? "FreeCAD is working…" : "Make draft"}
          </button>
          <button type="button" class="link" onclick={() => (creating = false)}>Cancel</button>
        </div>
      </form>
    {/if}

    {#if rows.length === 0}
      <p class="state">No programs yet. Make a draft from a STEP part.</p>
    {:else}
      <table class="grid">
        <thead>
          <tr>
            <th>Program</th>
            <th>Part</th>
            <th>State</th>
            <th>Hash</th>
            <th>Machine</th>
            <th class="num">Est. cycle</th>
            <th>Made</th>
          </tr>
        </thead>
        <tbody>
          {#each rows as p (p.program_id)}
            <tr
              class:selected={selected?.program_id === p.program_id}
              class:draft={p.state !== "released"}
              onclick={() => select(p.program_id)}
            >
              <td><button type="button" class="link">O{p.program_number}</button></td>
              <td>{p.step_filename}</td>
              <td><span class="badge badge--{p.state}">{camStateLabel(p.state)}</span></td>
              <td class="mono">{shortSha(p.program_sha256)}</td>
              <td>{p.machine_name}</td>
              <td class="num">{p.cycle_time ? formatDuration(p.cycle_time.total_s) : "—"}</td>
              <td class="muted">{p.created_at_utc.slice(0, 16).replace("T", " ")}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}

    {#if detailError !== null}
      <p class="state state--error">{detailError}</p>
    {/if}

    {#if selected}
      <article class="panel" aria-label="Program detail">
        <h3>
          O{selected.program_number} · {selected.step_filename}
          <span class="badge badge--{selected.state}">{camStateLabel(selected.state)}</span>
        </h3>
        {#if selected.state !== "released"}
          <p class="state state--warn">Not released: do not run this program for production.</p>
        {/if}
        <p class="mono small">SHA-256 {selected.program_sha256}</p>
        <p class="small muted">
          FreeCAD {selected.freecad_version} · {selected.machine_name}
          {selected.machine_verified ? "" : "(placeholder limits)"}
          {#if selected.work_order_id} · work order {selected.work_order_id}{/if}
        </p>

        {#if selected.cycle_time}
          <p class="small">
            Estimated cycle time <strong>{formatDuration(selected.cycle_time.total_s)}</strong>
            (cutting {formatDuration(selected.cycle_time.feed_s)}, rapids
            {formatDuration(selected.cycle_time.rapid_s)}, {selected.cycle_time.tool_changes}
            tool change(s) {formatDuration(selected.cycle_time.tool_change_s)}). An
            estimate from the program and placeholder machine rates, not a measured time.
            {#if selected.cycle_time.feed_moves_without_f > 0}
              <strong>{selected.cycle_time.feed_moves_without_f} feed move(s) had no feed rate and are not counted.</strong>
            {/if}
          </p>
        {/if}

        <h4>Holes drilled ({selected.holes.length})</h4>
        <table class="grid">
          <thead>
            <tr>
              <th class="num">X</th><th class="num">Y</th><th class="num">Ø</th>
              <th>Kind</th><th class="num">T</th><th class="num">Tip Z</th>
            </tr>
          </thead>
          <tbody>
            {#each selected.holes as h, i (i)}
              <tr>
                <td class="num">{h.x}</td><td class="num">{h.y}</td>
                <td class="num">{h.diameter_mm}</td>
                <td>{h.through ? "through" : "blind"}</td>
                <td class="num">T{h.tool_number}</td>
                <td class="num">{h.tip_z.toFixed(3)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if selected.bores_not_drilled.length > 0}
          <p class="state state--warn">
            {selected.bores_not_drilled.length} bore(s) in this part are NOT in the program
            (side holes or holes from below). This program is not the whole part.
          </p>
        {/if}
        {#if selected.milling && selected.milling.milled.length > 0}
          <h4>Milled</h4>
          <ul>
            {#each selected.milling.milled as m, i (i)}
              <li class="small">
                {m.kind === "outline" ? "Outline" : `Pocket ${m.face}`} with T{m.tool_number},
                Z{m.z_top} down to Z{m.z_bottom}
              </li>
            {/each}
          </ul>
        {/if}
        {#if selected.milling && selected.milling.not_milled.length > 0}
          <div class="state state--warn">
            {selected.milling.not_milled.length} recess(es) are NOT milled by this program:
            <ul>
              {#each selected.milling.not_milled as n (n.face)}
                <li>At X{n.x} Y{n.y}, floor Z{n.z}: {n.reason}.</li>
              {/each}
            </ul>
          </div>
        {/if}

        <div class="buttons">
          <button type="button" class="link" onclick={saveProgram}>Save program file</button>
          {#each camActions(selected.state) as step (step)}
            <button
              type="button"
              class={step === "withdraw" ? "link link--danger" : "page__primary"}
              onclick={() => openStep(step)}
            >
              {stepLabels[step]}
            </button>
          {/each}
        </div>

        {#if activeStep === "dry-run"}
          <div class="step" aria-label="Dry run">
            <h4>Dry run on the machine</h4>
            <label class="field">
              Machine (as named in the shop)
              <input type="text" bind:value={dryRun.machine} />
            </label>
            <label><input type="checkbox" bind:checked={dryRun.graphic_check} /> Checked in the control's graphic simulation</label>
            <label><input type="checkbox" bind:checked={dryRun.air_cut} /> Ran as an air cut, work offset raised</label>
            <label><input type="checkbox" bind:checked={dryRun.single_block_reduced_overrides} /> Single block, rapid and feed override reduced</label>
            <label><input type="checkbox" bind:checked={dryRun.tool_lengths_checked} /> Tool lengths on the control match the tool list</label>
            <label>
              <input type="checkbox" bind:checked={dryRun.machine_limits_checked} />
              Spindle limit and clearance checked on the control
              {#if !selected.machine_verified}<strong>(required: placeholder limits)</strong>{/if}
            </label>
            <label class="field">
              Notes
              <textarea rows="2" bind:value={dryRun.notes}></textarea>
            </label>
            {#if dryRunGaps.length > 0}
              <p class="small muted">Still needed: {dryRunGaps.join(", ")}</p>
            {/if}
          </div>
        {:else if activeStep === "release"}
          <div class="step" aria-label="Sign release">
            <h4>Sign the release of this exact program</h4>
            <p class="small">
              You are signing program SHA-256
              <span class="mono">{selected.program_sha256}</span>. Any change to
              the program makes a new draft that needs its own dry run and
              signature.
            </p>
            {#if programText !== null}
              <pre class="program">{programText}</pre>
            {:else if stepError === null}
              <p class="state">Loading the stored program…</p>
            {/if}
          </div>
        {:else if activeStep === "first-article"}
          <div class="step" aria-label="First article">
            <h4>First article</h4>
            <label><input type="radio" bind:group={faPassed} value={true} /> Passed inspection</label>
            <label><input type="radio" bind:group={faPassed} value={false} /> Failed (back to draft)</label>
            <label class="field">
              Inspection reference
              <input type="text" bind:value={faRef} placeholder="QC inspection or report id" />
            </label>
            <label class="field">
              Notes
              <textarea rows="2" bind:value={faNotes}></textarea>
            </label>
          </div>
        {:else if activeStep === "withdraw"}
          <div class="step" aria-label="Withdraw">
            <h4>Withdraw to draft</h4>
            <label class="field">
              Reason
              <input type="text" bind:value={withdrawReason} />
            </label>
          </div>
        {/if}

        {#if activeStep !== null}
          {#if stepError !== null}
            <p class="state state--error">{stepError}</p>
          {/if}
          <div class="buttons">
            <button
              type="button"
              class="page__primary"
              disabled={stepBusy ||
                (activeStep === "dry-run" && dryRunGaps.length > 0) ||
                (activeStep === "release" && programText === null)}
              onclick={runStep}
            >
              {stepBusy ? "Working…" : stepLabels[activeStep]}
            </button>
            <button type="button" class="link" onclick={closeStep}>Cancel</button>
          </div>
        {/if}

        <h4>History</h4>
        {#if selected.events.length === 0}
          <p class="small muted">Draft made by {selected.created_by} at {selected.created_at_utc}.</p>
        {:else}
          <ol class="history">
            <li class="small">Draft made by {selected.created_by} at {selected.created_at_utc}</li>
            {#each selected.events as ev (ev.event_id)}
              <li class="small">
                {ev.action.replaceAll("_", " ")}: {ev.from_state} → {ev.to_state}, by
                {ev.operator_user_id} at {ev.at_utc}
              </li>
            {/each}
          </ol>
        {/if}
      </article>
    {/if}

    <CamToolLibrary
      {tools}
      maxRpm={machine?.machine.max_spindle_rpm ?? 0}
      onsaved={(t) => {
        tools = [...tools.filter((x) => x.tool_id !== t.tool_id), t].sort(
          (a, b) => a.tool_number - b.tool_number,
        );
      }}
    />
  {/if}
</section>

<style>
  .page {
    padding: var(--space-4) var(--space-5);
    color: var(--color-text-primary);
  }
  .page__head-row {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-3);
  }
  .page__title {
    margin: 0;
    font-size: var(--type-size-lg);
    font-weight: 500;
    color: var(--color-text-strong);
  }
  .page__lede {
    margin: var(--space-2) 0 var(--space-3) 0;
    max-width: 64ch;
    font-size: var(--type-size-sm);
    color: var(--color-text-secondary);
  }
  .page__primary {
    padding: var(--space-2) var(--space-4);
    background: var(--color-signal-positive, var(--color-text-strong));
    color: var(--color-surface-base, white);
    border: 0;
    border-radius: var(--radius-sm);
    font-size: var(--type-size-sm);
    font-weight: 500;
    cursor: pointer;
  }
  .page__primary:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .panel {
    margin: var(--space-4) 0;
    padding: var(--space-4);
    border: 1px solid var(--color-surface-divider);
    border-radius: var(--radius-sm);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .panel h3,
  .panel h4 {
    margin: var(--space-2) 0 0 0;
    color: var(--color-text-strong);
    font-weight: 500;
  }
  .row,
  .buttons {
    display: flex;
    gap: var(--space-3);
    flex-wrap: wrap;
    align-items: end;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    font-size: var(--type-size-sm);
  }
  .step {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    background: var(--color-surface-raised, transparent);
    border-left: 3px solid var(--color-signal-warning, var(--color-surface-divider));
    font-size: var(--type-size-sm);
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--type-size-sm);
  }
  .grid th,
  .grid td {
    text-align: left;
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--color-surface-divider);
  }
  .grid th {
    color: var(--color-text-muted);
    font-weight: 600;
    font-size: var(--type-size-xs);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .grid .num {
    text-align: right;
  }
  tbody tr {
    cursor: pointer;
  }
  tr.selected {
    background: var(--color-surface-raised, rgba(127, 127, 127, 0.12));
  }
  .badge {
    display: inline-block;
    padding: 0 var(--space-2);
    border-radius: var(--radius-sm);
    font-size: var(--type-size-xs);
    border: 1px solid var(--color-surface-divider);
  }
  .badge--released {
    border-color: var(--color-signal-positive, currentColor);
    color: var(--color-signal-positive, inherit);
  }
  .badge--draft,
  .badge--dry_run_recorded,
  .badge--released_first_article {
    border-color: var(--color-signal-warning, currentColor);
    color: var(--color-signal-warning, inherit);
  }
  .mono {
    font-family: var(--type-family-mono, ui-monospace, monospace);
  }
  .small {
    font-size: var(--type-size-xs);
  }
  .muted {
    color: var(--color-text-muted);
  }
  .program {
    max-height: 320px;
    overflow: auto;
    padding: var(--space-3);
    background: var(--color-surface-base);
    border: 1px solid var(--color-surface-divider);
    font-family: var(--type-family-mono, ui-monospace, monospace);
    font-size: var(--type-size-xs);
  }
  .issues {
    margin: 0;
    color: var(--color-signal-negative, inherit);
    font-size: var(--type-size-xs);
  }
  .history {
    margin: 0;
    padding-left: var(--space-4);
  }
  .state {
    font-size: var(--type-size-sm);
  }
  .state--muted {
    color: var(--color-text-muted);
  }
  .state--error {
    color: var(--color-signal-negative, inherit);
  }
  .state--warn {
    color: var(--color-signal-warning, inherit);
  }
  .link {
    background: none;
    border: 0;
    padding: 0;
    color: var(--color-text-link, inherit);
    text-decoration: underline;
    cursor: pointer;
    font-size: var(--type-size-sm);
  }
  .link--danger {
    color: var(--color-signal-negative, inherit);
  }
</style>
