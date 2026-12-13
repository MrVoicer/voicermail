// UI polish shots on Linux: the synthetic whole-app fixture's main scenes in
// Omarchy (tokyo-night) and Paper, at base size 16, for design review.
// Run with `nsh test --target linux src/shell/fixtures/polishShots.test.tsx`
// beside a window-sizing helper (the window manager owns the size);
// headless runs skip (nothing is drawn). Synthetic data only. Shots go to
// .nsh/shots/polish-*.png.
import { open, test } from "nsh/test";

type App = Awaited<ReturnType<typeof open>>;
const DIR = ".nsh/shots/polish-";

async function drawn(app: App): Promise<boolean> {
  try {
    await app.screenshot();
    return true;
  } catch (error) {
    if (!String((error as Error).message).includes("real platform")) throw error;
    return false;
  }
}
async function k(app: App, keys: string, ms = 500) {
  await app.keyboard.press(keys);
  await app.wait(ms);
}
async function shot(app: App, name: string) {
  await app.wait(400);
  await app.screenshot(DIR + name + ".png");
}
async function home(app: App) {
  await k(app, "mod+shift+h", 700);
}

async function scenes(app: App, tag: string) {
  await home(app);
  await shot(app, tag + "-0-inbox");
  await k(app, "enter", 600);
  await k(app, "mod+shift+o", 800);
  await shot(app, tag + "-1-mail");
  // The message's foot: its attachments (thumbnails, then the file list).
  for (let i = 0; i < 6; i++) await k(app, "shift+j", 250);
  await shot(app, tag + "-2-attachments");
  await home(app);
  await k(app, "c", 900);
  await shot(app, tag + "-3-compose");
  await home(app);
  await app.wait(600);
  await k(app, "alt+c", 1200);
  await k(app, "w", 800);
  await shot(app, tag + "-5-calendar");
  await home(app);
  await k(app, "mod+,", 1000);
  await shot(app, tag + "-6-settings");
  await home(app);
  await k(app, "shift+/", 900);
  await shot(app, tag + "-9-help");
  await k(app, "escape", 600);
  // Under a tiling or floating window manager the app cannot size its own
  // window: a marker shot asks the watcher script (scratch, hyprctl) for it.
  await home(app);
  await app.screenshot(DIR + tag + "-narrow-request.png");
  await app.wait(2500);
  await shot(app, tag + "-8-narrow-list");
  await k(app, "enter", 600);
  await shot(app, tag + "-7-narrow-reader");
  // Close the message (Esc with nothing open would close the window), so the
  // next theme's first shot is the empty reader.
  await k(app, "escape", 600);
  await home(app);
  await app.screenshot(DIR + tag + "-wide-request.png");
  await app.wait(2500);
}

test("polish shots", async () => {
  const app = await open("./WholeApp.tsx", { platform: "linux", width: 1280, height: 800 });
  if (!(await drawn(app))) return;
  await app.waitFor("text:Ada Lovelace");
  await app.wait(800);
  await app.wait(2500); // the watcher sizes the window to 1280 x 800
  await k(app, "mod+shift+b", 800);
  await k(app, "mod+shift+d", 900);
  // The interface font as the owner's desktop sets it (sans), then mono (Folio).
  await k(app, "mod+shift+g", 600);
  await scenes(app, "omarchy");
  await k(app, "mod+shift+p", 900);
  await scenes(app, "paper");
  await k(app, "mod+shift+d", 900);
  await k(app, "mod+shift+f", 600);
  await scenes(app, "omarchy-mono");
  await k(app, "mod+shift+g", 600);
}, 900000);
