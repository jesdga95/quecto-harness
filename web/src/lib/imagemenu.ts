// Context menu items for pictures and project files.

import ArrowSquareOut from "phosphor-svelte/lib/ArrowSquareOutIcon";
import Browser from "phosphor-svelte/lib/BrowserIcon";
import Copy from "phosphor-svelte/lib/CopyIcon";
import File from "phosphor-svelte/lib/FileIcon";
import FolderOpen from "phosphor-svelte/lib/FolderOpenIcon";
import { copyImage, drawingPicture, urlPicture } from "./clipboard";
import type { MenuItem } from "./contextmenu.svelte";
import { previewOf } from "./files";
import { fileAction, fileUrl, loadFile } from "./state/app.svelte";
import { toast } from "./state/toast.svelte";

/** Shows a project file or folder in the platform's file manager. */
export function revealItem(path: string): MenuItem {
  return { label: "Show in folder", icon: FolderOpen, run: () => void fileAction(path, "reveal") };
}

/** Opens a URL outside the app: a new tab in the browser, or the application
    the desktop picks for it. */
export function openItem(url: string): MenuItem {
  return {
    label: "Open externally",
    icon: ArrowSquareOut,
    run: () => void window.open(url, "_blank", "noopener"),
  };
}

function copyItem(picture: () => Promise<Blob>): MenuItem {
  return {
    label: "Copy image",
    icon: Copy,
    run: async () => {
      if (await copyImage(picture)) toast("Image copied", "ok");
      else if (!window.isSecureContext) toast("Copying an image needs https or localhost. Download it instead.");
      else toast("The image could not be copied.");
    },
  };
}

/** The items for a picture. A URL adds opening it, and a project path adds
    showing the file. */
export function imageItems(picture: () => Promise<Blob>, at: { url?: string; path?: string } = {}): MenuItem[] {
  const items = [copyItem(picture)];
  if (at.url) items.push(openItem(at.url));
  if (at.path) items.push(revealItem(at.path));
  return items;
}

/** The items for a row of the file browser. */
export function fileItems(path: string, dir: boolean): MenuItem[] {
  if (dir) return [revealItem(path)];
  const items: MenuItem[] = [];
  const preview = previewOf(path);
  if (preview === "svg") {
    items.push(
      copyItem(async () => {
        const file = await loadFile(path, true);
        if (!file?.content) throw new Error("Nothing drawable");
        return drawingPicture(file.content);
      }),
    );
  } else if (preview === "image") {
    items.push(copyItem(() => urlPicture(fileUrl(path))));
  }
  items.push({
    label: "Copy file",
    icon: File,
    run: async () => {
      if (await fileAction(path, "copy")) toast("File copied", "ok");
    },
  });
  if (preview === "page") {
    items.push({ label: "Open in browser", icon: Browser, run: () => void fileAction(path, "open") });
  }
  items.push(revealItem(path));
  return items;
}
