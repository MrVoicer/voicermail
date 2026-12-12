// The sheet's rows on screen: in every section the actions line up one lane
// width after its column's widest row of caps, and no row of caps wraps.
import { expect, open, test } from "nsh/test";
import * as Keys from "../keys/keymap";

test("every section's actions line up 12pt after its column's widest caps, caps on one line", async () => {
  const app = await open("./fixtures/WholeApp.tsx", { width: 1280, height: 800, platform: "macos" });
  await app.waitFor("text:Ada Lovelace");
  await app.keyboard.press("shift+/");
  await app.waitFor("id:help-action-Moving-0");
  await app.wait(300);
  // The groups whose first caps start at one x share a column, and its lane.
  const columnWidest = (x: number) => Math.max(...Keys.helpGroups()
    .filter((g) => Math.abs((app.layout(`id:help-keys-${g.name}-0`)?.x ?? -999) - x) <= 1)
    .flatMap((g) => g.rows.map((_, i) => app.layout(`id:help-keys-${g.name}-${i}`)?.width ?? 0)));
  for (const group of ["Moving", "Acting", "Going", "Reading", "Mailbox"]) {
    const rows = Keys.helpGroups().find((g) => g.name === group)!.rows;
    const keys = rows.map((_, i) => app.layout(`id:help-keys-${group}-${i}`)!);
    const actions = rows.map((_, i) => app.layout(`id:help-action-${group}-${i}`)!);
    const left = keys[0].x;
    for (let i = 0; i < rows.length; i++) {
      expect(`${group} ${i} one line: ${keys[i].height <= 24}`).toBe(`${group} ${i} one line: true`);
      expect(Math.abs(actions[i].x - actions[0].x) <= 1).toBe(true);
    }
    expect(Math.abs(actions[0].x - (left + columnWidest(left) + 12)) <= 2).toBe(true);
  }
});
