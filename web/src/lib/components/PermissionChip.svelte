<script lang="ts">
  import type { Component } from "svelte";
  import CaretDown from "phosphor-svelte/lib/CaretDownIcon";
  import RocketLaunch from "phosphor-svelte/lib/RocketLaunchIcon";
  import Lightning from "phosphor-svelte/lib/LightningIcon";
  import ShieldCheck from "phosphor-svelte/lib/ShieldCheckIcon";
  import Popover from "./Popover.svelte";
  import type { PermMode } from "../api";
  import { app, permMode, setPermMode } from "../state/app.svelte";

  let open = $state(false);

  // One table drives the button and the menu.
  const modes = [
    {
      value: "ask",
      label: "Ask before commands",
      hint: "Every command waits for approval.",
      icon: ShieldCheck,
    },
    {
      value: "allowlist",
      label: "Auto with allowlist",
      hint: "Allowlisted commands run freely.",
      icon: Lightning,
    },
    {
      value: "full",
      label: "Full auto",
      hint: "Everything runs, unreviewed.",
      icon: RocketLaunch,
    },
  ] as const satisfies readonly {
    value: PermMode;
    label: string;
    hint: string;
    icon: Component;
  }[];

  const ceiling = $derived(app.opened?.id === app.sessionId ? app.opened.routineMode : undefined);
  const effective = $derived(ceiling === "ask" || permMode() === "ask" ? "ask" : ceiling ?? permMode());
  const current = $derived(modes.find((m) => m.value === effective) ?? modes[0]);
  const Icon = $derived(current.icon);

  async function pick(value: PermMode) {
    open = false;
    await setPermMode(value);
  }
</script>

{#if ceiling}
  <span class="chip chip-bare" title="Limited by routine and global permissions">
    <Icon /><span class="chip-perm-label">{current.label}</span>
  </span>
{:else}
<div class="relative">
  <button class="chip chip-bare" aria-haspopup="menu" aria-expanded={open} onclick={() => (open = !open)}>
    <Icon />
    <span class="chip-perm-label">{current.label}</span>
    <CaretDown class="chip-caret" />
  </button>

  {#if open}
    <Popover onclose={() => (open = false)} up width={300}>
      {#each modes as m (m.value)}
        <button class="popover-item" onclick={() => pick(m.value)}>
          <span class="item-tile"><m.icon /></span>
          <span class="min-w-0 flex-1">
            <span class="block" class:text-mode={m.value === current.value}>{m.label}</span>
            <span class="block text-[12px] text-muted">{m.hint}</span>
          </span>
        </button>
      {/each}
    </Popover>
  {/if}
</div>
{/if}
