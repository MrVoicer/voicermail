// Feature entry: the shell imports only what this file exports.
//
// The reader: the open message's header, the notices that explain how it is
// drawn, the invitation and the agent's findings, the body, its attachments,
// and the action bar on the reader's lower edge (MessageReader.qml,
// ReaderNotice.qml, ReaderBlankSlate.qml, ReaderSkeleton.qml).
import { ScrollFoot, scrollMore } from "../../ui/ScrollFoot";
import { cleanup, computed, effect, type JSX, reduceMotion, Scroll, signal, Text, untracked, View, type ScrollRef } from "nsh";
import {
  ActionBar, ActionBarGroup, ActionBarSeparator, ActionBarSpacer, Button, Tooltip, confirmAction, EmptyPane, Icon, Kbd,
  MenuButton, MenuItem, MenuLabel, MenuSeparator,
  NoticeStack, ReaderSkeleton, SegmentedControl, ToolButton, TEXT, LINE, RADIUS, cx, scaled, sizedBox, uiScale,
  type NoticeItem, type SegmentOption,
  touchUI,
} from "../../ui";
import { app } from "../../app/store";
import { hasCommand, registerCommand } from "../../keys/commands";
import { openMovePicker } from "../mailbox";
import * as Keys from "../../keys/keymap";
import { dock } from "../../app/dock";
import { listStore } from "../list/store";
import { listSlots } from "../../app/listSlots";
import { ConversationCards, ConversationTitle } from "./Conversation";
import { actionName } from "../../mail/listModel";
import { mailboxes } from "../../mail/providers/registry";
import * as Images from "../../mail/message/images";
import type { BodyMode } from "../../mail/message/html";
import { imageLinkIndex } from "../../mail/message/html";
import { Body, zoomLabel } from "./Body";
import { Header } from "./Header";
import { InviteCard, SuggestionsCard, ThreadDraftsCard } from "./Cards";
import { ImageViewer, openViewer } from "./ImageViewer";
import { AttachmentCards } from "./AttachmentThumbnails";
import { readerPrefs } from "./prefs";
import { registerReaderAssistant, useEventSuggestions } from "./assistant";
import { NOT_DOWNLOADED, reader, useReader } from "./store";
import { askAboutMessage, assistant } from "../assistant";

export { reader } from "./store";
export { readerPrefs } from "./prefs";

/** The page's one inset at base 14: 24, and 12 when the pane is narrow. */
/** Shows its child only once a load has taken a moment (180 ms): a message
 * that arrives from the cache never flashes a skeleton on its way in. */
function Patient(props: { children: JSX.Element }) {
  const due = signal(false);
  const timer = setTimeout(() => due.set(true), 180);
  cleanup(() => clearTimeout(timer));
  return <If when={due()}>{props.children}</If>;
}

export function pageInset(width: number): number {
  return width > 0 && width < 420 ? 12 : 24;
}

/** Under this width at base 14 the action bar is compact (a phone, a narrow
 * pane): the whole bar needs about 470pt. */
export const COMPACT_BAR_WIDTH = 520;
/** From these widths (base 14) the answers are worded: "Reply" first (the
 * one most pressed), then "Reply all" and "Forward"; narrower, they are
 * icons with their keys in the tooltip. */
export const WORDED_REPLY_WIDTH = 600;
export const WORDED_ANSWERS_WIDTH = 760;

/** Whether a reader `width` points wide, at a ui `scale`, takes the compact bar. */
export function compactBar(width: number, scale = 1): boolean {
  return width > 0 && width < COMPACT_BAR_WIDTH * scale;
}

const MODES: readonly SegmentOption<BodyMode>[] = [
  { value: "reader", label: "Reader", tooltip: "Rebuild this message for reading" },
  { value: "original", label: "Original", tooltip: "Show the sender's own formatting" },
  { value: "plain", label: "Plain", tooltip: "Show plain text" },
];

/** Asks before leaving the app for a sender's link, naming where it goes. */
function confirmLink(target: string): Promise<boolean> {
  return confirmAction({
    title: "Open this link in your browser?",
    description: target,
    actionLabel: "Open link",
  });
}

// ------------------------------------------------------------------ notices

