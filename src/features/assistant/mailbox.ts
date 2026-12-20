// State for a single, account-bound mailbox request. No model output from a
// message chat, draft or previous request can enter the approval path.
import { batch, signal } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { call } from "../../backend/client";
import { startOptions } from "../../mail/agent";
import {
  PAGE, MailboxError, changeMembership, confirmLabel, matchesRule, resolveLabel, searchPage, suggestion,
  type Label, type Page, type Plan, type Receipt, type Rule,
} from "../../mail/agent/mailbox";
import type { Summary } from "../../mail/listModel";
import { toast } from "../../ui";
import { host } from "./host";
import { runner } from "./service";

type Job = { id: string; kind: string; accountId: string; state: string; resultReady: boolean };
type Answer = { job: Job; plan?: unknown };
type Session = { owner: string; origin: string; selection: string[] };
type Review = Page & { plan: Plan; label?: Label; page: number; done: boolean };
const session = signal<Session | null>(null);
const review = signal<Review | null>(null);
const input = signal("");
const question = signal("");
const checked = signal<string[]>([]);
const progress = signal("");
const error = signal("");
const result = signal("");
const rules = signal<Rule[]>([]);
// Retain recent assignments by owner so an arrival cannot erase manual Undo.
const changes = signal<Receipt[]>([]);
function receipt() {
  const owner = account()?.id;
  return changes().find((change) => change.account.id === owner);
}
const writing = signal(false);
let generation = 0;
let planning = "";

function account() {
  const current = session();
  return current && current.origin === app.accountId() ? app.accounts().find((a) => a.id === current.owner) : undefined;
}

function cancel() {
  ++generation;
  if (planning) void call("agent.jobCancel", { id: planning }).catch(() => {});
  planning = "";
  progress.set("");
}

function reset(next: Session | null) {
  batch(() => {
    cancel();
    session.set(next);
    review.set(null);
    input.set("");
    question.set("");
    checked.set([]);
    error.set("");
    result.set("");
  });
}

function open(owner: string, selection: string[] = []) {
  reset({ owner, origin: app.accountId(), selection: selection.slice() });
}

function member(owner: string) {
  return app.accounts().some((a) => a.id === owner && a.provider === "gmail");
}

function message(e: unknown, fallback: string) {
  return e instanceof MailboxError ? e.message : fallback;
}

async function planRequest(a: AccountRef, prompt: string, selected: number, current: () => boolean) {
  if (!runner.providerAvailable()) throw new MailboxError(runner.availabilityError() || "Check Settings → AI.");
  const options = startOptions({ mailbox: a.provider, prompt, accountId: a.id, selectionCount: selected },
    runner.selectedAgent(), runner.selectedModel(), runner.apiVersion());
  if (!options.params) throw new MailboxError(options.error);
  const start = await call<Job>("agent.jobStart", options.params);
  const id = start?.id;
  if (typeof id !== "string" || !/^[a-f0-9]{32}$/.test(id) || start.accountId !== a.id || start.kind !== "mailbox")
    throw new MailboxError("Could not verify the AI request.");
  if (!current()) {
    void call("agent.jobCancel", { id }).catch(() => {});
    return;
  }
  planning = id;
  let finished = false;
  try {
    const deadline = Date.now() + 120000;
    while (current() && Date.now() < deadline) {
      const answer: Answer = await call<Answer>("agent.jobShow", { id });
      if (!current()) return;
      const job = answer?.job;
      if (job?.id !== id || job.kind !== "mailbox" || job.accountId !== a.id)
        throw new MailboxError("Could not verify the mailbox for that answer.");
      if (job.state === "running" || job.state === "queued") {
        await new Promise<void>((resolve) => setTimeout(resolve, 500));
        continue;
      }
      finished = true;
      if (job.state !== "done" || job.resultReady !== true) throw new MailboxError("The AI request did not finish. Try again.");
      return suggestion(answer.plan, a, selected);
    }
    throw new MailboxError("AI request timed out. Please try again.");
  } finally {
    if (planning === id) {
      planning = "";
      void call(finished ? "agent.jobForget" : "agent.jobCancel", { id }).catch(() => {});
    }
  }
}

async function submit(next = false) {
  const a = account();
  const s = session();
  const prompt = input().trim();
  const prior = next ? review() : null;
  if (!a || !s || progress() || writing() || (next ? !prior?.next : !prompt)) return;
  const selection = review()?.rows.length ? chosen() : s.selection;
  // An oversized selection must never be silently truncated for an action.
  const selected = selection.length > PAGE ? 0 : selection.length;
  const revision = runner.selectionRevision();
  const serial = ++generation;
  const current = () => generation === serial && account()?.id === a.id && revision === runner.selectionRevision();
  error.set("");
  result.set("");
  if (!next) {
    review.set(null);
    question.set(prompt);
  }
  progress.set(next ? "Searching…" : "Preparing a mailbox request…");
  try {
    const plan = prior?.plan ?? await planRequest(a, prompt, selected, current);
    if (!plan || !current()) return;
    progress.set("query" in plan ? "Searching the mailbox…" : "Checking the selection…");
    const label = "label" in plan ? await resolveLabel(a, plan.label) : undefined;
    if (!current()) return;
    if (plan.action === "create" && label?.id) throw new MailboxError("That label already exists.");
    const page = await searchPage(a, plan, selection, prior?.next);
    if (!current()) return;
    batch(() => {
      review.set({ ...page, plan, label, page: (prior?.page ?? 0) + 1, done: false });
      checked.set(page.rows.map((r) => r.id));
      if (!next && input().trim() === prompt) input.set("");
    });
  } catch (e) {
    if (current()) error.set(message(e, "Could not prepare the request. Check your mailbox and AI settings."));
  } finally {
    if (serial === generation) progress.set("");
  }
}

