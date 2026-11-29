interface Placement {
  up?: boolean;
  align?: "left" | "right";
  width?: number;
  min?: number;
  gap?: number;
  onclose?: () => void;
}

const EDGE = 8;

// The top layer clears clipping and stacking contexts without moving the
// element away from its trigger in the DOM.
export function placePopover(node: HTMLElement, options: Placement) {
  const anchor = node.parentElement!;
  const boundary = anchor.closest<HTMLElement>("[data-popover-boundary]");
  node.showPopover();

  function place() {
    const rect = anchor.getBoundingClientRect();
    const viewport = document.documentElement;
    const bounds = boundary?.getBoundingClientRect();
    const leftEdge = Math.max(0, bounds?.left ?? 0) + EDGE;
    const topEdge = Math.max(0, bounds?.top ?? 0) + EDGE;
    const rightEdge = Math.min(viewport.clientWidth, bounds?.right ?? viewport.clientWidth) - EDGE;
    const bottomEdge = Math.min(viewport.clientHeight, bounds?.bottom ?? viewport.clientHeight) - EDGE;
    const gap = options.gap ?? 4;
    const above = Math.max(0, rect.top - gap - topEdge);
    const below = Math.max(0, bottomEdge - rect.bottom - gap);
    const wanted = options.width ?? Math.max(rect.width, options.min ?? 0);
    const width = Math.max(0, Math.min(wanted, rightEdge - leftEdge));
    node.style.width = width + "px";

    let room = Math.max(0, Math.min(Math.max(above, below), bottomEdge - topEdge));
    let up = options.up ?? false;
    if (boundary) {
      if (room < rect.height || width <= 0) {
        options.onclose?.();
        return;
      }
      // Measure all the content, including rows below the scroll fold.
      // A side shorter than the trigger leaves too little room to scroll.
      const height = node.scrollHeight + node.offsetHeight - node.clientHeight;
      up = up ? height <= above || below < rect.height : height > below && above >= rect.height;
      room = Math.min(room, up ? above : below);
    }
    node.style.setProperty("--popover-room", room + "px");
    const height = node.getBoundingClientRect().height;
    if (!boundary && height > (up ? above : below)) up = above > below;
    const left = options.align === "right" ? rect.right - width : rect.left;
    const top = up ? rect.top - gap - height : rect.bottom + gap;
    node.style.left = Math.max(leftEdge, Math.min(left, rightEdge - width)) + "px";
    node.style.top = Math.max(topEdge, Math.min(top, bottomEdge - height)) + "px";
  }

  place();
  const size = new ResizeObserver(place);
  size.observe(anchor);
  size.observe(node);
  if (boundary) size.observe(boundary);
  const visibility = new IntersectionObserver(([entry]) => {
    if (boundary && !entry.isIntersecting) options.onclose?.();
    node.style.visibility = entry.isIntersecting ? "" : "hidden";
  });
  visibility.observe(anchor);
  window.addEventListener("scroll", place, true);
  window.addEventListener("resize", place);
  return {
    update(next: Placement) {
      options = next;
      place();
    },
    destroy() {
      size.disconnect();
      visibility.disconnect();
      window.removeEventListener("scroll", place, true);
      window.removeEventListener("resize", place);
    },
  };
}