export function unloadedText(count: number): string {
  return (count === 1 ? "1 image" : count + " images") + " could not be loaded";
}

const notices = computed<NoticeItem[]>(() => {
  const out: NoticeItem[] = [];
  const summary = reader.summary();
  if (!summary) return out;
  if (reader.tooHeavy()) {
    out.push({
      id: "heavy", tone: "warning", text: "Showing the plain text: this message is heavy enough to stall the shell",
      shortText: "Too large: plain text shown",
      action: { label: "Show anyway", shortLabel: "Show", onPress: () => reader.forceRich() },
    });
  }
  if (reader.readingEmpty()) {
    out.push({ id: "empty-reading", tone: "info", text: "Showing the sender's own formatting: there was nothing here to rebuild" });
  }
  if (!reader.loading() && reader.painted() && reader.body().source === "" && !reader.hasHtml() && reader.attachments().length === 0) {
    out.push({
      id: "no-text", tone: "info", text: "This message has no text to show",
      shortText: "No text to show",
      action: reader.canOpenOnWeb() ? { label: "Open on the web…", shortLabel: "Web…", onPress: () => void listStore.openInBrowser(reader.id()) } : undefined,
    });
  }
  if (reader.remoteAllowed() && reader.remoteLoading()) {
    out.push({ id: "loading-images", tone: "info", icon: "loading", text: "Loading images…" });
  }
  if (reader.remoteAllowed() && !reader.remoteLoading() && reader.remoteFailed() > 0) {
    out.push({ id: "failed-images", tone: "warning", text: unloadedText(reader.remoteFailed()) });
  }
  const detail = reader.unsubscribeDetail();
  if (detail !== "") {
    const label = reader.unsubscribeLabel();
    out.push({
      // The short line ("From a mailing list", the button says the rest): an optional action, not news.
      id: "unsubscribe", tone: "info", icon: "unsubscribe", text: reader.unsubscribeShortDetail() || detail,
      shortText: reader.unsubscribeShortDetail() || undefined,
      action: label !== "" ? {
        label, busy: reader.unsubscribing(), busyLabel: "Unsubscribing…",
        onPress: () => void reader.runUnsubscribe(confirmLink),
      } : undefined,
    });
  }
  // One quiet line each (Folio): the tone icon and the words say what it is
  // about; a heading over a single line was chrome that earned nothing.
  return out;
});

// ------------------------------------------------------------------ attachments

function Attachments(props: { onOpen: (attachment: Images.Attachment) => void }) {
  const files = () => reader.attachments();
  return (
    <If when={files().length > 0}>
      {/* Clear of the body above, as a section of the message's own. */}
      <View class="pt-2">
        <AttachmentCards attachments={files()} onOpen={props.onOpen} subject={reader.summary()?.subject ?? ""} />
      </View>
    </If>
  );
}

// ------------------------------------------------------------------ blank slate

function mailboxLabel(): string {
  const account = app.account() ?? app.accounts()[0];
  const key = app.mailbox() || "inbox";
  if (key.startsWith("label:")) return "Label";
  const found = mailboxes(account?.provider ?? "gmail").find((box) => box.key === key);
  return found ? found.label : "Inbox";
}

export function blankSubtitle(state: { loading: boolean; count: number; searching: boolean }): string {
  if (state.loading && state.count === 0) return "Fetching the mailbox";
  if (state.count === 0) return state.searching ? "Nothing matches that search" : "Nothing here";
  return "Pick a message to read it";
}

function BlankSlate() {
  const searching = () => app.query() !== "";
  const count = () => listStore.messages().length;
  const title = () => {
    const q = app.query();
    return searching() ? "\"" + (q.length > 36 ? q.substring(0, 35) + "…" : q) + "\"" : mailboxLabel();
  };
  return (
    <View testID="reader-blank" class="flex-1 items-center justify-center gap-4 p-6">
      <EmptyPane
        instant
        title={title()}
        description={blankSubtitle({ loading: listStore.loading(), count: count(), searching: searching() })}
        icon={searching() ? "search" : "mail"}
      />
    </View>
  );
}

// ------------------------------------------------------------------ footer

