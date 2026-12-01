<script lang="ts">
  import EmptyState from "./EmptyState.svelte";
  import BookmarkSimple from "phosphor-svelte/lib/BookmarkSimpleIcon";
  import X from "phosphor-svelte/lib/XIcon";

  let { notes, onchange }: { notes: string[] | null; onchange: (notes: string[]) => void } = $props();

  const LIMIT = 4096;
  let typed = $state("");
  const bytes = $derived(new Blob((notes ?? []).map((n) => n + "\n")).size);

  // A note typed and not yet added is part of what Save writes.
  export function flush() {
    const note = typed.trim();
    if (!note || !notes) return;
    typed = "";
    onchange([...notes, note]);
  }
</script>

{#snippet add()}
  <form
    class="field-row w-full"
    onsubmit={(e) => {
      e.preventDefault();
      flush();
    }}
  >
    <input class="input" placeholder="Add a note" aria-label="Add a note" disabled={!notes} bind:value={typed} />
    <button class="btn btn-ghost" disabled={!notes || !typed.trim()}>Add</button>
  </form>
{/snippet}

{#if notes && notes.length === 0}
  <EmptyState icon={BookmarkSimple} title="No notes yet" text="Notes here start every new conversation.">
    <div class="mt-3 flex w-full max-w-[380px]">{@render add()}</div>
  </EmptyState>
{:else}
  <div class="field-card">
    {@render add()}
    {#if notes}
      <ul class="flex flex-col divide-y divide-hair">
        {#each notes as note, i}
          <li class="group flex min-h-11 items-center gap-2">
            <input
              class="min-w-0 flex-1 border-0 bg-transparent text-[13px]"
              aria-label="Note"
              value={note}
              onchange={(e) => onchange(notes.map((n, j) => (j === i ? e.currentTarget.value : n)))}
            />
            <button
              type="button"
              class="icon-btn is-danger opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
              aria-label="Delete note"
              title="Delete note"
              onclick={() => onchange(notes.filter((_, j) => j !== i))}
            >
              <X size={14} />
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {#if bytes > 0}
    <span class="text-[11.5px]" class:text-muted={bytes <= LIMIT} class:text-crit={bytes > LIMIT}>
      {bytes} of {LIMIT} bytes
    </span>
  {/if}
  </div>
  <p class="text-[11.5px] text-muted">An open conversation keeps its notes until it compacts.</p>
{/if}
