// Ctrl+K: every command that works where you are, found by typing a few
// letters, with its key beside it so the next time can be the key. Built from
// the application menu, so its names, its keys and what is enabled are the
// menu's; the mailboxes come from Go › Mailbox and the accounts from Go ›
// Account.
import { batch, effect, signal, Text, untracked, View } from "nsh";
import type { MenuItem } from "nsh/desktop";
import { closePalette, matchPalette, paletteItems, setPaletteSource, type PaletteItem } from "../keys/palette";
import { runLive } from "../keys/router";
import { keyCaps } from "../keys/labels";
import { PickerKeys } from "../features/mailbox/LabelMenu";
import { cx, Dialog, FinderPanel, Input, Kbd, PickerRow, ScrollBox, TEXT } from "../ui";
import { commandOf, menuBar } from "./menuBar";

/** Commands the finder leaves out: itself, and the steps a list or a
 * conversation takes one at a time (typed, they are the keys' job). */
const LEFT_OUT = new Set(["commandPalette", "cursorDown", "cursorUp", "scrollDown", "scrollUp", "toggleCheck", "back"]);

/** The enabled command items of the menu, with where each lives. */
export function paletteFromMenu(menu: readonly MenuItem[]): PaletteItem[] {
  const out: PaletteItem[] = [];
  const walk = (items: readonly MenuItem[], path: string[]) => {
    for (const item of items) {
      if ("type" in item && item.type === "separator") continue;
      const action = item as Exclude<MenuItem, { type: "separator" }>;
      if (action.disabled) continue;
      if ("submenu" in action && action.submenu) {
        walk(action.submenu as MenuItem[], [...path, String(action.label ?? "")]);
        continue;
      }
      const command = commandOf(item);
      if (!command || LEFT_OUT.has(command.id)) continue;
      out.push({
        label: String(action.label ?? "").replace(/…$/, ""),
        path: path.join(" › "),
        sequence: command.sequence,
        run: () => runLive(command.id, command.sequence),
      });
    }
  };
  walk(menu, []);
  return out;
}

/** Runs `item` once the finder's dialog has gone and the key is live again
 * where the person was (a frame or two). */
function runSoon(item: PaletteItem) {
  let tries = 0;
  const attempt = () => {
    if (item.run() || ++tries > 10) return;
    setTimeout(attempt, 30);
  };
  setTimeout(attempt, 0);
}

export function CommandPalette() {
  setPaletteSource(() => paletteFromMenu(menuBar()));
  const query = signal("");
  const cursor = signal(0);
  effect(() => {
    paletteItems();
    untracked(() => batch(() => {
      query.set("");
      cursor.set(0);
    }));
  });
  const all = () => paletteItems() ?? [];
  const matches = () => matchPalette(all(), query());
  const choose = (index: number) => {
    const item = matches()[index];
    if (!item) return;
    closePalette();
    runSoon(item);
  };
  return (
    <Dialog
      testID="command-palette"
      variant="finder"
      title="Commands"
      width={480}
      open={paletteItems() !== null}
      closeOnEscape
      onOpenChange={(e) => {
        if (!e.open) closePalette();
      }}
    >
      <PickerKeys active={() => paletteItems() !== null} onEscape={closePalette} class="gap-5" count={() => matches().length} cursor={cursor} onChoose={() => choose(cursor())}>
        <FinderPanel title="Find" bodyClass="p-2">
          <Input
            variant="plain"
            testID="command-palette-field"
            value={query()}
            placeholder="Type a command, a mailbox or an account"
            autoFocus
            accessibilityLabel="Find a command"
            onChange={(e) =>
              batch(() => {
                query.set(e.value);
                cursor.set(0);
              })
            }
            onSubmit={() => choose(cursor())}
          />
        </FinderPanel>
        <FinderPanel testID="command-palette-results" title="Commands" count={`${matches().length} / ${all().length}`} bodyClass="p-1">
          <ScrollBox maxHeight={340} class="gap-0.5">
            <Each of={matches()} key={(item) => item.path + "\u0000" + item.label + "\u0000" + item.sequence}>
              {(item, index) => (
                <View class="flex-row items-center">
                  <View class="flex-1 min-w-0">
                    <PickerRow
                      testID={`command-palette-row-${index()}`}
                      label={item().label}
                      detail={item().path}
                      accessibilityLabel={item().label + (item().path ? ", " + item().path : "")}
                      cursor={cursor() === index()}
                      onPress={(clicks) => {
                        cursor.set(index());
                        if (clicks !== 2) choose(index());
                      }}
                    />
                  </View>
                  <View class="flex-row items-center gap-1 pl-2 pr-1.5" accessibilityElementsHidden>
                    <Each of={keyCaps(item().sequence)} key="index">{(cap) => <Kbd keys={cap()} size="compact" />}</Each>
                  </View>
                </View>
              )}
            </Each>
          </ScrollBox>
          <If when={matches().length === 0}>
            <Text class={cx("px-2 py-1.5", TEXT.caption)}>No command matches that</Text>
          </If>
        </FinderPanel>
      </PickerKeys>
    </Dialog>
  );
}
