<script lang="ts">
  import EmptyState from "./EmptyState.svelte";
  import NotePencil from "phosphor-svelte/lib/NotePencilIcon";
  import Plus from "phosphor-svelte/lib/PlusIcon";
  import Trash from "phosphor-svelte/lib/TrashIcon";
  import IconButton from "../ui/IconButton.svelte";

  let {
    notes,
    problem = "",
    onchange,
  }: { notes: string[] | null; problem?: string; onchange: (notes: string[]) => void } = $props();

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

{#if problem}
  <p class="text-[12.5px] text-crit">{problem}. Notes saved here replace the file.</p>
{/if}

{#if notes && notes.length === 0 && !problem}
  <EmptyState icon={NotePencil} title="No notes yet" text="Notes here start every new conversation.">
    <div class="mt-3 flex w-full max-w-[380px]">{@render add()}</div>
  </EmptyState>
{:else if notes}
  <!-- The rows carry the spacing, so the card adds almost none above and below. -->
  <div class="field-card !gap-0 !py-0.5">
    <ul class="flex flex-col divide-y divide-hair">
      {#each notes as note, i}
        <li class="group flex items-start gap-2 py-1.5">
          <!-- One line of memory.md, so Enter ends the edit rather than breaking it. -->
          <textarea
            class="note-field min-w-0 flex-1 resize-none border-0 bg-transparent py-[6px] text-[13px] leading-[22px] text-ink outline-none"
            rows="1"
            aria-label="Note"
            value={note}
            oninput={(e) => onchange(notes.map((n, j) => (j === i ? e.currentTarget.value : n)))}
            onkeydown={(e) => {
              if (e.key !== "Enter" || e.isComposing) return;
              e.preventDefault();
              e.currentTarget.blur();
            }}
          ></textarea>
          <IconButton
            label="Delete note"
            class="!h-[34px] !w-[34px] opacity-0 group-hover:opacity-100 focus-visible:opacity-100 [@media(hover:none)]:opacity-100"
            onclick={() => onchange(notes.filter((_, j) => j !== i))}
          >
            <Trash size={16} />
          </IconButton>
        </li>
      {/each}
    </ul>
    <form
      class="flex items-center gap-2 border-t border-hair py-1.5 text-muted"
      onsubmit={(e) => {
        e.preventDefault();
        flush();
      }}
    >
      <Plus size={16} />
      <input
        class="h-[34px] min-w-0 flex-1 border-0 bg-transparent text-[13px] text-ink outline-none"
        placeholder="Add a note"
        aria-label="Add a note"
        bind:value={typed}
      />
    </form>
  </div>
  <!-- The limit is said only once it is close. -->
  {#if bytes > LIMIT * 0.8}
    <span class="text-[11.5px]" class:text-muted={bytes <= LIMIT} class:text-crit={bytes > LIMIT}>
      {bytes} of {LIMIT} bytes
    </span>
  {/if}
{/if}
