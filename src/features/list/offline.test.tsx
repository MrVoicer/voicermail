import { expect, test } from "nsh/test";
import { assertGuarded, openGuarded } from "../../testing/previewGuard";

test("offline search keeps text separate, retries the cursor and detects added accounts", async () => {
  const { app, guard } = await openGuarded("./fixture/OfflineApp.tsx", { width: 900, height: 700, platform: "linux" });
  await app.waitFor("text:1.1:INBOX");
  await app.press("id:add");
  await app.waitFor("text:Jane supported");
  await app.press("id:search");
  await app.waitFor("text:search:ALL / budget");
  await app.waitFor("text:1.1:INBOX");
  expect(app.shows("text:Can't reach the server. Showing mail downloaded to this computer.")).toBe(true);
  await app.press("id:more");
  await app.waitFor("text:Could not load more downloaded mail. Try Load more again.");
  await app.press("id:more");
  await app.waitFor("text:1.1:INBOX,1.2:INBOX");
  expect(app.shows("text:search:ALL / budget / next")).toBe(true);
  assertGuarded(guard);
});
