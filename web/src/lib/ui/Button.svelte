<script lang="ts">
  import CaretDown from "phosphor-svelte/lib/CaretDownIcon";
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";

  let {
    variant = "ghost",
    size = "md",
    class: extra = "",
    children,
    ...rest
  }: HTMLButtonAttributes & {
    /** toolbar is a composer menu button, with a caret. */
    variant?: "primary" | "ghost" | "plain" | "danger" | "toolbar";
    size?: "sm" | "md";
    children: Snippet;
  } = $props();

  const LOOK = {
    primary: "btn btn-primary",
    ghost: "btn btn-ghost",
    plain: "btn btn-ghost !border-transparent",
    danger: "btn btn-danger !border-transparent",
    toolbar: "chip chip-bare",
  };
</script>

<button type="button" class="{LOOK[variant]} {size === 'sm' ? 'btn-sm' : ''} {extra}" {...rest}>
  {@render children()}
  {#if variant === "toolbar"}<CaretDown class="chip-caret" />{/if}
</button>
