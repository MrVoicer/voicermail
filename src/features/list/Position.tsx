// "3 of 4,417" with the previous and next message, in the header while a
// message is read in the list's place (no reading pane, or a narrow window).
import { Text, untracked, View } from "nsh";
import { app } from "../../app/store";
import { listSlots } from "../../app/listSlots";
import { cx, TEXT, ToolButton } from "../../ui";
import { listStore } from "./store";

/** Next at the end of what is loaded: the next page, then its first message,
 * if the person is still on the same one by then (one press, not two). */
function nextAfterMore() {
  const from = untracked(() => app.selectedId());
  const view = untracked(() => app.accountId() + "\u0000" + app.mailbox() + "\u0000" + app.query());
  const length = untracked(() => listStore.messages().length);
  listStore.loadMore();
  let waited = 0;
  const check = () => {
    // Only for the same message in the same list: another view, or a move,
    // and the press is spent.
    if (untracked(() => app.selectedId()) !== from) return;
    if (untracked(() => app.accountId() + "\u0000" + app.mailbox() + "\u0000" + app.query()) !== view) return;
    // New mail arriving at the top is not the next page: step only when the
    // open message is no longer the last.
    const list = untracked(() => listStore.messages());
    if (list.length > length && list[list.length - 1]?.id !== from) {
      listStore.moveCursor(1);
      return;
    }
    if ((waited += 100) < 15000) setTimeout(check, 100);
  };
  setTimeout(check, 100);
}

/** "3 of 4,417" and the previous and next message, for a message read in the list's place. */
export function ListPosition() {
  const list = () => listStore.messages();
  const at = () => list().findIndex((row) => row.id === app.selectedId());
  const total = () => Math.max(list().length, listStore.estimate());
  const known = () => total().toLocaleString("en-US") + (listStore.hasMore() && listStore.estimate() <= list().length ? "+" : "");
  return (
    <If when={at() >= 0}>
      <View testID="list-position" class="flex-row items-center gap-0.5">
        <Text class={cx(TEXT.caption, TEXT.figures, "pr-1")}>{(at() + 1).toLocaleString("en-US") + " of " + known()}</Text>
        <ToolButton testID="list-previous" label="Previous message" icon="chevronLeft" iconOnly shortcut="k" disabled={at() <= 0} onPress={() => listStore.moveCursor(-1)} />
        <ToolButton testID="list-next" label="Next message" icon="chevronRight" iconOnly shortcut="j"
          disabled={at() >= list().length - 1 && !listStore.hasMore()}
          onPress={() => (at() >= list().length - 1 ? nextAfterMore() : listStore.moveCursor(1))} />
      </View>
    </If>
  );
}


listSlots.setPosition(() => <ListPosition />);
