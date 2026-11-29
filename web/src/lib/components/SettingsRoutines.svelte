<script lang="ts">
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import DockEmpty from "./DockEmpty.svelte";
  import OptionPicker from "./OptionPicker.svelte";
  import RoutineRow from "./RoutineRow.svelte";
  import RoutineScheduleField from "./RoutineScheduleField.svelte";
  import { missedRunLabels, onScheduleElapsed } from "../routineSchedule";
  import { api, ApiError, type Routine, type RoutineDraft } from "../api";
  import { app } from "../state/app.svelte";
  import { confirm } from "../state/confirm.svelte";
  import { toast } from "../state/toast.svelte";
  import { inspectRun, openRoutineRun, refreshRoutines, routines, runLabels, runTime, runTimeTitle, startRoutine } from "../state/routines.svelte";

  // onleave keeps or discards a draft, runs open, and closes Settings only when
  // open reports that it navigated.
  let { onleave }: { onleave: (open: () => Promise<boolean>) => Promise<boolean> } = $props();
  let draft = $state<RoutineDraft | null>(null);
  let original = $state<RoutineDraft | null>(null);
  let editing = $state("");
  let advanced = $state(false);
  const currentRoutine = $derived(routines.definitions.find(r => r.id === editing));
  const consumed = $derived(currentRoutine?.consumed);
  const calendarZone = $derived(!editing || draft?.schedule !== original?.schedule ||
    (draft?.enabled && !original?.enabled) ? routines.browserZone : currentRoutine?.timeZone || routines.zone);
  const armed = $derived(draft?.enabled || (consumed && draft?.schedule !== original?.schedule));
  const dirty = $derived(!!draft && JSON.stringify(draft) !== JSON.stringify(original));
  let busy = $state(false);
  let error = $state("");
  let conflictId = $state("");

  const permissionChoices: { value: RoutineDraft["mode"]; label: string }[] = [
    { value: "ask", label: "Ask" }, { value: "allowlist", label: "Allowlist" },
  ];
  const missedChoices = (Object.keys(missedRunLabels) as RoutineDraft["missed"][]).map((value) => ({
    value, label: missedRunLabels[value],
  }));
  const advancedSummary = $derived(draft ? [
    permissionChoices.find((c) => c.value === draft?.mode)?.label, missedRunLabels[draft.missed],
  ].filter(Boolean).join(" · ") : "");
  const projects = $derived(app.projects.map((p) => ({ value: p.path, label: p.name })));
  let preview = $state<{ next?: string; zone: string }>();
  let previewError = $state("");
  let invalidSchedule = $state(false);
  let elapsed = $state(false);
  $effect(() => {
    elapsed = false;
    if (draft && armed && (!original?.enabled || !editing || draft.schedule !== original.schedule) &&
        draft.schedule.trim().startsWith("@once") && preview?.next) {
      return onScheduleElapsed(preview.next, () => elapsed = true);
    }
  });

  $effect(() => {
    const schedule = draft?.schedule.trim();
    const id = editing;
    // Resuming an interval gives it a new anchor.
    void draft?.enabled;
    const zone = calendarZone;
    previewError = "";
    invalidSchedule = false;
    preview = undefined;
    if (!schedule) return;
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const result = await api.previewRoutine(schedule, id, zone === "Server local time" ? undefined : zone);
        if (current) preview = result;
      } catch (err) {
        if (!current) return;
        invalidSchedule = err instanceof ApiError && err.status === 400;
        previewError = err instanceof Error ? err.message : "Could not preview the schedule.";
      }
    }, 250);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });

  export function flush() {}

  export async function canLeave() {
    if (busy) return false;
    if (!dirty) return true;
    return confirm({ title: "Discard routine changes?", body: "Your changes have not been saved.", confirmLabel: "Discard" });
  }

  function edit(r?: Routine) {
    editing = r?.id ?? "";
    draft = {
      name: r?.name ?? "", prompt: r?.prompt ?? "", schedule: r?.schedule ?? "@daily",
      project: r?.project ?? app.projects.find((p) => p.path === app.projectPath)?.path ?? app.projects[0]?.path ?? "",
      mode: r?.mode ?? "ask", missed: r?.missed ?? "run_once", enabled: r?.enabled ?? true,
    };
    advanced = false;
    original = $state.snapshot(draft);
    error = "";
  }

  async function act(work: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = "";
    conflictId = "";
    try {
      await work();
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        if (err.body?.code === "once_elapsed") elapsed = true;
        const run = err.body?.run;
        if (run && typeof run === "object" && "id" in run && typeof run.id === "string") conflictId = run.id;
      }
      error = err instanceof Error ? err.message : "Could not change the routine.";
    } finally {
      busy = false;
    }
  }

  function save(runNow = false) {
    if (!draft || (editing && !dirty) || !draft.schedule.trim() || invalidSchedule) return;
    const changes = $state.snapshot(draft);
    void act(async () => {
      if (editing && original) {
        const patch = Object.fromEntries(Object.entries(changes).filter(([key, value]) =>
          original?.[key as keyof RoutineDraft] !== value));
        if (changes.schedule !== original.schedule) patch.enabled = !!armed;
        await api.updateRoutine(editing, { ...patch, runNow });
      } else {
        await api.createRoutine({ ...changes, runNow });
      }
      draft = null;
      await refreshRoutines();
    });
  }

  function setEnabled(id: string, enabled: boolean) {
    if (enabled && editing === id && draft && original && draft.schedule !== original.schedule) {
      draft.enabled = true;
      return;
    }
    void act(async () => {
      try {
        await api.updateRoutine(id, { enabled });
      } catch (err) {
        if (!(err instanceof ApiError && err.body?.code === "once_elapsed")) throw err;
        if (!draft) {
          const routine = routines.definitions.find(r => r.id === id);
          if (!routine) throw err;
          edit(routine);
        }
        if (draft) draft.enabled = true;
        return;
      }
      if (editing === id && draft && original) {
        draft.enabled = enabled;
        original.enabled = enabled;
      }
      await refreshRoutines();
    });
  }

  async function remove(r: Routine) {
    const active = routines.runs.some((run) => run.routineId === r.id && !run.finishedAt);
    const body = active
      ? "Its conversations stay in the sidebar. The current run continues until it finishes."
      : "Its conversations stay in the sidebar.";
    if (!(await confirm({ title: `Delete ${r.name}?`, body, confirmLabel: "Delete" }))) return;
    await act(async () => {
      await api.deleteRoutine(r.id);
      await refreshRoutines();
    });
  }

  function run(r: Routine) {
    void act(async () => {
      const result = await startRoutine(r.id);
      toast(`${r.name}: ${runLabels[result.status]}`, "info");
    });
  }
