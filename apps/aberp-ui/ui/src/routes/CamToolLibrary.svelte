<script lang="ts">
  // ADR-0129 D19–D23 — the shop's tool library, the one source of the tools
  // FreeCAD is given. Tools are edited or deactivated, never deleted: programs
  // record the tools they were made with. The server validates again.
  import { saveCamTool, type CamTool, type CamToolInput } from "../lib/api";
  import { KIND_MILL, asKind, newTool, templateTools, toolProblems } from "../lib/cam-programs";

  let {
    tools,
    maxRpm,
    onsaved,
  }: { tools: CamTool[]; maxRpm: number; onsaved: (t: CamTool) => void } = $props();

  // `null` id = a new tool.
  let editing: { id: string | null; input: CamToolInput } | null = $state(null);
  let peckText = $state("");
  let saving = $state(false);
  let saveError: string | null = $state(null);

  function nextNumber(): number {
    return Math.max(0, ...tools.map((t) => t.tool_number)) + 1;
  }

  function openNew() {
    editing = { id: null, input: newTool(nextNumber()) };
    peckText = "";
    saveError = null;
  }

  function openEdit(t: CamTool) {
    const { tool_id, updated_by: _b, updated_at_utc: _a, ...input } = t;
    editing = { id: tool_id, input: { ...input } };
    peckText = t.peck_depth_mm === null ? "" : String(t.peck_depth_mm);
    saveError = null;
  }

  // D31: adds only what is missing: an existing T number, or a drill size the
  // library already has, is left alone.
  async function addTemplate() {
    saving = true;
    saveError = null;
    const numbers = new Set(tools.map((t) => t.tool_number));
    const drills = new Set(tools.filter((t) => t.kind === "drill").map((t) => t.diameter_mm));
    try {
      for (const t of templateTools()) {
        if (numbers.has(t.tool_number) || (t.kind === "drill" && drills.has(t.diameter_mm))) continue;
        onsaved(await saveCamTool(null, t));
      }
    } catch (err) {
      saveError = String(err);
    } finally {
      saving = false;
    }
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (editing === null) return;
    const input: CamToolInput = {
      ...editing.input,
      peck_depth_mm: peckText.trim() === "" ? null : Number(peckText),
    };
    const problems = toolProblems(input, maxRpm);
    if (problems.length > 0) {
      saveError = problems.join("; ");
      return;
    }
    saving = true;
    saveError = null;
    try {
      onsaved(await saveCamTool(editing.id, input));
      editing = null;
    } catch (err) {
      saveError = String(err);
    } finally {
      saving = false;
    }
  }
</script>

