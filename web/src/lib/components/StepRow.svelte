<script lang="ts">
  import { Tool } from "../tools";
  import Clock from "phosphor-svelte/lib/ClockIcon";
  import NotePencil from "phosphor-svelte/lib/NotePencilIcon";
  import ArrowSquareOut from "phosphor-svelte/lib/ArrowSquareOutIcon";
  import ArrowsIn from "phosphor-svelte/lib/ArrowsInIcon";
  import Brain from "phosphor-svelte/lib/BrainIcon";
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import FileText from "phosphor-svelte/lib/FileTextIcon";
  import Ghost from "phosphor-svelte/lib/GhostIcon";
  import ImageSquare from "phosphor-svelte/lib/ImageSquareIcon";
  import ListChecks from "phosphor-svelte/lib/ListChecksIcon";
  import MagnifyingGlass from "phosphor-svelte/lib/MagnifyingGlassIcon";
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import PaperPlaneTilt from "phosphor-svelte/lib/PaperPlaneTiltIcon";
  import Plug from "phosphor-svelte/lib/PlugIcon";
  import Question from "phosphor-svelte/lib/QuestionIcon";
  import Robot from "phosphor-svelte/lib/RobotIcon";
  import ShieldCheck from "phosphor-svelte/lib/ShieldCheckIcon";
  import Stop from "phosphor-svelte/lib/StopIcon";
  import Terminal from "phosphor-svelte/lib/TerminalIcon";
  import WarningCircle from "phosphor-svelte/lib/WarningCircleIcon";
  import FileBlock from "./FileBlock.svelte";
  import SearchResults from "./SearchResults.svelte";
  import TerminalCard from "./TerminalCard.svelte";
  import TodoList from "./TodoList.svelte";
  import StreamText from "./StreamText.svelte";
  import WriteDiff from "./WriteDiff.svelte";
  import type { TranscriptItem } from "../api";
  import { clockLabel, statusLabel } from "../format";
  import { asked } from "../question";
  import { mcpParts, stepDesc, stepFailed, stepName, stringArg, todosOf } from "../steps";
  import { app, shellAction, showProcesses } from "../state/app.svelte";

  // live marks the row the model is still writing into. opened holds the row
  // open until the reader opens or closes it.
  let { item, live = false, opened = false }: { item: TranscriptItem; live?: boolean; opened?: boolean } = $props();
  let toggled = $state<boolean | null>(null);
  const open = $derived(toggled ?? opened);

  // A subagent row names the agent it started and follows it, since what that
  // agent is doing is in a transcript of its own.
  const child = $derived(item.kind === "tool" ? item.child : undefined);
  const task = $derived(stringArg(item, "task"));
  // A run the launcher is not waiting on. Once the call has answered, the
  // harness says so in its result. Until then the call's own wait decides, or
  // the setting when it does not say. The icon follows how the run was
  // launched, so it does not change as the run ends.
  const background = $derived.by(() => {
    if (item.kind !== "tool" || item.name !== Tool.Subagent) return false;
    if (!item.running) return item.meta?.background === true;
    const wait = item.args.wait;
    return wait === false || (wait === undefined && !app.config?.subagent_wait);
  });

  // What a send_message call was given, so expanding the row shows the message
  // rather than the word the model got back for sending it.
  const message = $derived(
    item.kind === "tool" && item.name === Tool.SendMessage ? stringArg(item, "text") : "",
  );

  // read_image keeps its own copy of the picture, which the row shows rather
  // than the file as it stands now.
  const image = $derived(
    item.kind === "tool" && typeof item.meta?.image === "string" ? item.meta.image : "",
  );

  // An MCP call shows what it was given: a string with line breaks, such as
  // code, as it reads, and anything else as JSON. Its pictures are kept in
  // the file store, one id each.
  const mcp = $derived(mcpParts(item));
  const mcpArgs = $derived(
    mcp && item.kind === "tool"
      ? Object.entries(item.args).map(([key, value]) => ({
          key,
          text: typeof value === "string" ? value : JSON.stringify(value, null, 2),
        }))
      : [],
  );
  const mcpImages = $derived(
    mcp && item.kind === "tool" && Array.isArray(item.meta?.images)
      ? (item.meta.images as unknown[]).filter((id): id is string => typeof id === "string")
      : [],
  );

  const command = $derived(stringArg(item, "command"));
  const path = $derived(stringArg(item, "path"));
  const failed = $derived(stepFailed(item));
  const name = $derived(stepName(item));
  const desc = $derived(stepDesc(item, live, app.draft?.title ?? ""));
  const todos = $derived(todosOf(item));

  // The questions are in the call's own arguments and the answer is the result,
  // so the row draws each choice as it was put and what came back.
  const questions = $derived(
    item.kind === "tool" && item.name === Tool.AskUserQuestion ? asked(item.args) : [],
  );

  // The result is the labels that were chosen, or words nobody offered, so a
  // row is marked on an exact match and a typed answer marks nothing.
  const chosen = $derived(new Set(item.kind === "tool" ? item.output.split(", ") : []));

  // A command says how long it has been going against the limit it was given,
  // since a slow run and a stuck one look the same without them. A run under
  // five seconds says nothing once it is over.
  let now = $state(Date.now());
  $effect(() => {
    if (item.kind !== "tool" || !item.running || item.startedAt === undefined) return;
    const tick = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(tick);
  });

  const clock = $derived.by(() => {
    if (item.kind !== "tool" || item.name !== Tool.Bash) return "";
    if (!item.running) {
      return item.ranMs !== undefined && item.ranMs >= 5000 ? clockLabel(item.ranMs / 1000) : "";
    }
    if (item.startedAt === undefined) return "";
    const on = clockLabel((now - item.startedAt) / 1000);
    return item.timeoutS ? `${on} of ${clockLabel(item.timeoutS)}` : on;
  });

  // What a write or edit did to the file, as the text it wrote and the lines
  // it counted. The harness counts against the file as it was; a call still
  // running, or one stored before counts were kept, counts its own arguments.
  const edit = $derived.by(() => {
    if (item.kind !== "tool" || (item.name !== Tool.Write && item.name !== Tool.Edit)) return null;
    const text = (key: string) => (typeof item.args[key] === "string" ? (item.args[key] as string) : "");
    // An edit carries a list of replacements; one stored before it did names
    // a single one at the top level.
    const list = Array.isArray(item.args.edits) ? (item.args.edits as Record<string, unknown>[]) : null;
    const field = (e: Record<string, unknown>, key: string) =>
      e && typeof e[key] === "string" ? (e[key] as string) : "";
    const side = (key: string) =>
      list
        ? list.map((e) => field(e, key)).join("\n")
        : text(key);
    const added = item.name === Tool.Write ? text("content") : side("new_string");
    const removed = item.name === Tool.Write ? "" : side("old_string");
    const count = (s: string) => (s === "" ? 0 : s.replace(/\n$/, "").split("\n").length);
    const meta = item.meta;
    const counts =
      typeof meta?.added === "number" && typeof meta?.removed === "number"
        ? { added: meta.added, removed: meta.removed }
        : { added: count(added), removed: count(removed) };
    // Each replacement is drawn as a diff of its own, counted from its own
    // arguments, since the harness keeps counts only for the call as a whole.
    const parts =
      list && list.length > 1
        ? list.map((e) => {
            const a = field(e, "new_string");
            const r = field(e, "old_string");
            return { added: a, removed: r, counts: { added: count(a), removed: count(r) } };
          })
        : [{ added, removed, counts }];
    return { added, removed, counts, parts };
  });
  // A write that failed carries the error as its output, which is what the
  // row opens on instead of the text it did not write.
  const wrote = $derived(
    item.kind === "tool" &&
      (item.running || /^(wrote|replaced|edited) /.test(item.output)),
  );

  const isPath = $derived(item.kind === "tool" && item.name !== Tool.Grep && path !== "");
  // A background bash call has no output to show, only the process it started.
  const proc = $derived(
    item.kind === "tool" && item.name === Tool.Bash && typeof item.meta?.process === "string"
      ? item.meta.process
      : "",
  );
  // A foreground bash call the turn is waiting on can be moved to the
  // background or stopped without stopping the turn.
  const waiting = $derived(
    item.kind === "tool" && item.name === Tool.Bash && item.running && item.args.background !== true,
  );
  // A compaction with no summary is a divider and nothing more, and so is a
  // process that printed nothing or an empty answer.
  const expandable = $derived(
    (item.kind !== "compaction" || item.summary !== "") &&
      (item.kind !== "proc" || item.tail.length > 0) &&
      (item.kind !== "report" || item.text !== ""),
  );
