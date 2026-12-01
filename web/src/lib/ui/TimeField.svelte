<script lang="ts">
  import Minus from "phosphor-svelte/lib/MinusIcon";
  import Plus from "phosphor-svelte/lib/PlusIcon";

  let {
    value,
    label,
    onchange,
    pending = null,
    onpending,
  }: {
    /** HH:MM on the 24 hour clock. */
    value: string;
    label: string;
    onchange: (value: string) => void;
    /** What was typed and does not read as a time. It is shown in place of
        value until it is corrected, and value keeps the half of the day. */
    pending?: string | null;
    onpending?: (text: string | null) => void;
  } = $props();

  const STEP = 15;
  const DAY = 24 * 60;

  const minutes = $derived.by(() => {
    const [h, m] = value.split(":").map(Number);
    return Number.isFinite(h) && Number.isFinite(m) ? h * 60 + m : 9 * 60;
  });
  const pm = $derived(minutes >= DAY / 2);
  const bad = $derived(pending !== null);
  const text = $derived(pending ?? `${Math.floor(minutes / 60) % 12 || 12}:${String(minutes % 60).padStart(2, "0")}`);

  function put(total: number) {
    onpending?.(null);
    const t = (total + DAY) % DAY;
    onchange(`${String(Math.floor(t / 60)).padStart(2, "0")}:${String(t % 60).padStart(2, "0")}`);
  }

  // Reads 9, 915, 9:15, 9p or 21:00. A 12 hour time with no suffix keeps the
  // half of the day already chosen.
  function read(typed: string): number | null {
    const found = /^\s*(\d{1,2})(?::?(\d{2}))?\s*(?:([ap])\.?(?:m\.?)?)?\s*$/i.exec(typed);
    if (!found) return null;
    const h = Number(found[1]);
    const m = Number(found[2] ?? 0);
    const suffix = found[3]?.toLowerCase();
    if (h > 23 || m > 59 || (suffix && (h < 1 || h > 12))) return null;
    if (!suffix && (h === 0 || h > 12)) return h * 60 + m;
    const late = suffix ? suffix === "p" : pm;
    return ((h % 12) + (late ? 12 : 0)) * 60 + m;
  }

  function typed(input: HTMLInputElement) {
    const total = read(input.value);
    if (total === null && onpending) {
      onpending(input.value.trim());
      return;
    }
    if (total !== null) put(total);
    input.value = text;
  }
</script>

<div class="flex min-w-0 flex-col gap-1.5">
  <div class="field-row">
    <div class="input time" class:bad>
      <input
        class="num"
        aria-label={label}
        aria-invalid={bad}
        value={text}
        onchange={(e) => typed(e.currentTarget)}
      />
      <button type="button" aria-label="Earlier" title="Earlier" onclick={() => put(minutes - STEP)}>
        <Minus size={13} />
      </button>
      <button type="button" aria-label="Later" title="Later" onclick={() => put(minutes + STEP)}>
        <Plus size={13} />
      </button>
    </div>
    <button type="button" class="btn btn-ghost half num" title="Switch AM and PM" onclick={() => put(minutes + DAY / 2)}>
      {pm ? "PM" : "AM"}
    </button>
  </div>
  {#if bad}
    <span class="text-[11.5px] text-crit">Give a time such as 9:15 PM or 21:15</span>
  {/if}
</div>

<style>
  .time {
    display: flex;
    align-items: center;
    gap: 2px;
    padding-right: 4px;
  }
  .field-row > .time {
    padding-right: 4px;
  }
  .time.bad {
    border-color: var(--crit);
  }
  .time:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
    border-color: transparent;
  }
  .time input {
    min-width: 0;
    flex: 1;
    border: 0;
    outline: 0;
    padding: 0;
    background: none;
    color: inherit;
    font: inherit;
  }
  .time button {
    display: grid;
    place-items: center;
    flex: none;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  .time button:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .half {
    flex: none;
    width: 56px;
    justify-content: center;
  }
</style>
