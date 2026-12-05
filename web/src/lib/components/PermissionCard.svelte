<script lang="ts">
  import { Tool } from "../tools";
  import { untrack } from "svelte";
  import ShieldCheck from "phosphor-svelte/lib/ShieldCheckIcon";
  import type { PermissionDecision, TranscriptItem } from "../api";
  import { decide } from "../state/app.svelte";
  import { mcpOf } from "../steps";

  let {
    item,
    keys = false,
  }: {
    item: Extract<TranscriptItem, { kind: "permission" }>;
    /** Enter and Escape answer this card, so it says so. */
    keys?: boolean;
  } = $props();

  let prefix = $state(untrack(() => item.prefix));
  let reason = $state("");
  let asking = $state(false);
  // Set from the first answer until the harness has it, so a second click
  // cannot send another.
  let sent = $state(false);

  function send(decision: PermissionDecision): void {
    if (sent) return;
    sent = true;
    void decide(item, decision).finally(() => (sent = false));
  }

  // What the card says the call is about. The mono block below shows the
  // command, the query or the path, which is what the call is of. A subagent
  // asking is named; the conversation's own agent is the one the card is in.
  const mcp = $derived(mcpOf(item.tool));

  // An MCP call's arguments arrive as one JSON line; the card lays them out.
  const shown = $derived.by(() => {
    if (!mcp) return item.command;
    try {
      return JSON.stringify(JSON.parse(item.command), null, 2);
    } catch {
      return item.command;
    }
  });

  const replaces = $derived(item.command.startsWith("Replace:\n"));
  const forgets = $derived(item.command.startsWith("Forget: "));

  function cardTitle(tool: string, agent: string): string {
    const parts = mcpOf(tool);
    if (parts) {
      const action = `use ${parts.tool} on ${parts.server}`;
      return agent ? `${agent} wants to ${action}` : `Wants to ${action}`;
    }
    if (tool === Tool.Remember) {
      if (replaces) return "Replace this memory note?";
      return forgets ? "Remove this note from memory?" : "Save this note to memory?";
    }
    if (tool === Tool.Schedule) return "Create this routine?";
    const action =
      tool === Tool.WebSearch
        ? "search the web"
        : tool === Tool.Write || tool === Tool.Edit
          ? "change a file"
          : tool === Tool.Read || tool === Tool.ReadImage
            ? "read a file outside the project"
            : tool === Tool.Grep
              ? "search outside the project"
              : "run a command";
    return agent ? `${agent} wants to ${action}` : `Wants to ${action}`;
  }
</script>

<div class="card overflow-hidden">
  <div class="flex items-center gap-2 px-4 pt-3 text-[13px]">
    <ShieldCheck size={15} class="text-mode" />
    <span class="font-medium">
      {cardTitle(item.tool, item.agent ?? "")}
    </span>
    {#if item.agent}
      <span class="text-[12px] text-muted">Working for you</span>
    {/if}
  </div>

  {#if item.description}
    <p class="mx-4 mt-1.5 text-[13px] text-muted">{item.description}</p>
  {/if}

  <pre class="mono-block mx-4 mt-2.5">{shown}</pre>

  <div class="field-row flex-wrap px-4 py-3">
    <button class="chip chip-brand chip-tall" disabled={sent} onclick={() => send({ decision: "once" })}>
      {item.tool === Tool.Remember ? (replaces ? "Replace note" : forgets ? "Remove note" : "Save note") : item.tool === Tool.Schedule ? "Create routine" : "Allow once"}
    </button>
    {#if item.tool === Tool.Bash}
      <button
        class="chip chip-tall"
        disabled={sent}
        onclick={() => send({ decision: "always", prefix: prefix.trim() })}
      >
        Allow always
      </button>
      <input class="input !w-[180px] !flex-none" bind:value={prefix} aria-label="Allowed prefix" />
    {:else if mcp}
      <button class="chip chip-tall" disabled={sent} onclick={() => send({ decision: "always", prefix: "" })}>
        Allow always
      </button>
    {/if}
    <button
      class="chip chip-plain chip-tall ml-auto text-muted"
      disabled={sent}
      onclick={() => (asking ? send({ decision: "deny", reason: reason.trim() }) : (asking = true))}
    >
      Deny
    </button>
  </div>

  {#if asking}
    <div class="field-row px-4 pb-3">
      <input
        class="input"
        placeholder="Reason, optional"
        bind:value={reason}
        onkeydown={(e) => e.key === "Enter" && send({ decision: "deny", reason: reason.trim() })}
      />
      <button
        class="chip chip-tall"
        disabled={sent}
        onclick={() => send({ decision: "deny", reason: reason.trim() })}
      >
        Send
      </button>
    </div>
  {/if}

  {#if item.tool === Tool.Bash || mcp || keys}
    <p class="flex flex-wrap gap-x-3 px-4 pb-3 text-[11.5px] text-muted">
      {#if item.tool === Tool.Bash}
        <span>Always adds the prefix to the allowlist for this project</span>
      {:else if mcp}
        <span>Always lets this tool run without asking in allowlist mode, in every project</span>
      {/if}
      {#if keys}
        <span class="ml-auto">Enter allows once, Escape denies</span>
      {/if}
    </p>
  {/if}
</div>
