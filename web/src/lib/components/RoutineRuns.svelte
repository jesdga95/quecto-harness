<script lang="ts">
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import { routines, routineDeleted, runOrigins, runLabels, runTime, runTimeTitle, runTone } from "../state/routines.svelte";
  import type { RoutineRun } from "../api";

  let { runs, onpick }: { runs: RoutineRun[]; onpick: (run: RoutineRun, index: number) => void } = $props();

  // The inbox lists what needs attention: a run waiting on a decision, then
  // one still running, then any result not yet read, newest first in each.
  const rank = (r: RoutineRun) =>
    r.status === "waiting_permission" || r.status === "waiting_answer" ? 0 : r.status === "running" ? 1 : r.revision > r.seen ? 2 : -1;
  const at = (r: RoutineRun) => Date.parse(r.scheduledAt || r.startedAt) || 0;
  const sorted = $derived(runs.filter((r) => rank(r) >= 0)
    .map((r, i) => ({ r, i })).sort((a, b) => rank(a.r) - rank(b.r) || at(b.r) - at(a.r) || a.i - b.i).map((x) => x.r));
</script>

{#if routines.error}
  <p class="px-5 py-3 text-[13px] text-crit" role="alert">{routines.error}</p>
{/if}
{#each sorted as run, i (run.id)}
  <button class="inbox-row" onclick={() => onpick(run, i)}>
    <span class="slot">{#if run.revision > run.seen}<span class="finished" role="img" aria-label="Unread"></span>{/if}</span>
    <span class="min-w-0 flex-1">
      <span class="block truncate text-[13.5px] font-medium">{run.name}</span>
      <span class="block truncate text-[12px] text-muted" title={runTimeTitle(run.scheduledAt || run.startedAt)}>
        {[runOrigins[run.trigger], runTime(run.scheduledAt || run.startedAt, routines.zone, true), routineDeleted(run.routineId) ? "Routine deleted" : ""].filter(Boolean).join(" · ")}
      </span>
    </span>
    <span class="shrink-0 text-[13px] {runTone(run.status) || 'text-muted'}">
      {runLabels[run.status]}
    </span>
    <CaretRight size={14} class="shrink-0 text-muted" />
  </button>
{:else}
  {#if !routines.error}
    <p class="px-5 py-8 text-center text-[13px] text-muted">{routines.loaded ? "No runs need attention." : "Loading routine runs"}</p>
  {/if}
{/each}

<style>
  .inbox-row {
    display: flex;
    width: 100%;
    align-items: center;
    gap: 12px;
    padding: 11px 16px 11px 8px;
    border-bottom: 1px solid var(--border);
    text-align: left;
  }
  .inbox-row:last-child { border-bottom: 0; }
  .inbox-row:hover { background: var(--surface-2); }
  .slot {
    position: relative;
    width: 12px;
    height: 12px;
    flex-shrink: 0;
    margin-left: 8px;
  }
  .slot .finished { position: absolute; inset: 0; margin: 0; left: 0; top: 0; }
</style>
