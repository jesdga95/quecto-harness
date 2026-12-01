<script lang="ts">
  import EmptyState from "./EmptyState.svelte";
  import Clock from "phosphor-svelte/lib/ClockIcon";
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import Plus from "phosphor-svelte/lib/PlusIcon";
  import { untrack } from "svelte";
  import type { Routine, RoutineDraft, RoutineRun } from "../api";
  import { app, confirmFullAuto, deleteRoutine, loadRoutines, runRoutine, saveRoutine, selectSession } from "../state/app.svelte";
  import { confirm } from "../state/confirm.svelte";
  import OptionPicker from "./OptionPicker.svelte";
  import SplitDialog from "./SplitDialog.svelte";
  import TimeField from "../ui/TimeField.svelte";

  let { onclose }: { onclose: () => void } = $props();

  const REPEATS: { value: RoutineDraft["repeat"]; label: string }[] = [
    { value: "daily", label: "Every day" },
    { value: "weekdays", label: "Weekdays" },
    { value: "weekly", label: "Every week" },
    { value: "once", label: "Once" },
  ];
  const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"].map(
    (label, i) => ({ value: String(i), label }),
  );
  const MODES: { value: RoutineDraft["mode"]; label: string; hint: string }[] = [
    { value: "ask", label: "Ask", hint: "Every command and change is asked." },
    { value: "allowlist", label: "Allowlist", hint: "Writes and allowed commands run." },
    { value: "full", label: "Full auto", hint: "Everything runs, unreviewed." },
  ];

  // A routine runs on the clock of the browser that made it.
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;

  let draft = $state<RoutineDraft | null>(null);
  let base = $state("");
  let busy = $state(false);
  // A time typed that does not read as one. It belongs to the draft, holds
  // Save until it is corrected, and goes when the draft does.
  let pendingTime = $state<string | null>(null);

  const stored = $derived(app.routines.find((r) => r.id === draft?.id));
  const dirty = $derived(draft !== null && (JSON.stringify(draft) !== base || pendingTime !== null));
  const projects = $derived(app.projects.map((p) => ({ value: p.path, label: p.name })));

  function record(r?: Routine): RoutineDraft {
    if (!r) {
      return {
        id: "", name: "", project: app.projectPath || (app.projects[0]?.path ?? ""), prompt: "",
        repeat: "daily", time: "09:00", day: 1, date: "", zone, mode: "ask", enabled: true, catch_up: true,
      };
    }
    const { next: _n, runs: _r, ...rest } = $state.snapshot(r);
    return rest;
  }

  function show(r?: Routine) {
    pendingTime = null;
    draft = record(r);
    base = JSON.stringify(draft);
  }

  void loadRoutines().then(() => {
    if (!untrack(() => draft) && app.routines[0]) show(app.routines[0]);
  });

  async function letGo(): Promise<boolean> {
    if (!dirty) return true;
    return confirm({ title: "Discard routine changes?", body: "What was typed is not saved.", confirmLabel: "Discard" });
  }

  async function select(r?: Routine) {
    if (r && r.id === draft?.id) return;
    if (await letGo()) show(r);
  }

  async function leave() {
    if (await letGo()) onclose();
  }

  function edit(patch: Partial<RoutineDraft>) {
    if (draft) draft = { ...draft, ...patch };
  }

  async function pickMode(mode: RoutineDraft["mode"]) {
    if (mode === "full" && draft?.mode !== "full" && !(await confirmFullAuto("It applies to every run of this routine."))) return;
    edit({ mode });
  }

  async function act(work: () => Promise<void>) {
    if (busy) return;
    busy = true;
    await work();
    busy = false;
  }

  const save = () =>
    act(async () => {
      if (!draft) return;
      const id = await saveRoutine($state.snapshot(draft));
      if (id) show(app.routines.find((r) => r.id === id));
    });

  async function remove() {
    const name = stored?.name;
    if (!stored) {
      draft = null;
      return;
    }
    const ok = await confirm({ title: `Delete ${name}?`, body: "Its conversations are kept.", confirmLabel: "Delete" });
    if (!ok) return;
    await deleteRoutine(stored.id);
    if (app.routines[0]) show(app.routines[0]);
    else draft = null;
  }

  async function open(run: RoutineRun) {
    if (!run.session || !(await letGo())) return;
    onclose();
    await selectSession(run.session);
  }

  function when(at: string): string {
    return new Date(at).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  }

  function word(r: Routine): string {
    if (r.runs.some((run) => run.state === "waiting")) return "Waiting";
    return r.enabled ? "" : "Paused";
  }

  function line(r: Routine | undefined): string {
    if (!r) return "Not saved";
    return r.enabled && r.next ? `Next run ${when(r.next)}` : "Paused";
  }
</script>

