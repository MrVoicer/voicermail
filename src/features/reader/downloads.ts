// Attachments saved to Downloads, as the reader shows them: each file's
// state (queued, saving, saved, failed) and each message's "Download all"
// batch. Kept outside the reader's message so a batch goes on while another
// message is open, and remembered for the session: coming back to a message
// says what was saved and where. "Saved" records what was done; whether the
// file is still there is asked only when the person goes to it.
import { Notifications, batch as together, signal, untracked } from "nsh";
import { windows } from "nsh/desktop";
import { Backend } from "omamail-native";
import { app } from "../../app/store";
import { call } from "../../backend/client";
import { unifiedId } from "../../mail/unified";
import { attachmentRequest } from "../../mail/compose/host";
import type * as Images from "../../mail/message/images";

export type FileState = "queued" | "saving" | "saved" | "failed";

/** The message the files come from, fixed when a save starts. */
export interface Source {
  /** The reader's id for it (to go back to it). */
  readerId: string;
  accountId: string;
  sourceId: string;
  provider: string;
}

interface FileEntry {
  state: FileState;
  path: string;
}

export interface Batch {
  readerId: string;
  /** Whose message it is, and where it was listed, for going back to it from
   * another account or mailbox. */
  accountId: string;
  sourceId: string;
  mailbox: string;
  /** The folder's name under Downloads, as the backend made it ("Planning (2)"). */
  folderName: string;
  /** Its whole path, once the first file is written. */
  folderPath: string;
  ids: string[];
  saved: number;
  failed: number;
  running: boolean;
  cancelled: boolean;
  startedAt: number;
}

const files = signal<Record<string, FileEntry>>({});
const batches = signal<Record<string, Batch>>({});

const messageKey = (s: Pick<Source, "accountId" | "sourceId">) => s.accountId + "\u0000" + s.sourceId;
const fileKey = (s: Pick<Source, "accountId" | "sourceId">, attachmentId: string) => messageKey(s) + "\u0000" + attachmentId;

/** Finished files remembered for the session's ticks; the oldest go first. */
const KEEP_FILES = 300;

function setFile(s: Source, attachmentId: string, entry: FileEntry) {
  const next = { ...untracked(files), [fileKey(s, attachmentId)]: entry };
  const keys = Object.keys(next);
  for (let i = 0, over = keys.length - KEEP_FILES; i < keys.length && over > 0; i++) {
    const state = next[keys[i]].state;
    if (state === "saved" || state === "failed") {
      delete next[keys[i]];
      over--;
    }
  }
  files.set(next);
}
function patchBatch(s: Source, patch: Partial<Batch>) {
  const key = messageKey(s);
  const now = untracked(batches)[key];
  if (now) batches.set({ ...untracked(batches), [key]: { ...now, ...patch } });
}

function parent(path: string): string {
  const at = path.lastIndexOf("/");
  return at > 0 ? path.substring(0, at) : "";
}

/** "~/Downloads/Planning": a path as the person reads it. */
export function shortPath(path: string, home = homeDir()): string {
  return home !== "" && (path === home || path.startsWith(home + "/")) ? "~" + path.substring(home.length) : path;
}
function homeDir(): string {
  try {
    return String((globalThis as any).process?.env?.HOME ?? "");
  } catch {
    return "";
  }
}

async function fetchAndStore(s: Source, file: Images.Attachment, folder: { name: string; fresh: boolean } | null): Promise<{ path: string; folder: string }> {
  const id = String(file.attachmentId ?? "");
  const request = attachmentRequest(s.provider, s.sourceId, id);
  if (!request) throw new Error("unavailable");
  const loaded: any = await call(request.method, { ...request.params, accountId: s.accountId });
  const data = String(loaded?.data ?? "");
  if (data === "") throw new Error("empty");
  const name = String(file.filename || "attachment");
  const stored: any = await call("attachment.store", folder
    ? { filename: name, data, open: false, folder: folder.name, newFolder: folder.fresh }
    : { filename: name, data, open: false });
  const path = String(stored?.path ?? "");
  if (path === "") throw new Error("unsaved");
  return { path, folder: typeof stored?.folder === "string" ? stored.folder : "" };
}

/** One file into Downloads (a card's Save). Resolves with its path, "" when it failed. */
async function saveOne(s: Source, file: Images.Attachment): Promise<string> {
  const id = String(file.attachmentId ?? "");
  const state = untracked(files)[fileKey(s, id)]?.state;
  if (id === "" || state === "saving" || state === "queued") return "";
  // A file a Download all could not save goes, on its retry, to that
  // batch's folder and counts toward it, so the batch's "the other N" and
  // its counts stay true.
  const key = messageKey(s);
  const owner = untracked(batches)[key];
  const inBatch = !!owner && !owner.running && owner.ids.includes(id) && owner.folderPath !== "";
  setFile(s, id, { state: "saving", path: "" });
  try {
    const { path } = await fetchAndStore(s, file, inBatch ? { name: owner!.folderName, fresh: false } : null);
    setFile(s, id, { state: "saved", path });
    const now = untracked(batches)[key];
    if (inBatch && now && now.startedAt === owner!.startedAt && !now.running) {
      patchBatch(s, { saved: Math.min(now.ids.length, now.saved + 1), failed: Math.max(0, now.failed - 1) });
    }
    return path;
  } catch {
    setFile(s, id, { state: "failed", path: "" });
    return "";
  }
}