function Footer(props: { compact: boolean; inset: number; width: number }) {
  const id = () => reader.id();
  const summary = () => reader.summary();
  // Archive and Trash follow the selected conversation, like E and D.
  const rowId = () => reader.memberPosition() ? app.selectedId() : id();
  const filingLabel = (action: string) => {
    if (!reader.memberPosition()) return actionName(action);
    switch (action) {
      case "archive": return "Archive conversation";
      case "unarchive": return "Move conversation to Inbox";
      case "trash": return "Move conversation to trash";
      case "untrash": return "Restore conversation";
      default: return actionName(action);
    }
  };
  const archiveAction = computed(() => {
    listStore.messages();
    return listStore.keyAction("archive", [rowId()]) || "archive";
  });
  const trashAction = computed(() => {
    listStore.messages();
    return listStore.keyAction("trash", [rowId()]) || "trash";
  });
  const caps = computed(() => listStore.capabilitiesFor(id()));
  const answering = () => summary()?.isDraft !== true;
  // Each button once, placed by the wide and the compact bar alike.
  const wordedReply = () => !props.compact && props.width >= WORDED_REPLY_WIDTH * uiScale();
  const wordedAnswers = () => !props.compact && props.width >= WORDED_ANSWERS_WIDTH * uiScale();
  const reply = () => <ToolButton testID="reader-reply" label="Reply" icon="reply" iconOnly={!wordedReply()} shortcut="r" onPress={() => reader.compose("reply")} />;
  const replyAll = () => <ToolButton testID="reader-reply-all" label="Reply all" icon="replyAll" iconOnly={!wordedAnswers()} shortcut="a" onPress={() => reader.compose("replyAll")} />;
  const forward = () => <ToolButton testID="reader-forward" label="Forward" icon="forward" iconOnly={!wordedAnswers()} shortcut="f" onPress={() => reader.compose("forward")} />;
  // The AI dock about this message, whatever rows are ticked; the dock's
  // own Alt+G asks about the ticked rows, so the tooltip names no key.
  const askAi = () => (
    <If when={hasCommand("askAgent") && assistant.available()}>
      <ToolButton testID="reader-ask-ai" label="Ask AI about this message…" icon="sparkles" iconOnly onPress={() => askAboutMessage(id(), String(summary()?.subject ?? ""))} />
    </If>
  );
  const archive = () => (
    <If when={caps().archive}>
      <ToolButton
        testID="reader-archive"
        label={filingLabel(archiveAction())}
        icon={archiveAction() === "unarchive" ? "inbox" : "archive"}
        iconOnly
        shortcut={app.checked().length ? undefined : "e"}
        onPress={() => listStore.act(archiveAction(), [rowId()])}
      />
    </If>
  );
  const move = () => (
    <If when={caps().move || caps().labels}>
      <ToolButton
        label="Move to…"
        icon="label"
        iconOnly
        shortcut="v"
        onPress={() => {
          openMovePicker([id()], (labelId, ids) => listStore.act("label:" + labelId, ids));
        }}
      />
    </If>
  );
  const trash = () => (
    <ToolButton
      testID="reader-trash"
      label={filingLabel(trashAction())}
      icon={trashAction() === "untrash" ? "undo" : "trash"}
      iconOnly
      shortcut={app.checked().length ? undefined : "d"}
      onPress={() => listStore.act(trashAction(), [rowId()])}
    />
  );
  // A phone, or a pane too narrow for the whole bar: the answers and the
  // filing stay in view, spread over the width as a phone's toolbar is, and
  // how to show the message, its zoom and the browser go to a menu at the
  // end.
  // Spread over the width only on a touch screen (a phone's toolbar); on a
  // desktop the actions keep together at the start and the menu ends the bar.
  const gap = () => (touchUI() ? <ActionBarSpacer /> : null);
  const compactBar = () => (
    <ActionBar label="Message actions" edge="bottom" testID="reader-actions" inset={props.inset}>
      <If when={answering()}>
        {reply()}
        {gap()}
        {replyAll()}
        {gap()}
        {forward()}
        {gap()}
        {askAi()}
        {gap()}
      </If>
      <If when={caps().archive}>
        {archive()}
        {gap()}
      </If>
      <If when={caps().move || caps().labels}>
        {move()}
        {gap()}
      </If>
      {trash()}
      <If when={reader.hasHtml() || readerPrefs.zoom() !== 1 || caps().web}>
        <ActionBarSpacer />
        <MenuButton testID="reader-more" label="More actions" icon="more" iconOnly placement="top" align="end">
          <If when={reader.hasHtml()}>
            <MenuLabel label="Show this message as" />
            <Each of={MODES} key={(m) => m.value}>
              {(mode) => (
                <MenuItem
                  testID={"reader-mode-" + mode().value}
                  label={mode().label}
                  checked={readerPrefs.bodyMode() === mode().value}
                  closeOnSelect
                  onSelect={() => readerPrefs.setBodyMode(mode().value)}
                />
              )}
            </Each>
          </If>
          <If when={readerPrefs.zoom() !== 1}>
            <If when={reader.hasHtml()}>
              <MenuSeparator />
            </If>
            <MenuItem
              testID="reader-zoom"
              label={"Reset zoom to 100% (now " + zoomLabel(readerPrefs.zoom()) + ")"}
              shortcut="mod-0"
              onSelect={() => readerPrefs.resetZoom()}
            />
          </If>
          <If when={caps().web}>
            <If when={reader.hasHtml() || readerPrefs.zoom() !== 1}>
              <MenuSeparator />
            </If>
            <MenuItem label="Open in browser…" icon="external-link" shortcut="b" onSelect={() => void listStore.openInBrowser(id())} />
          </If>
        </MenuButton>
      </If>
    </ActionBar>
  );
  return (
    <If when={!props.compact} else={compactBar()}>
      <ActionBar label="Message actions" edge="bottom" testID="reader-actions" inset={props.inset}>
        <If when={answering()}>
          <ActionBarGroup label="Answer">
            {reply()}
            {replyAll()}
            {forward()}
            {askAi()}
          </ActionBarGroup>
          <ActionBarSeparator />
        </If>
        <ActionBarGroup label="File">
          {archive()}
          {move()}
          {trash()}
        </ActionBarGroup>
        <ActionBarSpacer />
        {/* The body's zoom, shown only while it is not 100%: a zoom nobody can
            see reads as a broken font size. Pressing it (or Ctrl+0) resets. */}
        <If when={readerPrefs.zoom() !== 1}>
          <ToolButton
            testID="reader-zoom"
            label={zoomLabel(readerPrefs.zoom())}
            accessibilityLabel={"Message zoom " + zoomLabel(readerPrefs.zoom()) + ". Reset to 100%"}
            shortcut="mod-0"
            onPress={() => readerPrefs.resetZoom()}
          />
        </If>
        <If when={reader.hasHtml()}>
          <SegmentedControl
            testID="reader-mode"
            label="How to show this message"
            options={MODES}
            value={readerPrefs.bodyMode()}
            onChange={(mode) => readerPrefs.setBodyMode(mode)}
          />
        </If>
        <If when={caps().web}>
          <ToolButton label="Open in browser" icon="browser" iconOnly shortcut="b" onPress={() => void listStore.openInBrowser(id())} />
        </If>
      </ActionBar>
    </If>
  );
}

