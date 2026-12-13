// One message summary in the list (port of omarchy/ui/components/MessageRow.qml),
// drawn by ui's `ListRow` (fixed height, flush, quick actions over the metadata).
//
// Rows are recycled cells of a virtualized `List`: nothing here keeps state of
// its own. Hover, cursor, selection and checks are read from the stores by
// the row's id, so a cell reused for another message shows that message's
// state. Every row has the same height; quick actions overlay the trailing
// metadata in place, so text never moves when they appear.
import { platform, signal, Text, untracked, View, type ViewRef } from "nsh";
import { Haptics } from "nsh/mobile";
import { app } from "../../app/store";
import type { Summary } from "../../mail/listModel";
import * as M from "../../mail/listModel";
import { rowIsConversation } from "../../mail/unified";
import { keyContext } from "../../keys/router";
import { Checkbox, Icon, ControlledContextMenu, ListRow, listRowHeight, cx, scaled, ShortcutTooltip, SwipeRow, touchUI, type RowQuickAction, type SwipeAction, TEXT, TYPE, FILL, LINE, RADIUS, sizedBox } from "../../ui";
import { prefs } from "../../app/prefs";
import { labelIdOfMailbox } from "../../mail/labels";
import { mailboxStore } from "../mailbox/store";
import { messageDrag } from "../mailbox/drag";
import { RowMenu } from "./RowMenu";
import { listStore } from "./store";
import { firstWeekday } from "../calendar/time";

/** Compact rows: the setting, never on a touch screen (a finger needs the
 * three-line target). */
/** One line per message: chosen (Compact), or with no reading pane, where
 * the list has the window's width and a message opens in its place. */
export const compactRows = (): boolean => !touchUI() && (prefs.listDensity() === "compact" || prefs.readingPane() === "off");

/** What the core knows of a message's attachments: a count, and up to
 * three names. */
export function attachmentsOf(row: Summary): { count: number; files: { filename: string; mimeType: string }[]; unnamed?: boolean } {
  const raw = row as unknown as { attachmentCount?: unknown; attachments?: unknown; hasAttachments?: unknown };
  const files = Array.isArray(raw.attachments)
    ? raw.attachments
        .map((f: any) => ({ filename: String(f?.filename ?? "").trim(), mimeType: String(f?.mimeType ?? "") }))
        .filter((f) => f.filename !== "")
    : [];
  const count = Math.max(files.length, Math.floor(Number(raw.attachmentCount ?? 0)) || 0);
  // Gmail: known to have attachments, not yet how many (a bare paperclip).
  if (count === 0 && raw.hasAttachments === true) return { count: 1, files, unnamed: true };
  return { count, files };
}

/** A message row's height (ListRow's `fixedHeight`, scaled with the base size),
 * from what the row draws: the preview line only when there is a preview, a
 * chip line for a message with attachments, and its date heading. Known from
 * the row's content, so the cursor's reveal needs no measuring. */
export const rowHeightOf = (row: Summary, index = -1, list: readonly Summary[] = []): number =>
  (compactRows() ? listRowHeight(true, false, true) : listRowHeight(String(row.snippet || "") !== "", attachmentsOf(row).count > 0)) +
  (index >= 0 && headingAt(list, index) !== "" ? scaled(HEADING_PT) : 0);

// ------------------------------------------------------------------ date headings

/** A date heading's band over the first row of its group (Today, Yesterday…). */
export const HEADING_PT = 32;
/** "Now" for the headings: moved on by the list every few minutes, so Today
 * becomes Yesterday after midnight without a reload. */
export const listNow = signal(Date.now());

/** The heading row `index` of `list` opens, "" for none. */
export function headingAt(list: readonly Summary[], index: number): string {
  return M.groupHeadingAt(list, index, listNow(), firstWeekday());
}
/** The estimate for rows not laid out yet: the common row, with a snippet. */
export const rowHeight = (): number => listRowHeight(true, false, compactRows());

/** The row's own labels, by name: not the system's, nor the one open. */
function labelNames(row: Summary, accountId: string, openLabel: string): string[] {
  return (row.labelIds ?? [])
    .filter((l) => !M.isSystemLabelId(l) && l !== openLabel)
    .map((l) => mailboxStore.labelById(accountId, l))
    .filter((l): l is NonNullable<typeof l> => !!l && l.system !== true)
    .map((l) => {
      const name = String(l.name ?? l.rawName ?? l.id);
      const leaf = name.split("/").pop() ?? name;
      return leaf.trim();
    })
    .filter((n) => n !== "");
}

