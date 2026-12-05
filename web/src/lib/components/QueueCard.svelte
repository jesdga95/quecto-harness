<script lang="ts">
  import ArrowRight from "phosphor-svelte/lib/ArrowRightIcon";
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import Trash from "phosphor-svelte/lib/TrashIcon";
  import { app, deleteSteer, editSteer, pendingQuestion, sendSteerNow } from "../state/app.svelte";

  let open = $state(true);

  // The message being reworded is in the composer, not in the list.
  const waiting = $derived(app.steers.filter((s) => s.id !== app.editing?.id));
  const note = $derived(
    app.status === "compacting" ? "Sent after the compaction" : "Sent after the current step",
  );

  function line(text: string, files: number): string {
    const first = text.split("\n")[0];
    if (first) return first;
    return files === 1 ? "1 file" : `${files} files`;
  }
</script>

{#if waiting.length > 0}
  <div class="queue-card">
    <button class="queue-head" aria-expanded={open} onclick={() => (open = !open)}>
      <span class="queue-title">Queued messages</span>
      <span class="queue-note">{note}</span>
      <span class="caret" class:is-open={open}><CaretRight /></span>
    </button>
    {#if open}
      <ul class="queue-list">
        {#each waiting as steer (steer.id)}
          <li class="queue-row">
            <span class="box"></span>
            <span class="queue-text" title={steer.text}>{line(steer.text, steer.files.length)}</span>
            {#if steer.editing}<span class="queue-note">Editing</span>{/if}
            <span class="queue-acts">
              <button class="queue-act" aria-label="Send now" title="Send now" disabled={steer.editing} onclick={() => sendSteerNow(steer.id)}>
                <ArrowRight />
              </button>
              <button
                class="queue-act"
                aria-label="Edit message"
                title="Edit"
                disabled={steer.editing || app.editPending || !!app.editing || steer.text === "" || pendingQuestion() !== undefined}
                onclick={() => editSteer(steer.id)}
              >
                <PencilSimple />
              </button>
              <button class="queue-act is-del" aria-label="Delete message" title="Delete" disabled={steer.editing} onclick={() => deleteSteer(steer.id)}>
                <Trash />
              </button>
            </span>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}