</script>

{#if routines.error || error}
  <p class="text-[13px] text-crit" role="alert">{error || routines.error}</p>
  {#if conflictId}
    {@const active = routines.runs.find((r) => r.id === conflictId)}
    {#if active?.sessionId}<button class="btn btn-sm btn-ghost self-start" onclick={() => onleave(async () => (await openRoutineRun(active)) === "opened")}>Open active run</button>{/if}
  {/if}
{/if}

{#if draft}
  <form class="field-card" onsubmit={(e) => { e.preventDefault(); if (!elapsed) save(); }}>
    <h4 class="field-head">{editing ? "Edit routine" : "New routine"}</h4>
    <div class="grid gap-3 sm:grid-cols-2">
      <label class="flex min-w-0 flex-col gap-1.5">
        <span class="label">Name</span>
        <input class="input" required bind:value={draft.name} />
      </label>
      <div class="flex min-w-0 flex-col gap-1.5">
        <span class="label">Project</span>
        <OptionPicker label="Project" value={draft.project} options={projects} placeholder="Choose a project"
          onpick={(value) => { if (draft) draft.project = value; }} />
      </div>
    </div>
    <label class="flex flex-col gap-1.5">
      <span class="label">Prompt</span><textarea class="input" rows="4" required bind:value={draft.prompt}></textarea>
      <span class="text-[11.5px] text-muted">Runs in the project folder, including uncommitted changes.</span>
    </label>
    <RoutineScheduleField bind:value={draft.schedule}
      zone={preview?.zone || calendarZone} serverZone={routines.zone}
      browserZone={routines.browserZone} occurrence={preview?.next}
      nextTitle={preview?.next && armed ? runTimeTitle(preview.next) : undefined}
      nextRun={preview?.next && armed ? runTime(preview.next) : ""}
      error={previewError} {elapsed} />
    <div class="border-t border-hair pt-3">
      <button type="button" class="advanced" aria-expanded={advanced} onclick={() => (advanced = !advanced)}>
        <span class="caret" class:is-open={advanced}><CaretRight /></span>
        <span class="font-medium text-ink">Advanced</span>
        {#if !advanced}<span class="min-w-0 truncate text-muted">{advancedSummary}</span>{/if}
      </button>
      {#if advanced}
        <div class="mt-3 grid gap-3 sm:grid-cols-2">
          <div class="flex min-w-0 flex-col gap-1.5">
            <span class="label">Permissions</span>
            <OptionPicker label="Permissions" value={draft.mode} options={permissionChoices} onpick={(value) => { if (draft) draft.mode = value; }} />
          </div>
          <div class="flex min-w-0 flex-col gap-1.5">
            <span class="label">Missed runs</span>
            <OptionPicker label="Missed runs" value={draft.missed} options={missedChoices} onpick={(value) => { if (draft) draft.missed = value; }} />
          </div>
        </div>
      {/if}
    </div>
    <div class="flex flex-wrap items-center gap-2 border-t border-hair pt-3">
      {#if editing && !consumed}
        <button type="button" class="btn btn-sm btn-ghost" disabled={busy}
          onclick={() => {
            if (!draft || !original) return;
            if (draft.enabled !== original.enabled) draft.enabled = original.enabled;
            else setEnabled(editing, !draft.enabled);
          }}>{draft.enabled !== original?.enabled ? "Cancel resume" : draft.enabled ? "Pause" : "Resume"}</button>
      {/if}
      <span class="flex-1"></span>
      <button type="button" class="btn btn-sm btn-ghost" disabled={busy} onclick={async () => { if (await canLeave()) { draft = null; error = ""; } }}>Cancel</button>
      {#if elapsed}
        <button type="button" class="btn btn-sm btn-primary" disabled={busy || !projects.some((p) => p.value === draft?.project)}
          onclick={(e) => { if (e.currentTarget.form?.reportValidity()) save(true); }}>Run now</button>
      {:else}
        <button class="btn btn-sm btn-primary" disabled={busy || (!!editing && !dirty) || !draft.schedule.trim() || invalidSchedule || !projects.some((p) => p.value === draft?.project)}>
          {editing ? "Save routine" : "Create routine"}
        </button>
      {/if}
    </div>
  </form>
{:else}
  {#if routines.definitions.length}
  <div class="flex justify-end">
    <button class="btn btn-sm btn-primary" disabled={busy || !app.projects.length || !routines.loaded || !!routines.error} onclick={() => edit()}>New routine</button>
  </div>
  {/if}
  {#each routines.definitions as r (r.id)}
    {@const last = routines.runs.find((run) => run.routineId === r.id)}
    <RoutineRow routine={r} {last} {busy} onedit={() => edit(r)} onrun={() => run(r)}
      ontoggle={() => setEnabled(r.id, !r.enabled)} ondelete={() => remove(r)}
      oninspect={(run) => run.sessionId && !run.sessionDeleted ? onleave(async () => (await openRoutineRun(run)) === "opened") : inspectRun(run)} />
  {:else}
    {#if !routines.error}
      {#if routines.loaded}
        <DockEmpty title="No routines yet"
          description="Run a prompt on a schedule in one of your projects.">
          {#snippet graphic()}
            <svg class="stopwatch" width="56" height="62" viewBox="0 0 88 98" aria-hidden="true"
              fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round">
              <path d="M37.5 18.5 37.3 12 28 12.1 27.8 4.2Q43.5 3.6 60 4L60.2 11.9 50.8 12 51 18.5" />
              <path class="dial" d="M44 16.8C65.4 16.5 82.8 33.5 82.9 55.3 83 77.6 66.1 94 44.3 94.2 22.2 94.4 5.3 77.9 5 56.1 4.7 34.8 21.8 17.1 44 16.8Z" />
              <path d="M43.7 27.9 43.9 59.1Q43.9 60.2 45 59.6L64.2 49" />
            </svg>
          {/snippet}
          <button class="btn btn-ghost mt-2" disabled={busy || !projects.length}
            title={!projects.length ? "Add a project to schedule a routine." : undefined}
            onclick={() => edit()}>New routine</button>
        </DockEmpty>
      {:else}
        <p class="grid flex-1 place-items-center px-6 text-center text-[13px] text-muted">Loading routines</p>
      {/if}
    {/if}
  {/each}
{/if}

<style>
  .advanced {
    display: flex;
    width: 100%;
    min-width: 0;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    text-align: left;
  }
  .caret {
    display: inline-grid;
    place-items: center;
    color: var(--border-2);
    transition: transform 120ms ease;
  }
  .caret.is-open { transform: rotate(90deg); }
  .caret :global(svg) {
    width: 13px;
    height: 13px;
  }
  .stopwatch {
    flex-shrink: 0;
    margin-bottom: 8px;
    color: var(--text-2);
  }
  .dial { fill: color-mix(in srgb, var(--surface-2) 82%, var(--brand)); }
</style>
