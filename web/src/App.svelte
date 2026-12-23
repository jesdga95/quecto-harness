<script lang="ts">
  import ArrowUUpLeft from "phosphor-svelte/lib/ArrowUUpLeftIcon";
  import Hero from "./lib/components/Hero.svelte";
  import Onboarding from "./lib/components/Onboarding.svelte";
  import PanelButton from "./lib/components/PanelButton.svelte";
  import SessionView from "./lib/components/SessionView.svelte";
  import SidePanel from "./lib/components/SidePanel.svelte";
  import ConfirmDialog from "./lib/components/ConfirmDialog.svelte";
  import Settings from "./lib/components/Settings.svelte";
  import Agents from "./lib/components/Agents.svelte";
  import McpServers from "./lib/components/McpServers.svelte";
  import Routines from "./lib/components/Routines.svelte";
  import Backdrop from "./lib/components/Backdrop.svelte";
  import Sidebar from "./lib/components/Sidebar.svelte";
  import Toasts from "./lib/components/Toasts.svelte";
  import ContextMenu from "./lib/components/ContextMenu.svelte";
  import PlusCircle from "phosphor-svelte/lib/PlusCircleIcon";
  import SidebarSimple from "phosphor-svelte/lib/SidebarSimpleIcon";
  import { activeSession, app, init, loadGit, newSession, selectSession } from "./lib/state/app.svelte";
  import { isNewSessionKey, isRoutinesKey, isSearchKey, SEARCH_EVENT } from "./lib/keys";
  import { shortPath } from "./lib/format";
  import { overlayOpen } from "./lib/overlay";
  import { tick } from "svelte";

  // Setup shows until there is an agent to answer with. An address that stops
  // answering later is not this screen's business: the fix is to switch agents
  // or edit one, and both are inside the app.
  const setup = $derived(app.agents.length === 0);

  void init();

  // Work done in an editor or a terminal while the tab was away shows when it
  // comes back.
  function refocus() {
    if (app.projectPath) void loadGit();
  }

  function closeAgents() {
    app.agentsOpen = false;
    app.backToSettings = "";
  }

  function closeMcp() {
    app.mcpOpen = false;
    app.backToSettings = "";
  }

  /** Closes a dialog Settings opened and reopens Settings where it was. */
  function backToSettings(close: () => void): () => void {
    return () => {
      const pane = app.backToSettings;
      close();
      app.settingsAt = pane;
    };
  }

  // The header and the panel beside the conversation belong to the project,
  // not to a conversation, so the empty screen carries them as well. Its
  // buttons open and close the panel's sections.
  const session = $derived(activeSession());
  const projectName = $derived(
    app.projects.find((p) => p.path === app.projectPath)?.name ?? "Session",
  );
  // Below this width the conversation and the panel cannot sit side by side,
  // so an open panel takes all of it.
  const SIDE_BY_SIDE = 760;
  let column = $state(0);
  $effect(() => {
    app.dockCrowded = app.projectPath !== "" && column > 0 && column < SIDE_BY_SIDE;
  });
  // Hidden rather than removed, so a message being typed survives the expand.
  const hideMain = $derived(app.panel && (app.artifactsWide || app.dockCrowded));

  // Below this width the sidebar leaves the page and opens over it instead.
  const NARROW = 860;
  let width = $state(window.innerWidth);
  const narrow = $derived(width < NARROW);
  let drawer = $state(false);

  // A hidden sidebar leaves the page; the header's top left then carries its
  // toggle and New session. Narrow, the toggle opens it over the page.
  const away = $derived(narrow || !app.sidebar);
  $effect(() => {
    document.documentElement.classList.toggle("sidebar-away", away);
  });

  function openSidebar() {
    if (narrow) drawer = true;
    else app.sidebar = true;
  }
  // Picking a session or widening the window puts the drawer away.
  $effect(() => {
    void app.sessionId;
    void narrow;
    drawer = false;
  });

  // Escape puts the drawer away. New session and search answer anywhere on
  // the page while no dialog is open; search brings the sidebar out first.
  async function pageKey(event: KeyboardEvent) {
    if (drawer && event.key === "Escape") drawer = false;
    if (setup || overlayOpen() || event.defaultPrevented) return;
    if (isNewSessionKey(event)) {
      event.preventDefault();
      void newSession();
    } else if (isRoutinesKey(event)) {
      event.preventDefault();
      drawer = false;
      app.routinesOpen = true;
    } else if (isSearchKey(event)) {
      event.preventDefault();
      if (away) openSidebar();
      await tick();
      window.dispatchEvent(new Event(SEARCH_EVENT));
    }
  }

  // The work mode colours the whole page, overlays included, so it is marked on
  // the root, where the mode tokens are set.
  $effect(() => {
    document.documentElement.classList.toggle("mode-plan", app.workMode === "plan");
  });
