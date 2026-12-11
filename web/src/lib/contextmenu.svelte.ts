// The one context menu on screen. A right click on anything that offers
// actions replaces it, and every other right click keeps the browser's own.

import type { Component } from "svelte";

export type MenuItem = {
  label: string;
  icon: Component;
  run: () => void | Promise<void>;
  danger?: boolean;
};

export const menu = $state<{ open: boolean; x: number; y: number; items: MenuItem[] }>({
  open: false,
  x: 0,
  y: 0,
  items: [],
});

export function closeMenu(): void {
  menu.open = false;
}

/** Opens the menu at the pointer. The items are read at the moment of the
    click, so they describe what is under it now. */
export function contextMenu(node: HTMLElement, items: () => MenuItem[]) {
  let read = items;
  const open = (event: MouseEvent) => {
    const list = read();
    if (list.length === 0) return;
    event.preventDefault();
    event.stopPropagation();
    Object.assign(menu, { open: true, x: event.clientX, y: event.clientY, items: list });
  };
  node.addEventListener("contextmenu", open);
  return {
    update(next: () => MenuItem[]) {
      read = next;
    },
    destroy() {
      node.removeEventListener("contextmenu", open);
    },
  };
}
