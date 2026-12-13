// The list and reader patterns from the design review: attachment chips and
// one label pill on list rows, the All / Unread filter, compact rows, the
// conversation's "1 of 3", and an answer docked under its message.
import { expect, open, test } from "nsh/test";
import { unreadOnlyQuery } from "../mail/list/providers/facts";
import { attachmentFolderName } from "../features/reader/store";

async function openApp() {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800, platform: "linux" });
  await app.waitFor("text:Ada Lovelace");
  return app;
}

test("a row with attachments shows two by name and counts the rest; one label pill, never the open one", async () => {
  const app = await openApp();
  await app.waitFor("id:message-row-0-attachments");
  expect(app.shows("text:engine-tables.pdf")).toBe(true);
  expect(app.shows("text:figure-3.png")).toBe(true);
  expect(app.shows("id:message-row-0-attachments >> text:+1")).toBe(true);
  // Clients and Receipts: the first as a pill, "+1" for the other.
  expect(app.shows("id:message-row-0-labels >> text:Clients")).toBe(true);
  expect(app.shows("id:message-row-0-labels >> text:+1")).toBe(true);
  // A row with attachments is a chip line taller than one without.
  const withFiles = app.layout("id:message-row-0")!;
  const without = app.layout("id:message-row-1")!;
  expect(withFiles.height > without.height + 10).toBe(true);
});

test("the filter narrows the open mailbox to unread; u toggles it and a new mailbox starts at All", async () => {
  const app = await openApp();
  // Under the inbox's tabs All / Unread shows only while Unread is on.
  await app.waitFor("id:list-category-tabs");
  expect(app.shows("id:list-filter")).toBe(false);
  await app.press("id:message-row-0");
  await app.keyboard.press("escape");
  await app.keyboard.press("u");
  await app.waitUntil(() => app.accessibility("id:list-filter-unread")?.selected === true);
  await app.keyboard.press("u");
  await app.waitUntil(() => !app.shows("id:list-filter"));
  await app.keyboard.press("u");
  await app.waitFor("id:list-filter");
  // Starred has no tabs: the filter stays, back at All.
  await app.press("id:mailbox-starred");
  await app.waitUntil(() => app.accessibility("id:list-filter-all")?.selected === true);
});

test("each provider's query is narrowed with its own unread term, once", () => {
  expect(unreadOnlyQuery("gmail", "in:inbox")).toBe("in:inbox is:unread");
  expect(unreadOnlyQuery("imap", "folder:INBOX")).toBe("folder:INBOX UNSEEN");
  expect(unreadOnlyQuery("imap", "folder:INBOX UNSEEN")).toBe("folder:INBOX UNSEEN");
  expect(unreadOnlyQuery("jmap", "role:inbox")).toBe("role:inbox unseen");
  expect(unreadOnlyQuery("gmail", "")).toBe("is:unread");
});

test("Download all's folder is the subject, without Re: and characters a folder cannot hold", () => {
  expect(attachmentFolderName("Re: Fwd: Q4 plan / budget")).toBe("Q4 plan - budget");
  expect(attachmentFolderName("  ")).toBe("Attachments");
  expect(attachmentFolderName("x".repeat(120)).length).toBe(80);
});

test("compact rows: one line per message, from Settings", async () => {
  const app = await openApp();
  const tall = app.layout("id:message-row-1")!.height;
  await app.keyboard.press("ctrl+,");
  await app.waitFor("id:settings-list-density");
  await app.press("id:settings-list-density >> text:Compact");
  await app.keyboard.press("escape");
  await app.waitFor("text:Ada Lovelace");
  await app.waitUntil(() => (app.layout("id:message-row-1")?.height ?? tall) < tall * 0.6);
  // Files show as a paperclip on the line, not a chip line.
  expect(app.shows("id:message-row-0-attachments")).toBe(false);
  await app.keyboard.press("ctrl+,");
  await app.waitFor("id:settings-list-density");
  await app.press("id:settings-list-density >> text:Comfortable");
  await app.keyboard.press("escape");
});

test("a conversation's message says where it sits: 3 of 3, the newest", async () => {
  const app = await openApp();
  await app.press("text:Compiler review on Thursday");
  await app.waitFor("id:reader-thread-position");
  // Oldest first: the row's message is the conversation's newest.
  expect(app.shows("text:3 of 3")).toBe(true);
});

test("a reply docks under its message, the list stays; Expand takes the whole window", async () => {
  const app = await openApp();
  await app.press("text:Ada Lovelace");
  await app.waitFor("id:reader-subject");
  await app.keyboard.press("r");
  await app.waitFor("id:reader-docked-compose");
  expect(app.shows("id:list-pane")).toBe(true);
  expect(app.shows("id:reader-subject")).toBe(true);
  expect(app.shows("id:compose-send")).toBe(true);
  expect(app.shows("id:compose-back")).toBe(false);
  await app.press("id:compose-expand");
  await app.waitUntil(() => !app.shows("id:list-pane") && app.shows("id:compose-back"));
});

