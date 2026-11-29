<script lang="ts">
  import CheckSquare from "phosphor-svelte/lib/CheckSquareIcon";
  import Square from "phosphor-svelte/lib/SquareIcon";
  import type { TranscriptItem } from "../api";
  import { answer, app, stop } from "../state/app.svelte";
  import { missedRunLabels, differentZone, onScheduleElapsed, readSchedule, zoneSuffix } from "../routineSchedule";
  import RoutineFacts from "./RoutineFacts.svelte";
  import { fileName } from "../format";
  import { routines, runTime, runTimeTitle } from "../state/routines.svelte";
  import { asked } from "../question";

  // The body of the composer while a call waits on the reader. The field
  // becomes the typed answer and the transcript keeps only the call's row.
  let { item }: { item: Extract<TranscriptItem, { kind: "tool" }> } = $props();

  let expanded = $state(false);
  const proposal = $derived(item.proposal);
  let elapsed = $state(false);
  let replacement = $state("");
  const askId = $derived(item.askId);
  $effect(() => {
    if (askId) replacement = "";
  });
  $effect(() => {
    const pending = proposal;
    elapsed = !!pending?.expired;
    if (pending?.schedule.startsWith("@once") && !pending.expired) {
      return onScheduleElapsed(pending.next, () => elapsed = true);
    }
  });
  const different = $derived(proposal && differentZone(routines.zone, routines.browserZone));
  const rule = $derived(proposal ? readSchedule(proposal.schedule, proposal.next) : undefined);
  const foreignRule = $derived(proposal && differentZone(proposal.zone, routines.browserZone));
  const scheduleLabel = $derived(foreignRule && rule?.frequency ? rule.frequency : rule?.label ?? "");
  const displayZone = $derived(proposal?.schedule.startsWith("@once") ? routines.browserZone : proposal?.zone);
  const rawRule = $derived(scheduleLabel === proposal?.schedule);
  const questions = $derived(asked(item.args));
  const many = $derived(questions.length > 1);
  // The question the turn is open on. The backend reveals one at a time, so
  // what is before it is settled and what is after it has not been asked.
  const current = $derived(Math.min(item.askIndex ?? 0, Math.max(questions.length - 1, 0)));
  const cur = $derived(questions[current] ?? { question: "", options: [], multi: false });
  const last = $derived(current >= questions.length - 1);
  // Between one answer and the next question the call has no id to answer.
  const open = $derived(item.askId !== undefined);

  let chosen = $state<number[]>([]);
  let typed = $state("");
  let input = $state<HTMLInputElement | null>(null);

  // The field takes the keyboard as each question opens, unless the reader
  // has put it somewhere else.
  $effect(() => {
    if (!open || !input) return;
    const at = document.activeElement;
    if (!at || at === document.body) input.focus();
  });

  function dotClass(i: number): string {
    const size = i === current ? "h-1.5 w-4" : "h-1.5 w-1.5";
    if (i <= current) return `qcard-dot ${size} rounded-full`;
    return `${size} rounded-full bg-line-strong`;
  }

  function toggle(i: number): void {
    chosen = chosen.includes(i) ? chosen.filter((n) => n !== i) : [...chosen, i].sort();
  }

  function send(options: number[]): void {
    if (!open || (options.length === 0 && typed.trim() === "")) return;
    const a = { options, text: typed.trim() };
    chosen = [];
    typed = "";
    void answer(item, a);
  }
</script>