/**
 * Every attachment of a message into one folder, Downloads/<name>/, one after
 * another. Files already saved by this batch are skipped, so pressing again
 * after a cancel or a failure fills the gaps in the same folder.
 */
async function saveAll(s: Source, all: readonly Images.Attachment[], folderName: string): Promise<void> {
  const key = messageKey(s);
  const before = untracked(batches)[key];
  if (before?.running) return;
  const ids = all.map((f) => String(f.attachmentId ?? "")).filter((id) => id !== "");
  if (ids.length === 0) return;
  // A finished batch pressed again (Download all again) starts a new folder.
  const resume = !!before && (before.cancelled || before.failed > 0) && before.saved < before.ids.length;
  const batch: Batch = resume
    ? { ...before!, running: true, cancelled: false, failed: 0 }
    : { readerId: s.readerId, accountId: s.accountId, sourceId: s.sourceId, mailbox: untracked(app.mailbox), folderName, folderPath: "", ids, saved: 0, failed: 0, running: true, cancelled: false, startedAt: Date.now() };
  batches.set({ ...untracked(batches), [key]: batch });
  const todo = all.filter((f) => {
    const id = String(f.attachmentId ?? "");
    return id !== "" && (!resume || untracked(files)[fileKey(s, id)]?.state !== "saved");
  });
  for (const f of todo) setFile(s, String(f.attachmentId), { state: "queued", path: "" });
  let folder = { name: batch.folderName, fresh: !resume || batch.folderPath === "" };
  let saved = resume ? batch.saved : 0;
  let failed = 0;
  for (const f of todo) {
    if (untracked(batches)[key]?.cancelled) break;
    const id = String(f.attachmentId);
    setFile(s, id, { state: "saving", path: "" });
    try {
      const result = await fetchAndStore(s, f, folder);
      if (result.folder !== "") folder = { name: result.folder, fresh: false };
      setFile(s, id, { state: "saved", path: result.path });
      saved++;
      patchBatch(s, { saved, folderName: folder.name, folderPath: parent(result.path) });
    } catch {
      setFile(s, id, { state: "failed", path: "" });
      failed++;
      patchBatch(s, { failed });
    }
  }
  // Whatever a cancel left queued goes back to plain.
  const now = { ...untracked(files) };
  for (const f of todo) {
    const k = fileKey(s, String(f.attachmentId));
    if (now[k]?.state === "queued") delete now[k];
  }
  files.set(now);
  const end = untracked(batches)[key]!;
  patchBatch(s, { running: false });
  void announceIfAway(end, saved, failed);
}

/** A long batch that ends while the window is in the background says so on
 * the desktop: the count only, no names nor subjects. */
async function announceIfAway(batch: Batch, saved: number, failed: number): Promise<void> {
  if (batch.cancelled || Date.now() - batch.startedAt < 30000) return;
  let focused = true;
  try {
    focused = windows().some((w) => w.state()?.focused === true);
  } catch {
    return;
  }
  if (focused) return;
  // Asked here, not through the list's helper: this module loads with the
  // status bar, and the list's store starts loading mail when it loads.
  const state = await Notifications.permission().catch(() => "unavailable");
  if (state !== "granted") return;
  const total = batch.ids.length;
  const title = failed === 0 ? (saved === 1 ? "1 attachment saved" : saved + " attachments saved") : saved + " of " + total + " attachments saved";
  await Notifications.show({ id: "downloads-" + batch.startedAt, title, body: failed > 0 ? failed + " could not be saved" : "In your Downloads folder" })
    .catch(() => false);
}

export const downloads = {
  fileState: (s: Pick<Source, "accountId" | "sourceId">, attachmentId: string): FileEntry | null =>
    files()[fileKey(s, attachmentId)] ?? null,
  batch: (s: Pick<Source, "accountId" | "sourceId">): Batch | null => batches()[messageKey(s)] ?? null,
  /** Back to a batch's message: its account and mailbox first, then the
   * message, under the id the view in front now uses. */
  goTo: (b: Batch) => together(() => {
    const unified = untracked(app.unified);
    if (!unified && untracked(app.accountId) !== b.accountId) app.openAccount(b.accountId);
    if (untracked(app.mailbox) !== b.mailbox) app.openMailbox(b.mailbox);
    app.openPage("mail");
    app.select(unified ? unifiedId(b.accountId, b.sourceId) : b.sourceId);
  }),
  /** The batch saving right now, wherever it comes from (the status bar's). */
  running: (): Batch | null => Object.values(batches()).find((b) => b.running) ?? null,
  saveOne,
  saveAll,
  cancel: (s: Pick<Source, "accountId" | "sourceId">) => patchBatch(s as Source, { cancelled: true }),
  /** A new folder next time: the batch is forgotten, the files' ticks stay. */
  forgetBatch: (s: Pick<Source, "accountId" | "sourceId">) => {
    const next = { ...untracked(batches) };
    delete next[messageKey(s)];
    batches.set(next);
  },
  /** Opens a saved file's folder, if the file is still there. */
  showInFolder: (path: string): "ok" | "missing" => {
    try {
      if (!Backend.downloadExists(path)) return "missing";
      Backend.openDownloadFolder(parent(path));
      return "ok";
    } catch {
      return "missing";
    }
  },
  openFolder: (path: string): boolean => {
    try {
      Backend.openDownloadFolder(path);
      return true;
    } catch {
      return false;
    }
  },
};
