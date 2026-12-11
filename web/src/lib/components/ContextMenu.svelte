<script lang="ts">
  import { pushOverlay } from "../overlay";
  import { closeMenu, menu, type MenuItem } from "../contextmenu.svelte";

  const EDGE = 8;

  let el = $state<HTMLDivElement | null>(null);
  let at = $state<{ top: number; left: number } | null>(null);

  // Opens down and to the right of the pointer, and flips on either axis when
  // that would leave the window.
  $effect(() => {
    if (!menu.open || !el) {
      at = null;
      return;
    }
    const { x, y } = menu;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    at = {
      left: Math.max(EDGE, x + w > window.innerWidth - EDGE ? x - w : x),
      top: Math.max(EDGE, y + h > window.innerHeight - EDGE ? y - h : y),
    };
  });

  $effect(() => {
    if (!menu.open) return;
    const pop = pushOverlay(closeMenu);
    window.addEventListener("scroll", closeMenu, true);
    window.addEventListener("resize", closeMenu);
    window.addEventListener("blur", closeMenu);
    return () => {
      pop();
      window.removeEventListener("scroll", closeMenu, true);
      window.removeEventListener("resize", closeMenu);
      window.removeEventListener("blur", closeMenu);
    };
  });

  function away(event: MouseEvent) {
    if (menu.open && el && !event.composedPath().includes(el)) closeMenu();
  }

  function choose(item: MenuItem) {
    closeMenu();
    void item.run();
  }
</script>

<svelte:window onpointerdown={away} />

{#if menu.open}
  <div
    bind:this={el}
    class="popover fixed z-50"
    role="menu"
    tabindex="-1"
    style="min-width:180px;{at ? `top:${at.top}px;left:${at.left}px` : 'top:0;left:0;visibility:hidden'}"
    oncontextmenu={(e) => e.preventDefault()}
  >
    {#each menu.items as item (item.label)}
      {@const Icon = item.icon}
      <button class="popover-item" class:text-crit={item.danger} role="menuitem" onclick={() => choose(item)}>
        <Icon size={15} />
        {item.label}
      </button>
    {/each}
  </div>
{/if}
