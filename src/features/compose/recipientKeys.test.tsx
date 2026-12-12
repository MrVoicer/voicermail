// Choosing a recipient suggestion: Up / Down walk the matches and Return takes
// the highlighted one (before, Down left the field for Subject and only the
// first match could be had from the keyboard); a press that lands a while
// after the field lost the focus, as a touchpad tap's release does, still
// chooses; coming back to the field keeps its matches. Synthetic mailbox and
// contacts only.
//
// For "l" the synthetic book answers, in order: 李雷, Ann Lee, 王小明.
import { expect, open, test } from "nsh/test";
import { assertGuarded, openGuarded } from "../../testing/previewGuard";

// Inputs take the focus by being typed into (press() reaches pressables only):
// Subject gets an "x", To nothing, so its query and matches stay as they were.

type App = Awaited<ReturnType<typeof open>>;

const FIRST = "李雷 <lilei@example.cn>, ";
const SECOND = "Ann Lee <ann@example.net>, ";
const LAST = "王小明 <wang@example.cn>, ";

async function start() {
  const { app, guard } = await openGuarded("./fixtures/Cjk.tsx", { width: 1000, height: 760 });
  await app.press("id:new");
  await app.waitFor("id:compose");
  await app.type("id:compose-to", "l");
  await app.waitFor("id:compose-to-suggestion-2");
  return { app, guard };
}

function probe(app: App, name: string): string {
  const prefix = `${name}=`;
  return (app.texts() as string[]).find((t) => t.startsWith(prefix))?.slice(prefix.length) ?? "";
}

/** Waits for To to hold exactly `want` (a chosen chip ends in ", "). */
async function expectTo(app: App, want: string, timeout = 2000) {
  const end = Date.now() + timeout;
  while (probe(app, "to") !== want) {
    if (Date.now() > end) throw new Error(`To is ${JSON.stringify(probe(app, "to"))}, wanted ${JSON.stringify(want)}`);
    await app.wait(25);
  }
}

test("To: Return alone takes the first suggestion", async () => {
  const { app, guard } = await start();
  await app.keyboard.press("Enter");
  await expectTo(app, FIRST);
  assertGuarded(guard);
});

test("To: Down then Return takes the second suggestion", async () => {
  const { app, guard } = await start();
  await app.keyboard.press("Down");
  // The field keeps the keyboard: the matches are still there.
  expect(app.shows("id:compose-to-suggestion-1")).toBe(true);
  await app.keyboard.press("Enter");
  await expectTo(app, SECOND);
  assertGuarded(guard);
});

test("To: Up from the first suggestion wraps to the last", async () => {
  const { app, guard } = await start();
  await app.keyboard.press("Up");
  await app.keyboard.press("Enter");
  await expectTo(app, LAST);
  assertGuarded(guard);
});

test("To: a press 250 ms after the field lost the focus still chooses", async () => {
  const { app, guard } = await start();
  // Another field takes the keyboard, as a row's pointer-down does; a
  // touchpad tap's release arrives about 180 ms later.
  await app.type("id:compose-subject", "x");
  await app.wait(250);
  expect(app.shows("id:compose-to-suggestion-1")).toBe(true);
  await app.press("id:compose-to-suggestion-1");
  await expectTo(app, SECOND);
  assertGuarded(guard);
});

test("To: Down in another field does not walk To's matches", async () => {
  const { app, guard } = await start();
  await app.type("id:compose-subject", "x");
  await app.keyboard.press("Down");
  // Back in To within the grace period: the highlight is still the first row.
  await app.type("id:compose-to", "");
  await app.keyboard.press("Enter");
  await expectTo(app, FIRST);
  assertGuarded(guard);
});

test("To: coming back within the grace period keeps the matches", async () => {
  const { app, guard } = await start();
  await app.type("id:compose-subject", "x");
  await app.wait(100);
  await app.type("id:compose-to", "");
  // Past the first blur's timer: the list must still show.
  await app.wait(600);
  expect(app.shows("id:compose-to-suggestion-0")).toBe(true);
  assertGuarded(guard);
});

test("To: after an uninterrupted blur the matches do go", async () => {
  const { app, guard } = await start();
  await app.type("id:compose-subject", "x");
  await app.wait(700);
  expect(app.shows("id:compose-to-suggestion-0")).toBe(false);
  assertGuarded(guard);
});

test("To: Ctrl+N walks down and Ctrl+P back up, like Down and Up", async () => {
  const { app, guard } = await start();
  await app.keyboard.press("ctrl+n");
  await app.keyboard.press("ctrl+n");
  await app.keyboard.press("ctrl+p");
  await app.keyboard.press("Enter");
  await expectTo(app, SECOND);
  assertGuarded(guard);
});

test("To: Escape in Subject is not taken by To's lingering matches", async () => {
  const { app, guard } = await start();
  await app.type("id:compose-subject", "x");
  await app.keyboard.press("Escape");
  // To's matches were not dismissed by it: back in To, Down still walks them.
  await app.type("id:compose-to", "");
  await app.waitFor("id:compose-to-suggestion-1");
  assertGuarded(guard);
});
