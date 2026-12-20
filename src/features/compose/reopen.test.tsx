// A saved draft reopened by its id alone is read from its mailbox. Saving
// replaces the saved copy only once the composer holds all of it: a save made
// while the draft or its files are still being read, or after the user typed
// over the wait, makes a new draft. Synthetic mailbox only.
import { expect, test, type App } from "nsh/test";
import { openGuarded } from "../../testing/previewGuard";

async function start() {
  const { app } = await openGuarded("./fixtures/ReopenApp.tsx", { width: 1100, height: 800, platform: "linux" });
  await app.waitFor("id:probe");
  await app.press("id:load-accounts");
  return app;
}

function probe(app: App): string {
  return app.texts().find((t) => t.startsWith("saved=")) ?? "";
}

/** Back → Save draft; the draft id the provider save carried. */
async function save(app: App): Promise<string> {
  await app.press("id:compose-back");
  await app.press("id:compose-exit-save");
  await app.waitUntil(() => !probe(app).startsWith("saved=[none]"));
  return probe(app).replace(/^saved=\[([^\]]*)\].*$/, "$1");
}

test("read untouched, saving it replaces the copy it came from", async () => {
  const app = await start();
  await app.press("id:reopen");
  await app.waitUntil(() => app.value("id:compose-body") === "Saved body");
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("7:Drafts");
});

test("text typed while the draft is read stays, and saving it leaves the saved copy", async () => {
  const app = await start();
  await app.press("id:hold-read");
  await app.press("id:reopen");
  await app.type("id:compose-body", "New words");
  await app.press("id:release-read");
  await app.waitUntil(() => app.value("id:compose-subject") === "Saved subject");
  expect(app.value("id:compose-body")).toBe("New words");
  expect(await save(app)).toBe("");
});

test("saving before the draft is read leaves the saved copy", async () => {
  const app = await start();
  await app.press("id:hold-read");
  await app.press("id:reopen");
  await app.type("id:compose-subject", "Changed");
  expect(await save(app)).toBe("");
});

test("saving before the draft's files arrive leaves the saved copy with them", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("");
});

test("a draft whose file could not be read does not replace the saved copy that has it", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:fail-file");
  await app.waitUntil(() => probe(app).includes("loading=false"));
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("");
});

test("a recovery record written while the draft's files load carries no link to the saved copy", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.type("id:compose-body", " and more");
  await app.waitUntil(() => probe(app).includes("typed=true"));
  expect(probe(app)).toContain("recovered=[]");
});

test("Retry after a draft's file failed reads it again, and the draft can be sent and saved in place", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:fail-file");
  await app.waitFor("text:Retry");
  expect(probe(app)).toContain("send=false");
  await app.press("text:Retry");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:release-file");
  await app.waitUntil(() => probe(app).includes("loading=false send=true"));
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("7:Drafts");
});

test("a draft moved to another mailbox while its files load is not linked to the first mailbox's copy", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:from-jane");
  await app.press("id:release-file");
  await app.waitUntil(() => probe(app).includes("loading=false"));
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("");
});

test("a file attached while the draft's files load is kept beside them", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:attach-note");
  await app.press("id:release-file");
  await app.waitUntil(() => probe(app).includes("loading=false"));
  expect(probe(app)).toContain("files=plan.pdf,notes.txt");
});

function line(app: App, prefix: string): string {
  return app.texts().find((t) => t.startsWith(prefix)) ?? "";
}

test("a reopened draft saves its Bcc, Reply-To and file contents", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:reopen");
  await app.waitUntil(() => probe(app).includes("loading=true"));
  await app.press("id:release-file");
  await app.waitUntil(() => probe(app).includes("loading=false send=true"));
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("7:Drafts");
  const composed = line(app, "bcc=");
  expect(composed).toContain("bo@example.net");
  expect(composed).toContain("replyTo=");
  expect(composed).toContain("team@example.net");
  expect(composed).toContain("plan.pdf:UERG");
  expect(line(app, "sam=")).toBe("sam=[8:Drafts] jane=[7:Drafts]");
});

