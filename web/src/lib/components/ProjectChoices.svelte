<script lang="ts">
  import Check from "phosphor-svelte/lib/CheckIcon";
  import type { Project } from "../api/types";

  let { projects, selected, onpick }: {
    projects: Project[];
    selected?: string;
    onpick: (project: Project) => void;
  } = $props();
</script>

{#each projects as project (project.path)}
  <button class="popover-item" onclick={() => onpick(project)}>
    <span class="min-w-0 flex-1">
      <span class="block truncate">{project.name}</span>
      <span class="block truncate text-[12px] text-muted">{project.path}</span>
    </span>
    {#if project.path === selected}
      <Check size={14} class="text-accent" />
    {/if}
  </button>
{/each}
