<script lang="ts">
  import { fileLinks } from "../fileclick";
  import { fileLinkHtml, mentions } from "../files";
  import ArrowClockwise from "phosphor-svelte/lib/ArrowClockwiseIcon";
  import ArrowDown from "phosphor-svelte/lib/ArrowDownIcon";
  import ArrowsLeftRight from "phosphor-svelte/lib/ArrowsLeftRightIcon";
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import ChatText from "phosphor-svelte/lib/ChatTextIcon";
  import CheckCircle from "phosphor-svelte/lib/CheckCircleIcon";
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import Robot from "phosphor-svelte/lib/RobotIcon";
  import Warning from "phosphor-svelte/lib/WarningIcon";
  import CopyButton from "./CopyButton.svelte";
  import Prose from "./Prose.svelte";
  import PlanCard from "./PlanCard.svelte";
  import QuotePopover from "./QuotePopover.svelte";
  import StepRow from "./StepRow.svelte";
  import TurnFooter from "./TurnFooter.svelte";
  import type { Attached, TranscriptItem } from "../api";
  import { app, attachmentUrl, canResend, openAttachment, resend } from "../state/app.svelte";
  import { previewKind } from "../attachments";
  import AttachmentTile from "./AttachmentTile.svelte";
  import { timeOf } from "../format";
  import { followEnd } from "../stream.svelte";
  import { asked } from "../question";
  import { splitQuotes } from "../quote";
  import { stepDesc, stepName } from "../steps";

  let scroller = $state<HTMLDivElement | null>(null);
  let atBottom = $state(true);

  // Seconds spent on the current wait. A wait can run for minutes and draws
  // nothing while it does, and a spinner on its own reads as a page that has
  // stopped.
  let waited = $state(0);
  $effect(() => {
    if (!app.awaitingModel) {
      waited = 0;
      return;
    }
    const started = app.waitSince || Date.now();
    waited = Math.max(0, Math.floor((Date.now() - started) / 1000));
    const tick = setInterval(() => {
      waited = Math.floor((Date.now() - started) / 1000);
    }, 1000);
    return () => clearInterval(tick);
  });
  const clock = $derived(
    waited < 60 ? `${waited}s` : `${Math.floor(waited / 60)}m ${waited % 60}s`,
  );

  // The message being rewritten, by id, and the words as they stand.
  let editing = $state("");
  let draft = $state("");

  function edit(item: TranscriptItem): void {
    if (item.kind !== "user") return;
    editing = item.id;
    draft = item.text;
  }

  function commit(item: TranscriptItem): void {
    if (item.kind !== "user") return;
    // The state can turn while the message is open for editing, and the send
    // is a click later than the button that offered it.
    if (!canResend(item)) return;
    const text = draft;
    if (!text.trim() && item.files.length === 0) return;
    editing = "";
    void resend(item.seq, text);
  }

  // Enter sends, Shift and Enter makes a line, Escape leaves the message as
  // it was. The composer reads the same way.
  function onkeydown(event: KeyboardEvent, item: TranscriptItem) {
    if (event.key === "Escape") {
      editing = "";
      return;
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      commit(item);
    }
  }
  const count = $derived(app.items.length);
  const tail = $derived(app.items.at(-1));

  // A turn is the message that started it and everything after it up to the
  // next one. An approved plan and a compaction start one too: the work after
  // either reads as its own, and a compaction stays in view. The steps fold
  // under one line, and what a person reads or answers stays out: the reply,
  // and a card waiting on them. A running turn folds up to its newest step.
  function pending(item: TranscriptItem): boolean {
    if (item.kind === "permission") return item.outcome === null;
    if (item.kind !== "tool" || !item.running) return false;
    // A multi-question call holds its card for the whole batch, so it is pending
    // for as long as it runs, even between the sub-questions.
    if (item.name === "ask_user_question" && asked(item.args).length > 1) return true;
    return item.askId !== undefined;
  }
  function isProcess(item: TranscriptItem): boolean {
    return item.kind === "tool" || item.kind === "reasoning" || item.kind === "permission" || item.kind === "proc" || item.kind === "report";
  }
  // Notices the model has not answered yet sit open.
  const unanswered = $derived.by(() => {
    const ids = new Set<string>();
    for (let i = app.items.length - 1; i >= 0; i--) {
      const item = app.items[i]!;
      if (item.kind === "assistant") break;
      if (item.kind === "proc" || item.kind === "report") ids.add(item.id);
    }
    return ids;
  });
  function lastIndex(items: TranscriptItem[], test: (item: TranscriptItem) => boolean): number {
    for (let i = items.length - 1; i >= 0; i--) if (test(items[i]!)) return i;
    return -1;
  }
  type Note = { item: Extract<TranscriptItem, { kind: "assistant" }>; steps: TranscriptItem[] };
  type Turn = {
    key: string;
    head: TranscriptItem | null;
    body: TranscriptItem[];
    fold: TranscriptItem[];
    notes: Note[];
    rest: TranscriptItem[];
    live: boolean;
  };

  // The notes group a fold: each block of text the model wrote between its
  // steps, with the steps that followed it. Steps before the first block go
  // with that block, and a block with no text is not one.
  function notesOf(items: TranscriptItem[]): Note[] {
    const out: Note[] = [];
    const lead: TranscriptItem[] = [];
    for (const item of items) {
      if (item.kind === "assistant") {
        if (item.text.trim()) out.push({ item, steps: [] });
      } else (out.at(-1)?.steps ?? lead).push(item);
    }
    out[0]?.steps.unshift(...lead);
    return out;
  }
  const turns = $derived.by(() => {
    const out: Turn[] = [];
    let cur: Turn | null = null;
    for (const item of app.items) {
      const starts = item.kind === "user" || item.kind === "mode" || item.kind === "compaction";
      if (starts || !cur) {
        cur = { key: item.id, head: null, body: [], fold: [], notes: [], rest: [], live: false };
        out.push(cur);
        if (starts) {
          cur.head = item;
          continue;
        }
      }
      cur.body.push(item);
    }
    out.forEach((turn, i) => {
      turn.live = (i === out.length - 1 && app.status !== "idle") || turn.body.some(pending);
      const lastProcess = lastIndex(turn.body, (item) => isProcess(item) && !pending(item));
      let cut = lastProcess + 1;
      if (!turn.live) {
        const answer = lastIndex(turn.body, (item) => item.kind === "assistant");
        if (answer > lastProcess) cut = answer;
        // A notice nothing has answered yet sits open under the fold instead
        // of folded away with the steps that led to it.
        const last = turn.body[lastProcess]?.kind;
        if (answer < lastProcess && (last === "proc" || last === "report")) cut = lastProcess;
        // Planning ends in the plan being approved rather than in a reply, and
        // the approval line under it says so, so all of it folds.
        const next = out[i + 1]?.head;
        if (next?.kind === "mode" && next.kickoff) cut = turn.body.length;
      }
      const folded = turn.body.slice(0, cut);
      turn.fold = folded.filter((item) => !pending(item));
      turn.notes = notesOf(turn.fold);
      turn.rest = [...folded.filter(pending), ...turn.body.slice(cut)];
    });
    return out;
  });

  // The running turn whose rail shows the wait for the model, when it has one.
  const waitTurn = $derived.by(() => {
    const last = turns.at(-1);
    if (!app.awaitingModel || app.status === "compacting") return undefined;
    return last && last.fold.length > 0 ? last.key : undefined;
  });

  // Which folded turns, which notes in them, and which turns the reader has
  // opened flat. Each sticks until closed.
  const openTurns = $state<Record<string, boolean>>({});
  const openNotes = $state<Record<string, boolean>>({});
  const flatTurns = $state<Record<string, boolean>>({});

  function foldLabel(items: TranscriptItem[]): string {
    const tools = items.filter((i) => i.kind === "tool").length;
    if (tools > 0) return `Used ${tools} ${tools === 1 ? "tool" : "tools"}`;
    const thoughts = items.filter((i) => i.kind === "reasoning").length;
    if (thoughts > 0) return `${thoughts} ${thoughts === 1 ? "thought" : "thoughts"}`;
    const steps = items.filter((i) => i.kind !== "assistant").length;
    return `${steps} ${steps === 1 ? "step" : "steps"}`;
  }

  // The steps a fold holds, which is every folded item but the notes: what
  // the flat view lists and what the count on the control names.
  function stepCount(turn: Turn): number {
    return turn.fold.filter((item) => item.kind !== "assistant").length;
  }

  // The count on the right of a note, of the steps that followed it.
  function tally(steps: TranscriptItem[]): string {
    const tools = steps.filter((i) => i.kind === "tool").length;
    if (tools > 0) return `${tools} ${tools === 1 ? "tool" : "tools"}`;
    if (steps.some((i) => i.kind === "reasoning")) return "Thought";
    return steps.length > 0 ? `${steps.length} ${steps.length === 1 ? "step" : "steps"}` : "";
  }

  // What a running turn is doing now: the newest call still running, or else
  // its newest step, with a thought read at its latest paragraph.
  function nowStep(items: TranscriptItem[]): { name: string; desc: string } {
    const step =
      items[lastIndex(items, (i) => i.kind === "tool" && i.running)] ??
      items[lastIndex(items, isProcess)];
    if (!step) return { name: "", desc: "" };
    return { name: stepName(step), desc: stepDesc(step, true, app.draft?.title ?? "") };
  }

  // An opened fold of a running turn scrolls inside itself and keeps to its end
  // as steps arrive, until the reader scrolls up inside it.
  function followList(node: HTMLElement, live: boolean) {
    let on = live;
    let pinned = true;
    const onscroll = () => {
      pinned = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
    };
    node.addEventListener("scroll", onscroll);
    const follow = followEnd(node, () => on && pinned);
    if (on) node.scrollTop = node.scrollHeight;
    return {
      update(next: boolean) {
        on = next;
      },
      destroy() {
        node.removeEventListener("scroll", onscroll);
        follow.destroy();
      },
    };
  }

  // How much the last item has to draw. A reply, a thinking block and a command
  // still running all grow line by line, and an expanded one moves the end of
  // the page as it does.
  const tailLength = $derived.by(() => {
    if (!tail) return 0;
    if (tail.kind === "assistant" || tail.kind === "reasoning") return tail.text.length;
    if (tail.kind === "tool") return tail.output.length;
    return 0;
  });

  // Follows the stream while the reader is at the end, and stops following the
  // moment they scroll up.
  $effect(() => {
    void count;
    void app.steers.length;
    void tailLength;
    if (scroller && atBottom) scroller.scrollTop = scroller.scrollHeight;
  });

  // A compaction can start while the reader is scrolled up, and it is the one
  // wait worth seeing, so it is pulled into view when it starts.
  $effect(() => {
    if (app.status !== "compacting" || !scroller) return;
    atBottom = true;
    scroller.scrollTop = scroller.scrollHeight;
  });

  function onscroll() {
    if (!scroller) return;
    atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 40;
  }

  function toBottom() {
    atBottom = true;
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }

  // A reply is split around the tool calls the model made in the middle of
  // it, so the copy button takes the blocks before the one it sits under as
  // well. Keyed by the id of the last block of each turn.
  const replies = $derived.by(() => {
    const out = new Map<string, string>();
    let parts: string[] = [];
    let last = "";
    for (const item of app.items) {
      if (item.kind === "user") {
        if (last) out.set(last, parts.join("\n\n"));
        parts = [];
        last = "";
      } else if (item.kind === "assistant") {
        parts.push(item.text);
        last = item.id;
      }
    }
    if (last) out.set(last, parts.join("\n\n"));
    return out;
  });

  // The box opens with the caret at the end of the message and grows with it,
  // so a long message is edited whole rather than through a slot three lines
  // high.
  function editBox(node: HTMLTextAreaElement) {
    const fit = () => {
      const line = parseFloat(getComputedStyle(node).lineHeight) || 20;
      const pad = node.offsetHeight - node.clientHeight + 8;
      node.style.height = "auto";
      node.style.height = Math.min(node.scrollHeight, Math.round(line * 12 + pad)) + "px";
    };
    fit();
    node.focus();
    node.setSelectionRange(node.value.length, node.value.length);
    node.addEventListener("input", fit);
    return { destroy: () => node.removeEventListener("input", fit) };
  }
