import { expect, open, test } from "nsh/test";

test("a Gmail inbox has Primary, Promotions, Social and Updates tabs; a conversation names who wrote", async () => {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800 });
  await app.waitFor("id:list-category-tabs");
  expect(app.accessibility("id:list-category-primary")?.selected).toBe(true);
  await app.press("id:list-category-social");
  await app.waitUntil(() => app.accessibility("id:list-category-social")?.selected === true);
  expect(app.accessibility("id:list-category-primary")?.selected).toBe(false);
  // Grace's conversation: Grace, then Jane's own reply.
  expect(app.shows("text:Grace, me")).toBe(true);
  // Elsewhere than the Inbox there are no tabs.
  await app.press("text:Starred");
  await app.waitFor("id:list-category-tabs", { state: "gone" });
});
