<script lang="ts">
  import type { Snippet } from "svelte";

  let { graphic, title, description, children }: {
    graphic: Snippet;
    title: string;
    description: string;
    children?: Snippet;
  } = $props();
</script>

<div class="dock-empty" class:with-action={!!children}>
  {@render graphic()}
  <h3>{title}</h3>
  <p>{description}</p>
  {@render children?.()}
</div>

<style>
  .with-action { padding: 24px 0 16px; }
  .with-action p { max-width: none; }
</style>
