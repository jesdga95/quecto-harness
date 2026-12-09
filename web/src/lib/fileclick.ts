import { inProject, writtenMatch } from "./files";
import { app, openFile } from "./state/app.svelte";
import { Tool } from "./tools";

/** The project paths the session wrote or edited. A call that changed a file
    reports the lines it added; one that failed reports nothing. */
function written(): string[] {
  const out = new Set<string>();
  for (const item of app.items) {
    if (item.kind !== "tool" || (item.name !== Tool.Write && item.name !== Tool.Edit)) continue;
    if (typeof item.args.path !== "string" || typeof item.meta?.added !== "number") continue;
    out.add(inProject(item.args.path, app.projectPath));
  }
  return [...out];
}

/** Opens the file a [data-file] button in the node names. The buttons are
    markup rather than components, so one listener answers for all of them. */
export function fileLinks(node: HTMLElement) {
  const click = (event: MouseEvent) => {
    const link = (event.target as HTMLElement).closest<HTMLElement>("[data-file]");
    if (!link || !node.contains(link)) return;
    event.preventDefault();
    const line = Number(link.dataset.line ?? 0);
    const path = writtenMatch(inProject(link.dataset.file ?? "", app.projectPath), written());
    void openFile(path, Number.isFinite(line) ? line : 0);
  };
  node.addEventListener("click", click);
  return { destroy: () => node.removeEventListener("click", click) };
}
