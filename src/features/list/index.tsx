// The message list: a virtualized column of summaries for the open mailbox,
// label, search or the unified view (port of omarchy/ui/components/MessageList*.qml
// and the list's half of App.qml). Data and actions live in ./store.ts; this
// file draws them and answers the list's keys.
import { cleanup, effect, List, signal, Text, untracked, View, type ListRef } from "nsh";
import { app } from "../../app/store";
import * as M from "../../mail/listModel";
import { registerCommand, reportKeyState } from "../../keys/commands";
import {
  Icon, type IconKey, ActionBar, ActionBarGroup, ActionBarSpacer, Button, EmptyPane, LINE, ListSkeleton, LoadingRow, Notice, TEXT, ToolButton, cx, scaled, sizedBox, touchUI, SegmentedControl, type SegmentOption,
} from "../../ui";
import { hoveredId, listNow, listWidth, MessageRow, rowHeight, rowHeightOf } from "./Row";
import { listStore, type InboxCategory } from "./store";
import "./Position";
import { listSlots } from "../../app/listSlots";
import { keyContext } from "../../keys/router";

/** Gmail's inbox tabs, as its web inbox draws them. */
const CATEGORY_TABS: readonly { value: InboxCategory; label: string; icon: IconKey }[] = [
  { value: "primary", label: "Primary", icon: "inbox" },
  { value: "promotions", label: "Promotions", icon: "label" },
  { value: "social", label: "Social", icon: "people" },
  { value: "updates", label: "Updates", icon: "info" },
];

/** Primary, Promotions, Social and Updates over a Gmail inbox: the open one
 * in the accent, underlined. */
function CategoryTabs() {
  return (
    <View testID="list-category-tabs" role="tablist" class={cx("flex-row border-b", LINE.divider, sizedBox("px-2", "px", 8))}>
      {CATEGORY_TABS.map((tab) => {
        const on = () => listStore.inboxCategory() === tab.value;
        return (
          <View
            testID={"list-category-" + tab.value}
            role="tab"
            accessibilityLabel={tab.label}
            accessibilityState={{ selected: on() }}
            focusable
            onPress={() => listStore.setInboxCategory(tab.value)}
            class={cx("flex-auto min-w-0 px-1 flex-row items-center justify-center gap-1.5 hover:bg-foreground/5 border-b-2",
              on() ? "border-primary" : "border-transparent")}
            style={{ height: scaled(40) }}
          >
            {/* Icons only where the four labels fit beside them. */}
            <If when={listWidth() >= scaled(460)}>
              <Icon name={tab.icon} size={14} class={on() ? "text-primary" : "text-text-secondary"} />
            </If>
            <Text class={cx(TEXT.caption, "shrink min-w-0 line-clamp-1", on() ? "text-primary font-semibold" : "text-text-secondary")}>{tab.label}</Text>
          </View>
        );
      })}
    </View>
  );
}

const FILTERS: readonly SegmentOption<"all" | "unread">[] = [
  { value: "all", label: "All", tooltip: "Every message here · u" },
  { value: "unread", label: "Unread", tooltip: "Only unread messages here · u" },
];

export { listStore, messages, refresh, act, loadMore } from "./store";

/** Points below the last row (the sidebar's `pb-2`); the first row starts at the top, as the sidebar's does. */
const LIST_PAD = 8;

