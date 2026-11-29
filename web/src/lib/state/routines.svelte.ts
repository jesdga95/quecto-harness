import { calendarTime } from "../format";
import { differentZone, zoneSuffix } from "../routineSchedule";
import { randomID } from "../id";
import { api, ApiError, type Routine, type RoutineRun } from "../api";
import { loadSessions, selectSession } from "./app.svelte";
import { toast } from "./toast.svelte";

export const routines = $state({
  definitions: [] as Routine[],
  runs: [] as RoutineRun[],
  zone: "",
  browserZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
  unread: 0,
  error: "",
  loaded: false,
  inboxOpen: false,
});

export const runOrigins: Record<RoutineRun["trigger"], string> = {
  manual: "Manual", scheduled: "Scheduled", recovered: "Recovered",
};

export const runLabels: Record<RoutineRun["status"], string> = {
  running: "Running",
  waiting_permission: "Waiting for permission",
  waiting_answer: "Waiting for an answer",
  completed: "Completed",
  failed: "Failed",
  stopped: "Stopped",
  interrupted: "Interrupted",
  skipped: "Skipped",
};

export function runTone(status: RoutineRun["status"]): string {
  if (status === "waiting_permission" || status === "waiting_answer") return "text-warn";
  if (status === "failed" || status === "interrupted") return "text-crit";
  return "";
}

export function routineDeleted(id: string): boolean {
  return routines.loaded && !routines.error && !routines.definitions.some((routine) => routine.id === id);
}

export function runTime(value?: string, zone = routines.zone, compact = false): string {
  if (!value) return "";
  return calendarTime(value, compact) + zoneSuffix(zone, routines.browserZone, value, routines.browserZone);
}

export function runTimeTitle(value?: string, zone = routines.zone): string | undefined {
  if (!value) return;
  const local = new Date(value).toLocaleString();
  return differentZone(zone, routines.browserZone) ? `${local} (${routines.browserZone})` : local;
}

let generation = 0;

export async function refreshRoutines(): Promise<void> {
  routines.browserZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const request = ++generation;
  try {
    const inbox = await api.routineInbox();
    if (request !== generation) return;
    const known = new Set(routines.runs.map((run) => run.sessionId));
    routines.definitions = inbox.routines ?? [];
    routines.runs = inbox.runs ?? [];
    routines.unread = inbox.unread;
    routines.zone = inbox.zone;
    routines.error = inbox.error ?? "";
    const sessions = new Set(routines.runs.map((run) => run.sessionId));
    if (sessions.size !== known.size || [...sessions].some((id) => !known.has(id))) void loadSessions();
  } catch (err) {
    if (request === generation) routines.error = err instanceof Error ? err.message : "Could not read routines.";
  } finally {
    if (request === generation) routines.loaded = true;
  }
}

export function watchRoutines(): () => void {
  let stopped = false;
  let timer: ReturnType<typeof setTimeout>;
  async function poll() {
    if (!document.hidden) await refreshRoutines();
    if (!stopped) timer = setTimeout(poll, 4000);
  }
  function resume() {
    if (!document.hidden) void refreshRoutines();
  }
  void poll();
  document.addEventListener("visibilitychange", resume);
  return () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", resume);
  };
}

export function openInbox() {
  routines.inboxOpen = true;
}

export async function markRunRead(run: RoutineRun) {
  if (run.seen >= run.revision) return;
  try {
    await api.readRoutineRun(run.id, run.revision);
  } catch (err) {
    if (!(err instanceof ApiError && err.status === 404)) {
      toast(err instanceof Error ? err.message : "Could not mark the run as read.");
      return;
    }
  }
  await refreshRoutines();
}

/** Why a run has no conversation to open, from what the server stored. */
export function runReason(run: RoutineRun): string {
  const parts = [run.detail, run.sessionDeleted ? "Its conversation was deleted." : ""].filter(Boolean);
  return parts.length ? parts.join(" ") : runLabels[run.status];
}

// A run is read in its conversation, opened by ID wherever it now lives. It
// counts as read once the conversation opens or is confirmed gone; a run that
// never had one says why and counts as read.
export async function inspectRun(run: RoutineRun) {
  if (run.sessionId && !run.sessionDeleted) {
    await openRoutineRun(run);
    return;
  }
  toast(`${run.name}: ${runReason(run)}`, "info");
  await markRunRead(run);
}

export type Opened = "opened" | "missing" | "failed";

// One read opens the run's conversation, and a newer selection wins over a
// slow one. A failure leaves the conversation on screen as it was. The run
// counts as read once it opens or is confirmed gone; quiet leaves telling the
// person to the caller.
export async function openRoutineRun(run: RoutineRun, quiet = false): Promise<Opened> {
  if (!run.sessionId) return "missing";
  let outcome = "failed" as Opened;
  const opened = await selectSession(run.sessionId, () => {
    outcome = "missing";
  }, (err) => {
    toast(err instanceof Error ? err.message : "Could not open the conversation.");
  });
  if (outcome === "missing") {
    await markRunRead(run);
    void loadSessions();
    if (!quiet) toast(`${run.name}: ${runReason({ ...run, sessionDeleted: true })}`, "info");
    return "missing";
  }
  if (!opened) return "failed";
  routines.inboxOpen = false;
  void markRunRead(run);
  return "opened";
}

const pendingKeys = new Map<string, string>();

export async function startRoutine(id: string): Promise<RoutineRun> {
  const key = pendingKeys.get(id) ?? randomID();
  pendingKeys.set(id, key);
  try {
    const run = await api.runRoutine(id, key);
    pendingKeys.delete(id);
    await refreshRoutines();
    return run;
  } catch (err) {
    if (err instanceof ApiError && err.status >= 400 && err.status < 500) pendingKeys.delete(id);
    await refreshRoutines();
    throw err;
  }
}
