import { expect, open, test } from "nsh/test";

test("a conversation shows its other messages as cards, and a card opens its message in place", async () => {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800 });
  await app.waitFor("text:Compiler review on Thursday");
  await app.press("text:Compiler review on Thursday");
  await app.waitFor("id:conversation-before");
  expect(app.shows("text:3 messages in this conversation")).toBe(true);
  // Oldest first: the two earlier messages above the open (newest) one, none below.
  expect(app.shows("id:conversation-card-m2b")).toBe(true);
  expect(app.shows("id:conversation-card-m2c")).toBe(true);
  expect(app.shows("id:conversation-after")).toBe(false);
  await app.press("id:conversation-card-m2b");
  // m2b is open now: it leaves the cards, the other two stand after it.
  await app.waitFor("id:conversation-after");
  expect(app.shows("id:conversation-card-m2b")).toBe(false);
  expect(app.shows("id:conversation-card-m2")).toBe(true);
  expect(app.accessibility("id:conversation-card-m2")?.label).toContain("Message from Grace Hopper");
  // The preview backend has no body for m2b: the failure stays in its place,
  // and the conversation stays on screen around it.
  expect(app.shows("id:reader-member-error")).toBe(true);
  expect(app.shows("id:reader-error")).toBe(false);
  await app.press("id:conversation-card-m2");
  await app.waitFor("id:conversation-before");
  expect(app.shows("id:reader-member-error")).toBe(false);
});