test("a read draft moved to another mailbox saves a new copy there and leaves both mailboxes' drafts", async () => {
  const app = await start();
  await app.press("id:reopen");
  await app.waitUntil(() => app.value("id:compose-body") === "Saved body");
  await app.press("id:from-jane");
  await app.type("id:compose-body", " and more");
  expect(await save(app)).toBe("");
  expect(line(app, "sam=")).toBe("sam=[7:Drafts] jane=[7:Drafts,8:Drafts]");
});

test("forwarding a list row, which carries headers only, reads the message for its body and files", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:forward-row");
  // The original's file is listed only by the read, and its fetch starts.
  await app.waitUntil(() => probe(app).includes("loading=true"), { timeout: 3000 });
});

// A forward's files come from the forwarded message only. Part ids are per
// message: reading them from the message open in the reader (another mail,
// whose part "a1" is a different file) would attach that mail's file.
test("forwarding a row while another message is open reads its files from the forwarded message", async () => {
  const app = await start();
  await app.press("id:with-file");
  await app.press("id:select-other");
  await app.press("id:forward-row");
  await app.waitUntil(() => probe(app).includes("loading=true"), { timeout: 3000 });
  await app.waitUntil(() => app.texts().some((t: string) => t.startsWith("fileFrom=[") && t !== "fileFrom=[]"), { timeout: 3000 });
  const from = (app.texts() as string[]).find((t) => t.startsWith("fileFrom="));
  expect(from).toBe("fileFrom=[9]");
});

// A reply from the list opens before the original is read; what the user
// types meanwhile (body, subject) is theirs and is not replaced when the
// read lands and the quote is placed.
test("a reply typed while the original is read keeps its text, with the quote placed after it", async () => {
  const app = await start();
  await app.press("id:hold-read");
  await app.press("id:reply-row");
  await app.waitFor("id:compose-body");
  await app.type("id:compose-body", "My quick answer");
  await app.type("id:compose-subject", "My own subject");
  await app.press("id:release-read");
  await app.wait(500);
  expect((app.value("id:compose-body") ?? "").startsWith("My quick answer")).toBe(true);
  expect(app.value("id:compose-subject")).toBe("My own subject");
});

// Writing A, then opening a new message (a mailto: link, c) sets A aside;
// saving B must bring A back, not close compose and let the record go.
test("saving a second draft reopens the first one set aside instead of losing it", async () => {
  const app = await start();
  await app.press("id:new-message");
  await app.waitFor("id:compose-body");
  await app.type("id:compose-subject", "Draft A");
  await app.type("id:compose-body", "Half of A");
  await app.press("id:new-message");
  await app.waitUntil(() => app.value("id:compose-subject") === "");
  await app.type("id:compose-subject", "Draft B");
  await app.type("id:compose-body", "All of B");
  await app.press("id:hold-save");
  await save(app);
  await app.waitUntil(() => app.shows("id:compose-subject") && app.value("id:compose-subject") === "Draft A", { timeout: 3000 });
  expect((app.value("id:compose-body") ?? "").startsWith("Half of A")).toBe(true);
  await app.type("id:compose-body", " and more");
  await app.waitUntil(() => probe(app).includes("typed=true"));
  expect(app.texts()).toContain("Recovery Draft A / Draft B");
  await app.press("id:release-save");
  await app.waitFor("text:Recovery Draft A / -");
});

test("a late failed save returns once with its file after a newer save finishes", async () => {
  const app = await start();
  await app.press("id:hold-save");
  await app.press("id:new-message");
  await app.waitFor("id:compose-body");
  await app.type("id:compose-subject", "First");
  await app.type("id:compose-body", "Keep me");
  await app.press("id:attach-note");
  await save(app);
  await app.press("id:new-message");
  await app.waitFor("id:compose-body");
  await app.type("id:compose-subject", "Second");
  await app.type("id:compose-body", "Done");
  await save(app);
  await app.waitFor("text:Draft saved");
  await app.waitFor("text:Recovery First / -");
  await app.press("id:fail-save");
  await app.waitUntil(() => app.value("id:compose-subject") === "First");
  expect(app.value("id:compose-body")).toBe("Keep me");
  expect(probe(app)).toContain("files=notes.txt");
  await app.press("id:compose-back");
  await app.press("id:compose-exit-discard");
  await app.waitFor("id:compose-body", { state: "gone" });
  await app.waitFor("text:Recovery - / -");
});
