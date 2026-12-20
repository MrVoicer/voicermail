// The whole-app fixture: it reaches no native module (headless, every export
// of omamail-native is a failing stand-in), and in each scene every control
// a screen reader meets has a name.
import { expect, test } from "nsh/test";
import { assertGuarded, openGuarded } from "../../testing/previewGuard";

const CONTROL = /button|link|checkbox|switch|tab|menuitem|textbox|combobox|slider/;

function unnamed(node: any, out: string[] = [], path = ""): string[] {
  if (!node) return out;
  if (node.role && CONTROL.test(node.role) && !String(node.name ?? "").trim()) out.push(path + " " + node.role);
  for (const child of node.children ?? []) unnamed(child, out, path + "/" + (child.role ?? ""));
  return out;
}

test("every scene names its controls and makes no native call", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  const scenes: Array<[string, string[]]> = [
    ["mail", ["enter", "mod+shift+o"]],
    ["assistant", ["alt+g"]],
    ["compose", ["mod+shift+h", "c"]],
    ["calendar", ["mod+shift+h", "alt+c"]],
    ["settings", ["mod+shift+h", "mod+,"]],
  ];
  for (const [scene, keys] of scenes) {
    for (const key of keys) await app.keyboard.press(key);
    await app.wait(500);
    expect(scene + ": " + unnamed(app.accessibility()).join(", ")).toBe(scene + ": ");
  }
  await app.keyboard.press("mod+shift+h");
  await new Promise((r) => setTimeout(r, 300));
  assertGuarded(guard);
});

test("ui confirm() asks in the main window, and Cancel answers it", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  await app.keyboard.press("mod+shift+k");
  await app.waitFor("text:Delete the synthetic draft?");
  expect(app.shows("id:confirm")).toBe(true);
  await app.press("id:confirm-cancel");
  await app.waitUntil(() => !app.shows("text:Delete the synthetic draft?"));
  assertGuarded(guard);
});

test("one column: the reader shows Back, and Back returns to the list", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 640, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  await app.keyboard.press("enter");
  await app.keyboard.press("mod+shift+o");
  await app.waitFor("id:reader-back");
  expect(app.shows("id:list-pane")).toBe(false);
  await app.press("id:reader-back");
  await app.waitUntil(() => !app.shows("id:reader-back"));
  await app.waitFor("text:Ada Lovelace");
  expect(app.shows("id:list-pane")).toBe(true);
  assertGuarded(guard);
});

test("side by side: the reader has no Back", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  await app.keyboard.press("enter");
  await app.keyboard.press("mod+shift+o");
  await app.waitFor("text:Planning for the winter release");
  expect(app.shows("id:reader-back")).toBe(false);
  assertGuarded(guard);
});

test("the status line is 28 tall, holds the sidebar's toggle, and leaves the address to the sidebar", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  await app.waitFor("id:status-sidebar-toggle");
  const bar = app.layout("id:status-bar")!;
  expect(Math.round(bar.height)).toBe(28);
  // The toggle sits inside the line, clear of the window's edge.
  const toggle = app.layout("id:status-sidebar-toggle")!;
  expect(toggle.y - bar.y).toBeGreaterThanOrEqual(3);
  expect(bar.y + bar.height - (toggle.y + toggle.height)).toBeGreaterThanOrEqual(3);
  // The address is the sidebar footer's, not repeated on the line.
  expect(app.shows("id:status-bar >> text:jane@example.com")).toBe(false);
  expect(app.shows("id:account-footer")).toBe(true);
  // It hides the sidebar, then shows it again.
  await app.press("id:status-sidebar-toggle");
  await app.waitUntil(() => app.accessibility("id:status-sidebar-toggle")?.name === "Show the sidebar");
  await app.press("id:status-sidebar-toggle");
  await app.waitUntil(() => app.accessibility("id:status-sidebar-toggle")?.name === "Hide the sidebar");
  // Alt+A opens the account switcher from the sidebar's footer.
  await app.keyboard.press("alt+a");
  await app.waitFor("id:account-switcher");
  assertGuarded(guard);
});

test("Ask AI submits only the open conversation member to the context service", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "linux" });
  await app.waitFor("text:Compiler review on Thursday");
  await app.keyboard.press("mod+shift+r");
  await app.press("text:Compiler review on Thursday");
  await app.waitFor("id:conversation-card-m2b");
  await app.press("id:conversation-card-m2b");
  await app.waitFor("text:Opened m2b");
  await app.press("id:header-ask-ai");
  await app.waitFor("label:Message AI");
  await app.type("label:Message AI", "Summarize this");
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.texts().some((t) => t.startsWith("Context ")));
  expect(app.texts().find((t) => t.startsWith("Context "))).toBe("Context jane@example.com/m2b/m2b");
  assertGuarded(guard);
});

test("Alt+G in All mailboxes asks for the account and member reached with P", async () => {
  const { app, guard } = await openGuarded("./WholeApp.tsx", { width: 1280, height: 800, platform: "linux" });
  await app.waitFor("text:Compiler review on Thursday");
  await app.keyboard.press("mod+shift+r");
  await app.keyboard.press("mod+shift+u");
  await app.waitUntil(() => app.accessibility("id:account-footer")?.name?.startsWith("All mailboxes") === true);
  await app.press("text:Compiler review on Thursday");
  await app.waitFor("text:Opened m2");
  await app.keyboard.press("p");
  await app.waitFor("text:Opened m2c");
  await app.keyboard.press("alt+g");
  await app.waitFor("label:Message AI");
  await app.type("label:Message AI", "Summarize this");
  await app.keyboard.press("enter");
  await app.waitUntil(() => app.texts().some((t) => t.startsWith("Context ")));
  expect(app.texts().find((t) => t.startsWith("Context "))).toBe("Context jane@example.com/m2c/m2c");
  assertGuarded(guard);
});
