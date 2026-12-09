<script lang="ts">
  import { Tool } from "../tools";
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
  import Stack from "phosphor-svelte/lib/StackIcon";
  import User from "phosphor-svelte/lib/UserIcon";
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
  // next one. A message steered into a running turn belongs to it. An
  // approved plan and a compaction start one too: the work after either reads
  // as its own, and a compaction stays in view. The steps fold under one line,
  // and what a person reads or answers stays out: the reply, and a card
  // waiting on them. A running turn folds up to its newest step.
  function pending(item: TranscriptItem): boolean {
    if (item.kind === "permission") return item.outcome === null;
    if (item.kind !== "tool" || !item.running) return false;
    // A multi-question call holds its card for the whole batch, so it is pending
    // for as long as it runs, even between the sub-questions.
    if (item.name === Tool.AskUserQuestion && asked(item.args).length > 1) return true;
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
  type Steered = Extract<TranscriptItem, { kind: "user" }>;
  type Entry =
    | { kind: "note"; id: string; item: Extract<TranscriptItem, { kind: "assistant" }> }
    | { kind: "steer"; id: string; item: Steered }
    | { kind: "run"; id: string; steps: TranscriptItem[] };
  type Turn = {
    key: string;
    head: TranscriptItem | null;
    body: TranscriptItem[];
    fold: TranscriptItem[];
    entries: Entry[];
    rest: TranscriptItem[];
    live: boolean;
  };

  // An opened fold reads in the order things happened: each block of text the
  // model wrote, each message steered in, and between them the runs of steps,
  // each drawn as one row that opens in place. A block with no text is not one.
  function entriesOf(items: TranscriptItem[]): Entry[] {
    const out: Entry[] = [];
    for (const item of items) {
      if (item.kind === "assistant") {
        if (item.text.trim()) out.push({ kind: "note", id: item.id, item });
      } else if (item.kind === "user") {
        out.push({ kind: "steer", id: item.id, item });
      } else {
        const last = out.at(-1);
        if (last?.kind === "run") last.steps.push(item);
        else out.push({ kind: "run", id: item.id, steps: [item] });
      }
    }
    return out;
  }
  // A fold of nothing but steps lists them, since one run row under the fold's
  // own line would say the same thing twice.
  function grouped(turn: Turn): boolean {
    return turn.entries.some((e) => e.kind !== "run");
  }
  const turns = $derived.by(() => {
    const out: Turn[] = [];
    let cur: Turn | null = null;
    for (const item of app.items) {
      const starts = (item.kind === "user" && !item.steer) || item.kind === "mode" || item.kind === "compaction";
      if (starts || !cur) {
        cur = { key: item.id, head: null, body: [], fold: [], entries: [], rest: [], live: false };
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
      turn.entries = entriesOf(turn.fold);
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

  // Which folded turns, which runs and long texts in them, and which turns the
  // reader has opened flat. Each sticks until closed.
  const openTurns = $state<Record<string, boolean>>({});
  const openRuns = $state<Record<string, boolean>>({});
  const openText = $state<Record<string, boolean>>({});
  const flatTurns = $state<Record<string, boolean>>({});

  // A text longer than its row shows its first line there and opens below.
  function isLong(text: string): boolean {
    const t = text.trim();
    return t.includes("\n") || t.length > 160;
  }
  function firstLine(text: string): string {
    const line = text.trim().split("\n")[0] ?? "";
    return line.replace(/^#+\s+|^[-*]\s+/, "").replace(/\*\*|`/g, "");
  }
  // The newest run of a running turn stays open, so its steps can be watched.
  function runOpen(turn: Turn, id: string): boolean {
    return openRuns[id] ?? (turn.live && turn.entries.at(-1)?.id === id);
  }

  function foldLabel(items: TranscriptItem[]): string {
    const said = items.filter((i) => i.kind === "user").length;
    const tail = said > 0 ? ` · ${said} ${said === 1 ? "message" : "messages"}` : "";
    const tools = items.filter((i) => i.kind === "tool").length;
    if (tools > 0) return `Used ${tools} ${tools === 1 ? "tool" : "tools"}${tail}`;
    const thoughts = items.filter((i) => i.kind === "reasoning").length;
    if (thoughts > 0) return `${thoughts} ${thoughts === 1 ? "thought" : "thoughts"}${tail}`;
    const steps = items.filter((i) => i.kind !== "assistant" && i.kind !== "user").length;
    if (steps === 0 && said > 0) return `${said} ${said === 1 ? "message" : "messages"}`;
    return `${steps} ${steps === 1 ? "step" : "steps"}${tail}`;
  }

  // The steps a fold holds, which is every folded item but the notes and the
  // steered messages: what the count on the control names.
  function stepCount(turn: Turn): number {
    return turn.fold.filter((item) => item.kind !== "assistant" && item.kind !== "user").length;
  }

  // What a collapsed run did: its count, and the names of its tools.
  function runLabel(steps: TranscriptItem[]): string {
    const tools = steps.filter((i) => i.kind === "tool").length;
    const thoughts = steps.filter((i) => i.kind === "reasoning").length;
    const parts: string[] = [];
    if (tools > 0) parts.push(`${tools} ${tools === 1 ? "tool" : "tools"}`);
    if (thoughts > 0) parts.push(`${thoughts} ${thoughts === 1 ? "thought" : "thoughts"}`);
    if (parts.length === 0) parts.push(`${steps.length} steps`);
    return parts.join(", ");
  }
  function runNames(steps: TranscriptItem[]): string {
    const names = steps.filter((i) => i.kind !== "reasoning").map(stepName);
    return [...new Set(names)].join(", ") || "Think";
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

<!-- A note or a steered message in an opened fold: a row in the step's shape.
     A long one shows its first line and opens below the way a thought does. -->
{#snippet textRow(id: string, kind: "note" | "steer", text: string, item: TranscriptItem)}
  {@const long = isLong(text)}
  {@const open = long && openText[id] === true}
  {#snippet mark()}
    {#if kind === "note"}<ChatText class="fold-mark-note" />{:else if item.kind === "user" && item.from}<Robot class="fold-mark-said" />{:else}<User class="fold-mark-said" />{/if}
    {#if item.kind === "user"}
      <span class="name">{item.from || "You"}</span>
      <span class="sep">&middot;</span>
    {/if}
  {/snippet}
  <div class="fold-text" class:is-note={kind === "note"}>
    {#if long}
      <button class="step" onclick={() => (openText[id] = !open)}>
        {@render mark()}
        <span class="desc">{firstLine(text)}</span>
        <span class="caret" class:is-open={open}><CaretRight /></span>
      </button>
    {:else}
      <div class="step is-static is-wrap">
        {@render mark()}
        <div class="desc">
          {#if item.kind === "assistant"}<Prose text={item.text} streaming={item.streaming} files={false} />{:else}{@render message(text)}{/if}
        </div>
      </div>
    {/if}
    {#if item.kind === "user" && item.files.length > 0}
      <div class="step-body">{@render attachments(item.files, item.id)}</div>
    {/if}
    {#if open}
      <div class="step-body">
        {#if item.kind === "assistant"}
          <div class="fold-text-body"><Prose text={item.text} streaming={item.streaming} files={false} /></div>
        {:else}
          <div class="fold-text-body">{@render message(text)}</div>
        {/if}
      </div>
    {/if}
  </div>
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
  {:else if item.kind === "tool" && item.name === Tool.ExitPlanMode && item.running && item.askId}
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
              {@const flat = flatTurns[turn.key] === true || !grouped(turn)}
              <div class="fold-body" class:is-live={turn.live} use:followList={turn.live}>
                <div class="fold-list">
                  {#each turn.entries as entry (entry.id)}
                    {#if entry.kind === "note"}
                      {@render textRow(entry.id, "note", entry.item.text, entry.item)}
                    {:else if entry.kind === "steer"}
                      {@render textRow(entry.id, "steer", entry.item.text, entry.item)}
                    {:else if flat || entry.steps.length === 1}
                      {#each entry.steps as item (item.id)}
                        {@render renderItem(item)}
                      {/each}
                    {:else}
                      {@const open = runOpen(turn, entry.id)}
                      <button class="step" aria-expanded={open} onclick={() => (openRuns[entry.id] = !open)}>
                        <Stack />
                        <span class="name">{runLabel(entry.steps)}</span>
                        <span class="sep">&middot;</span>
                        <span class="desc">{runNames(entry.steps)}</span>
                        <span class="caret" class:is-open={open}><CaretRight /></span>
                      </button>
                      {#if open}
                        <div class="fold-run">
                          {#each entry.steps as item (item.id)}
                            {@render renderItem(item)}
                          {/each}
                        </div>
                      {/if}
                    {/if}
                  {/each}
                </div>
                {#if grouped(turn) && turn.entries.some((e) => e.kind === "run" && e.steps.length > 1)}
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
