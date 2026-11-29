<script lang="ts">
  import X from "phosphor-svelte/lib/XIcon";
  import { tick } from "svelte";
  import type { RoutineRun } from "../api";
  import { app } from "../state/app.svelte";
  import { markRunRead, openRoutineRun, routines, runReason } from "../state/routines.svelte";
  import Dialog from "./Dialog.svelte";
  import RoutineRuns from "./RoutineRuns.svelte";

  const close = () => (routines.inboxOpen = false);
  let notice = $state("");
  let list = $state<HTMLElement | null>(null);
  let closer = $state<HTMLButtonElement | null>(null);

  // A run without a conversation leaves the list once read, so its reason
  // stays here. Focus moves to the row that took its place, unless the person
  // already moved it elsewhere.
  async function pick(run: RoutineRun, index: number) {
    notice = "";
    const from = document.activeElement;
    let reason = runReason(run);
    if (run.sessionId && !run.sessionDeleted) {
      const result = await openRoutineRun(run, true);
      if (result !== "missing") return;
      reason = runReason({ ...run, sessionDeleted: true });
    } else {
      await markRunRead(run);
    }
    notice = `${run.name}: ${reason}`;
    await tick();
    const now = document.activeElement;
    if (now !== from && now !== document.body && now?.isConnected) return;
    const rows = list?.querySelectorAll<HTMLButtonElement>(".inbox-row") ?? [];
    (rows[index] ?? rows[index - 1] ?? closer)?.focus();
  }


  function manage() {
    close();
    app.settingsAt = "routines";
  }
</script>

<Dialog label="Routine inbox" width={560} onclose={close}>
  <div class="flex max-h-[min(640px,80vh)] w-full flex-col">
    <header class="flex shrink-0 items-center gap-2 border-b border-hair py-3 pr-3 pl-5">
      <h3 class="flex-1 text-[15px] font-medium">Routine inbox</h3>
      <button class="btn btn-sm btn-ghost" onclick={manage}>Manage routines</button>
      <button class="icon-btn" aria-label="Close" bind:this={closer} onclick={close}><X size={14} /></button>
    </header>
    <p class="px-5 text-[13px] text-muted" class:py-2.5={notice} class:border-b={notice} class:border-hair={notice} role="status">{notice}</p>
    <nav class="min-h-0 flex-1 overflow-y-auto" aria-label="Routine runs" bind:this={list}>
      <RoutineRuns runs={routines.runs} onpick={pick} />
    </nav>
  </div>
</Dialog>
