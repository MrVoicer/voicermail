// Finder surfaces: the finder Dialog, the titled Popover, Titled's surfaces.
import { expect, open, test } from "nsh/test";

const APP = "./fixtures/FinderApp.tsx";
// A desktop window: base 14 (mobile defaults to 16).
const SIZE = { width: 820, height: 640, platform: "linux" as const };

type Box = { x: number; y: number; width: number; height: number };
const midY = (b: Box) => b.y + b.height / 2;

test("a finder dialog is a named modal, its title heading the card, and Escape closes it", async () => {
  const app = await open(APP, SIZE);
  await app.waitFor("id:open-finder");
  await app.press("id:open-finder");
  await app.waitFor("id:finder-field");
  const dialog = app.accessibility("role:dialog");
  expect(dialog?.label).toBe("Move to");
  // Folio: the title is a small capital heading inside the card, above its body.
  const frame = app.layout("id:finder-card-frame")!;
  const title = app.layout("id:finder-card-title")!;
  expect(title.y + title.height).toBeLessThanOrEqual(frame.y + 1);
  // The field panel carries its count on its heading's line, at the right.
  expect(app.texts()).toContain("3 / 12");
  const count = app.layout("id:finder-field-trailing")!;
  const fieldTitle = app.layout("id:finder-field-title")!;
  expect(count.y).toBeGreaterThanOrEqual(fieldTitle.y);
  expect(count.y + count.height).toBeLessThanOrEqual(fieldTitle.y + fieldTitle.height + 0.5);
  await app.keyboard.press("escape");
  await app.waitFor("id:finder-card", { state: "gone" });
  expect(app.accessibility("role:dialog")).toBeFalsy();
});

test("the finder card pads 12 (inside its 1pt frame) at base 14 and 16/14 as much at 16", async () => {
  const app = await open(APP, SIZE);
  const padding = async () => {
    await app.press("id:open-finder");
    await app.waitFor("id:finder-field");
    const card = app.layout("id:finder-card")!;
    const field = app.layout("id:finder-field")!;
    const pad = field.x - card.x;
    await app.keyboard.press("escape");
    await app.waitFor("id:finder-card", { state: "gone" });
    return pad;
  };
  await app.waitFor("id:base-14");
  // The frame is transparent at rest, so focus never shifts the content.
  expect(await padding()).toBe(13);
  await app.press("id:base-16");
  await app.waitUntil(() => app.layout("id:base-16")!.height > 26);
  expect(Math.abs((await padding()) - 1 - 12 * (16 / 14))).toBeLessThanOrEqual(0.5);
  await app.press("id:base-14");
  await app.waitUntil(() => app.layout("id:base-16")!.height === 26);
  expect(await padding()).toBe(13);
});

test("a titled popover heads its body with its title", async () => {
  const app = await open(APP, SIZE);
  await app.waitFor("id:switcher-trigger");
  await app.press("id:switcher-trigger");
  await app.waitFor("ACCOUNTS");
  const frame = app.layout("id:switcher-frame-frame")!;
  const title = app.layout("id:switcher-frame-title")!;
  expect(title.y + title.height).toBeLessThanOrEqual(frame.y + 1);
  expect(app.texts()).toContain("jane@example.com");
});

test("a titled panel is a soft step above the surface it sits on, its title on that fill", async () => {
  const app = await open(APP, SIZE);
  await app.waitFor("id:muted-panel");
  await app.waitUntil(() => !!app.viewStyle("id:muted-panel")?.backgroundColor);
  const panel = app.viewStyle("id:muted-panel")!.backgroundColor;
  // No knockout: the title draws no fill of its own over the block's.
  expect(app.viewStyle("id:muted-panel-title")?.backgroundColor ?? null).toBe(null);
  expect(app.viewStyle("id:dock")!.backgroundColor === panel).toBe(false);
});

test("Escape from the finder's focused field closes the finder", async () => {
  const app = await open(APP, SIZE);
  await app.waitFor("id:open-finder");
  await app.press("id:open-finder");
  await app.waitFor("id:finder-input");
  await app.type("id:finder-input", "ar");
  await app.keyboard.press("escape");
  await app.waitFor("id:finder-card", { state: "gone" });
});
