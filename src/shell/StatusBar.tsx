// The status line (Visual language v2, after NsVim's): 28 tall on the muted
// well. At the left the sidebar's toggle, the ticked count and what is in
// flight; on the right either a notice or the keys useful from here as key
// caps. Port
// of App.qml's `statusBar`. A notice replaces the hints, because it is what
// the window most needs to say.
import { signal, Text, View } from "nsh";
import { app } from "../app/store";
import { hasCommand, keyReport, runCommand } from "../keys/commands";
import * as Keys from "../keys/keymap";
import { keyCaps } from "../keys/labels";
import { keyContext } from "../keys/router";
import { Button, cx, FILL, Kbd, LINE, sizedBox, StatusButton, TEXT, TYPE } from "../ui";
import { AccountMenu } from "./AccountMenu";
import { downloads } from "../features/reader/downloads";
import { active as offlineActive, startOffline, stateText } from "../mail/offline";

/** The status bar's line for downloaded mail: one account's state, or the
 * accounts' sum while several download ("" when none is busy). */
function offlineLine(): string {
  const busy = offlineActive();
  if (busy.length === 0) return "";
  if (busy.length === 1) return stateText(busy[0]);
  const downloading = busy.filter((s) => s.state === "downloading");
  if (downloading.length > 0 && downloading.every((s) => s.totalExact)) {
    const done = downloading.reduce((n, s) => n + s.downloaded, 0);
    const total = downloading.reduce((n, s) => n + s.total, 0);
    return "Downloading mail · " + done.toLocaleString("en-US") + " of " + total.toLocaleString("en-US");
  }
  return stateText(busy[0]) + " · " + busy.length + " mailboxes";
}
import type { Mode } from "./layout";

/** "3 selected", as the Qt bar said it. */
export function selectionStatus(count: number): string {
  return count === 1 ? "1 selected" : count + " selected";
}

export interface StatusBarProps {
  mode: Mode;
  /** The sidebar can be shown or hidden here (it has a pane in this layout). */
  sidebarToggle: boolean;
}

