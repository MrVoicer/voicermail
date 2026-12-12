// Voicermail sends no usage statistics: no consent prompt, no installation ID
// and no batch, even when an earlier Omamail install recorded an opt-in.
// (Omamail's own consent tests covered the opt-in flow this fork removed.)
import { expect, open, test } from "nsh/test";

const PROMPT = "id:analytics-consent-action";
const SETTING = "id:analytics-setting";
const CONSENT_FILE = "fixture.consentFile";
const INSTALL_ID = "nsmetry.uid";
const ENTRY = "./fixtures/ConsentApp.tsx";
const SIZE = { width: 600, height: 400 };

type App = Awaited<ReturnType<typeof open>>;
function batches(app: App): string[] {
  return JSON.parse(app.storage()["fixture.batches"] ?? "[]");
}

test("a first run asks nothing and sends nothing", async () => {
  const app = await open(ENTRY, SIZE);
  await app.waitFor("role:button[Calendar]");
  expect(app.shows(PROMPT)).toBe(false);
  await app.press("role:button[Calendar]");
  await app.setLifecycle("background");
  expect(batches(app)).toEqual([]);
  expect(app.storage()[INSTALL_ID]).toBe(undefined);
});

test("an opt-in recorded by Omamail still asks nothing and sends nothing", async () => {
  const app = await open(ENTRY, { ...SIZE, platform: "macos", storage: { [CONSENT_FILE]: "true" } });
  await app.waitFor("role:button[Calendar]");
  expect(app.shows(PROMPT)).toBe(false);
  // The Privacy row says statistics are off; there is no switch to turn on.
  expect(app.shows(SETTING)).toBe(false);
  expect(app.shows("text:Off. Voicermail does not collect or send usage statistics.")).toBe(true);
  await app.press("role:button[Calendar]");
  await app.wait(1000);
  await app.setLifecycle("background");
  expect(batches(app)).toEqual([]);
  expect(app.storage()[INSTALL_ID]).toBe(undefined);
});
