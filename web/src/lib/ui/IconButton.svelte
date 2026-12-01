<script lang="ts">
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";

  let {
    label,
    variant = "plain",
    active = false,
    class: extra = "",
    children,
    ...rest
  }: HTMLButtonAttributes & {
    /** Read out and shown on hover, since the button has no text. */
    label: string;
    /** outline is the composer's add button, send its primary action. */
    variant?: "plain" | "outline" | "send" | "danger";
    active?: boolean;
    children: Snippet;
  } = $props();

  const LOOK = { plain: "icon-btn", outline: "round", send: "round send", danger: "icon-btn is-danger" };
</script>

<button type="button" class="{LOOK[variant]} {extra}" class:is-on={active} aria-label={label} title={label} {...rest}>
  {@render children()}
</button>