{#if proposal}
  <div class="max-h-[55vh] overflow-y-auto">
    <div class="mb-2 text-[15px] font-medium">{elapsed ? "The scheduled time has passed." : "Create routine?"}</div>
    <RoutineFacts>
      <dt class="text-muted">Name</dt><dd class="break-words">{proposal.name}</dd>
      <dt class="text-muted">Project</dt><dd class="break-all" title={proposal.project}>{app.projects.find((p) => p.path === proposal.project)?.name ?? fileName(proposal.project)}</dd>
      <dt class="text-muted">Schedule</dt><dd title={different || foreignRule ? proposal.schedule + " (" + proposal.zone + ")" : proposal.schedule}>{rawRule ? ("Custom cron: " + scheduleLabel) : scheduleLabel}{foreignRule && rule?.frequency ? "" : zoneSuffix(routines.zone, routines.browserZone, proposal.next, displayZone)}</dd>
      <dt class="text-muted">{elapsed ? "Scheduled for" : "Next run"}</dt><dd title={runTimeTitle(proposal.next)}>{runTime(proposal.next)}</dd>
      <dt class="text-muted">Permissions</dt><dd>{proposal.mode === "ask" ? "Ask" : "Allowlist"}</dd>
      {#if proposal.missed === "skip"}
        <dt class="text-muted">Missed runs</dt><dd>{missedRunLabels[proposal.missed]}</dd>
      {/if}
      <dt class="text-muted">Prompt</dt><dd class="whitespace-pre-wrap break-words">{proposal.prompt.length > 320 && !expanded ? proposal.prompt.slice(0, 320) + "…" : proposal.prompt}</dd>
    </RoutineFacts>
    {#if proposal.prompt.length > 320}
      <button class="chip chip-plain mt-1" aria-expanded={expanded} onclick={() => expanded = !expanded}>{expanded ? "Show less" : "Show full prompt"}</button>
    {/if}
  </div>
  {#if elapsed}
    <form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={(e) => { e.preventDefault(); if (open && replacement) void answer(item, { options: [2], text: replacement }); }}>
      <label class="flex flex-col gap-1"><span class="label" title={different ? routines.browserZone : undefined}>New date and time{zoneSuffix(routines.zone, routines.browserZone, replacement || undefined, routines.browserZone)}</span>
        <input class="input num" type="datetime-local" required bind:value={replacement} />
      </label>
      <button class="chip chip-tall" disabled={!open || !replacement}>Choose another time</button>
    </form>
  {/if}
  <div class="mt-3 flex items-center gap-2 border-t border-hair pt-3">
    <button class="chip chip-brand chip-tall" disabled={!open} onclick={() => answer(item, { options: [elapsed ? 3 : 0], text: "" })}>{elapsed ? "Run now" : "Create routine"}</button>
    <button class="chip chip-tall" disabled={!open} onclick={() => answer(item, { options: [1], text: "" })}>Cancel</button>
  </div>
{:else}
<div class:opacity-60={!open}>
  {#if many}
    <div class="flex items-center gap-2 text-[12px] text-muted">
      <span>Question {current + 1} of {questions.length}</span>
      <span class="ml-auto flex items-center gap-1">
        {#each questions as _q, i (i)}
          <span class={dotClass(i)}></span>
        {/each}
      </span>
    </div>
  {/if}

  <div class="text-[15px] font-medium" class:pt-1={many}>{cur.question}</div>

  <div class="-mx-[9px] flex flex-col pt-1.5">
    {#each cur.options as option, i (i)}
      <button
        class="popover-item"
        aria-pressed={cur.multi ? chosen.includes(i) : undefined}
        disabled={!open}
        onclick={() => (cur.multi ? toggle(i) : send([i]))}
      >
        {#if cur.multi}
          {#if chosen.includes(i)}
            <CheckSquare class="qcard-tick" />
          {:else}
            <Square />
          {/if}
        {/if}
        <span class="min-w-0 flex-1">
          <span class="block">{option.label}</span>
          {#if option.description}
            <span class="block text-[12px] text-muted">{option.description}</span>
          {/if}
        </span>
      </button>
    {/each}
  </div>

  <div class="mt-2 flex items-center gap-2 border-t border-hair pt-3">
    <input
      bind:this={input}
      class="min-w-0 flex-1 border-0 bg-transparent py-1.5 text-[15px] text-ink outline-none placeholder:text-muted"
      placeholder="Or answer in your own words"
      bind:value={typed}
      disabled={!open}
      onkeydown={(e) => e.key === "Enter" && send(chosen)}
    />
    <button
      class="chip chip-brand chip-tall"
      disabled={!open || (chosen.length === 0 && typed.trim() === "")}
      onclick={() => send(chosen)}
    >
      {many && !last ? "Next" : "Send"}
    </button>
    <button class="round send is-stop" aria-label="Stop" onclick={() => stop()}>
      <Square weight="fill" />
    </button>
  </div>
</div>
{/if}
