<script lang="ts">
  import type { HTMLInputAttributes, HTMLTextareaAttributes } from "svelte/elements";

  let {
    value = $bindable(""),
    label = "",
    hint = "",
    multiline = false,
    class: extra = "",
    ...rest
  }: Omit<HTMLInputAttributes & HTMLTextareaAttributes, "value"> & {
    value?: string;
    /** Shown over the field. A field without one needs an aria-label. */
    label?: string;
    /** Shown under the field. */
    hint?: string;
    multiline?: boolean;
  } = $props();
</script>

{#snippet field()}
  {#if multiline}
    <textarea class="input {extra}" bind:value {...rest}></textarea>
  {:else}
    <input class="input {extra}" bind:value {...rest} />
  {/if}
{/snippet}

{#if label || hint}
  <label class="flex min-w-0 flex-col gap-1.5">
    {#if label}<span class="label">{label}</span>{/if}
    {@render field()}
    {#if hint}<span class="text-[11.5px] text-muted">{hint}</span>{/if}
  </label>
{:else}
  {@render field()}
{/if}