test("Ctrl+K finds a command by a few letters, shows its key, and runs it where you were", async () => {
  const app = await openApp();
  await app.press("id:message-row-0");
  await app.keyboard.press("Control+k");
  await app.waitFor("id:command-palette-field");
  // Commands of the open message and the mailboxes, with their keys.
  expect(app.shows("label:Archive, Message")).toBe(true);
  await app.type("id:command-palette-field", "starr");
  await app.waitFor("label:Starred, Go › Mailbox");
  await app.keyboard.press("Return");
  await app.waitUntil(() => !app.shows("id:command-palette-field"));
  await app.waitUntil(() => app.accessibility("id:mailbox-starred")?.selected === true);
});

test("the finder says when nothing matches, and Escape leaves it", async () => {
  const app = await openApp();
  await app.keyboard.press("Control+k");
  await app.waitFor("id:command-palette-field");
  await app.type("id:command-palette-field", "zzzz");
  await app.waitFor("text:No command matches that");
  await app.keyboard.press("Escape");
  await app.waitUntil(() => !app.shows("id:command-palette-field"));
});

test("Mark as read: Manually leaves an opened message unread; When opened marks it", async () => {
  const app = await openApp();
  const unreadRow = () => [0, 1, 2, 3, 4, 5].find((i) => String(app.accessibility("id:message-row-" + i)?.label ?? "").startsWith("Unread"));
  const row = unreadRow();
  expect(row).not.toBe(undefined);
  await app.keyboard.press("ctrl+,");
  await app.waitFor("id:settings-mark-read");
  await app.press("id:settings-mark-read >> text:Manually");
  await app.keyboard.press("escape");
  await app.waitFor("text:Ada Lovelace");
  await app.press("id:message-row-" + row);
  await app.waitFor("id:reader-subject");
  await new Promise((r) => setTimeout(r, 300));
  expect(String(app.accessibility("id:message-row-" + row)?.label).startsWith("Unread")).toBe(true);
  await app.keyboard.press("ctrl+,");
  await app.waitFor("id:settings-mark-read");
  await app.press("id:settings-mark-read >> text:When opened");
  await app.keyboard.press("escape");
});

test("the layout button also sets the message list: Compact from the header", async () => {
  const app = await openApp();
  const tall = app.layout("id:message-row-1")!.height;
  await app.press("id:reading-pane");
  await app.waitFor("id:list-density-compact");
  await app.press("id:list-density-compact");
  await app.waitUntil(() => (app.layout("id:message-row-1")?.height ?? tall) < tall * 0.6);
  await app.press("id:reading-pane");
  await app.press("id:list-density-comfortable");
  await app.waitUntil(() => (app.layout("id:message-row-1")?.height ?? 0) >= tall - 1);
});

test("the arrows follow the pane clicked last: a mailbox walks the sidebar, a message the list", async () => {
  const app = await openApp();
  // A mailbox clicked: Down moves to the next mailbox, as a native sidebar does.
  await app.press("id:mailbox-inbox");
  await app.keyboard.press("Down");
  await app.waitUntil(() => app.accessibility("id:mailbox-unread")?.selected === true);
  // Back to Inbox, then a message clicked: Down now walks the messages.
  await app.press("id:mailbox-inbox");
  await app.waitFor("text:Ada Lovelace");
  await app.press("id:message-row-0");
  await app.waitUntil(() => app.accessibility("id:message-row-0")?.selected === true);
  await app.keyboard.press("Down");
  await app.waitUntil(() => app.accessibility("id:message-row-1")?.selected === true);
  expect(app.accessibility("id:mailbox-inbox")?.selected).toBe(true);
});

test("with no reading pane the list is one line a message, whatever the density", async () => {
  const app = await openApp();
  const tall = app.layout("id:message-row-1")!.height;
  await app.press("id:reading-pane");
  await app.press("id:reading-pane-off");
  await app.waitUntil(() => (app.layout("id:message-row-1")?.height ?? tall) < tall * 0.6);
  await app.press("id:reading-pane");
  expect(app.shows("id:list-density-compact")).toBe(false);
  await app.press("id:reading-pane-right");
  await app.waitUntil(() => (app.layout("id:message-row-1")?.height ?? 0) >= tall - 1);
});

test("the list is grouped under date headings, newest first", async () => {
  const app = await openApp();
  await app.waitFor("id:list-heading-0");
  expect(app.shows("id:list-heading-0 >> text:TODAY")).toBe(true);
  // Only a group's first row carries a heading.
  expect(app.shows("id:list-heading-1")).toBe(false);
});

test("a message read in the list's place says where it sits, and steps to the next and previous", async () => {
  const app = await openApp();
  await app.press("id:reading-pane");
  await app.press("id:reading-pane-off");
  await app.press("id:message-row-1");
  await app.waitFor("id:list-position");
  expect(app.shows("text:2 of 6")).toBe(true);
  await app.press("id:list-next");
  await app.waitFor("text:3 of 6");
  await app.press("id:list-previous");
  await app.waitFor("text:2 of 6");
  await app.press("id:reader-back");
  await app.press("id:reading-pane");
  await app.press("id:reading-pane-right");
});