</script>

<!-- A tile opens its file in the panel, once the message is stored and the
     tile has a key the panel can name it by. -->
{#snippet attachments(files: Attached[], owner = "")}
  <div class="tiles">
    {#each files as file, i (file.path)}
      <AttachmentTile
        path={file.path}
        kind={previewKind(file.path, file.kind)}
        size={file.bytes}
        src={attachmentUrl(file)}
        text={file.content}
        refused={file.refused}
        onopen={owner ? () => openAttachment(`${owner}:${i}`) : undefined}
      />
    {/each}
  </div>
{/snippet}

<!-- Quoted passages lead the message as tags and draw as blocks of their own,
     each with its note, above what was typed. -->
{#snippet message(text: string)}
  {@const split = splitQuotes(text)}
  {#if split.quotes.length > 0}
    <div class="quotes">
      {#each split.quotes as q, i (i)}
        <div class="quote">
          <div class="quote-body">
            <span class="quote-text">{q.text}</span>
            {#if q.note}<span class="quote-note">{q.note}</span>{/if}
          </div>
        </div>
      {/each}
    </div>
  {/if}
  {#if split.body}
    <!-- A file quoted with @ opens in the panel, as a file named in a reply does. -->
    <p class="bubble-text" use:fileLinks>{#each mentions(split.body) as part, i (i)}{#if "ref" in part}{@html fileLinkHtml(part.ref, part.label, true)}{:else}{part.text}{/if}{/each}</p>
  {/if}
{/snippet}

<!-- The clock is aria-hidden: a reader does not need it announced every
     second. -->
{#snippet waitClock()}
  {#if waited >= 2}
    <span class="num text-[12px]" aria-hidden="true">{clock}</span>
  {/if}
{/snippet}

{#snippet renderItem(item: TranscriptItem)}
  {#if item.kind === "user" && editing === item.id}
    <div class="composer mt-4 px-3 pt-3 pb-2">
      {#if item.files.length > 0}
        {@render attachments(item.files)}
      {/if}
      <textarea
        class="textarea"
        rows="1"
        bind:value={draft}
        onkeydown={(event) => onkeydown(event, item)}
        use:editBox
      ></textarea>
      <div class="mt-2 flex items-center gap-2">
        {#if item.files.length > 0}
          <span class="text-[12px] text-muted">The files stay as they are</span>
        {/if}
        <div class="ml-auto flex items-center gap-2">
          <button class="btn" onclick={() => (editing = "")}>Cancel</button>
          <button
            class="btn btn-primary btn-mode"
            onclick={() => commit(item)}
            disabled={!canResend(item) || (!draft.trim() && item.files.length === 0)}
          >
            Send
          </button>
        </div>
      </div>
    </div>
  {:else if item.kind === "user"}
    <div class="mt-4 flex flex-col items-end gap-1">
      {#if item.from}
        <span class="flex items-center gap-1.5 text-[12px] text-muted">
          <Robot size={13} />
          {item.from}
        </span>
      {/if}
      <div class="bubble">
        {#if item.files.length > 0}
          {@render attachments(item.files, item.id)}
        {/if}

        {#if item.text}
          {@render message(item.text)}
        {/if}
      </div>
      <div class="flex items-center gap-1">
        {#if item.edited}
          <span class="mr-1 text-[12px] text-muted">Edited</span>
        {/if}
        {#if item.at}
          <span class="num mr-1 text-[12px] text-muted" title={new Date(item.at).toLocaleString()}>
            {timeOf(item.at)}
          </span>
        {/if}
        {#if item.text && !item.from}
          <CopyButton text={item.text} label="Copy message" />
        {/if}
        {#if canResend(item)}
          <button class="icon-btn" aria-label="Edit message" onclick={() => edit(item)}>
            <PencilSimple />
          </button>
          <button class="icon-btn" aria-label="Send again" onclick={() => resend(item.seq)}>
            <ArrowClockwise />
          </button>
        {/if}
      </div>
    </div>
  {:else if item.kind === "assistant"}
    <div class="my-2">
      {#if item.text === "" && !item.streaming}
        <p class="text-[14px] text-muted">Ended without a reply.</p>
      {:else}
        <div data-quote>
          <Prose text={item.text} streaming={item.streaming} />
        </div>
      {/if}
      <!-- The cost arrives when the turn ends, so it is also what says
           this block is the end of one rather than a fragment between
           two tool calls. -->
      {#if item.cost}
        <TurnFooter text={replies.get(item.id) ?? item.text} cost={item.cost} at={item.at} />
      {/if}
    </div>
  {:else if item.kind === "mode"}
    <!-- A mode switch the reader made is shown by the composer, so only an
         approved plan, which starts work, draws a line. -->
    {#if item.kickoff}
      <p class="plan-approved">
        <CheckCircle size={15} weight="fill" class="shrink-0" />
        <span><b>Plan approved</b>{item.title ? `: ${item.title}` : ""}</span>
      </p>
    {/if}
  {:else if item.kind === "status"}
    <div class="flex items-center gap-2 py-[5px] text-[13px] text-muted">
      <ArrowsLeftRight size={15} class="shrink-0" />
      <span class="truncate">{item.text}</span>
    </div>
  {:else if item.kind === "error"}
    <div class="flex items-center gap-2 py-[5px] text-[13px] text-crit">
      <Warning size={15} class="shrink-0" />
      <span class="truncate">{item.message}</span>
    </div>
  {:else if item.kind === "permission" && item.outcome === null}
    <!-- An open permission card is docked above the composer, and an open
         question takes the composer's place, where either stays in reach
         however far up the reader has scrolled. -->
  {:else if item.kind === "tool" && item.name === "exit_plan_mode" && item.running && item.askId}
    <div class="my-2">
      <PlanCard {item} />
    </div>
  {:else}
    <StepRow {item} live={item === app.items.at(-1) && app.status !== "idle"} opened={unanswered.has(item.id)} />
  {/if}
{/snippet}

<QuotePopover />

<div class="relative min-h-0 flex-1">
  <div bind:this={scroller} {onscroll} use:followEnd={() => atBottom} class="h-full overflow-y-auto">
    <div class="mx-auto flex w-full max-w-[820px] flex-col gap-1.5 px-6 py-6">
      {#each turns as turn (turn.key)}
        {#if turn.head}
          {@render renderItem(turn.head)}
        {/if}
        {#if turn.fold.length > 0}
          <div class="fold" class:is-open={openTurns[turn.key]}>
            <button
              class="fold-head"
              class:no-rule={turn.rest.length === 0 && !openTurns[turn.key]}
              aria-expanded={openTurns[turn.key] === true}
              onclick={() => (openTurns[turn.key] = !openTurns[turn.key])}
            >
              {#if turn.live && turn.key === waitTurn}
                <span class="spinner"></span>
                <span class="fold-now" aria-live="polite"><span class="fold-name">Working on it</span></span>
                {@render waitClock()}
                <span class="text-[12px]">{foldLabel(turn.fold)}</span>
              {:else if turn.live}
                {@const now = nowStep(turn.fold)}
                <span class="spinner"></span>
                <span class="fold-now">
                  <span class="fold-name">{now.name}</span>
                  <span class="sep">&middot;</span>
                  {now.desc}
                </span>
                <span class="text-[12px]">{foldLabel(turn.fold)}</span>
              {:else}
                <span>{foldLabel(turn.fold)}</span>
              {/if}
              <span class="caret" class:is-open={openTurns[turn.key]}><CaretRight /></span>
            </button>
            {#if openTurns[turn.key]}
              <div class="fold-body" class:is-live={turn.live} use:followList={turn.live}>
                {#if turn.notes.length > 0 && flatTurns[turn.key] !== true}
                  <div class="fold-groups">
                    {#each turn.notes as note (note.item.id)}
                      {@const label = tally(note.steps)}
                      {@const id = note.item.id}
                      <div class="fold-note">
                        <ChatText />
                        <div class="fold-note-text"><Prose text={note.item.text} streaming={note.item.streaming} /></div>
                        {#if label}
                          <button
                            class="fold-tally"
                            aria-expanded={openNotes[id] === true}
                            onclick={() => (openNotes[id] = !openNotes[id])}
                          >
                            {label}
                            <span class="caret" class:is-open={openNotes[id]}><CaretRight /></span>
                          </button>
                        {/if}
                      </div>
                      {#if openNotes[id] && label}
                        <div class="fold-note-steps">
                          {#each note.steps as item (item.id)}
                            {@render renderItem(item)}
                          {/each}
                        </div>
                      {/if}
                    {/each}
                  </div>
                {:else}
                  <div class="fold-list">
                    {#each turn.fold as item (item.id)}
                      {@render renderItem(item)}
                    {/each}
                  </div>
                {/if}
                {#if turn.notes.length > 0 && stepCount(turn) > 0}
                  <button
                    class="fold-more"
                    aria-pressed={flatTurns[turn.key] === true}
                    onclick={() => (flatTurns[turn.key] = flatTurns[turn.key] !== true)}
                  >
                    {flatTurns[turn.key] === true ? "Group the steps" : `Show all ${stepCount(turn)} steps`}
                  </button>
                {/if}
              </div>
            {/if}
          </div>
        {/if}
        {#each turn.rest as item (item.id)}
          {@render renderItem(item)}
        {/each}
      {/each}

      <!-- The stretch between asking the model and its first output draws
           nothing of its own, so the wait takes the rail of the running turn,
           with the seconds it has taken. Before a turn has a rail, and for a
           compaction, which gets the squeeze mark, it draws one of its own. -->
      {#if app.awaitingModel && !waitTurn}
        <div class="fold">
          <div class="fold-head no-rule is-static" aria-live="polite">
            {#if app.status === "compacting"}
              <span class="sq" aria-hidden="true"><i></i><i></i><i></i><i></i></span>
              <span class="fold-now"><span class="fold-name">Compacting</span></span>
            {:else}
              <span class="spinner"></span>
              <span class="fold-now"><span class="fold-name">Working on it</span></span>
            {/if}
            {@render waitClock()}
          </div>
        </div>
      {/if}
    </div>
  </div>

  {#if !atBottom}
    <button
      class="round absolute bottom-4 left-1/2 -translate-x-1/2"
      aria-label="Scroll to the end"
      onclick={toBottom}
    >
      <ArrowDown />
    </button>
  {/if}
</div>
