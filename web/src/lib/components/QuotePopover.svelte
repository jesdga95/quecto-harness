<script lang="ts">
  import { tick } from "svelte";
  import ArrowRight from "phosphor-svelte/lib/ArrowRightIcon";
  import Check from "phosphor-svelte/lib/CheckIcon";
  import Copy from "phosphor-svelte/lib/CopyIcon";
  import Quotes from "phosphor-svelte/lib/QuotesIcon";
  import { addQuote } from "../state/quotes.svelte";

  // Floats over text selected inside a reply. Only a selection that starts and
  // ends inside one element marked data-quote opens it.

  let el = $state<HTMLDivElement | null>(null);
  let open = $state(false);
  let picked = $state("");
  let copied = $state(false);
  let note = $state("");
  let noting = $state(false);
  let field = $state<HTMLInputElement | null>(null);
  let box = $state({ top: 0, left: 0 });

  const GAP = 8;
  const EDGE = 8;

  function selected(): Range | null {
    const sel = getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
    const range = sel.getRangeAt(0);
    const start = holder(range.startContainer);
    if (!start || start !== holder(range.endContainer)) return null;
    return sel.toString().trim() ? range : null;
  }

  function holder(node: Node): Element | null {
    const at = node instanceof Element ? node : node.parentElement;
    return at?.closest("[data-quote]") ?? null;
  }

  // Centred over the first line of the selection, or under the last line when
  // the first is too close to the top of the window.
  function place() {
    const range = selected();
    if (!range || !el) {
      if (!held()) open = false;
      return;
    }
    const rects = [...range.getClientRects()].filter((r) => r.width > 0);
    const first = rects[0];
    const last = rects.at(-1);
    if (!first || !last) {
      open = false;
      return;
    }
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const above = first.top - h - GAP >= EDGE;
    const anchor = above ? first : last;
    const left = anchor.left + anchor.width / 2 - w / 2;
    box = {
      top: above ? first.top - h - GAP : last.bottom + GAP,
      left: Math.max(EDGE, Math.min(left, window.innerWidth - w - EDGE)),
    };
  }

  function show() {
    if (!selected()) {
      if (!held()) close();
      return;
    }
    const next = getSelection()?.toString().trim() ?? "";
    if (next !== picked) note = "";
    if (!held()) noting = false;
    picked = next;
    copied = false;
    open = true;
    requestAnimationFrame(place);
  }

  // Quote turns the popover into a reply to the passage, which Enter sends to
  // the composer with whatever was typed.
  async function reply() {
    noting = true;
    await tick();
    place();
    field?.focus();
  }

  function quote() {
    addQuote(picked, note);
    note = "";
    getSelection()?.removeAllRanges();
    close();
  }

  function close() {
    open = false;
    // The reply stays drawn while the popover fades out.
    setTimeout(() => {
      if (open) return;
      noting = false;
      note = "";
    }, 150);
  }

  function onfocusout() {
    setTimeout(() => {
      if (noting && !held()) close();
    }, 0);
  }

  // Typing in the note takes focus from the selection, which stays quoted.
  function held(): boolean {
    return !!el && el.contains(document.activeElement);
  }

  function onnotekey(event: KeyboardEvent) {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      quote();
    } else if (event.key === "Escape") {
      event.preventDefault();
      field?.blur();
      getSelection()?.removeAllRanges();
      close();
    }
  }

  function copy() {
    void navigator.clipboard?.writeText(picked);
    copied = true;
  }

  function onmouseup(event: MouseEvent) {
    if (el?.contains(event.target as Node)) return;
    setTimeout(show, 0);
  }

  function onkeyup(event: KeyboardEvent) {
    if (event.shiftKey && event.key.startsWith("Arrow")) show();
  }

  // Q quotes and Escape lets the selection go, while the popover is open and
  // the key is not meant for a field.
  function onkeydown(event: KeyboardEvent) {
    if (!open || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
    const target = event.target;
    if (target instanceof Element && target.closest("input, textarea, select, [contenteditable]")) return;
    if (event.key === "q" || event.key === "Q") {
      event.preventDefault();
      void reply();
    } else if (event.key === "Escape") {
      event.preventDefault();
      getSelection()?.removeAllRanges();
      close();
    }
  }

  $effect(() => {
    const changed = () => {
      if (open && !selected() && !held()) close();
    };
    const moved = () => {
      if (open) place();
    };
    document.addEventListener("selectionchange", changed);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", moved);
    return () => {
      document.removeEventListener("selectionchange", changed);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", moved);
    };
  });
</script>

<svelte:window {onmouseup} {onkeyup} {onkeydown} />

<div
  bind:this={el}
  class="popover quote-pop"
  class:is-open={open}
  class:is-noting={noting}
  style="top: {box.top}px; left: {box.left}px"
  role="toolbar"
  aria-label="Selection"
  aria-hidden={!open}
  onmousedown={(e) => {
    if (e.target !== field) e.preventDefault();
  }}
  onfocusout={onfocusout}
>
  {#if noting}
    <div class="quote-pop-quote">{picked}</div>
    <div class="quote-pop-reply">
      <input
        bind:this={field}
        bind:value={note}
        class="quote-pop-note"
        placeholder="Add a note (optional)"
        aria-label="Note on the quote"
        onkeydown={onnotekey}
      />
      <button class="quote-pop-go" aria-label="Add quote" onclick={quote}>
        <ArrowRight />
      </button>
    </div>
  {:else}
    <button class="quote-pop-btn" tabindex={open ? 0 : -1} onclick={reply}>
      <Quotes size={15} weight="fill" class="text-mode" />
      Quote
      <span class="quote-pop-key">Q</span>
    </button>
    <span class="quote-pop-sep"></span>
    <button class="quote-pop-btn" tabindex={open ? 0 : -1} onclick={copy}>
      {#if copied}
        <Check size={15} class="text-muted" />
        Copied
      {:else}
        <Copy size={15} class="text-muted" />
        Copy
      {/if}
    </button>
  {/if}
</div>
