import { expect, open, test } from "nsh/test";

const owner = "owner@example.org";
const job = { id: "a".repeat(32), accountId: owner, kind: "mailbox" };
const inbox = { id: "INBOX", name: "INBOX", system: true };
const label = { id: "Label_123", name: "Receipts" };
const proposal = { action: "label", query: "subject:invoice", label: label.name };

async function start(plan: object, existing = true, wrongOwner = false) {
  const calls: { method: string; params: any }[] = [];
  const labels = existing ? [inbox, label] : [inbox];
  const tagged = new Set(existing ? ["two"] : []);
  function answer(method: string, params: any) {
    calls.push({ method, params });
    switch (method) {
      case "system.info": return { capabilities: { agent: true }, apiVersion: 11 };
      case "agent.providerStatus": return { available: true, provider: "opencode" };
      case "agent.jobStart": return job;
      case "agent.jobShow": return { job: { ...job, accountId: wrongOwner ? "other@example.org" : owner, state: "done", resultReady: true }, plan };
      case "providers.resolve": return { value: params.search };
      case "gmail.list": return params.pageToken ? { ids: ["three"] } : { ids: ["one", "two", "excluded"], nextPageToken: "page2" };
      case "gmail.read": return { id: params.id, labelIds: tagged.has(params.id) ? ["INBOX", "UNREAD", label.id] : ["INBOX", "UNREAD"], subject: "Invoice " + params.id };
      case "message.summaries": return { summaries: params.messages };
      case "gmail.labels": return labels;
      case "gmail.createLabel": labels.push(label); return label;
      case "gmail.batchModify":
        for (const id of params.ids) {
          if (params.addLabelIds.length) tagged.add(id);
          else tagged.delete(id);
        }
        return {};
      default: return null;
    }
  }
  const app = await open("./fixtures/MailboxApp.tsx", { width: 1080, height: 830, platform: "linux", modules: {
    "omamail-native": {
      "Backend.request": (method: string, params: any) => ({ result: answer(method, params) }),
      "Backend.nextEvent": () => null, "Backend.os": () => "linux", "Backend.shutdown": () => undefined,
      "Backend.readConfig": () => null, "Backend.writeConfig": () => undefined,
    },
  } });
  await app.waitFor("text:Ready");
  const writes = () => calls.filter((c) => c.method.startsWith("gmail.") && !["gmail.list", "gmail.labels", "gmail.read"].includes(c.method));
  async function ask(selected = false) {
    await app.press(selected ? "id:selected" : "id:ask");
    if (selected) await app.press("id:agent-mailbox");
    await app.waitFor("label:Ask about mailbox");
    await app.type("label:Ask about mailbox", "Organize invoices");
    await app.keyboard.press("enter");
  }
  return { app, calls, writes, ask, labels };
}

test("AI Gmail review changes only checked, unlabeled mail and Undo preserves the Inbox and earlier labels", async () => {
  const { app, calls, writes, ask } = await start(proposal);
  await ask();
  await app.waitFor("id:mailbox-result-2");
  expect(writes()).toEqual([]);
  expect(calls.find((c) => c.method === "agent.jobStart")?.params.payload)
    .toEqual({ mailbox: "gmail", accountId: owner, selectionCount: 0, prompt: "Organize invoices" });
  await app.press("id:mailbox-result-2");
  await app.press("id:mailbox-approve");
  await app.waitFor("id:mailbox-undo");
  expect(writes()).toEqual([{ method: "gmail.batchModify", params: { accountId: owner, ids: ["one"], addLabelIds: [label.id], removeLabelIds: [] } }]);
  await app.press("id:mailbox-undo");
  await app.waitUntil(() => writes().length === 2);
  expect(writes()[1].params).toEqual({ accountId: owner, ids: ["one"], addLabelIds: [], removeLabelIds: [label.id] });
});

test("a missing Gmail label is created only after approval for the open message", async () => {
  const { app, calls, writes, ask } = await start({ action: "selected", label: "Receipts" }, false);
  await ask(true);
  await app.waitFor("id:mailbox-approve");
  expect(writes()).toEqual([]);
  expect(calls.some((c) => c.method === "gmail.list")).toBe(false);
  await app.press("id:mailbox-approve");
  await app.waitFor("id:mailbox-undo");
  expect(writes().map((c) => c.method)).toEqual(["gmail.createLabel", "gmail.batchModify"]);
  expect(writes()[0].params).toEqual({ accountId: owner, name: "Receipts" });
  expect(writes()[1].params.ids).toEqual(["one"]);
});

