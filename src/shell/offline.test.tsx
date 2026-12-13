import { expect, open, test } from "nsh/test";

test("downloading mail shows in the status bar and opens its settings, where it pauses and resumes", async () => {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800 });
  await app.waitFor("text:Ada Lovelace");
  await app.waitFor("id:status-offline");
  expect(app.shows("text:Downloading mail · 1,240 of 8,500")).toBe(true);
  await app.press("id:status-offline");
  await app.waitFor("id:settings-section-offline");
  await app.waitFor("id:offline-pause-imap-sam-example-org");
  // Jane's Gmail can't keep mail yet: its switch is off and says so.
  expect(app.shows("text:Coming later for Gmail mailboxes")).toBe(true);
  await app.press("id:offline-pause-imap-sam-example-org");
  await app.waitFor("text:Resume");
  expect(app.shows("text:Paused · 1,240 downloaded")).toBe(true);
  await app.press("id:offline-pause-imap-sam-example-org");
  await app.waitFor("text:Pause");
});