// ------------------------------------------------------------------ the reader

function Message() {
  const width = signal(0);
  const paneH = signal(0);
  const viewport = signal(0);
  const below = scrollMore();
  let scroll: ScrollRef | null = null;
  let offset = 0;
  let contentHeight = 0;
  const inset = () => scaled(pageInset(width()));
  const compact = () => compactBar(width(), uiScale());
  effect(() => {
    reader.id();
    untracked(() => {
      offset = 0;
      scroll?.scrollTo({ y: 0, animated: false });
    });
  });

  function scrollBy(steps: number) {
    if (!scroll) return;
    const step = Math.max(40, Math.round(viewport() * 0.15));
    const max = Math.max(0, contentHeight - viewport());
    offset = Math.max(0, Math.min(max, offset + steps * step));
    scroll.scrollTo({ y: offset, animated: !reduceMotion() });
  }
  // Answering the open message (KEYS.md): a draft is continued, not answered.
  const answer = (mode: "reply" | "replyAll" | "forward") => () => {
    if (reader.summary()?.isDraft === true) reader.compose("draft");
    else reader.compose(mode);
  };
  registerCommand("reply", answer("reply"));
  registerCommand("replyAll", answer("replyAll"));
  registerCommand("forward", answer("forward"));
  registerCommand("nextMember", () => reader.openMember(1));
  registerCommand("previousMember", () => reader.openMember(-1));
  registerCommand("scrollDown", () => scrollBy(1));
  registerCommand("scrollUp", () => scrollBy(-1));

  function gallery(): Images.GalleryEntry[] {
    return Images.gallery(reader.shownImages(), reader.attachments(), reader.shownMode() === "plain");
  }

  function onLink(url: string) {
    const picture = imageLinkIndex(url);
    if (picture > 0) {
      if (picture <= reader.shownImages().length) openViewer(gallery(), picture - 1);
      return;
    }
    void reader.openLink(url, confirmLink);
  }

  // A picture attachment opens in the viewer; anything else in another app.
  function openAttachment(attachment: Images.Attachment) {
    const entries = Images.viewable(attachment) ? gallery() : [];
    const at = Images.attachmentIndex(entries, attachment);
    if (at >= 0) openViewer(entries, at);
    else void reader.openAttachment(attachment);
  }

  const bodyWidth = () => Math.max(80, width() - inset() * 2);
  return (
    <View class="flex-1" onLayout={(e) => {
      width.set(e.bounds.size.width);
      paneH.set(e.bounds.size.height);
    }}>
      <View class="flex-1 relative">
      <Scroll
        testID="messageBodyScroller"
        class="flex-1"
        ref={(ref) => (scroll = ref)}
        onLayout={(e) => {
          viewport.set(e.bounds.size.height);
          below.viewport(e.bounds.size.height);
        }}
        onScroll={(e) => {
          offset = e.offset.y;
          contentHeight = e.contentSize.height;
          below.scrolled(e);
        }}
        contentStyle={{ paddingHorizontal: inset(), paddingTop: inset(), paddingBottom: scaled(32) }}
      >
        {/* Header, notes and cards 8pt apart: one block above the message. */}
        <View class="gap-2" onLayout={(e) => below.content(e.bounds.size.height + inset() + scaled(32))}>
          {/* A conversation: its earlier messages collapsed above the open one. */}
          <ConversationTitle />
          <ConversationCards side="before" />
          <If when={reader.summary()}>
            {(s) => (
              <Header
                summary={s()}
                width={bodyWidth()}
                note={(text) => app.setNotice(text)}
                onStar={() => starOpen()}
                onContinueDraft={() => reader.compose("draft")}
              />
            )}
          </If>
          <If when={!reader.summary() && reader.error() !== ""}>
            <View testID="reader-member-error" class={cx("flex-row items-center gap-3 rounded-lg border px-3 py-2", LINE.divider)}>
              <Icon name="error" size={16} label="" class="text-danger" />
              <Text class={cx(TEXT.body, "flex-1")}>{reader.error() + (reader.error() === NOT_DOWNLOADED ? ". It opens once you're back online." : ". The message may have moved, or the connection dropped.")}</Text>
              <Button label="Try again" onPress={() => reader.retry()} />
            </View>
          </If>
          <If when={notices().length > 0}>
            <NoticeStack items={notices()} testID="reader-notices" />
          </If>
          <If when={reader.invite()}>
            {(found) => (
              <InviteCard
                invite={found()}
                response={reader.response()}
                canRespond={reader.canRespond()}
                sending={reader.rsvpSending() || reader.calendarState().busy}
                calendarState={reader.calendarState()}
                onSaveCalendar={() => reader.retryCalendar()}
                fallbackAvailable={reader.rsvpFallback()}
                calendarUrl={reader.calendarUrl()}
                onRespond={(answer) => void reader.rsvp(answer)}
                onMailOnly={(answer) => void reader.rsvp(answer, true)}
                onOpen={(url) => void reader.openLink(url, confirmLink)}
              />
            )}
          </If>
          <If when={reader.suggestions().length > 0}>
            <SuggestionsCard
              suggestions={reader.suggestions()}
              onAdd={(s) => reader.onAddSuggestion?.(s)}
              onDismiss={(key) => reader.onDismissSuggestion?.(key)}
            />
          </If>
          <If when={reader.painted()} else={<If when={reader.error() === ""}><Patient><ReaderSkeleton testID="reader-body-skeleton" /></Patient></If>}>
            {/* Cards above the body: the body starts 16pt below (the column's gap and this). */}
            <View class={sizedBox("pt-2", "pt", 8)}>
              <Body width={bodyWidth()} onLink={onLink} />
            </View>
          </If>
          <Attachments onOpen={openAttachment} />
          <ConversationCards side="after" />
          <If when={reader.threadDrafts().length > 0}>
            <ThreadDraftsCard drafts={reader.threadDrafts()} onContinue={(id) => reader.continueThreadDraft(id)} />
          </If>
        </View>
      </Scroll>
      <ScrollFoot show={below.more()} fill="background" testID="reader-scroll-foot" />
      </View>
      {/* An answer being written sits here, under the message it answers,
          in place of the action bar: the message stays readable above it. */}
      <If when={app.composing() && dock.docked()} else={
        <Footer compact={compact()} width={width()} inset={Math.max(0, inset() - scaled(7))} />
      }>
        <View testID="reader-docked-compose" class={cx("border-t", LINE.divider)} style={{ height: Math.max(scaled(300), Math.round(paneH() * 0.58)) }}>
          {dock.surface()}
        </View>
      </If>
    </View>
  );
}

