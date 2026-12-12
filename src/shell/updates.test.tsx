// Voicermail has no in-app updater (nsh.json has none, and Omamail's would
// install Omamail's releases): no check at launch, and no "Check for
// Updates..." in the app menu or Settings. The updater is a stand-in that
// records each call; nothing is downloaded.
import { expect, open, test } from "nsh/test";

type Prompt = { quiet?: boolean | null } | null | undefined;

function updater(prompts: Prompt[]) {
  return { "nsh/updater": { promptForUpdate: (options: Prompt) => void prompts.push(options) } };
}

function backend() {
  return {
    "omamail-native": {
      "Backend.request": (method: string) =>
        method === "accounts.read"
          ? { result: { revision: "r1", registry: { version: 1, accounts: [], activeId: "" } } }
          : { result: null },
      "Backend.nextEvent": () => null,
      "Backend.shutdown": () => undefined,
      "Backend.os": () => "linux",
      "Backend.launchMailto": null,
      "Backend.readConfig": (name: string) => name === "analytics.json" ? "false" : null,
      "Backend.writeConfig": () => undefined,
    },
  };
}

test("the app never looks for an update at launch", async () => {
  const prompts: Prompt[] = [];
  const app = await open("../../App.tsx", { modules: { ...backend(), ...updater(prompts) }, width: 1280, height: 820 });
  await app.waitFor("status-bar");
  await app.wait(500);
  expect(prompts.length).toBe(0);
});

test("neither the app menu nor Settings offers Check for Updates...", async () => {
  const prompts: Prompt[] = [];
  const app = await open("../../App.tsx", {
    width: 1280,
    height: 820,
    platform: "linux",
    modules: { ...backend(), ...updater(prompts) },
  });
  await app.waitFor("status-bar");
  await app.press("label:Menu");
  expect(app.shows("id:app-menu-updates")).toBe(false);
  await app.press("id:app-menu-settings");
  await app.waitFor("id:settings-version-label");
  expect(app.shows("id:settings-check-updates")).toBe(false);
  expect(prompts.length).toBe(0);
});
