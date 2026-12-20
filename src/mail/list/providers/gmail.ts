// Gmail for the list (GmailApiClient.qml): gmail.list / gmail.read per id /
// gmail.modify, gmail.batchModify, gmail.trash, gmail.untrash; queued changes
// settle by `gmail.settled`, or fail as lost after 180 s.
import { labelChangesFor, pageOf, pageSize, sentenceFor, type MailClient, type Rpc } from "./shared";

/** One cold page costs up to 1,365 units including attachment names.
 * Bound a multi-page refresh to four pages (5,460 units before retries). */
const THREAD_PAGE = 25;

/** Gmail mutations answer `{queued, ticket}` and settle by `gmail.settled`. */
export function gmailClient(rpc: Rpc, accountId: string): MailClient {
  const parked = new Map<string, { resolve: () => void; reject: (code: string) => void; timer: number }>();
  rpc.on("gmail.settled", (params: any) => {
    if (String(params?.accountId ?? accountId) !== accountId) return;
    const entry = parked.get(String(params?.ticket ?? ""));
    if (!entry) return;
    parked.delete(String(params.ticket));
    clearTimeout(entry.timer);
    if (params.ok === true) entry.resolve();
    else entry.reject(String(params.error || "gmail_queue_lost"));
  });
  async function mutate(method: string, params: object): Promise<void> {
    const result: any = await rpc.call(method, { ...params, accountId });
    if (!result || result.queued !== true || String(result.ticket ?? "") === "") return;
    const ticket = String(result.ticket);
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        parked.delete(ticket);
        reject(new Error("gmail_queue_lost"));
      }, 180000);
      parked.set(ticket, { resolve, reject: (code) => reject(new Error(code)), timer });
    });
  }
  return {
    provider: "gmail",
    async list(query, limit, pageToken, grouped = false, reloadDepth = 0) {
      // A thread's representative excludes drafts when there is a sent or
      // received message. Drafts must always use individual message IDs.
      if (grouped && !/^(?:in|label):drafts?(?:\s|$)/i.test(query.trim())) {
        const size = Math.min(pageSize(limit), THREAD_PAGE);
        const rows = new Map<string, Record<string, unknown>>();
        let token = String(pageToken ?? "");
        let estimate = 0;
        const seen = new Set<string>();
        do {
          seen.add(token);
          const answer: any = await rpc.call("gmail.threads", {
            query: String(query ?? ""), pageToken: token, pageSize: size, accountId,
          });
          for (const row of Array.isArray(answer?.threads) ? answer.threads : []) {
            const id = String(row?.id ?? "");
            if (id && !rows.has(id)) rows.set(id, row);
          }
          if (seen.size === 1) estimate = Math.max(0, Math.floor(Number(answer?.resultSizeEstimate)) || 0);
          token = String(answer?.nextPageToken ?? "");
          if (seen.has(token)) token = "";
        } while (!pageToken && token && rows.size < reloadDepth && seen.size < 4);
        return { ids: [...rows.keys()], nextPageToken: token, estimate, warning: "", rows: [...rows.values()] };
      }
      return pageOf(await rpc.call("gmail.list", { query: String(query ?? ""), pageToken: String(pageToken ?? ""), pageSize: pageSize(limit), accountId }));
    },
    async read(ids) {
      let warning = "";
      const answers = await Promise.all(ids.map((id) =>
        rpc.call("gmail.read", { id: String(id), full: false, accountId }).catch((error) => {
          if (!warning) warning = sentenceFor("gmail", error);
          return null;
        })));
      return { messages: answers.filter((m) => !!m), warning };
    },
    async changeLabel(ids, labelId, remove) {
      if (!/^Label_[a-zA-Z0-9_-]+$/.test(labelId) || !ids.length || ids.length > 20 ||
        ids.some((id) => !/^[a-zA-Z0-9_-]{1,256}$/.test(id))) throw new Error("invalid_params");
      await mutate("gmail.batchModify", {
        ids, addLabelIds: remove ? [] : [labelId], removeLabelIds: remove ? [labelId] : [],
      });
    },
    async act(action, ids, sourceLabelId = "") {
      const failed: string[] = [];
      let error = "";
      if (action === "trash" || action === "untrash") {
        await Promise.all(ids.map((id) => mutate("gmail." + action, { id: String(id) }).catch((e) => {
          failed.push(id);
          if (!error) error = sentenceFor("gmail", e);
        })));
        return { failedIds: failed, error };
      }
      const change = labelChangesFor(action, sourceLabelId);
      if (!change) return { failedIds: [], error: "" };
      try {
        if (ids.length > 1) await mutate("gmail.batchModify", { ids, addLabelIds: change.add, removeLabelIds: change.remove });
        else await mutate("gmail.modify", { id: String(ids[0] ?? ""), addLabelIds: change.add, removeLabelIds: change.remove });
        return { failedIds: [], error: "" };
      } catch (e) {
        return { failedIds: ids.slice(), error: sentenceFor("gmail", e) };
      }
    },
    cancel() {},
  };
}