</script>

<svelte:window onfocus={refocus} onkeydown={pageKey} bind:innerWidth={width} />

{#if app.ready && setup}
  <Onboarding />
{:else if app.ready}
  <div class="flex h-screen bg-page text-ink">
    {#if !away}
      <Sidebar onsettings={() => (app.settingsAt = "general")} />
    {/if}
    <main class="relative isolate flex min-w-0 flex-1 flex-col">
      <Backdrop />
      {#if !app.projectPath}
        <Hero />
      {:else}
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
            <h1 class="max-w-[420px] truncate text-[15px] font-medium">{session?.title ?? projectName}</h1>
            {#if session?.parent}
              <span class="shrink-0 text-[12.5px] text-muted">Working for another agent</span>
            {:else}
              <span class="session-path truncate text-[12.5px] text-muted">{shortPath(app.projectPath)}</span>
            {/if}
          </div>
          <div class="ml-auto flex shrink-0 items-center">
            <PanelButton />
          </div>
        </header>
        <div class="flex min-h-0 flex-1" bind:clientWidth={column}>
          <div class="flex min-w-0 flex-1 flex-col" class:hidden={hideMain}>
            {#if app.items.length === 0}
              <Hero />
            {:else}
              <SessionView />
            {/if}
          </div>
          {#if app.panel}
            <SidePanel />
          {/if}
        </div>
      {/if}
      <!-- After the page, so its no-drag region outranks the header's drag
           region in the desktop window. -->
      {#if away}
        <div class="top-tools">
          <button class="icon-btn" aria-label="Open sidebar" title="Open sidebar" onclick={openSidebar}>
            <SidebarSimple />
          </button>
          <button class="icon-btn" aria-label="New session" title="New session" onclick={() => newSession()}>
            <PlusCircle />
          </button>
        </div>
      {/if}
    </main>
  </div>

  {#if narrow && drawer}
    <div class="drawer-scrim" role="presentation" onclick={() => (drawer = false)}></div>
    <div class="drawer">
      <Sidebar overlay onclose={() => (drawer = false)} onsettings={() => (app.settingsAt = "general")} />
    </div>
  {/if}

  {#if app.settingsAt}
    <Settings start={app.settingsAt} onclose={() => (app.settingsAt = "")} />
  {/if}
  {#if app.agentsOpen}
    <Agents onclose={closeAgents} onback={app.backToSettings ? backToSettings(closeAgents) : undefined} />
  {/if}
  {#if app.routinesOpen}
    <Routines onclose={() => (app.routinesOpen = false)} />
  {/if}
  {#if app.mcpOpen}
    <McpServers onclose={closeMcp} onback={app.backToSettings ? backToSettings(closeMcp) : undefined} />
  {/if}
{:else}
  <div class="grid h-screen place-items-center text-[13px] text-muted">
    {app.error ? "" : "Loading"}
  </div>
{/if}

<!-- Sits over the page rather than in it, so a failure moves nothing. -->

<ConfirmDialog />
<ContextMenu />
<Toasts />