</script>

<div>
  <div class="step-line">
  <button class="step" class:has-acts={waiting} disabled={!expandable} onclick={() => (toggled = !open)}>
    {#if item.kind === "reasoning"}
      <Brain />
    {:else if item.kind === "permission"}
      <ShieldCheck />
    {:else if item.kind === "compaction"}
      <ArrowsIn />
    {:else if item.kind === "error"}
      <WarningCircle class="text-crit" />
    {:else if item.kind === "proc"}
      <Terminal />
    {:else if item.kind === "report"}
      <Ghost />
    {:else if item.kind === "tool" && item.name === Tool.Read}
      <FileText />
    {:else if item.kind === "tool" && item.name === Tool.ReadImage}
      <ImageSquare />
    {:else if item.kind === "tool" && item.name === Tool.Grep}
      <MagnifyingGlass />
    {:else if item.kind === "tool" && item.name === Tool.WebSearch}
      <MagnifyingGlass />
    {:else if item.kind === "tool" && (item.name === Tool.Write || item.name === Tool.Edit)}
      <PencilSimple />
    {:else if item.kind === "tool" && (item.name === Tool.TodoWrite || item.name === Tool.ExitPlanMode || item.name === Tool.WritePlan)}
      <ListChecks />
    {:else if item.kind === "tool" && item.name === Tool.AskUserQuestion}
      <Question />
    {:else if item.kind === "tool" && item.name === Tool.Subagent}
      {#if background}<Ghost />{:else}<Robot />{/if}
    {:else if item.kind === "tool" && item.name === Tool.Schedule}
      <Clock />
    {:else if item.kind === "tool" && item.name === Tool.Remember}
      <NotePencil />
    {:else if item.kind === "tool" && item.name === Tool.SendMessage}
      <PaperPlaneTilt />
    {:else if mcp}
      <Plug />
    {:else}
      <Terminal />
    {/if}

    <span class="name">{name}</span>
    <span class="sep">&middot;</span>
    <span class="desc" class:path={isPath && !failed} class:text-crit={failed}>{desc}</span>

    {#if proc}
      <span class="text-[12px] text-muted">Background</span>
    {/if}

    {#if edit && wrote && (edit.counts.added > 0 || edit.counts.removed > 0)}
      <span class="num text-[12px]">
        <span class="stat-add">+{edit.counts.added}</span>
        <span class="stat-del">&minus;{edit.counts.removed}</span>
      </span>
    {/if}
    {#if item.kind === "permission" && item.outcome}
      <span class="text-[12px] text-muted">{item.outcome}</span>
    {/if}
    {#if item.kind === "tool" && item.name === Tool.ExitPlanMode && !item.running}
      <span class="text-[12px] text-muted">
        {item.output === "approved" ? "Approved" : item.output.startsWith("not approved") ? "Revised" : ""}
      </span>
    {/if}
    {#if item.kind === "tool" && item.exitCode !== null && item.exitCode !== 0}
      <span class="text-[12px] text-crit">Exit {item.exitCode}</span>
    {/if}
    {#if clock}
      <span class="text-[12px] text-muted">{clock}</span>
    {/if}
    {#if child && child.status !== "idle"}
      <span class="text-[12px] text-muted">{statusLabel(child.status)}</span>
      <span class="spinner"></span>
    {:else if item.kind === "tool" && item.running}
      <span class="spinner"></span>
    {/if}
    {#if expandable && !waiting}
      <span class="caret" class:is-open={open}><CaretRight /></span>
    {/if}
  </button>
  {#if waiting}
    <!-- The row is a button, so the actions sit over its end rather than in it. -->
    <div class="step-acts">
      <span class="step-bar"></span>
      <span class="flex gap-0.5">
        <button class="icon-btn is-stop" title="Stop" aria-label="Stop" onclick={() => void shellAction(item.id, "stop")}><Stop /></button>
        <button class="icon-btn" title="Move to the background" aria-label="Move to the background" onclick={() => void shellAction(item.id, "background")}><ArrowSquareOut /></button>
      </span>
      <span class="caret" class:is-open={open}><CaretRight /></span>
    </div>
  {/if}
  </div>

  {#if open && expandable}
    <div class="step-body">
      {#if item.kind === "reasoning"}
        <StreamText class="step-text" text={item.text} {live} />
      {:else if item.kind === "compaction"}
        <p class="step-text">{item.summary}</p>
      {:else if item.kind === "error"}
        <p class="step-text">{item.message}</p>
      {:else if item.kind === "report"}
        <p class="step-text">{item.text}</p>
      {:else if item.kind === "proc"}
        <pre class="mono-block">{item.tail.join("\n")}</pre>
      {:else if item.kind === "permission"}
        <pre class="mono-block">{item.command}</pre>
      {:else if mcp && item.kind === "tool"}
        {#each mcpArgs as arg (arg.key)}
          <span class="text-[11.5px] text-muted">{arg.key}</span>
          <pre class="mono-block">{arg.text}</pre>
        {/each}
        {#each mcpImages as id (id)}
          <a class="step-shot" href="/api/files/{id}" target="_blank" rel="noopener noreferrer" title={mcp.tool}>
            <img src="/api/files/{id}" alt={mcp.tool} />
          </a>
        {/each}
        {#if item.output}
          <span class="text-[11.5px]" class:text-muted={!failed} class:text-crit={failed}>
            {failed ? "Failed" : "Result"}
          </span>
          <pre class="mono-block">{item.output}</pre>
        {/if}
        {#if item.truncated}
          <span class="text-[11.5px] text-muted">Truncated, head and tail kept</span>
        {/if}
      {:else if failed && item.kind === "tool"}
        <pre class="mono-block">{item.output}</pre>
      {:else if item.kind === "tool" && item.name === Tool.TodoWrite}
        <TodoList {todos} />
      {:else if item.kind === "tool" && item.name === Tool.AskUserQuestion}
        {#if questions.length > 1}
          {#if item.output}
            <div class="text-[13px] text-ink-2 whitespace-pre-wrap">{item.output}</div>
          {/if}
        {:else}
          <ul class="flex flex-col gap-1">
            {#each (questions[0]?.options ?? []) as option (option.label)}
              <li class="todo" class:is-doing={chosen.has(option.label)}>
                <span>{option.label}</span>
              </li>
            {/each}
          </ul>
          {#if item.output}
            <p class="text-[13px] text-ink-2">Answered {item.output}</p>
          {/if}
        {/if}
      {:else if item.kind === "tool" && item.name === Tool.ExitPlanMode}
        {#if item.output.startsWith("not approved: ")}
          <p class="text-[13px] text-ink-2">Asked for: {item.output.slice(14)}</p>
        {:else if item.output}
          <p class="step-text">{item.output}</p>
        {/if}
      {:else if item.kind === "tool" && item.name === Tool.Bash}
        {#if proc}
          <p class="step-text">
            Running in the background.
            <button class="proc-more" onclick={() => showProcesses(proc)}>Open its tail</button>
          </p>
        {:else}
          <TerminalCard
            {command}
            output={item.output}
            exitCode={item.exitCode}
            truncated={item.truncated}
          />
        {/if}
      {:else if item.kind === "tool" && item.name === Tool.Subagent}
        {#if task}
          <p class="step-text">{task}</p>
        {/if}
        {#if item.output}
          <p class="step-text">{item.output}</p>
        {/if}
      {:else if item.kind === "tool" && item.name === Tool.SendMessage}
        {#if message}
          <p class="step-text">{message}</p>
        {/if}
        {#if item.output}
          <span class="text-[11.5px] text-muted">{item.output}</span>
        {/if}
      {:else if item.kind === "tool" && item.name === Tool.ReadImage && image}
        <a class="step-shot" href="/api/files/{image}" target="_blank" rel="noopener noreferrer" title={path}>
          <img src="/api/files/{image}" alt={path} />
        </a>
      {:else if item.kind === "tool" && item.name === Tool.Read && item.output}
        <FileBlock {path} output={item.output} />
      {:else if item.kind === "tool" && item.name === Tool.WebSearch}
        <SearchResults item={item} />
      {:else if edit && wrote && path}
        {#each edit.parts as part, i (i)}
          <WriteDiff {path} added={part.added} removed={part.removed} counts={part.counts} />
        {/each}
      {:else if item.kind === "tool"}
        {#if item.output}
          <pre class="mono-block">{item.output}</pre>
        {/if}
        {#if item.truncated}
          <span class="text-[11.5px] text-muted">
            Truncated to 16 kb, head and tail kept
          </span>
        {/if}
      {/if}
    </div>
  {/if}
</div>
