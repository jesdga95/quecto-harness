<script lang="ts">
  import PlanView from "./PlanView.svelte";
  import { app } from "../state/app.svelte";
</script>

<div class="plan-section">
  {#if app.draft}
    {#if app.draft.title}
      <h2 class="plan-section-title">{app.draft.title}</h2>
    {/if}
    <PlanView plan={app.draft} />
  {:else}
    <p class="plan-section-empty">There is no plan yet. Switch to plan mode and describe a change.</p>
  {/if}
</div>
