// "Keep mail on this computer": each account's downloaded-mail state, as the
// backend's offline store reports it (offline.status, offline.progress), and
// the controls the Settings page and the status bar use. No list or reader
// import: the shell loads this with the status bar.
import { effect, network, signal, untracked } from "nsh";
import { app } from "../app/store";
import { call, on } from "../backend/client";

export type OfflineState =
  | "disabled" | "discovering" | "downloading" | "upToDate" | "paused"
  | "waiting" | "backoff" | "needsAttention" | "removing";

export interface OfflineStatus {
  accountId: string;
  enabled: boolean;
  supported: boolean;
  state: OfflineState;
  /** Why it waits or needs attention: "offline", "metered", "budget", "lowDisk", "signIn", "error". */
  reason: string | null;
  downloaded: number;
  total: number;
  totalExact: boolean;
  failed: number;
  bytesUsed: number;
  budgetBytes: number;
  retryAt: number | null;
  lastSyncedAt: number | null;
  sequence: number;
}

export const DEFAULT_BUDGET = 10 * 1024 ** 3;
export const BUDGETS = [2, 5, 10, 25, 50].map((gb) => gb * 1024 ** 3);

const statuses = signal<Record<string, OfflineStatus>>({});
const errors = signal<Record<string, string>>({});
let started = false;
let readSerial = 0;

function accept(raw: any) {
  if (!raw || typeof raw.accountId !== "string" || raw.accountId === "") return;
  const now = untracked(statuses)[raw.accountId];
  // Notifications can pass a status read a moment earlier: the newer sequence wins.
  if (now && Number(raw.sequence ?? 0) < now.sequence && raw.state !== "disabled") return;
  const status: OfflineStatus = {
    accountId: raw.accountId,
    enabled: raw.enabled === true,
    supported: raw.supported !== false,
    state: (raw.state ?? "disabled") as OfflineState,
    reason: typeof raw.reason === "string" ? raw.reason : null,
    downloaded: Number(raw.downloaded ?? 0) || 0,
    total: Number(raw.total ?? 0) || 0,
    totalExact: raw.totalExact === true,
    failed: Number(raw.failed ?? 0) || 0,
    bytesUsed: Number(raw.bytesUsed ?? 0) || 0,
    budgetBytes: Number(raw.budgetBytes ?? DEFAULT_BUDGET) || DEFAULT_BUDGET,
    retryAt: typeof raw.retryAt === "number" ? raw.retryAt : null,
    lastSyncedAt: typeof raw.lastSyncedAt === "number" ? raw.lastSyncedAt : null,
    sequence: Number(raw.sequence ?? 0) || 0,
  };
  statuses.set({ ...untracked(statuses), [status.accountId]: status });
}

function setError(accountId: string, text: string) {
  const next = { ...untracked(errors) };
  if (text === "") delete next[accountId];
  else next[accountId] = text;
  errors.set(next);
}

const SENTENCES: Record<string, string> = {
  offline_unsupported_provider: "This kind of mailbox can't keep mail on this computer yet",
  offline_attachments_unsupported: "Keeping attachments isn't available yet",
  offline_account_unknown: "This mailbox is no longer set up",
};

async function run(accountId: string, method: string, params: Record<string, unknown> = {}): Promise<boolean> {
  setError(accountId, "");
  try {
    const answer: any = await call(method, { accountId, ...params });
    if (answer && answer.accountId) accept(answer);
    return true;
  } catch (e) {
    const code = String((e as Error)?.message ?? e);
    setError(accountId, SENTENCES[code] ?? "Couldn't change downloaded mail. Try again.");
    return false;
  }
}