/** Star or unstar the message on screen, from its own flags: along a
 * conversation it can be a message the list has no row for. */
function starOpen(): boolean {
  const s = untracked(() => reader.summary());
  const id = untracked(() => reader.id());
  if (!s || id === "") return false;
  const on = s.starred !== true;
  const selected = untracked(() => app.selectedId());
  const member = listStore.rowFor(selected)?.thread?.memberIds.includes(id);
  if (member) return listStore.act(on ? "star" : "unstar", [selected], { starMember: id });
  const done = listStore.act(on ? "star" : "unstar", [id]);
  if (done && !listStore.rowFor(id)) reader.noteStarred(on);
  return done;
}
listSlots.setReaderStar(starOpen);

export interface ReaderProps {
  /** Set when the reader stands alone in a one-column window (the shell's
   * compact layout): a Back button at its top returns to the list. Escape
   * does the same, through the shell's keys. */
  onBack?: () => void;
}

export function Reader(props: ReaderProps = {}) {
  useReader();
  registerReaderAssistant();
  useEventSuggestions();
  registerCommand("zoomIn", () => readerPrefs.zoomBy(0.1));
  registerCommand("zoomOut", () => readerPrefs.zoomBy(-0.1));
  registerCommand("zoomReset", () => readerPrefs.resetZoom());
  const state = computed<"blank" | "loading" | "error" | "message">(() => {
    if (reader.id() === "") return "blank";
    if (reader.summary()) return "message";
    // Along a conversation a message that fails stays among its cards, so the
    // others are still a press away.
    if (reader.conversation().length > 0) return "message";
    if (reader.error() !== "") return "error";
    return "loading";
  });
  return (
    <View testID="reader" class="flex-1 bg-background">
      <If when={!!props.onBack && state() !== "blank"}>
        <ActionBar label="Navigation" edge="top" testID="reader-backbar">
          <ToolButton testID="reader-back" label="Back" icon="back" shortcut="esc" onPress={() => props.onBack?.()} />
        </ActionBar>
      </If>
      <If when={state() === "blank"}>
        <BlankSlate />
      </If>
      <If when={state() === "loading"}>
        <View class="flex-1 p-6">
          <Patient><ReaderSkeleton testID="reader-skeleton" /></Patient>
        </View>
      </If>
      <If when={state() === "error"}>
        <EmptyPane
          instant
          testID="reader-error"
          title={reader.error()}
          description={reader.error() === NOT_DOWNLOADED
            ? "You're offline. It opens once this computer reaches the server, or when the download gets to it."
            : "The message may have moved, or the connection dropped."}
          icon="error"
          tone="danger"
          actions={<Button label="Try again" onPress={() => reader.retry()} />}
        />
      </If>
      <If when={state() === "message"}>
        <Message />
      </If>
      <ImageViewer />
    </View>
  );
}
