<script lang="ts">
  import OptionPicker from "./OptionPicker.svelte";
  import PencilSimple from "phosphor-svelte/lib/PencilSimpleIcon";
  import { untrack } from "svelte";
  import { presetSchedule, readSchedule, ruleLabel, zoneSuffix, weekdays, type Preset } from "../routineSchedule";

  let { value = $bindable(), zone, serverZone, browserZone, occurrence, nextRun, nextTitle, error, elapsed }: {
    value: string; zone: string; serverZone: string; browserZone: string; occurrence?: string; nextRun: string; nextTitle?: string; error: string; elapsed: boolean;
  } = $props();
  const presets: { value: Preset; label: string }[] = [
    { value: "hourly", label: "Hourly" },
    { value: "daily", label: "Daily" },
    { value: "weekdays", label: "Weekdays" },
    { value: "weekly", label: "Weekly" },
    { value: "once", label: "Once" },
    { value: "custom", label: "Custom" },
  ];
  const zoneMark = $derived(zoneSuffix(serverZone, browserZone, occurrence, zone));
  const days = weekdays.map((label, i) => ({ label, value: String(i) }));
  let source = untrack(() => value);
  const initial = readSchedule(source);
  let preset = $state<Preset>(initial.preset);
  let time = $state(initial.time);
  let day = $state(initial.day);
  let date = $state(initial.date ?? "");
  // A saved custom rule reads as words; the expression opens only on request.
  let ruleOpen = $state(false);
  const rule = $derived(ruleLabel(value, occurrence));

  function choose(next: Preset) {
    if (preset === "custom") {
      source = value;
      const parsed = readSchedule(source);
      if (parsed.preset !== "custom") {
        time = parsed.time;
        day = parsed.day;
        if (parsed.date) date = parsed.date;
      }
    }
    preset = next;
    ruleOpen = next === "custom";
    update();
  }

  function update() {
    const saved = readSchedule(source);
    if (preset === "custom") {
      if (saved.preset === "custom") value = source;
      return;
    }
    const cron = presetSchedule(preset, time, day, date);
    value = saved.preset === preset && presetSchedule(preset, saved.time, saved.day, saved.date) === cron ? source : cron;
  }
</script>

<!-- The preset and what it needs share one row, so the form keeps its two columns. -->
<div class="flex min-w-0 flex-col gap-1.5">
  <span class="label" title={zoneMark ? zone : undefined}>Schedule<span class="normal-case tracking-normal">{zoneMark}</span></span>
  <div class="grid gap-3 sm:grid-cols-2">
    <OptionPicker label={"Schedule" + zoneMark} value={preset} options={presets} onpick={choose} />
    {#if preset === "custom"}
      <button type="button" class="input rule" title="Edit rule" aria-expanded={ruleOpen}
        onclick={() => (ruleOpen = !ruleOpen)}>
        <span class="min-w-0 flex-1 truncate">{rule}</span><PencilSimple size={14} class="shrink-0 text-muted" />
      </button>
    {:else if preset === "weekly" || preset === "once"}
      <!-- A native date control needs about ten rem, so the pair sits side by
           side only when both fit. -->
      <div class="min-w-0"><div class="pair grid gap-3">
        {#if preset === "weekly"}
          <OptionPicker label="Day" value={String(day)} options={days} onpick={(v) => { day = Number(v); update(); }} />
        {:else}
          <input type="date" class="input num" required aria-label="Date" value={date} oninput={(e) => { date = e.currentTarget.value; update(); }} />
        {/if}
        <input type="time" class="input num" required aria-label="Time" value={time} oninput={(e) => { time = e.currentTarget.value; update(); }} />
      </div></div>
    {:else if preset !== "hourly"}
      <input type="time" class="input num" required aria-label="Time" value={time} oninput={(e) => { time = e.currentTarget.value; update(); }} />
    {/if}
  </div>
  <p class="text-[11.5px] text-muted" role="status">
    {#if error}<span class="text-crit">{error}</span>
    {:else if elapsed}The scheduled time has passed. Run now or choose another time.
    {:else if preset === "custom"}{#if nextRun}<span title={nextTitle}>Next run {nextRun}</span>{/if}
    {:else}{rule}{#if nextRun}{" · "}<span title={nextTitle}>Next run {nextRun}</span>{/if}{/if}
  </p>
  {#if preset === "custom" && ruleOpen}
    <div class="flex flex-col gap-1.5">
      <label class="flex flex-col gap-1.5">
        <span class="label">Cron expression</span>
        <input class="input font-mono" aria-describedby="routine-cron-help" required {value}
          oninput={(e) => { value = e.currentTarget.value; }} />
      </label>
      <span id="routine-cron-help" class="text-[11.5px] text-muted">Five cron fields, @hourly, @daily or @every with a whole-minute interval.</span>
    </div>
  {/if}
</div>

<style>
  .pair { grid-template-columns: repeat(auto-fit, minmax(10rem, 1fr)); }
  .rule {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    text-align: left;
    cursor: pointer;
  }
</style>