export function MessageList() {
  let listRef: ListRef | null = null;
  const viewport = signal(0);

  // The cursor stays in view with the smallest scroll; a row that is already
  // visible does not move the list.
  effect(() => {
    const cursor = app.cursorId();
    const list = untracked(() => listStore.messages());
    const index = M.indexById(list, cursor);
    if (index < 0 || !listRef) return;
    const ref = listRef;
    void ref.measureScrollPosition().then((position) => {
      if (!position) return;
      // Rows have their own heights (with or without a snippet): a row's
      // position is the sum of those before it.
      const heights = untracked(() => list.map((row, i) => rowHeightOf(row, i, list)));
      const pad = untracked(() => scaled(LIST_PAD));
      const yOf = (i: number) => heights.slice(0, i).reduce((sum, h) => sum + h, 0);
      const contentY = yOf(position.index) + position.offset;
      const height = untracked(viewport);
      if (height <= 0) {
        ref.scrollToIndex({ index, animated: true });
        return;
      }
      // The last row takes the list's bottom padding with it, so reaching it
      // shows the 8pt.
      const last = index === list.length - 1;
      const itemY = yOf(index);
      const itemH = heights[index] + (last ? pad : 0);
      const target = M.contentYToReveal(contentY, height, itemY, itemH, yOf(list.length) + pad);
      if (Math.abs(target - contentY) > 0.5) ref.scrollToOffset({ offset: target, animated: true });
    });
  });

  // The date headings move on with the clock (Today is Yesterday after midnight).
  const clock = setInterval(() => listNow.set(Date.now()), 5 * 60 * 1000);
  cleanup(() => clearInterval(clock));

  // A reload that drops the hovered row forgets it.
  effect(() => {
    const hovered = hoveredId();
    if (hovered !== "" && M.indexById(listStore.messages(), hovered) < 0) untracked(() => hoveredId.set(""));
  });

  // The list's keys (docs/KEYS.md): the newest registration wins, so the reader may take them over.
  registerCommand("cursorDown", () => listStore.moveCursor(1));
  registerCommand("cursorUp", () => listStore.moveCursor(-1));
  registerCommand("open", () => listStore.openCursor());
  registerCommand("openReader", () => listStore.openCursor());
  registerCommand("archive", () => listStore.actSlot("archive"));
  registerCommand("trash", () => listStore.actSlot("trash"));
  registerCommand("star", () => (keyContext() === "reader" && listSlots.readerStar()) || listStore.actSlot("star"));
  registerCommand("markRead", () => listStore.act("markRead"));
  registerCommand("markUnread", () => listStore.act("markUnread"));
  registerCommand("toggleCheck", () => listStore.toggleCheck());
  registerCommand("checkAll", () => listStore.checkAll());
  registerCommand("refresh", () => listStore.refresh({ check: true }));
  registerCommand("openInBrowser", () => {
    const id = untracked(() => app.cursorId() || app.selectedId());
    if (id !== "") void listStore.openInBrowser(id);
  });
  registerCommand("markAllRead", () => listStore.markAllRead());
  registerCommand("unreadOnly", () => listStore.toggleUnreadOnly());
  registerCommand("openWebInbox", () => void listStore.openWebInbox());
  registerCommand("moveToLabel", () => listStore.openMove());
  // Escape unticks through the shell (docs/NSH-PORT.md "Keys and commands"), after popups close.
  reportKeyState(() => {
    const id = app.cursorId() || app.selectedId();
    const caps = listStore.capabilitiesFor(id);
    const unavailable: string[] = [];
    if (!caps.archive) unavailable.push("archive");
    if (!caps.star) unavailable.push("star");
    if (!caps.move) unavailable.push("move");
    if (!caps.web) unavailable.push("openInBrowser");
    return {
      unavailable,
      actions: { archive: listStore.keyAction("archive"), trash: listStore.keyAction("trash") },
      listLoading: listStore.loading() || listStore.loadingMore(),
      lastError: listStore.error() || undefined,
      canOpenWebInbox: listStore.canOpenWebInbox(),
    };
  });

  const list = () => listStore.messages();
  const searching = () => app.query().trim() !== "";
  const skeleton = () => M.showInitialListSkeleton(listStore.loading(), list().length);
  const checkedCount = () => app.checked().length;
  const summary = () => M.resultSummary(list(), listStore.estimate(), listStore.hasMore());

  return (
    <View class="flex-1 bg-background" role="region" accessibilityLabel="Messages">
      {/* A phone puts the selection's actions in its bottom toolbar and its count in the bar. */}
      <If when={checkedCount() > 0 && !touchUI()}>
        <ActionBar label="Selected messages" edge="top">
          <Text class={cx(TEXT.captionStrong, "px-1")} accessibilityLiveRegion="polite">
            {M.selectionStatus(checkedCount())}
          </Text>
          <ActionBarSpacer />
          <ActionBarGroup label="Actions on the selection">
            <ToolButton iconOnly icon="archive" label={M.actionName(listStore.keyAction("archive")) || "Archive"} shortcut="e"
              onPress={() => listStore.actSlot("archive")} />
            <ToolButton iconOnly icon="trash" label={M.actionName(listStore.keyAction("trash"))} shortcut="d"
              onPress={() => listStore.actSlot("trash")} />
            <ToolButton iconOnly icon="read" label="Mark read" shortcut="shift-i" onPress={() => listStore.act("markRead")} />
            <ToolButton iconOnly icon="unread" label="Mark unread" shortcut="shift-u" onPress={() => listStore.act("markUnread")} />
            <ToolButton iconOnly icon="star" label={listStore.keyAction("star") === "unstar" ? "Unstar" : "Star"} shortcut="s"
              onPress={() => listStore.actSlot("star")} />
            <ToolButton label="Clear" icon="close" onPress={() => listStore.clearChecks()} />
          </ActionBarGroup>
        </ActionBar>
      </If>
      <If when={listStore.inboxCategory() !== null && checkedCount() === 0}>
        <CategoryTabs />
      </If>
      {/* All / Unread, for the open mailbox or label (u). Under the inbox's
          tabs it shows only while Unread is on, so the list starts higher
          (as Gmail's does) and an active filter is never hidden. */}
      <If when={listStore.unreadFilterable() && checkedCount() === 0 && (listStore.inboxCategory() === null || listStore.unreadOnly())}>
        <View testID="list-filter-bar" class={cx("flex-row items-center", sizedBox("px-3", "px", 12), sizedBox("pt-2", "pt", 8))}>
          <SegmentedControl
            testID="list-filter"
            label="Show"
            size="small"
            value={listStore.unreadOnly() ? "unread" : "all"}
            options={FILTERS}
            onChange={(value) => listStore.setUnreadOnly(value === "unread")}
          />
        </View>
      </If>
      <If when={searching() && list().length > 0}>
        <View class={cx(sizedBox("h-7", "h", 28), "flex-row items-center px-4 border-b", LINE.divider)}>
          <Text class={TEXT.caption} accessibilityLiveRegion="polite">{summary()}</Text>
        </View>
      </If>
      <If when={listStore.error() !== "" && list().length > 0}>
        <View class={cx("px-4 py-2 border-b", LINE.divider)}>
          <Notice testID="list-error" tone="danger" text={listStore.error()} action={{ label: "Retry", onPress: () => listStore.refresh() }} />
        </View>
      </If>
      <If when={listStore.error() === "" && listStore.warning() !== ""}>
        <View class={cx("px-4 py-2 border-b", LINE.divider)}>
          <Notice testID="list-warning" text={listStore.warning()} />
        </View>
      </If>
      <If when={!skeleton()} else={<ListSkeleton />}>
        <List
          testID="message-list"
          role="list"
          accessibilityLabel="Messages"
          ref={(node) => (listRef = node)}
          onLayout={(e) => {
            viewport.set(e.bounds.size.height);
            listWidth.set(e.bounds.size.width);
          }}
          // 6pt below the header, as the sidebar's first row: the list itself
          // is inset (its content's own top padding would shift the reveal maths).
          class={cx("flex-1", sizedBox("mt-1.5", "mt", 6))}
          contentClass={sizedBox("pb-2", "pb", LIST_PAD)}
          each={list()}
          keyExtractor={(row) => row.id}
          estimatedItemSize={rowHeight()}
          loadMoreThreshold={0.5}
          onLoadMore={() => {
            if (listStore.hasMore() && !listStore.error()) listStore.loadMore();
          }}
          empty={() => (
            <If
              when={listStore.error() === ""}
              else={
                <EmptyPane
                  instant
                  icon="error"
                  tone="danger"
                  title="Could not load messages"
                  description={listStore.error()}
                  actions={<Button label="Try again" onPress={() => listStore.refresh()} />}
                />
              }
            >
              <If when={listStore.loaded()} else={<LoadingRow label="Loading messages" layout="block" />}>
                <EmptyPane
                  instant
                  icon={searching() ? "search" : "inbox"}
                  title={searching() ? "Nothing matches that search" : "Nothing here"}
                />
              </If>
            </If>
          )}
          footer={() => (
            <If when={M.showListFooter(list().length) && listStore.hasMore()}>
              <View class={cx(sizedBox("h-12", "h", 48), "items-center justify-center")}>
                <If when={listStore.loadingMore()} else={<Button label="Load more" size="small" onPress={() => listStore.loadMore()} />}>
                  <LoadingRow label="Loading" />
                </If>
              </View>
            </If>
          )}
        >
          {(item, index) => <MessageRow item={item} index={index} />}
        </List>
      </If>
    </View>
  );
}