function chosen() {
  const selected = checked();
  return review()?.rows.filter((r) => selected.includes(r.id)).map((r) => r.id) ?? [];
}

function noteChange(change: Receipt) {
  if (change.ids.length) {
    let count = 0;
    changes.set([change, ...changes().filter((c) => c.account.id !== change.account.id || ++count < 20)]);
  }
  host().labelsChanged?.(change.account.id);
}

async function approve() {
  const a = account();
  const r = review();
  const ids = chosen();
  if (!a || !r?.label || r.done || progress() || writing()) return;
  if (r.plan.action !== "rule" && r.plan.action !== "create" && !ids.length) return;
  const serial = generation;
  const current = () => generation === serial && account()?.id === a.id && member(a.id);
  error.set("");
  writing.set(true);
  let created = false;
  try {
    const label = await confirmLabel(a, r.label, current);
    created = !r.label.id;
    if (created) host().labelsChanged?.(a.id);
    if (!current()) return;
    if (created) review.set({ ...r, label });
    let text = "Created “" + label.name + "”.";
    if (r.plan.action === "rule") {
      rules.set([...rules(), { account: { id: a.id, provider: a.provider }, label, plan: r.plan }]);
      text = "Automatic labeling is on until you stop it or quit Voicermail.";
    } else if (r.plan.action !== "create") {
      const change = await changeMembership(a, label, ids, false, current);
      noteChange(change);
      text = change.ids.length ? "Added “" + label.name + "” to " + change.ids.length + " messages." : "All selected messages already had this label.";
    }
    if (current()) {
      result.set(text);
      review.set({ ...r, done: true, label });
    } else toast({ title: text });
  } catch (e) {
    const text = (created ? "The label was created. " : "") + message(e, "Could not confirm the changes. Check Gmail before retrying.");
    if (current()) error.set(text);
    else toast({ title: text, kind: "error" });
  } finally {
    writing.set(false);
  }
}

async function undo() {
  const change = receipt();
  if (!change || writing() || progress() || change.account.id !== account()?.id) return;
  writing.set(true);
  error.set("");
  const serial = generation;
  const current = () => generation === serial && account()?.id === change.account.id && changes().includes(change);
  try {
    await confirmLabel(change.account, change.label, current);
    const removed = await changeMembership(change.account, change.label, change.ids, true, current);
    if (current()) result.set("Undid the label assignment. The label itself is still available.");
    changes.set(changes().filter((c) => c !== change));
    host().labelsChanged?.(removed.account.id);
  } catch (e) {
    if (current()) error.set(message(e, "Could not undo. Check Gmail and try again."));
  } finally {
    writing.set(false);
  }
}

// Local opt-in rules only inspect newly detected inbox arrivals. They have no
// model calls, saved credentials, arbitrary conditions or external actions.
export async function labelArrivals(owner: string, arrivals: Summary[]) {
  for (const rule of rules().filter((r) => r.account.id === owner)) {
    const current = () => member(owner) && rules().includes(rule);
    const ids = arrivals.filter((r) => matchesRule(rule, r)).map((r) => r.id);
    if (!ids.length || !current()) continue;
    try {
      await confirmLabel(rule.account, rule.label, current);
      for (let i = 0; i < ids.length && current(); i += PAGE) {
        const change = await changeMembership(rule.account, rule.label, ids.slice(i, i + PAGE), false, current, true);
        if (change.ids.length) {
          noteChange(change);
          toast({ title: "Added “" + rule.label.name + "” to " + change.ids.length + " new messages." });
        }
      }
    } catch {
      if (current()) {
        rules.set(rules().filter((r) => r !== rule));
        toast({ title: "Automatic labeling stopped. Check the Gmail label and connection.", kind: "warning" });
      }
    }
  }
}

export const mailbox = {
  open, account, session, input, question, checked, chosen, review, error, progress, result, writing, cancel, submit, approve, undo,
  close: () => reset(null),
  rules: () => rules().filter((r) => r.account.id === account()?.id),
  stop: (rule: Rule) => rules.set(rules().filter((r) => r !== rule)),
  receipt,
  dismiss() {
    if (progress() || writing()) return;
    review.set(null);
    checked.set([]);
    result.set("");
    question.set("");
    error.set("");
  },
  reconcile() {
    const s = session();
    const stale = s && (app.accountId() !== s.origin || (s.owner && !account()));
    const remaining = rules().filter((r) => member(r.account.id));
    if (remaining.length !== rules().length) rules.set(remaining);
    const valid = changes().filter((c) => member(c.account.id));
    if (valid.length !== changes().length) changes.set(valid);
    return stale;
  },
};
