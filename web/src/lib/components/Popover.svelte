<script lang="ts">
  import type { Snippet } from "svelte";
  import { placePopover } from "../placePopover";
  import { pushOverlay } from "../overlay";

  let {
    onclose,
    align = "left",
    up = false,
    width = 300,
    fill = false,
    min = 0,
    children,
  }: {
    onclose: () => void;
    align?: "left" | "right";
    up?: boolean;
    width?: number;
    /** Spans the anchor rather than taking a width of its own, which is what a
        list under a field needs. */
    fill?: boolean;
    /** How narrow a filled list may get. A field beside its heading is only as
        wide as its value, and a list of sentences needs more room than that. */
    min?: number;
    children: Snippet;
  } = $props();

  let el = $state<HTMLDivElement | null>(null);
  let ready = $state(false);

  // The click that opened this is still travelling, so outside clicks only
  // count from the next task on.
  $effect(() => {
    const timer = setTimeout(() => (ready = true), 0);
    return () => clearTimeout(timer);
  });

  // Escape goes through the shared stack, so a popover inside a dialog closes
  // itself and leaves the dialog open.
  $effect(() => pushOverlay(onclose));

  // The path is the one the click was sent along, so a row that swaps the
  // popover's contents still counts as inside after it leaves the page.
  function away(event: MouseEvent) {
    const anchor = el?.parentElement;
    if (!ready || !anchor) return;
    if (!event.composedPath().includes(anchor)) onclose();
  }
</script>

<svelte:window onclick={away} />

<div
  bind:this={el}
  class="popover"
  popover="manual"
  use:placePopover={{ up, align, width: fill ? undefined : width, min, onclose }}
>
  {@render children()}
</div>
