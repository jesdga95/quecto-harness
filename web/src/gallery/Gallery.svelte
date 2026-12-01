<script lang="ts">
  import ArrowRight from "phosphor-svelte/lib/ArrowRightIcon";
  import NotePencil from "phosphor-svelte/lib/NotePencilIcon";
  import Plus from "phosphor-svelte/lib/PlusIcon";
  import RocketLaunch from "phosphor-svelte/lib/RocketLaunchIcon";
  import ShieldCheck from "phosphor-svelte/lib/ShieldCheckIcon";
  import TerminalWindow from "phosphor-svelte/lib/TerminalWindowIcon";
  import X from "phosphor-svelte/lib/XIcon";
  import EmptyState from "../lib/components/EmptyState.svelte";
  import OptionPicker from "../lib/components/OptionPicker.svelte";
  import Button from "../lib/ui/Button.svelte";
  import IconButton from "../lib/ui/IconButton.svelte";
  import TextField from "../lib/ui/TextField.svelte";
  import TimeField from "../lib/ui/TimeField.svelte";

  let time = $state("09:00");

  const STATES = [
    { name: "Rest", cls: "", off: false },
    { name: "Hover", cls: "g-hover", off: false },
    { name: "Focus", cls: "g-focus", off: false },
    { name: "Disabled", cls: "", off: true },
  ];
  const VARIANTS = ["primary", "ghost", "plain", "danger", "toolbar"] as const;
  const ICONS = ["plain", "danger", "outline", "send"] as const;

  let text = $state("");
  let picked = $state("daily");
  let message = $state("");
  const LEVELS = [
    { name: "Auto", short: "", bars: -1 }, { name: "Off", short: "Off", bars: 0 }, { name: "Low", short: "Low", bars: 1 },
    { name: "Medium", short: "Med", bars: 2 }, { name: "High", short: "High", bars: 3 }, { name: "Extra high", short: "Max", bars: 4 },
  ];
  let level = $state(5);
</script>

{#snippet head()}
  <div class="grid grid-cols-[110px_repeat(4,1fr)] gap-3 text-[11.5px] text-muted">
    <span></span>
    {#each STATES as s}<span>{s.name}</span>{/each}
  </div>
{/snippet}

<header class="sticky top-0 z-30 border-b border-hair bg-page px-6 py-3">
  <h1 class="m-0 text-[16px]">Components</h1>
</header>

<main class="mx-auto flex max-w-[820px] flex-col gap-8 px-6 py-8 pb-40">
  <!-- The effort as a short word. Auto says nothing. -->
  {#snippet word(i: number)}
    {#if LEVELS[i].short}<span class="text-[11.5px] font-normal text-muted">{LEVELS[i].short}</span>{/if}
  {/snippet}

  <section class="flex flex-col gap-3">
    <h2 class="field-head">Composer</h2>
    <div class="composer composer-main flex flex-col gap-2.5">
      <textarea
        class="g-grow mx-2.5 mt-1.5 resize-none border-0 bg-transparent py-[6px] text-[14px] text-ink outline-none"
        rows="1"
        placeholder="Message the agent, @ to quote a file"
        bind:value={message}
      ></textarea>
      <div class="flex items-center gap-1.5">
        <IconButton label="Add" variant="outline"><Plus /></IconButton>
        <IconButton label="Mode: Execute" variant="outline"><TerminalWindow /></IconButton>
        <IconButton label="Permissions: Full auto" variant="outline"><RocketLaunch /></IconButton>
        <span class="flex-1"></span>
        <Button variant="toolbar" title={`GLM53, effort: ${LEVELS[level].name}`} onclick={() => (level = (level + 1) % LEVELS.length)}>
          GLM53 {@render word(level)}
        </Button>
        <IconButton label="Send" variant="send" disabled={!message.trim()}><ArrowRight /></IconButton>
      </div>
    </div>
    <span class="text-[11.5px] text-muted">Click the agent to step through the effort levels.</span>
    <div class="grid grid-cols-6 gap-y-2 text-[13px] text-ink-2">
      {#each LEVELS as l}<span class="text-[11.5px] text-muted">{l.name}</span>{/each}
      {#each LEVELS as _, i}<span class="flex items-center gap-1.5">GLM53 {@render word(i)}</span>{/each}
    </div>
  </section>

  <section class="field-card">
    <h2 class="field-head">Button</h2>
    {@render head()}
    {#each VARIANTS as variant}
      <div class="grid grid-cols-[110px_repeat(4,1fr)] items-center gap-3">
        <span class="text-[12px] text-muted">{variant}</span>
        {#each STATES as s}
          <span><Button {variant} class={s.cls} disabled={s.off}>{variant === "danger" ? "Delete" : "Save"}</Button></span>
        {/each}
      </div>
    {/each}
    <div class="flex items-center gap-3">
      <span class="w-[98px] text-[12px] text-muted">small</span>
      <Button size="sm" variant="primary">Add project</Button>
      <Button size="sm">Cancel</Button>
    </div>
  </section>

  <section class="field-card">
    <h2 class="field-head">Icon button</h2>
    {@render head()}
    {#each ICONS as variant}
      <div class="grid grid-cols-[110px_repeat(4,1fr)] items-center gap-3">
        <span class="text-[12px] text-muted">{variant}</span>
        {#each STATES as s}
          <span>
            <IconButton label={variant} {variant} class={s.cls} disabled={s.off}>
              {#if variant === "danger"}<X size={15} />{:else if variant === "outline"}<Plus />{:else if variant === "send"}<ArrowRight />{:else}<ShieldCheck size={15} />{/if}
            </IconButton>
          </span>
        {/each}
      </div>
    {/each}
  </section>

  <section class="field-card">
    <h2 class="field-head">Text field</h2>
    <TextField label="Name" placeholder="Dependency check" bind:value={text} hint="A hint under the field." />
    <div class="grid grid-cols-2 gap-3">
      <TextField label="Focus" value="Focused" class="g-focus" />
      <TextField label="Disabled" value="Disabled" disabled />
    </div>
    <TextField label="Multiline" multiline rows={3} placeholder="Prompt" />
    <div class="field-row">
      <TextField placeholder="Add a note" aria-label="Add a note" />
      <Button>Add</Button>
    </div>
  </section>

  <section class="field-card">
    <h2 class="field-head">Time field</h2>
    <TimeField label="Time" value={time} onchange={(v) => (time = v)} />
  </section>

  <section class="field-card">
    <h2 class="field-head">Dropdown</h2>
    <div class="max-w-[320px]">
      <OptionPicker
        label="Repeats"
        value={picked}
        options={[
          { value: "daily", label: "Every day" },
          { value: "weekly", label: "Every week", hint: "On one day of the week." },
          { value: "once", label: "Once" },
        ]}
        onpick={(v) => (picked = v)}
      />
    </div>
  </section>

  <section class="field-card">
    <h2 class="field-head">Empty state</h2>
    <EmptyState compact icon={NotePencil} title="No notes yet" text="Notes here start every new conversation.">
      <div class="field-row mt-3 w-full max-w-[380px]">
        <TextField placeholder="Add a note" aria-label="Add a note" />
        <Button>Add</Button>
      </div>
    </EmptyState>
  </section>
</main>
