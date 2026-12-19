// The header: the app's name and menu, the search field centred on the
// window, and the mailbox's own actions (check mail, compose). The sidebar
// toggle sits beside the menu, as in Qt's header. Port of
// App.qml's `header`. Hidden while composing: the draft has its own bar.
import { cleanup, signal, Text, View, type JSX } from "nsh";
import { app } from "../app/store";
import { hasCommand, keyReport, runCommand } from "../keys/commands";
import { Button, cx, LINE, MenuButton, MenuItem, MenuLabel, MenuSeparator, touchUI, scaled, sizedBox, TEXT, TitleBar, ToolButton, Tooltip, TYPE, uiScale } from "../ui";
import { LIST_DENSITIES, prefs, READING_PANES, type ListDensity, type ReadingPane } from "../app/prefs";
import { AppMenu } from "./AppMenu";
import { listSlots } from "../app/listSlots";
import type { Mode } from "./layout";
import { releaseSearchFocus, SearchBar } from "./SearchBar";
import { askAboutCurrentLabel, assistant, canAskAboutCurrent } from "../features/assistant";

export interface HeaderProps {
  mode: Mode;
  canQuit: boolean;
  onQuit: () => void;
  /** The open mailbox's name for the breadcrumb ("Inbox", a label's leaf).
   * Given by the shell, so the header itself never loads the mailbox store. */
  mailbox?: () => string;
  /** Where the message list starts (the sidebar's width, its divider
   * included), 0 without a sidebar: the search sits over the list it filters. */
  listStart?: () => number;
}

const height = signal(0);

/** The header's height in base-14 points (unscaled), 0 while it is not shown:
 * what panels over the window leave uncovered (the shortcut sheet). */
export function headerHeight(): number {
  return height() / uiScale();
}

// STOPGAP (SearchBar.tsx releaseSearchFocus; remove with it): on macOS a
// press in the title bar's area is lost while the search field has the
// focus. The pointer coming over one of the header's buttons (each button,
// not the gaps between them), or a touch on one, releases the field first;
// releaseSearchFocus does nothing unless the field holds the focus.
function ReleasesSearch(props: { children: JSX.Element }) {
  return (
    <View onMouseEnter={() => releaseSearchFocus()} onTouchStartCapture={() => releaseSearchFocus()}>
      {props.children}
    </View>
  );
}

/** Where the window is, Folio's way: "Voicermail / Inbox", the place bright, the root muted and a way home. */
function Breadcrumb(props: { compact: boolean; mailbox?: () => string }) {
  const place = () => {
    if (app.showPage()) return app.navPage().kind === "settings" ? "Settings" : "Add a mailbox";
    if (app.calendarVisible()) return "Calendar";
    return app.accounts().length > 0 ? props.mailbox?.() ?? "" : "";
  };
  const home = () => app.showPage() && app.nav().length > 1;
  return (
    <View testID="header-breadcrumb" class="flex-row items-center gap-2 min-w-0 shrink" role="header">
      <If when={!props.compact}>
        <View
          testID="header-home"
          role={home() ? "button" : undefined}
          focusable={home()}
          accessibilityLabel={home() ? "Back to mail" : "Voicermail"}
          onPress={() => {
            if (home()) app.back();
          }}
          class="group"
        >
          <Text class={cx(TYPE.md, "text-text-secondary", home() ? "group-hover:text-foreground" : "")}>Voicermail</Text>
        </View>
        <If when={place() !== ""}>
          <Text class={cx(TYPE.md, "text-text-faint")}>/</Text>
        </If>
      </If>
      <Text testID="header-place" class={cx(TYPE.md, "text-bright font-semibold line-clamp-1 min-w-0")}>{place()}</Text>
    </View>
  );
}