export function StatusBar(props: StatusBarProps) {
  startOffline();
  const hintsWidth = signal(0);
  const barWidth = signal(0);
  const leftWidth = signal(0);
  const report = () => keyReport();
  const notice = () => {
    if (app.notice() !== "") return app.notice();
    return report().lastError ?? "";
  };
  const isError = () => app.notice() === "" && (report().lastError ?? "") !== "";
  const hints = () => Keys.hintsFor(keyContext(), report().unavailable ?? [], app.cursorId() !== "" || app.checked().length > 0, report().actions ?? null)
    .map((h) => ({ caps: keyCaps(h.key), label: h.label }));
  // Hints are a nicety and the address a fact: they step off whole rather
  // than arrive cut in half.
  const hintsFit = () => barWidth() - leftWidth() - 24 >= hintsWidth();
  // Narrow, the first (how to move) and the last two (the way out and the key
  // action, or "? shortcuts"): still keyboard-first where the sidebar has gone.
  const shown = () => {
    const all = hints();
    return props.mode === "compact" && all.length > 3 ? [all[0], ...all.slice(-2)] : all;
  };
  const selecting = () => app.checked().length > 0 && !app.showPage() && !app.composing();
  return (
    <View
      testID="status-bar"
      class={cx(sizedBox("h-7", "h", 28), "flex-row items-center gap-2 border-t", sizedBox("pr-[23px]", "pr", 23), LINE.divider, FILL.inset)}
      onLayout={(e) => barWidth.set(e.bounds.size.width)}
    >
      {/* The sidebar's toggle at the window's corner (its one home), then
          what is ticked and what is in flight. The address is the sidebar's
          footer, so the line names it only where no sidebar shows. */}
      <View
        // The toggle's glyph on the sidebar icons' line (12 in); without a
        // sidebar, the address's text 12 in, as the hints are at the right.
        class={cx("flex-row items-center gap-2 shrink", props.sidebarToggle ? sizedBox("pl-[9.5px]", "pl", 9.5) : sizedBox("pl-[6px]", "pl", 6))} onLayout={(e) => leftWidth.set(e.bounds.size.width)}>
        <If when={props.sidebarToggle}>
          <StatusButton
            testID="status-sidebar-toggle"
            icon="sidebar"
            // The label says which way it goes; the sidebar shows whether it is out.
            label={app.sidebarCollapsed() ? "Show the sidebar" : "Hide the sidebar"}
            shortcut="["
            onPress={() => {
              if (!runCommand("toggleSidebar")) app.toggleSidebar();
            }}
          />
        </If>
        {/* No sidebar here to name the mailbox: the line does, in mail (a
            narrow window). A page or compose names its own context, so the
            line's left stays clear there rather than meaning a third thing. */}
        <If when={!props.sidebarToggle && !app.showPage() && app.overlay() !== "compose"}>
          <AccountMenu />
        </If>
        <If when={selecting()}>
          <Text testID="status-selection" class={cx(TEXT.captionStrong, "font-semibold")}>
            {selectionStatus(app.checked().length)}
          </Text>
        </If>
        {/* A Download all still going for a message not on screen: its
            progress, and a press back to that message. */}
        <If when={downloads.running() && downloads.running()!.readerId !== app.selectedId()}>
          <StatusButton
            testID="status-downloads"
            label="Go to the message whose attachments are saving"
            text={"Saving attachments · " + downloads.running()!.saved + " of " + downloads.running()!.ids.length}
            onPress={() => downloads.goTo(downloads.running()!)}
          />
        </If>
        {/* Keep mail on this computer: how far the download got, and a press to its settings. */}
        <If when={offlineLine() !== ""}>
          <StatusButton
            testID="status-offline"
            label="Downloaded mail settings"
            text={offlineLine()}
            onPress={() => app.push("settings", { section: "offline" })}
          />
        </If>
        <If when={(report().activity ?? "") !== "" && !app.showPage()}>
          <Text testID="status-activity" class={cx(TEXT.caption, sizedBox("max-w-[360px]", "max-w", 360), "line-clamp-1")}>
            {report().activity ?? ""}
          </Text>
        </If>
      </View>
      <View class="flex-1" />
      <If when={notice() !== ""}>
        <View class={cx("flex-row items-center gap-2 shrink")}>
          <Text
            testID="status-notice"
            class={cx(isError() ? TYPE.sm + " " + TEXT.danger : TEXT.caption, "line-clamp-1")}
            accessibilityLiveRegion="polite"
          >
            {isError() ? "Error: " + notice() : notice()}
          </Text>
          <If when={isError() && hasCommand("diagnoseError")}>
            <Button label="Diagnose with AI…" size="small" variant="ghost" onPress={() => runCommand("diagnoseError")} />
          </If>
        </View>
      </If>
      <If when={notice() === ""}>
        <View
          testID="status-key-hints"
          class={hintsFit() ? "opacity-100" : "opacity-0"}
          accessibilityElementsHidden={!hintsFit()}
          onLayout={(e) => hintsWidth.set(e.bounds.size.width)}
        >
          {/* One cap per key (⇧J ⇧K), not KeyHints' one cap per hint. */}
          <View class={cx("flex-row items-center gap-3")} accessibilityLabel="Keyboard shortcuts">
            <Each of={shown()} key={(h) => `${h.caps.join(" ")}\u0000${h.label}`}>
              {(hint) => (
                <View class={cx("flex-row items-center gap-1")}>
                  <Each of={hint().caps} key="index">{(cap) => <Kbd keys={cap()} size="compact" />}</Each>
                  <Text class={cx(TEXT.caption, "leading-none")}>{hint().label}</Text>
                </View>
              )}
            </Each>
          </View>
        </View>
      </If>
    </View>
  );
}