<section class="tools" aria-labelledby="tools-title">
  <div class="tools__head">
    <h3 id="tools-title">Tool library</h3>
    <button type="button" class="link" onclick={openNew}>+ Add tool</button>
    <button type="button" class="link" disabled={saving} onclick={addTemplate}>+ Add standard set (template)</button>
  </div>
  <p class="small muted">
    The drills and end mills on the machine, by T number. Drafts take their tools from here. A tool
    that leaves the machine is deactivated, not deleted.
  </p>

  {#if tools.some((t) => t.active && t.description.startsWith("TEMPLATE "))}
    <p class="state state--warn">
      Tools marked TEMPLATE hold typical values for aluminium and made-up T numbers. Match
      each one to the tool in the machine before running a program.
    </p>
  {/if}
  {#if saveError !== null && editing === null}
    <p class="state state--error">{saveError}</p>
  {/if}

  {#if editing !== null}
    <form class="tool-form" onsubmit={save}>
      <label>T <input class="n" type="number" min="1" max="999" bind:value={editing.input.tool_number} /></label>
      <label>Ø mm <input class="n" type="number" step="0.001" bind:value={editing.input.diameter_mm} /></label>
      <label>Kind
        <select
          value={editing.input.kind}
          onchange={(e) => {
            if (editing) editing.input = asKind(editing.input, e.currentTarget.value);
            peckText = "";
          }}
        >
          <option value="drill">Drill</option>
          <option value={KIND_MILL}>End mill (centre-cutting)</option>
        </select>
      </label>
      {#if editing.input.kind !== KIND_MILL}
        <label>Point ° <input class="n" type="number" step="0.1" bind:value={editing.input.point_angle_deg} /></label>
      {/if}
      <label>rpm <input class="n" type="number" bind:value={editing.input.spindle_rpm} /></label>
      <label>Feed mm/min <input class="n" type="number" step="0.1" bind:value={editing.input.feed_mm_min} /></label>
      {#if editing.input.kind === KIND_MILL}
        <label>Plunge mm/min <input class="n" type="number" step="0.1" bind:value={editing.input.plunge_feed_mm_min} /></label>
        <label>Step down mm <input class="n" type="number" step="0.01" bind:value={editing.input.step_down_mm} /></label>
        <label>Max depth below part top mm <input class="n" type="number" step="0.1" bind:value={editing.input.max_depth_mm} /></label>
      {:else}
        <label>Peck mm <input class="n" type="text" placeholder="none" bind:value={peckText} /></label>
      {/if}
      <label class="wide">Description <input type="text" maxlength="200" bind:value={editing.input.description} /></label>
      <label><input type="checkbox" bind:checked={editing.input.active} /> Active</label>
      <div class="tool-form__actions">
        <button type="submit" class="page__primary" disabled={saving}>
          {saving ? "Saving…" : editing.id === null ? "Add tool" : "Save tool"}
        </button>
        <button type="button" class="link" onclick={() => (editing = null)}>Cancel</button>
      </div>
      {#if saveError !== null}
        <p class="state state--error">{saveError}</p>
      {/if}
    </form>
  {/if}

  {#if tools.length === 0}
    <p class="state">No tools yet.</p>
  {:else}
    <table class="grid">
      <thead>
        <tr>
          <th class="num">T</th>
          <th>Kind</th>
          <th class="num">Ø mm</th>
          <th class="num">Point °</th>
          <th class="num">rpm</th>
          <th class="num">Feed</th>
          <th class="num">Peck</th>
          <th>Description</th>
          <th>Status</th>
        </tr>
      </thead>
      <tbody>
        {#each tools as t (t.tool_id)}
          <tr class:inactive={!t.active} onclick={() => openEdit(t)}>
            <td class="num">T{t.tool_number}</td>
            <td>{t.kind === KIND_MILL ? "End mill" : "Drill"}</td>
            <td class="num">{t.diameter_mm}</td>
            <td class="num">{t.kind === KIND_MILL ? "—" : t.point_angle_deg}</td>
            <td class="num">{t.spindle_rpm}</td>
            <td class="num">{t.feed_mm_min}</td>
            <td class="num">{t.peck_depth_mm ?? "—"}</td>
            <td>{t.description}</td>
            <td>{t.active ? "active" : "inactive"}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</section>

<style>
  .tools {
    margin-top: var(--space-6, 1.5rem);
  }
  .tools__head {
    display: flex;
    align-items: baseline;
    gap: var(--space-4, 1rem);
  }
  .tool-form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2, 0.5rem) var(--space-4, 1rem);
    align-items: end;
    margin: var(--space-3, 0.75rem) 0;
  }
  .tool-form label {
    display: flex;
    flex-direction: column;
    font-size: var(--type-size-sm, 0.875rem);
  }
  .tool-form .wide {
    flex: 1 1 16em;
  }
  .tool-form__actions {
    display: flex;
    gap: var(--space-3, 0.75rem);
    align-items: center;
  }
  input.n {
    width: 6em;
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
  }
  .grid th,
  .grid td {
    padding: var(--space-1, 0.25rem) var(--space-2, 0.5rem);
    border-bottom: 1px solid var(--color-surface-divider);
    text-align: left;
  }
  .grid .num {
    text-align: right;
  }
  tbody tr {
    cursor: pointer;
  }
  tr.inactive {
    opacity: 0.55;
  }
</style>