export function Header(props: HeaderProps) {
  const wide = () => props.mode !== "compact";
  // Over the list it filters: the field's box on the list rows' selection
  // fill (7pt inside the column), box on box. Without a sidebar, centred.
  const listStart = () => (wide() && mailTools() ? props.listStart?.() ?? 0 : 0);
  cleanup(() => height.set(0));
  const mailTools = () => !app.showPage() && !app.composing() && !app.calendarVisible();
  const ready = () => app.accounts().length > 0;
  const loading = () => keyReport().listLoading === true;
  return (
    <View onLayout={(e) => height.set(e.bounds.size.height)}>
    <TitleBar title={null} class={cx(sizedBox("h-11", "h", 44), LINE.divider)}>
      <View class={cx("flex-1 flex-row items-center gap-3")}>
        {/* Folio's one left spine: the menu glyph on the sidebar icons' axis
            (2.5pt left of the bar's inset) and "Voicermail" on the sidebar
            labels' edge (41pt in), so header and sidebar share both lines. */}
        <View class={cx("flex-row items-center min-w-0", wide() && listStart() === 0 ? "flex-1 basis-0" : "")}
          style={listStart() > 0 ? { marginLeft: -scaled(3.6), width: listStart() + scaled(7) - scaled(12) - scaled(12) + scaled(3.6) } : { marginLeft: -scaled(3.6) }}>
          {/* One column with a message open: the way back to the list takes
              the menu's place, instead of a bar of its own over the reader. */}
          <If
            when={(props.mode === "compact" || prefs.readingPane() === "off") && app.readerOpen() && !app.showPage() && !app.calendarVisible()}
            else={
              <ReleasesSearch>
                <AppMenu canQuit={props.canQuit} onQuit={props.onQuit} />
              </ReleasesSearch>
            }
          >
            <ToolButton testID="reader-back" label="Back" icon="back" iconOnly shortcut="esc" onPress={() => app.back()} />
          </If>
          <View style={{ marginLeft: scaled(3.1) }} class="min-w-0 shrink">
            <Breadcrumb compact={props.mode === "compact"} mailbox={props.mailbox} />
          </View>
        </View>
        {/* Wide: the search sits on the window's centre line (the two sides
            share the rest equally), wherever the breadcrumb ends. */}
        <View class={cx("flex-row justify-center", wide() ? "" : "flex-1")} style={wide() ? { flexBasis: scaled(340), flexShrink: 1, flexGrow: 0 } : undefined}>
          <If when={mailTools()}>
            <View class={"w-full " + sizedBox("max-w-[340px]", "max-w", 340) + " " + sizedBox("min-w-[120px]", "min-w", 120)}>
              <SearchBar />
            </View>
          </If>
        </View>
        <If when={wide() && !mailTools()}>
          <View class="flex-1 basis-0" />
        </If>
        <If when={mailTools()}>
          <View class={cx("flex-row items-center justify-end gap-2", wide() ? "flex-1 basis-0" : "", listStart() > 0 ? "grow" : "")}>
            {/* A message in the list's place: where it sits in the list, and
                the next and previous without going back (j and k too). */}
            <If when={(props.mode === "compact" || prefs.readingPane() === "off") && app.readerOpen() && !app.showPage() && !app.calendarVisible()}>
              {listSlots.position()}
            </If>
            <ReleasesSearch>
              <ToolButton
                icon="refresh"
                iconOnly
                label={loading() ? "Checking for mail" : "Check mail"}
                loading={loading()}
                disabled={!ready() || loading() || !hasCommand("refresh")}
                shortcut="f5"
                onPress={() => runCommand("refresh")}
              />
            </ReleasesSearch>
            {/* The reading pane, as Gmail's split menu: only where there is
                room for two panes (a narrow window is always one at a time). */}
            <If when={wide() && !app.calendarVisible()}>
              <ReleasesSearch>
                <ReadingPaneMenu />
              </ReleasesSearch>
            </If>
            {/* The AI dock about what is open: the message, or the ticked
                rows (Alt+G). Off until there is one to ask about; absent
                where no AI runs. */}
            <If when={hasCommand("askAgent") && assistant.available()}>
              <ReleasesSearch>
                <ToolButton
                  testID="header-ask-ai"
                  icon="sparkles"
                  iconOnly
                  label={askAboutCurrentLabel()}
                  disabled={!ready() || !canAskAboutCurrent()}
                  shortcut="alt-g"
                  onPress={() => runCommand("askAgent")}
                />
              </ReleasesSearch>
            </If>
            <ReleasesSearch>
              <Button
                label="Compose"
                icon="pencil"
                variant="ghost"
                size="medium"
                disabled={!ready()}
                tooltip={<Tooltip label="Compose" shortcut="c" />}
                onPress={() => {
                  if (!runCommand("compose")) app.openOverlay("compose");
                }}
              />
            </ReleasesSearch>
          </View>
        </If>
        <If when={!ready() && app.showPage()}>
          <Text class={TEXT.caption}>Add a mailbox to start</Text>
        </If>
      </View>
    </TitleBar>
    </View>
  );
}

export const PANE_LABEL: Record<ReadingPane, string> = { right: "Reader on the right", below: "Reader below", off: "No reader pane" };
const DENSITY_LABEL: Record<ListDensity, string> = { comfortable: "Comfortable", compact: "Compact: one line each" };
const PANE_ICON = { right: "paneRight", below: "paneBelow", off: "paneOff" } as const;

/** Where the message reads (the Reading pane setting), from the header. */
function ReadingPaneMenu() {
  return (
    <MenuButton testID="reading-pane" label={"Layout: " + PANE_LABEL[prefs.readingPane()] + ", " + (prefs.readingPane() === "off" ? "one-line" : DENSITY_LABEL[prefs.listDensity()].split(":")[0].toLowerCase()) + " list"} icon={PANE_ICON[prefs.readingPane()]} iconOnly align="end">
      <MenuLabel label="Reading pane" />
      <Each of={[...READING_PANES]} key={(p) => p}>
        {(pane) => (
          <MenuItem
            testID={"reading-pane-" + pane()}
            label={PANE_LABEL[pane()]}
            checked={prefs.readingPane() === pane()}
            closeOnSelect
            onSelect={() => prefs.setReadingPane(pane())}
          />
        )}
      </Each>
      {/* The list's rows beside where it reads: one line a message pairs
          with a pane below or none (the list then has the whole width). */}
      {/* With no pane the list is one line a message (as a full-width list
          reads); the choice is for a list beside or above the reader. */}
      <If when={!touchUI() && prefs.readingPane() !== "off"}>
        <MenuSeparator />
        <MenuLabel label="Message list" />
        <Each of={[...LIST_DENSITIES]} key={(d) => d}>
          {(density) => (
            <MenuItem
              testID={"list-density-" + density()}
              label={DENSITY_LABEL[density()]}
              checked={prefs.listDensity() === density()}
              closeOnSelect
              onSelect={() => prefs.setListDensity(density())}
            />
          )}
        </Each>
      </If>
    </MenuButton>
  );
}
