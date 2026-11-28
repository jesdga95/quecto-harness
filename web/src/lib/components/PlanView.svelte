<script lang="ts">
  import type { Component } from "svelte";
  import CaretRight from "phosphor-svelte/lib/CaretRightIcon";
  import Database from "phosphor-svelte/lib/DatabaseIcon";
  import FileCode from "phosphor-svelte/lib/FileCodeIcon";
  import ListNumbers from "phosphor-svelte/lib/ListNumbersIcon";
  import Question from "phosphor-svelte/lib/QuestionIcon";
  import Robot from "phosphor-svelte/lib/RobotIcon";
  import SealCheck from "phosphor-svelte/lib/SealCheckIcon";
  import TerminalWindow from "phosphor-svelte/lib/TerminalWindowIcon";
  import TestTube from "phosphor-svelte/lib/TestTubeIcon";
  import TreeStructure from "phosphor-svelte/lib/TreeStructureIcon";
  import Warning from "phosphor-svelte/lib/WarningIcon";
  import { escapeHtml } from "../highlight";
  import type { Plan } from "../plan";

  let { plan }: { plan: Plan } = $props();

  // Backticks are the one piece of markdown a plan line uses, for a name or a
  // command. The rest is escaped.
  function inline(text: string): string {
    return escapeHtml(text).replace(/`([^`]+)`/g, "<code>$1</code>");
  }

  // A code or test line names its file first, as "path: what changes", and
  // the path is drawn apart from the words.
  function split(line: string): { path: string; rest: string } {
    const at = line.indexOf(": ");
    if (at <= 0 || at > 120 || /\s/.test(line.slice(0, at))) return { path: "", rest: line };
    return { path: line.slice(0, at), rest: line.slice(at + 2) };
  }

  const lists: { key: "code" | "tests" | "validation"; label: string; icon: Component; paths: boolean }[] = [
    { key: "code", label: "Code", icon: FileCode, paths: true },
    { key: "tests", label: "Tests", icon: TestTube, paths: true },
    { key: "validation", label: "Validation", icon: SealCheck, paths: false },
  ];

</script>

{#snippet head(Icon: Component, label: string)}
  <div class="plan-sh">
    <Icon size={14} />
    <span class="plan-label">{label}</span>
  </div>
{/snippet}

{#snippet bullets(items: string[], paths = false)}
  <ul class="plan-items">
    {#each items as line, i (i)}
      {@const parts = paths ? split(line) : { path: "", rest: line }}
      <li>
        {#if parts.path}<span class="plan-path">{parts.path}</span>{/if}
        <span>{@html inline(parts.rest)}</span>
      </li>
    {/each}
  </ul>
{/snippet}

<div class="plan-view">
  {#if plan.goal}
    <p class="plan-lede">{@html inline(plan.goal)}</p>
  {/if}

  {#if plan.steps.length > 0}
    <section>
      {@render head(ListNumbers, "Steps")}
      <ol class="plan-steps">
        {#each plan.steps as step, i (i)}
          <li>
            <span class="plan-box"></span>
            <span>{@html inline(step)}</span>
          </li>
        {/each}
      </ol>
    </section>
  {/if}

  {#if plan.execution.length > 0}
    <section>
      {@render head(TreeStructure, "Agents")}
      <div class="plan-agents">
        {#each plan.execution as a (a.agent)}
          <details class="plan-agent">
            <summary>
              {#if a.agent === 0}<TerminalWindow size={14} />{:else}<Robot size={14} />{/if}
              <span class="plan-who">{a.agent === 0 ? "Main" : `Agent ${a.agent}`}</span>
              <span class="plan-peek">
                {#if a.files.length > 0}
                  <span class="plan-file">{a.files[0]}</span>
                  {#if a.files.length > 1}<span class="plan-more">+{a.files.length - 1}</span>{/if}
                {/if}
              </span>
              <CaretRight class="plan-caret" size={12} />
            </summary>
            <div class="plan-agent-body">
              {@html inline(a.goal)}
              {#if a.files.length > 0}
                <div class="plan-files">
                  {#each a.files as file (file)}<span class="plan-file">{file}</span>{/each}
                </div>
              {/if}
            </div>
          </details>
        {/each}
      </div>
    </section>
  {/if}

  {#each lists as sec (sec.key)}
    {#if plan[sec.key].length > 0}
      <section>
        {@render head(sec.icon, sec.label)}
        {@render bullets(plan[sec.key], sec.paths)}
      </section>
    {/if}
  {/each}

  {#if plan.migration}
    <section>
      {@render head(Database, "Migration")}
      {@render bullets([plan.migration])}
    </section>
  {/if}

  {#if plan.risks.length > 0}
    <section>
      {@render head(Warning, "Risks")}
      {@render bullets(plan.risks)}
    </section>
  {/if}

  {#if plan.open.length > 0}
    <section>
      {@render head(Question, "Open")}
      {@render bullets(plan.open)}
    </section>
  {/if}
</div>