/** One quiet chip: a glyph and a few words (attachment chips, the label pill). */
function Chip(props: { icon?: "file" | "image" | "attachment"; text: string; testID?: string; maxWidth?: number; fixed?: boolean }) {
  return (
    // Outlined on the row's own fill, the icon in the accent: a file to notice,
    // not a dark hole in the row (a sunken fill read as black).
    <View testID={props.testID} class={cx("flex-row items-center gap-1 border", props.fixed ? "shrink-0" : "shrink min-w-0", sizedBox("h-5", "h", 20), sizedBox("px-1.5", "px", 6), RADIUS, "border-border bg-surface-raised/40")}
      style={props.maxWidth ? { maxWidth: props.maxWidth } : undefined}>
      <If when={props.icon}>
        <Icon name={props.icon!} size={12} class="text-primary" />
      </If>
      <Text class={cx(TYPE.xs, "text-foreground/85 line-clamp-1", props.fixed ? "shrink-0" : "shrink min-w-0")}>{props.text}</Text>
    </View>
  );
}

/** The list's width (every row's: rows are flush and full width), from the list's layout; 0 before it. */
export const listWidth = signal(0);

/**
 * The unified list's mailbox label at most a third of the row (Qt's
 * MessageRow: min(implicit width, row / 3)): its own width below that, so a
 * usual name never elides, and a long one leaves the sender the rest.
 */
export function sourceLabelCap(rowWidth: number): number | undefined {
  return rowWidth > 0 ? Math.floor(rowWidth / 3) : undefined;
}

/** The id under the pointer, "" for none: one for the whole list, keyed by id. */
export const hoveredId = signal("");

export interface MessageRowProps {
  item: () => Summary;
  index: () => number;
}

export function MessageRow(props: MessageRowProps) {
  const heading = () => headingAt(listStore.messages(), props.index());
  return (
    <If when={heading() !== ""} else={<MessageRowBody {...props} />}>
      <View>
        {/* A group's start reads at a glance: the accent label, heavier than
            the rows' text, and a rule running on across the list. */}
        <View
          testID={"list-heading-" + props.index()}
          class={cx("flex-row items-end gap-3", sizedBox("px-[21px]", "px", 21), sizedBox("pb-[7px]", "pb", 7))}
          style={{ height: scaled(HEADING_PT) }}
        >
          <Text role="header" class={cx(TYPE.xs, "uppercase tracking-[0.08em] font-semibold text-primary")}>{heading()}</Text>
          <View class={cx("flex-1 border-b", LINE.divider)} style={{ marginBottom: scaled(6) }} />
        </View>
        <MessageRowBody {...props} />
      </View>
    </If>
  );
}