<SplitDialog label="Routines" title="Routines" onclose={leave}>
  {#snippet rail()}
    <nav class="-mx-1 min-h-0 flex-1 overflow-y-auto px-1">
      <div class="rail-group">
        {#each app.routines as r (r.id)}
          <button class="rail-row" class:is-active={r.id === draft?.id} onclick={() => select(r)}>
            <span class="min-w-0 flex-1">
              <span class="block truncate">{r.name}</span>
              <span class="rail-sub">{REPEATS.find((o) => o.value === r.repeat)?.label}</span>
            </span>
            {#if word(r)}
              <span class="shrink-0 text-[11px] text-muted">{word(r)}</span>
            {/if}
            <CaretRight size={14} class="rail-chevron" />
          </button>
        {/each}
        {#if draft && !draft.id}
          <button class="rail-row is-active">
            <span class="min-w-0 flex-1 truncate">{draft.name || "New routine"}</span>
            <span class="shrink-0 text-[11px] text-muted">Not saved</span>
            <CaretRight size={14} class="rail-chevron" />
          </button>
        {/if}
      </div>
    </nav>
    <button class="rail-add" onclick={() => select()}>
      <Plus size={14} />
      New routine
    </button>
  {/snippet}

  {#snippet detail()}
    {#if draft}
      <header class="shrink-0 border-b border-hair px-6 pt-4 pr-14 pb-3.5">
        <div class="flex min-w-0 flex-col gap-0.5">
          <h3 class="truncate text-[17px] font-medium">{draft.name || "New routine"}</h3>
          <span class="truncate text-[12px] text-muted">{line(stored)}</span>
        </div>
      </header>

      <div class="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto px-6 pt-4 pb-6">
        <div class="field-card">
          <label class="flex cursor-pointer items-center justify-between gap-6">
            <span class="text-[13px]">Enabled</span>
            <input class="switch" type="checkbox" checked={draft.enabled} onchange={(e) => edit({ enabled: e.currentTarget.checked })} />
          </label>
          <div class="grid grid-cols-2 gap-3">
            <label class="flex flex-col gap-1.5">
              <span class="label">Name</span>
              <input class="input" value={draft.name} oninput={(e) => edit({ name: e.currentTarget.value })} />
            </label>
            <div class="flex min-w-0 flex-col gap-1.5">
              <span class="label">Project</span>
              <OptionPicker label="Project" value={draft.project} options={projects} onpick={(project) => edit({ project })} />
            </div>
          </div>
          <label class="flex flex-col gap-1.5">
            <span class="label">Prompt</span>
            <textarea class="input" rows="3" value={draft.prompt} oninput={(e) => edit({ prompt: e.currentTarget.value })}></textarea>
          </label>
        </div>

        <div class="field-card">
          <h4 class="field-head">Schedule</h4>
          <div class="grid grid-cols-2 gap-3">
            <div class="flex min-w-0 flex-col gap-1.5">
              <span class="label">Repeats</span>
              <OptionPicker label="Repeats" value={draft.repeat} options={REPEATS} onpick={(repeat) => edit({ repeat })} />
            </div>
            <div class="flex min-w-0 flex-col gap-1.5">
              <span class="label">Time{draft.zone && draft.zone !== zone ? ` in ${draft.zone}` : ""}</span>
              <TimeField
                label="Time"
                value={draft.time}
                onchange={(time) => edit({ time })}
                pending={pendingTime}
                onpending={(text) => (pendingTime = text)}
              />
            </div>
            {#if draft.repeat === "weekly"}
              <div class="flex min-w-0 flex-col gap-1.5">
                <span class="label">Day</span>
                <OptionPicker label="Day" value={String(draft.day)} options={DAYS} onpick={(day) => edit({ day: Number(day) })} />
              </div>
            {:else if draft.repeat === "once"}
              <label class="flex flex-col gap-1.5">
                <span class="label">Date</span>
                <input class="input num" placeholder="YYYY-MM-DD" value={draft.date} oninput={(e) => edit({ date: e.currentTarget.value.trim() })} />
              </label>
            {/if}
          </div>
          <label class="flex cursor-pointer items-center justify-between gap-6">
            <span class="flex flex-col gap-0.5">
              <span class="text-[13px]">Catch up</span>
              <span class="text-[12px] text-muted">Run a missed occurrence when the harness starts.</span>
            </span>
            <input class="switch" type="checkbox" checked={draft.catch_up} onchange={(e) => edit({ catch_up: e.currentTarget.checked })} />
          </label>
          <div class="flex flex-col gap-1.5">
            <span class="label">Permissions</span>
            <OptionPicker label="Permissions" value={draft.mode} options={MODES} onpick={pickMode} />
          </div>
        </div>

        {#if stored}
          <div class="field-card !gap-1.5 !pb-2">
            <h4 class="field-head">Runs</h4>
            <ul class="-mx-2 flex flex-col">
              {#each stored.runs as run (run.at)}
                <li>
                  <button
                    class="flex min-h-[34px] w-full items-center justify-between gap-4 rounded-[10px] px-2 text-left text-[13px] enabled:hover:bg-(--surface-2)"
                    disabled={!run.session}
                    onclick={() => open(run)}
                  >
                    <span>{when(run.at)}</span>
                    <span class="flex min-w-0 items-center gap-1.5 text-[12px] text-muted">
                      <span class="truncate">
                        {run.error || (run.state === "waiting" ? "Waiting on you" : run.state === "running" ? "Running" : "")}
                      </span>
                      {#if run.session}<CaretRight size={14} />{/if}
                    </span>
                  </button>
                </li>
              {:else}
                <li><EmptyState compact icon={Clock} title="No runs yet" text="Each run shows here." /></li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>

      <footer class="flex shrink-0 items-center justify-end gap-2.5 border-t border-hair bg-panel px-6 py-3">
        <button class="btn btn-danger !border-transparent" onclick={remove}>{stored ? "Delete" : "Discard"}</button>
        {#if stored}
          <button class="btn btn-ghost !border-transparent" disabled={busy || dirty} onclick={() => act(() => runRoutine(stored.id))}>
            Run now
          </button>
        {/if}
        <button class="btn btn-primary" disabled={busy || (!dirty && !!stored) || !draft.name || !draft.prompt || pendingTime !== null} onclick={save}>
          {busy ? "Saving" : "Save"}
        </button>
      </footer>
    {:else}
      <EmptyState icon={Clock} title="No routines yet" text="Run a prompt on a schedule in a project." />
    {/if}
  {/snippet}
</SplitDialog>
