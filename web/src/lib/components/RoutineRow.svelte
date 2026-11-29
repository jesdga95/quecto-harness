<script lang="ts">
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import ArrowClockwise from "phosphor-svelte/lib/ArrowClockwiseIcon";
  import ClockClockwise from "phosphor-svelte/lib/ClockClockwiseIcon";
  import Play from "phosphor-svelte/lib/PlayIcon";
  import Pause from "phosphor-svelte/lib/PauseIcon";
  import RowMenu from "./RowMenu.svelte";
  import type { Routine, RoutineRun } from "../api";
  import { fileName } from "../format";
  import { differentZone, onceLabel, readSchedule, ruleLabel, zoneSuffix } from "../routineSchedule";
  import { app } from "../state/app.svelte";
  import { routines, runLabels, runTime, runTimeTitle, runTone } from "../state/routines.svelte";

  let { routine, last, busy, onedit, onrun, ontoggle, ondelete, oninspect }: {
    routine: Routine; last?: RoutineRun; busy: boolean;
    onedit: () => void; onrun: () => void; ontoggle: () => void; ondelete: () => void;
    oninspect: (run: RoutineRun) => void;
  } = $props();

  const project = $derived(app.projects.find(p => p.path === routine.project)?.name ?? fileName(routine.project));
  const different = $derived(differentZone(routines.zone, routines.browserZone));
  const rule = $derived(readSchedule(routine.schedule, routine.next));
  const foreignRule = $derived(differentZone(routine.timeZone || routines.zone, routines.browserZone));
  const shownZone = $derived(rule.date && routine.next ? routines.browserZone : routine.timeZone || routines.zone);
  const schedule = $derived(routine.consumed ? "Once" : foreignRule && rule.frequency ? rule.frequency :
    (rule.date && routine.next ? onceLabel(routine.next) : ruleLabel(routine.schedule, routine.next)) +
    zoneSuffix(routines.zone, routines.browserZone, routine.next, shownZone));
  const unread = $derived(last && last.seen < last.revision);
  const waiting = $derived(last?.status === "waiting_permission" || last?.status === "waiting_answer");
  const inspect = $derived(last && (unread || waiting) ? last : undefined);
  const paused = $derived(!routine.enabled && !routine.consumed);
  const result = $derived.by(() => {
    if (!last || (paused && !inspect)) return "";
    const time = last.finishedAt ? runTime(last.finishedAt, routines.zone, true) : "";
    return [runLabels[last.status], time].filter(Boolean).join(" ");
  });
  const next = $derived(!result && routine.enabled && !rule.date && routine.next
    ? "Next " + runTime(routine.next, routines.zone, true) : "");
  const summary = $derived([project, schedule, paused && "Paused", result || next].filter(Boolean).join(" · "));
  const actions = $derived([
    { label: routine.consumed ? "Run again" : "Run now", icon: routine.consumed ? ArrowClockwise : Play, select: onrun },
    ...(routine.consumed ? [] : [{ label: paused ? "Resume" : "Pause", icon: paused ? ClockClockwise : Pause, select: ontoggle }]),
    { label: "Edit", icon: PencilSimple, select: onedit },
  ]);
</script>

<div class="routine-row relative">
  <button class="field-card routine-card w-full min-w-0 text-left" disabled={busy}
    aria-label={inspect ? 'Open latest run for ' + routine.name : 'Edit ' + routine.name}
    aria-describedby={'routine-prompt-' + routine.id + ' routine-status-' + routine.id}
    onclick={() => inspect ? oninspect(inspect) : onedit()}>
    <span class="field-head block truncate pr-14">{routine.name}</span>
    <span id={'routine-prompt-' + routine.id} class="block truncate text-[13px] text-muted" title={routine.prompt}>{routine.prompt}</span>
    <span id={'routine-status-' + routine.id} class="routine-status text-[12px] text-muted" title={summary}>
      <span class="project truncate">{project}</span><span aria-hidden="true"> · </span>
      <span class="truncate" class:shrink-0={routine.consumed} title={different || foreignRule ? rule.label + " (" + shownZone + ")" : undefined}>{schedule}</span>
      {#if paused}<span class="shrink-0"> · Paused</span>{/if}
      {#if result || next}<span aria-hidden="true"> · </span><span title={runTimeTitle(result ? last?.finishedAt : routine.next)} class={'outcome truncate ' + (result && last ? runTone(last.status) : '')}>{result || next}</span>{/if}
    </span>
  </button>
  <!-- The unread mark and the menu share one slot, as in a sidebar row. -->
  <div class="row-actions absolute grid place-items-center">
    {#if unread}<span class="finished" role="img" aria-label="Unread"></span>{/if}
    <RowMenu {actions} {ondelete} label={'Options for ' + routine.name} disabled={busy} />
  </div>
</div>

<style>
  .routine-card { gap: 3px; }
  .routine-card:hover { background: var(--surface-2); }
  .routine-status { display: flex; align-items: baseline; gap: 0.25rem; white-space: nowrap; }
  .project { max-width: 45%; flex-shrink: 12; }
  .outcome { max-width: 56%; flex-shrink: 0; }
  .row-actions { top: 12px; right: 16px; pointer-events: none; }
  .row-actions :global(.relative) { pointer-events: auto; }
  .row-actions > :global(*) { grid-area: 1 / 1; }
  .row-actions .finished { position: static; margin: 0; }
  @media (hover: hover) {
    .routine-row:not(:hover):not(:focus-within) :global(.row-menu:not(.is-open)) { opacity: 0; }
    .routine-row:is(:hover, :focus-within) .finished { opacity: 0; }
  }
  @media (hover: none) {
    .row-actions { display: flex; gap: 8px; }
  }
</style>