function MessageRowBody(props: MessageRowProps) {
  const id = () => props.item().id;
  const touch = touchUI();
  const row = () => props.item();
  const selected = () => app.selectedId() === id() && app.readerOpen();
  // A touch layout draws the cursor only while a hardware keyboard drives the
  // list: after a tap, Back from the reader leaves the cursor on the message
  // just read, and its fill would stay on that row as if it were still open
  // (as Mail, the list comes back plain). The next key shows it again.
  const cursor = () => app.cursorId() === id() && (!touch || app.keyboardDriven());
  const checked = () => app.checked().includes(id());
  const menuOpen = () => listStore.menuTarget() === id();
  const selectionMode = () => app.checked().length > 0;
  const filled = () => selected() || cursor() || checked() || menuOpen();
  const caps = () => listStore.capabilitiesFor(id());
  const view = () => listStore.view();
  const archiveVerb = () => M.keyActionFor("archive", [row()], view());
  const trashVerb = () => M.keyActionFor("trash", [row()], view());
  const starVerb = () => M.starActionFor([row()]);
  const count = () => M.badgeCount(row());
  const compact = () => compactRows();
  const files = () => attachmentsOf(row());
  const labels = () => labelNames(row(), listStore.ownerOf(id()).accountId, labelIdOfMailbox(app.mailbox()));
  const fileIcon = (mime: string) => (mime.startsWith("image/") ? "image" : "file") as "image" | "file";
  // Up to two named chips, then "+n" for the rest; names unknown, one chip
  // counts them.
  const chips = () => (
    <View testID={"message-row-" + props.index() + "-attachments"} class="flex-row items-center gap-1.5 flex-1 min-w-0"
      accessibilityLabel={files().unnamed ? "Attachments" : files().count === 1 ? "1 attachment" : files().count + " attachments"}>
      <If when={files().files.length > 0} else={<Chip icon="attachment" text={files().unnamed ? "Attachments" : files().count === 1 ? "1 attachment" : files().count + " attachments"} />}>
        {files().files.slice(0, 2).map((f) => <Chip icon={fileIcon(f.mimeType)} text={M.middleEllipsis(f.filename, 22)} maxWidth={scaled(180)} />)}
        <If when={files().count > Math.min(2, files().files.length)}>
          <Chip fixed text={"+" + (files().count - Math.min(2, files().files.length))} />
        </If>
      </If>
    </View>
  );
  // One label at most, then "+n" (the open label is never repeated).
  const labelPill = () => (
    <If when={labels().length > 0}>
      <View class="flex-row items-center gap-1 shrink-0" testID={"message-row-" + props.index() + "-labels"}>
        <Chip text={labels()[0]} maxWidth={scaled(120)} />
        <If when={labels().length > 1}>
          <Chip fixed text={"+" + (labels().length - 1)} />
        </If>
      </View>
    </If>
  );

  const quickActions = (): RowQuickAction[] => {
    const actions: RowQuickAction[] = [];
    if (caps().archive) {
      actions.push({
        name: "archive",
        label: M.actionName(archiveVerb(), M.plainMailbox(view()) === ""),
        icon: archiveVerb() === "unarchive" ? "inbox" : "archive",
        shortcut: "e",
        onPerform: () => listStore.act(untracked(archiveVerb), [untracked(id)]),
      });
    }
    actions.push({
      name: "trash",
      label: M.actionName(trashVerb()),
      icon: trashVerb() === "untrash" ? "undo" : "trash",
      shortcut: "d",
      onPerform: () => listStore.act(untracked(trashVerb), [untracked(id)]),
    });
    if (caps().star) {
      actions.push({
        name: "star",
        label: starVerb() === "unstar" ? "Unstar" : "Star",
        icon: "star",
        selected: row().starred,
        shortcut: "s",
        onPerform: () => listStore.act(untracked(starVerb), [untracked(id)]),
      });
    }
    return actions;
  };

  // A phone's row: swipes for the common actions (as Mail), a long press to
  // start ticking rows, and a tap that ticks while ticking. The pointer's
  // drag to the sidebar, middle click and right-click menu are the desktop's.
  const readSwipe = (): SwipeAction => {
    const unread = row().unread;
    return {
      name: "read",
      label: unread ? "Read" : "Unread",
      icon: unread ? "read" : "unread",
      tone: "primary",
      onPerform: () => listStore.act(unread ? "markRead" : "markUnread", [untracked(id)]),
    };
  };
  const trashSwipe = (): SwipeAction => ({
    name: "trash",
    // Short under the glyph: "Trash", or "Restore" in the trash.
    label: trashVerb() === "untrash" ? "Restore" : "Trash",
    icon: trashVerb() === "untrash" ? "undo" : "trash",
    tone: trashVerb() === "untrash" ? "primary" : "danger",
    removes: true,
    onPerform: () => listStore.act(untracked(trashVerb), [untracked(id)]),
  });
  function longPress() {
    if (untracked(selectionMode)) return;
    if (!platform.desktop) Haptics.selection();
    listStore.toggleCheck(untracked(id));
  }

  const label = () => {
    const parts = [row().unread ? "Unread" : "", M.conversationSenders(row()), row().subject || "(no subject)", row().time];
    if (row().starred) parts.push("starred");
    if (count() > 1) parts.push(count() + " messages");
    if (app.unified() && row().sourceLabel) parts.push(String(row().sourceLabel));
    return parts.filter((p) => p !== "").join(", ");
  };

  let rowNode: ViewRef | null = null;
  function press(e: { clickCount?: number; modifiers: { control: boolean; platform: boolean; shift: boolean } }) {
    app.setKeyboardDriven(false);
    // A click makes the list the focused pane, as clicking a mailbox makes the
    // sidebar: the arrows then walk the messages, not the mailboxes.
    if (!touch && (e.clickCount ?? 0) > 0) setTimeout(() => rowNode?.focus(), 0);
    if (touch && untracked(selectionMode)) {
      listStore.toggleCheck(untracked(id));
      return;
    }
    if (e.modifiers.control || e.modifiers.platform) {
      listStore.toggleCheck(id());
      return;
    }
    if (e.modifiers.shift) {
      listStore.checkRange(id());
      return;
    }
    app.select(id());
  }

  function dragRows() {
    const ids = M.reachedIds(untracked(() => app.checked()), id());
    return M.summariesById(untracked(() => listStore.messages()), ids)
      .map((r) => ({ id: r.id, unread: r.unread, starred: r.starred, labelIds: r.labelIds }));
  }

  const rowView = (
    <ListRow
      testID={"message-row-" + props.index()}
      role="row"
      fixedHeight
      inset
      // Ticking rows (Qt's selection mode): the checkbox ends the title line on
      // every row, always shown; otherwise `quickActions` overlay the metadata.
      accessibilityLabel={label()}
      overline={M.conversationSenders(row())}
      meta={
        <>
          <If when={app.unified() && !!row().sourceLabel}>
            <View
              testID={"message-row-" + props.index() + "-source"}
              tooltip={<ShortcutTooltip label={String(row().sourceLabel ?? "")} />}
              style={{ maxWidth: sourceLabelCap(listWidth()) }}
              class="shrink-0 min-w-0 self-center"
            >
              <Text class={cx(TEXT.caption, "line-clamp-1")}>{String(row().sourceLabel ?? "")}</Text>
            </View>
          </If>
          {/* A starred row keeps a quiet mark on the trailing spine, named for screen
              readers (as Qt, not while ticking rows). */}
          {/* Compact rows have no chip line: a paperclip says "files". */}
          <If when={compact() && files().count > 0}>
            <Icon name="attachment" size={12} label={files().count === 1 ? "1 attachment" : files().count + " attachments"} class={TEXT.secondary} />
          </If>
          <If when={caps().star && row().starred && !selectionMode()}>
            <Icon name="star" filled size={12} label="Starred" class="text-primary" />
          </If>
        </>
      }
      threadCount={rowIsConversation(row()) ? count() : 0}
      time={row().time}
      timeTooltip={<ShortcutTooltip label={M.fullTime(row().date)} />}
      title={row().subject || "(no subject)"}
      detail={row().snippet || ""}
      detailTrail={labelPill()}
      footer={!compact() && files().count > 0 ? chips() : undefined}
      compact={compact()}
      unread={row().unread}
      // As Qt's MessageRow: one fill for the reader's row, the cursor, checked
      // rows and the menu's row (so ListRow's cursor bar stays off; hover is its own wash).
      selected={filled()}
      // The reader has the keys: its row stays marked, but quieter.
      // (The cursor rests on the reader's row too: only the keys' owner counts.)
      passive={selected() && !checked() && !menuOpen() && keyContext() === "reader"}
      checked={checked()}
      onPress={press}
      rowRef={(r) => (rowNode = r)}
      onLongPress={touch ? longPress : undefined}
      onMouseUp={(e) => {
        if (e.button === "middle" && caps().archive) listStore.actSlot("archive", [id()]);
      }}
      onMouseEnter={() => hoveredId.set(id())}
      onMouseLeave={() => {
        if (untracked(hoveredId) === id()) hoveredId.set("");
      }}
      onMouseMove={(e) => {
        if (messageDrag.active()) messageDrag.move(e.pagePosition);
      }}
      panActivation={touch ? undefined : { activeOffsetX: 12, failOffsetY: 10 }}
      onPanStart={touch ? undefined : () => messageDrag.begin(dragRows())}
      onPanEnd={touch ? undefined : (e) => {
        if (e.cancelled) {
          messageDrag.cancel();
          return;
        }
        messageDrag.move({ x: e.origin.x + e.translation.x, y: e.origin.y + e.translation.y });
        const target = messageDrag.end();
        if (!target) return;
        const ids = M.reachedIds(untracked(() => app.checked()), untracked(id));
        listStore.act(target.kind === "label" ? M.MOVE_PREFIX + target.key : target.verb, ids);
      }}
      // Quick actions over the trailing metadata: ListRow shows them while the row
      // is hovered, selected or focused, for the pointer (no Tab stops); screen
      // readers get them as the row's actions. Each is also in the row menu and
      // the keymap (e, d, s). Ticking rows show the checkbox instead.
      quickActions={selectionMode() ? undefined : quickActions()}
      // A phone has no hover: the swipes and the selection bar replace the lane;
      // screen readers keep the row's actions.
      laneHidden={touch}
      actions={
        <If when={selectionMode()}>
          {/* A zero-height box centred on the title's line: the checkbox is taller
              than the line and must not push the row's three lines apart. */}
          <View
            class="h-0 justify-center"
            tooltip={<ShortcutTooltip label="Select · ctrl+click toggles; shift+click selects or clears a range" shortcut="x" />}
          >
            <Checkbox
              label=""
              accessibilityLabel={"Select " + (row().subject || "message")}
              checked={checked()}
              onChange={() => listStore.toggleCheck(untracked(id))}
            />
          </View>
        </If>
      }
    />
  );

  return (
    // Controlled by the message's identity: a recycled cell showing another
    // message is closed, since its id is no longer the menu's target.
    <ControlledContextMenu
      open={menuOpen()}
      onOpenChange={(open) => {
        const own = untracked(id);
        if (open) listStore.setMenuTarget(own);
        else if (untracked(() => listStore.menuTarget()) === own) listStore.setMenuTarget("");
      }}
      menu={<RowMenu />}
      // A phone's long press ticks the row instead (the selection bar has the actions).
      disabled={touch}
    >
      {touch ? (
        <SwipeRow
          testID={"message-row-" + props.index() + "-swipe"}
          resetKey={id()}
          disabled={selectionMode()}
          leading={readSwipe()}
          trailing={trashSwipe()}
        >
          {rowView}
        </SwipeRow>
      ) : rowView}
    </ControlledContextMenu>
  );
}
