// The Reading pane setting, from the header's menu: the reader beside the
// list (the default), below it, or in its place with Escape back.
import { expect, open, test } from "nsh/test";

async function openApp() {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800, platform: "linux" });
  await app.waitFor("text:Ada Lovelace");
  await app.waitFor("id:reading-pane");
  return app;
}

async function choose(app: Awaited<ReturnType<typeof openApp>>, pane: "right" | "below" | "off") {
  await app.press("id:reading-pane");
  await app.waitFor("id:reading-pane-" + pane);
  await app.press("id:reading-pane-" + pane);
  await app.waitFor("id:reading-pane-" + pane, { state: "gone" });
}

test("right (the default): the reader sits beside the list", async () => {
  const app = await openApp();
  const list = app.layout("id:list-pane")!;
  const reader = app.layout("id:reader-pane")!;
  expect(reader.x >= list.x + list.width - 1).toBe(true);
  expect(Math.abs(reader.y - list.y) <= 1).toBe(true);
});

test("below: the reader sits under the list, across its width", async () => {
  const app = await openApp();
  await choose(app, "below");
  await app.waitUntil(() => app.layout("id:reader-pane")!.y > app.layout("id:list-pane")!.y + 50);
  const list = app.layout("id:list-pane")!;
  const reader = app.layout("id:reader-pane")!;
  expect(reader.y >= list.y + list.height - 1).toBe(true);
  expect(Math.abs(reader.width - list.width) <= 1).toBe(true);
  await choose(app, "right");
});

test("off: the list fills the pane; a message opens in its place and Escape goes back", async () => {
  const app = await openApp();
  await choose(app, "off");
  await app.waitUntil(() => !app.shows("id:reader-pane"));
  expect(app.shows("id:list-pane")).toBe(true);
  await app.press("text:Ada Lovelace");
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.shows("id:reader-pane") && !app.shows("id:list-pane"));
  expect(app.shows("id:reader-back")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitUntil(() => app.shows("id:list-pane") && !app.shows("id:reader-pane"));
  await choose(app, "right");
});
