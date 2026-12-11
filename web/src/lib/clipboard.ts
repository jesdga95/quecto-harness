// Copies text and pictures and reports whether they landed. The async clipboard
// exists only in a secure context, so text over plain http falls back to a selection.

import { standalone } from "./svg";

/** How long a copy button shows its tick. */
export const COPIED_MS = 1500;

export async function copyText(text: string): Promise<boolean> {
  if (navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // A denied permission or an unfocused document; try the selection.
    }
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.append(area);
  area.select();
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    area.remove();
  }
}

/** Copies a picture as PNG, the one image type every clipboard takes. The
    async clipboard is the only way to copy an image, so outside a secure
    context this reports failure. */
export async function copyImage(picture: () => Promise<Blob>): Promise<boolean> {
  if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") return false;
  try {
    // The item is built before anything is awaited, or Safari no longer
    // counts the write as part of the click.
    await navigator.clipboard.write([new ClipboardItem({ "image/png": picture().then(toPng) })]);
    return true;
  } catch {
    return false;
  }
}

/** A drawing's source as a picture, on the theme background it is shown on. */
export async function drawingPicture(source: string): Promise<Blob> {
  const file = standalone(source);
  if (!file) throw new Error("Nothing drawable");
  const image = await load(new Blob([file.markup], { type: "image/svg+xml" }));
  const background = getComputedStyle(document.body).getPropertyValue("--page").trim();
  return render(image, file.width, file.height, background);
}

/** The image at a URL. An SVG is cleaned and drawn like a drawing in a reply. */
export async function urlPicture(url: string): Promise<Blob> {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Fetch failed with ${response.status}`);
  const blob = await response.blob();
  if (blob.type === "image/svg+xml") return drawingPicture(await blob.text());
  return blob;
}

async function toPng(blob: Blob): Promise<Blob> {
  if (blob.type === "image/png") return blob;
  const image = await load(blob);
  return render(image, image.naturalWidth, image.naturalHeight, "");
}

async function load(blob: Blob): Promise<HTMLImageElement> {
  const url = URL.createObjectURL(blob);
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    return image;
  } finally {
    URL.revokeObjectURL(url);
  }
}

function render(image: HTMLImageElement, width: number, height: number, background: string): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("No canvas");
  if (background) {
    context.fillStyle = background;
    context.fillRect(0, 0, width, height);
  }
  context.drawImage(image, 0, 0, width, height);
  return new Promise((resolve, reject) =>
    canvas.toBlob((png) => (png ? resolve(png) : reject(new Error("Encoding failed"))), "image/png"),
  );
}
