<script lang="ts">
  import type { Component, Snippet } from "svelte";

  let {
    icon,
    title,
    text,
    compact = false,
    children,
  }: {
    icon: Component<{ size?: number }>;
    title: string;
    /** What would fill it. */
    text: string;
    /** Inside a card, with less room around it. */
    compact?: boolean;
    /** An action under the text. */
    children?: Snippet;
  } = $props();

  const Icon = $derived(icon);
</script>

<div class="dock-empty" class:is-compact={compact}>
  <div class="dock-empty-icon"><Icon size={21} /></div>
  <h3>{title}</h3>
  <p>{text}</p>
  {@render children?.()}
</div>
