<script lang="ts">
  import DotsThree from "phosphor-svelte/lib/DotsThreeIcon";
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import Trash from "phosphor-svelte/lib/TrashIcon";
  import { tick } from "svelte";
  import ProjectChoices from "./ProjectChoices.svelte";
  import type { Project } from "../api/types";
  import Popover from "./Popover.svelte";

  let {
    onrename,
    projects = [],
    onmove,
    ondelete,
    deleteLabel = "Delete",
  }: {
    projects?: Project[];
    onmove?: (project: Project) => void;
    onrename?: () => void;
    ondelete: () => void;
    deleteLabel?: string;
  } = $props();

  let open = $state(false);
  let choosing = $state(false);
  let trigger: HTMLButtonElement;
  let choices = $state<HTMLDivElement>();

  async function chooseProject() {
    choosing = true;
    await tick();
    choices?.querySelector("button")?.focus();
  }

  function close() {
    open = false;
    choosing = false;
  }
</script>

<div class="relative">
  <button
    bind:this={trigger}
    class="row-menu"
    class:is-open={open}
    aria-label="Row options"
    aria-haspopup="menu"
    aria-expanded={open}
    onclick={(e) => {
      e.stopPropagation();
      if (open) close();
      else open = true;
    }}
  >
    <DotsThree weight="bold" />
  </button>

  {#if open}
    <Popover onclose={close} align="right" width={choosing ? 260 : 180} float>
      {#if choosing && onmove}
        <div class="max-h-[50vh] overflow-y-auto" bind:this={choices}>
          <ProjectChoices {projects} onpick={(project) => {
            close();
            trigger.focus();
            onmove?.(project);
          }} />
        </div>
      {:else}
        {#if onrename}
          <button
            class="popover-item"
            onclick={() => {
              close();
              onrename();
            }}
          >
            <PencilSimple size={15} />
            Rename
          </button>
        {/if}
        {#if onmove && projects.length}
          <button class="popover-item" onclick={chooseProject}>Move to project…</button>
        {/if}
        <button
          class="popover-item text-crit"
          onclick={() => {
            close();
            ondelete();
          }}
        >
          <Trash size={15} />
          {deleteLabel}
        </button>
      {/if}
    </Popover>
  {/if}
</div>