test("AI search pages are account bound and do not submit mail to the agent", async () => {
  const { app, calls, writes, ask } = await start({ action: "search", query: "subject:invoice" });
  await ask();
  await app.waitFor("text:Invoice one");
  await app.press("label:Next page");
  await app.waitFor("text:Invoice three");
  expect(calls.filter((c) => c.method === "gmail.list").map((c) => c.params)).toEqual(
    ["", "page2"].map((pageToken) => ({ accountId: owner, query: "subject:invoice", pageSize: 20, pageToken })));
  expect(calls.some((c) => c.method === "agent.context")).toBe(false);
  expect(writes()).toEqual([]);
});

test("a different account's answer cannot even start a search", async () => {
  const { app, calls, ask } = await start(proposal, true, true);
  await ask();
  await app.waitFor("text:Could not verify the mailbox for that answer.");
  expect(calls.some((c) => c.method.startsWith("gmail."))).toBe(false);
});

test("a mailbox change invalidates a pending label approval", async () => {
  const { app, writes, ask } = await start({ action: "create", label: "Receipts" }, false);
  await ask();
  await app.waitFor("id:mailbox-approve");
  await app.press("id:switch");
  await app.waitFor("id:mailbox-approve", { state: "gone" });
  expect(writes()).toEqual([]);
});

test("arrival rules need approval, match only the requested subject and can be stopped", async () => {
  const { app, writes, ask } = await start({ action: "rule", label: "Receipts", field: "subject", contains: "invoice" });
  await ask();
  await app.waitFor("id:mailbox-approve");
  await app.press("id:arrival");
  expect(writes()).toEqual([]);
  await app.press("id:mailbox-approve");
  await app.waitFor("label:Stop rule");
  await app.press("id:arrival");
  await app.waitFor("id:mailbox-undo");
  expect(writes()[0].params.ids).toEqual(["one"]);
  await app.press("label:Stop rule");
  await app.press("id:mailbox-undo");
  await app.waitFor("id:mailbox-undo", { state: "gone" });
  await app.press("id:arrival");
  expect(writes().length).toBe(2);
});

test("a model cannot provide message IDs or preapprove a change", async () => {
  const { app, calls, ask } = await start({ ...proposal, ids: ["other"], approved: true });
  await ask();
  await app.waitFor("text:I couldn't turn that into a safe search or label. Try a more specific request.");
  expect(calls.some((c) => c.method.startsWith("gmail."))).toBe(false);
});

test("a system label cannot be applied even after a valid search request", async () => {
  const { app, calls, ask } = await start({ ...proposal, label: "Inbox" });
  await ask();
  await app.waitFor("text:I couldn't turn that into a safe search or label. Try a more specific request.");
  expect(calls.some((c) => c.method.startsWith("gmail."))).toBe(false);
});

test("a replacement label with the same name cannot inherit approval", async () => {
  const { app, labels, writes, ask } = await start(proposal);
  await ask();
  await app.waitFor("id:mailbox-approve");
  labels[1] = { ...label, id: "Label_other" };
  await app.press("id:mailbox-approve");
  await app.waitFor("text:The mailbox or label changed. Review a fresh suggestion.");
  expect(writes()).toEqual([]);
});

test("a standalone label can be dismissed or created without reading or changing any messages", async () => {
  const { app, calls, writes, ask } = await start({ action: "create", label: label.name }, false);
  await ask();
  await app.waitFor("label:Dismiss");
  await app.press("label:Dismiss");
  await app.waitFor("id:mailbox-approve", { state: "gone" });
  expect(writes()).toEqual([]);
  await app.type("label:Ask about mailbox", "Create Receipts");
  await app.keyboard.press("enter");
  await app.waitFor("id:mailbox-approve");
  await app.press("id:mailbox-approve");
  await app.waitFor("text:Created “Receipts”.");
  expect(writes()).toEqual([{ method: "gmail.createLabel", params: { accountId: owner, name: label.name } }]);
  expect(calls.some((c) => c.method === "gmail.list" || c.method === "gmail.read")).toBe(false);
});
