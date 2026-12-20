// Suggestions can describe a query or a label by name. Account, provider,
// message IDs and Gmail label IDs always come from the app and provider.
import type { AccountRef } from "../../app/store";
import { call } from "../../backend/client";
import { clientFor, capabilitiesOf } from "../list/providers";
import { fetchLabels } from "../labels-api";
import { hydrateSummary, isSystemLabelId, type Summary } from "../listModel";

export const PAGE = 20;
type Account = Pick<AccountRef, "id" | "provider">;
export type Plan =
  | { action: "search"; query: string }
  | { action: "create" | "selected"; label: string }
  | { action: "label"; query: string; label: string }
  | { action: "rule"; field: "subject" | "from"; contains: string; label: string };
export type Label = { name: string; id: string };
export type Page = { rows: Summary[]; next: string; warning: string };
export type Receipt = { account: Account; label: Label; ids: string[] };
export type Rule = { account: Account; plan: Extract<Plan, { action: "rule" }>; label: Label };

export class MailboxError extends Error {}

const validText = (s: unknown, limit: number): s is string =>
  typeof s === "string" && s.length > 0 && s.length <= limit && s.trim() === s &&
  !/[\x00-\x1f\x7f-\x9f\u2028-\u202e\u2066-\u2069]/.test(s);

export function suggestion(value: any, account: Account, selected: number): Plan {
  const reject = () => { throw new MailboxError("I couldn't turn that into a safe search or label. Try a more specific request."); };
  if (!value || typeof value !== "object" || Array.isArray(value)) return reject();
  const keys = (...names: string[]) => Object.keys(value).every((k) => k === "action" || names.includes(k));
  const { action, label, query, field, contains } = value;
  if (action === "clarify" && keys("question") && validText(value.question, 250)) throw new MailboxError(value.question);
  if (action === "search" && keys("query") && validText(query, 512)) return { action, query };
  if (account.provider !== "gmail") throw new MailboxError("Only Gmail supports adding labels here.");
  if (!validText(label, 100) || isSystemLabelId(label.toUpperCase()) || label.split("/").some((part) => !part.trim())) return reject();
  if (action === "create" && keys("label")) return { action, label };
  if (action === "selected" && keys("label") && selected > 0 && selected <= PAGE) return { action, label };
  if (action === "label" && keys("query", "label") && validText(query, 512)) return { action, query, label };
  if (action === "rule" && keys("label", "field", "contains") && (field === "from" || field === "subject") && validText(contains, 128))
    return { action, field, contains, label };
  return reject();
}

function checkIds(ids: string[]) {
  if (ids.length > PAGE || ids.some((id) => !validText(id, 4096)) || new Set(ids).size !== ids.length)
    throw new MailboxError("The server returned an invalid list of messages.");
}

async function read(account: Account, ids: string[]) {
  checkIds(ids);
  if (!ids.length) return [];
  const result = await clientFor(account).read(ids);
  if (result.warning || result.messages.length !== ids.length) throw new MailboxError("Some messages could not be read. Try again.");
  const byId = new Map(result.messages.map((row: any) => [row?.id, row]));
  if (ids.some((id) => !byId.has(id))) throw new MailboxError("The messages changed. Search again.");
  return ids.map((id) => byId.get(id));
}

export async function searchPage(account: Account, plan: Plan, selection: string[], token = ""): Promise<Page> {
  let ids = selection;
  let next = "";
  let warning = "";
  if ("query" in plan) {
    if (!capabilitiesOf(account.provider).search) throw new MailboxError("This mailbox does not support search.");
    const { value } = await call<{ value: string }>("providers.resolve", {
      operation: "query", provider: account.provider, mailbox: "all", search: plan.query, defaultQuery: "",
    });
    if (!validText(value, 4096)) throw new MailboxError("Try different search terms.");
    const page = await clientFor(account).list(value, PAGE, token, false);
    ids = page.ids;
    next = page.nextPageToken;
    if (next && (!validText(next, 16384) || next === token)) throw new MailboxError("Invalid next page. Search again.");
    warning = page.warning;
  } else if (plan.action !== "selected") ids = [];
  const messages = await read(account, ids);
  if (!messages.length) return { rows: [], next, warning };
  const { summaries } = await call<{ summaries: any[] }>("message.summaries", { messages, now: Date.now() });
  if (summaries.length !== ids.length || ids.some((id, i) => summaries[i]?.id !== id))
    throw new MailboxError("The messages changed. Search again.");
  return { rows: summaries.map((row) => hydrateSummary(row)), next, warning };
}

const userLabel = (id: unknown): id is string => typeof id === "string" && /^Label_[a-zA-Z0-9_-]+$/.test(id);
export async function resolveLabel(account: Account, name: string): Promise<Label> {
  if (account.provider !== "gmail" || !capabilitiesOf(account.provider).labels) throw new MailboxError("Gmail labels are unavailable.");
  const labels = await fetchLabels(account.provider, account.id);
  const matches = labels.filter((l) => (l.rawName || l.name || "").toLowerCase() === name.toLowerCase());
  if (!matches.length) return { name, id: "" };
  if (matches.length !== 1 || matches[0].system || !userLabel(matches[0].id))
    throw new MailboxError("Choose a unique, non-system Gmail label.");
  const label = matches[0];
  return { name: label.rawName || label.name || name, id: label.id };
}

/** Recheck the reviewed name and ID before writing. Never create a replacement for a removed label. */
export async function confirmLabel(account: Account, approved: Label, current: () => boolean): Promise<Label> {
  const fresh = await resolveLabel(account, approved.name);
  if (!current() || fresh.id !== approved.id || fresh.name !== approved.name)
    throw new MailboxError("The mailbox or label changed. Review a fresh suggestion.");
  if (fresh.id) return fresh;
  const created = await call<any>("gmail.createLabel", { accountId: account.id, name: approved.name });
  if (!userLabel(created?.id) || created.name !== approved.name || created.type === "system")
    throw new MailboxError("Could not confirm label creation. Check Gmail before retrying.");
  return { name: approved.name, id: created.id };
}

/** Only add missing memberships. Undo can then remove exactly those additions. */
export async function changeMembership(account: Account, label: Label, ids: string[], remove: boolean,
  current: () => boolean, arrival = false): Promise<Receipt> {
  if (account.provider !== "gmail" || !userLabel(label.id) || !current()) throw new MailboxError("Mailbox changed.");
  const messages = await read(account, ids);
  const changed = messages.filter((m) => {
    if (!Array.isArray(m.labelIds) || !m.labelIds.every((v: unknown) => typeof v === "string"))
      throw new MailboxError("Could not verify existing labels. No messages were changed.");
    if (arrival && (!m.labelIds.includes("UNREAD") || !m.labelIds.includes("INBOX"))) return false;
    return m.labelIds.includes(label.id) === remove;
  }).map((m) => m.id as string);
  const client = clientFor(account);
  if (!client.changeLabel || !current()) throw new MailboxError("Mailbox changed.");
  if (changed.length) await client.changeLabel(changed, label.id, remove);
  return { account, label, ids: changed };
}

export function matchesRule(rule: Rule, row: Summary): boolean {
  const source = rule.plan.field === "from" ? row.from?.email : row.subject;
  return !!source && row.inInbox === true && row.unread && source.toLowerCase().includes(rule.plan.contains.toLowerCase());
}