/** Starts listening (once): the backend's progress, and the network's state for it. */
export function startOffline() {
  if (started) {
    // Reopening Settings also retries an unavailable status read.
    if (untracked(() => app.accounts().some((a) => !statusOf(a.id)))) void refresh();
    return;
  }
  started = true;
  on("offline.progress", (params) => accept(params));
  let previous = "";
  effect(() => {
    const ids = app.accounts().map((a) => a.id);
    const key = JSON.stringify(ids);
    if (previous === key) return;
    previous = key;
    untracked(() => {
      const active = new Set(ids);
      statuses.set(Object.fromEntries(Object.entries(statuses()).filter(([id]) => active.has(id))));
      errors.set(Object.fromEntries(Object.entries(errors()).filter(([id]) => active.has(id))));
      void refresh();
    });
  });
  // The backend pauses on its own when told the link is down or metered.
  effect(() => {
    const net = network();
    const online = net.online;
    const metered = net.expensive || net.constrained;
    untracked(() => void call("offline.environment", { online, metered }).catch(() => undefined));
  });
}

export async function refresh(): Promise<void> {
  const serial = ++readSerial;
  try {
    const answer: any = await call("offline.status", {});
    if (serial !== readSerial) return;
    const active = new Set(app.accounts().map((a) => a.id));
    for (const s of Array.isArray(answer?.accounts) ? answer.accounts : []) {
      if (active.has(s?.accountId)) accept(s);
    }
  } catch {
    // No offline store in this build or fixture: nothing to show.
  }
}

/** One status per account, as the backend last said. */
export function statusOf(accountId: string): OfflineStatus | null {
  return statuses()[accountId] ?? null;
}

export function errorOf(accountId: string): string {
  return errors()[accountId] ?? "";
}

/** Accounts downloading or waiting to: what the status bar shows. */
export function active(): OfflineStatus[] {
  return Object.values(statuses()).filter((s) => s.enabled && s.state !== "disabled" && s.state !== "upToDate");
}

export const offline = {
  configure: (accountId: string, enabled: boolean, budgetBytes?: number) =>
    run(accountId, "offline.configure", { enabled, attachments: false, ...(budgetBytes ? { budgetBytes } : {}) }),
  pause: (accountId: string) => run(accountId, "offline.pause"),
  resume: (accountId: string) => run(accountId, "offline.resume"),
  retry: (accountId: string) => run(accountId, "offline.retry"),
  remove: async (accountId: string) => {
    const done = await run(accountId, "offline.remove");
    if (done) void refresh();
    return done;
  },
};

// ---------------------------------------------------------------- words

export function bytesText(bytes: number): string {
  if (bytes < 1024 * 1024) return Math.max(0, Math.round(bytes / 1024)) + " KB";
  if (bytes < 1024 ** 3) return Math.round(bytes / 1024 ** 2) + " MB";
  const gb = bytes / 1024 ** 3;
  return (gb < 10 ? gb.toFixed(1) : String(Math.round(gb))) + " GB";
}

const count = (n: number) => n.toLocaleString("en-US");

/** One line for an account's state ("Downloading mail · 1,240 of 8,500"). */
export function stateText(s: OfflineStatus): string {
  switch (s.state) {
    case "disabled":
      return "Off";
    case "discovering":
      return "Finding messages…";
    case "downloading":
      return s.totalExact && s.total > 0
        ? "Downloading mail · " + count(s.downloaded) + " of " + count(s.total)
        : "Downloading mail · " + count(s.downloaded) + " downloaded";
    case "upToDate":
      return "Up to date · " + count(s.downloaded) + (s.downloaded === 1 ? " message" : " messages");
    case "paused":
      // Paused by the person, or by the storage limit or a nearly full disk.
      return s.reason === "budget" ? "Storage limit reached · " + count(s.downloaded) + " downloaded"
        : s.reason === "lowDisk" ? "This computer is low on space · paused"
        : "Paused · " + count(s.downloaded) + " downloaded";
    case "waiting":
      return s.reason === "offline" ? "Offline · reading downloaded mail" : s.reason === "metered" ? "Waiting for an unmetered connection" : "Waiting";
    case "backoff":
      return "The server asked to slow down · trying again soon";
    case "needsAttention":
      return s.reason === "signIn" ? "Sign in again to keep downloading"
        : s.reason === "budget" ? "Storage limit reached"
        : s.reason === "lowDisk" ? "This computer is low on space"
        : s.failed > 0 ? "Mail download · " + count(s.failed) + " failed" : "Mail download stopped";
    case "removing":
      return "Removing downloaded mail…";
  }
}
