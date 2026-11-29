<script lang="ts">
  import ArrowUUpLeft from "phosphor-svelte/lib/ArrowUUpLeftIcon";
  import { routines, runLabels } from "../state/routines.svelte";
  import Composer from "./Composer.svelte";
  import PanelButton from "./PanelButton.svelte";
  import SidePanel from "./SidePanel.svelte";
  import Transcript from "./Transcript.svelte";
  import { activeSession, app, selectSession } from "../state/app.svelte";
  import { shortPath } from "../format";
  import { arriveComposer } from "../firstsend";

  const routine = $derived(routines.runs.find((r) => r.sessionId === app.sessionId));
  const session = $derived(activeSession());
  const showPanel = $derived(app.panel);
  // Below this width the conversation and the panel cannot sit side by side,
  // so an open panel takes all of it.
  const SIDE_BY_SIDE = 760;
  let width = $state(0);
  $effect(() => {
    app.dockCrowded = width > 0 && width < SIDE_BY_SIDE;
  });
  // Hidden rather than removed, so a message being typed survives the expand.
  const hideMain = $derived(showPanel && (app.artifactsWide || app.dockCrowded));
</script>

<!-- One header over the conversation and the panel. Its buttons open and
     close the panel's sections, so the panel carries no tabs of its own. -->
<div class="flex min-h-0 min-w-0 flex-1 flex-col" bind:clientWidth={width}>
  <header class="session-head">
    {#if session?.parent}
      <button
        class="icon-btn shrink-0"
        aria-label="Back to the conversation that launched this"
        onclick={() => void selectSession(session.parent)}
      >
        <ArrowUUpLeft size={16} />
      </button>
    {/if}
    <div class="flex min-w-0 items-baseline gap-3">
      <h1 class="max-w-[420px] truncate text-[15px] font-medium">{session?.title ?? "Session"}</h1>
      {#if routine}
        <span class="truncate text-[12px] text-muted" class:text-warn={routine.status.startsWith("waiting_")}>Routine · {runLabels[routine.status]}</span>
      {:else if session?.routineMode && !session.parent}
        <span class="truncate text-[12px] text-muted">Routine</span>
      {:else if session?.parent}
        <span class="shrink-0 text-[12.5px] text-muted">Working for another agent</span>
      {:else}
        <span class="session-path truncate text-[12.5px] text-muted">{shortPath(app.projectPath)}</span>
      {/if}
    </div>
    <div class="ml-auto flex shrink-0 items-center">
      <PanelButton />
    </div>
  </header>

  <div class="flex min-h-0 flex-1">
    <div class="flex min-w-0 flex-1 flex-col" class:hidden={hideMain}>
      <Transcript />

      <div class="shrink-0 px-6 pt-2 pb-5">
        <div class="mx-auto w-full max-w-[820px]" use:arriveComposer>
          <Composer placeholder="Message the agent, @ to quote a file" compact={showPanel} />
        </div>
      </div>
    </div>

    {#if showPanel}
      <SidePanel />
    {/if}
  </div>
</div>
