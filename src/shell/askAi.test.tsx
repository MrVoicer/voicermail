// The AI dock's buttons outside compose: one in the header, about what is
// open or ticked, and one in the reader, about the message it shows.
import { expect, open, test } from "nsh/test";

async function openApp() {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800, platform: "linux" });
  await app.waitFor("text:Ada Lovelace");
  return app;
}

const label = (app: Awaited<ReturnType<typeof open>>) => String(app.accessibility("id:header-ask-ai")?.label ?? "");

test("the header offers mailbox search without a selection and asks about an open message", async () => {
  const app = await openApp();
  await app.waitFor("id:header-ask-ai");
  expect(app.enabled("id:header-ask-ai")).toBe(true);
  await app.press("id:header-ask-ai");
  await app.waitFor("text:AI · Mailbox");
  await app.press("label:Close AI");
  await app.press("text:Ada Lovelace");
  await app.waitFor("id:reader-subject");
  await app.waitUntil(() => app.enabled("id:header-ask-ai"));
  expect(label(app)).toContain("Ask AI about this message…");
  await app.press("id:header-ask-ai");
  await app.waitFor("text:AI · Notes on the analytical engine");
});

test("the header's Ask AI asks about the ticked rows", async () => {
  const app = await openApp();
  await app.waitFor("id:header-ask-ai");
  await app.keyboard.press("ctrl+a");
  await app.waitUntil(() => label(app).includes("Ask AI about 6 messages…"));
  await app.press("id:header-ask-ai");
  await app.waitFor("text:AI · 6 messages");
});

test("one tick is not a selection: the header's Ask AI stays on the open message", async () => {
  const app = await openApp();
  await app.keyboard.press("j"); // opens the first message
  await app.waitFor("id:reader-subject");
  await app.keyboard.press("x");
  await app.waitFor("text:1 selected");
  expect(label(app)).toContain("Ask AI about this message…");
  await app.press("id:header-ask-ai");
  await app.waitFor("text:AI · Notes on the analytical engine");
});

test("the reader's Ask AI asks about the message it shows, not the ticked rows", async () => {
  const app = await openApp();
  await app.keyboard.press("ctrl+a");
  await app.waitUntil(() => label(app).includes("messages"));
  await app.press("text:Compiler review on Thursday");
  await app.waitFor("id:reader-ask-ai");
  await app.press("id:reader-ask-ai");
  await app.waitFor("text:AI · Compiler review on Thursday");
  // The rows are still ticked; the dock is about the shown message.
  expect(label(app)).toContain("Ask AI about 6 messages…");
  expect(app.shows("text:AI · 6 messages")).toBe(false);
});
