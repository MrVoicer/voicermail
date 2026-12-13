// The general sections of Settings: version and diagnosis, appearance, reading,
// notifications, writing's undo window, AI, keyboard and the Google client.
// Port of components/SettingsPage.qml, BackendSetup.qml and AiSettings.qml.
import { appInfo, cleanup, signal, Text, View } from "nsh";
import { MailClient } from "omamail-native";
import { app } from "../../app/store";
import { prefs, type ListDensity, type MarkRead, type ReadingPane } from "../../app/prefs";
import { AGENTS } from "../../mail/agent/options";
import * as Google from "../../mail/providers/google";
import { Button, Checkbox, cx, Switch, Hint, SettingRow, Input, SegmentedControl, Select, Stepper, TEXT, toast, scaled, actionInset } from "../../ui";
import { diagnose } from "../assistant";
import { googleClient } from "../accounts/flows";
import { accountsStore } from "../../mail/accounts-store";
import * as Model from "./model";
import { settings } from "./store";

// ---------------------------------------------------------------- general

/** The app's version and updates, and the diagnosis report. The mail library
 * runs in process, so there is no separate backend to report on. */
export function GeneralSection() {
  const diagnosing = signal(false);

  async function runDiagnosis() {
    diagnosing.set(true);
    const notice = await diagnose();
    diagnosing.set(false);
    toast({ title: notice });
  }

  return (
    <View>
      <SettingRow title="Version" description="Updates come from rebuilding Voicermail.">
        {/* One control group: under the words on a narrow page, the number stays beside its button. */}
        <View class="flex-row items-center gap-6">
          <Text testID="settings-version-label" class={cx(TEXT.caption, TEXT.figures)}>
            {appInfo().version ?? "unknown"}
          </Text>
        </View>
      </SettingRow>
      <SettingRow
        title="Diagnose"
        description="A report with no addresses or message text, for your AI agent."
      >
        <View style={{ marginRight: -actionInset() }}>{/* a quiet button's text on the row's right edge */}
          <Button
            testID="settings-diagnose"
            size="small"
            action
            label="Diagnose with AI…"
            loading={diagnosing()}
            disabled={diagnosing()}
            onPress={() => void runDiagnosis()}
          />
        </View>
      </SettingRow>
    </View>
  );
}

// ---------------------------------------------------------------- appearance

export function AppearanceSection() {
  return (
    <SettingRow
      title="Theme"
      description="System follows light or dark mode. Omarchy follows your desktop."
      testID="settings-theme"
    >
      <SegmentedControl
        label="Theme"
        options={Model.APPEARANCE.map((value) => ({ value, label: value }))}
        value={settings.appearance()}
        onChange={(value) => settings.setAppearance(value)}
      />
    </SettingRow>
  );
}

/** Interface font: the system's sans (what the desktop chose for reading), or the theme's mono throughout. */
export function InterfaceFontSection() {
  return (
    <SettingRow
      title="Interface font"
      description="Mono uses the theme's monospace font; messages stay in sans."
      testID="settings-interface-font"
    >
      <SegmentedControl
        label="Interface font"
        options={Model.INTERFACE_FONTS.map((value) => ({ value, label: value }))}
        value={settings.interfaceFont()}
        onChange={(value) => settings.setInterfaceFont(value)}
      />
    </SettingRow>
  );
}

/** The sans typeface, each name drawn in its own face. */
export function TypefaceSection() {
  return (
    <SettingRow
      title="Typeface"
      description={settings.interfaceFont() === "Mono" ? "The typeface messages are set in." : "The interface's and messages' typeface."}
      testID="settings-typeface"
    >
      <Select
        testID="settings-typeface-select"
        accessibilityLabel="Typeface"
        items={Model.TYPEFACES.map((value) => ({ value, label: value }))}
        value={settings.typeface()}
        onChange={(e) => settings.setTypeface(e.value as Model.Typeface)}
      />
    </SettingRow>
  );
}

// ---------------------------------------------------------------- reading

/**
 * An on / off setting as a row like every other: its name and what it means
 * on the left, a switch on the right (it takes effect at once), so labels and
 * controls keep the page's two spines. The switch is named by the title.
 */
function CheckRow(props: {
  testID: string;
  title: string;
  description: string;
  checked: boolean;
  onChange: (event: { checked: boolean }) => void;
}) {
  return (
    <SettingRow title={props.title} description={props.description} testID={props.testID + "-row"} compact>
      <Switch
        testID={props.testID}
        label=""
        accessibilityLabel={props.title}
        checked={props.checked}
        onChange={(e) => props.onChange(e)}
      />
    </SettingRow>
  );
}

const BODY_MODES = [
  { value: "reader" as const, label: "Reader" },
  { value: "original" as const, label: "Original" },
  { value: "plain" as const, label: "Plain text" },
];

export function ReadingSection() {
  const zoomPercent = () => Math.round(settings.bodyZoom() * 100);
  return (
    <View>
      <SettingRow
        title="Reading pane"
        description="Where a message opens: beside the list, below it, or in its place."
        testID="settings-reading-pane"
      >
        <SegmentedControl
          label="Reading pane"
          options={[{ value: "right", label: "Right" }, { value: "below", label: "Below" }, { value: "off", label: "Off" }]}
          value={prefs.readingPane()}
          onChange={(value) => prefs.setReadingPane(value as ReadingPane)}
        />
      </SettingRow>
      <SettingRow
        title="Message list"
        description="Comfortable shows the sender, subject and preview; Compact fits one message to a line."
        testID="settings-list-density"
      >
        <SegmentedControl
          label="Message list"
          options={[{ value: "comfortable", label: "Comfortable" }, { value: "compact", label: "Compact" }]}
          value={prefs.listDensity()}
          onChange={(value) => prefs.setListDensity(value as ListDensity)}
        />
      </SettingRow>
      <CheckRow
        testID="settings-group-conversations"
        title="Group messages into conversations"
        description="A conversation is one row in the list, and its messages read together. Gmail mailboxes for now."
        checked={prefs.groupConversations()}
        onChange={(e) => prefs.setGroupConversations(e.checked)}
      />
      <SettingRow
        title="Mark as read"
        description="When an opened message stops counting as unread. After 2 seconds lets you glance at one and move on."
        testID="settings-mark-read"
      >
        <SegmentedControl
          label="Mark as read"
          options={[{ value: "open", label: "When opened" }, { value: "delay", label: "After 2 seconds" }, { value: "manual", label: "Manually" }]}
          value={prefs.markRead()}
          onChange={(value) => prefs.setMarkRead(value as MarkRead)}
        />
      </SettingRow>
      <SettingRow
        title="Show messages as"
        description="Reader simplifies a message; Original keeps the sender's layout."
      >
        <SegmentedControl
          label="Show messages as"
          options={BODY_MODES}
          value={settings.bodyMode()}
          onChange={(value) => settings.setBodyMode(value)}
        />
      </SettingRow>
      <SettingRow title="Text size" description="Message text only; the interface is unaffected.">
        <View class="flex-row items-center gap-2">
          <Stepper
            testID="settings-body-zoom"
            name="Text size"
            value={zoomPercent() + "%"}
            onStep={(dir) => settings.setBodyZoom(Model.zoomAfterStep(settings.bodyZoom(), dir * 0.1))}
          />
          {/* Only where there is something to reset (a disabled one is a ghost box). */}
          <If when={zoomPercent() !== 100}>
            <View style={{ marginRight: -actionInset() }}>{/* a quiet button's text on the row's right edge */}
              <Button
                size="small"
                action
                label="Reset"
                onPress={() => settings.resetBodyZoom()}
              />
            </View>
          </If>
        </View>
      </SettingRow>
      <CheckRow
        testID="settings-always-render-heavy"
        title="Always render heavy messages"
        description="Renders it directly; a heavy layout can stall the app"
        checked={settings.alwaysRenderHeavyMessages()}
        onChange={(e) => settings.setAlwaysRenderHeavy(e.checked)}
      />
      <SettingRow title="Message direction" description="Auto reads it from the message's text.">
        <SegmentedControl
          label="Message direction"
          options={Model.DIRECTION.map((value) => ({ value, label: value }))}
          value={settings.contentDirection()}
          onChange={(value) => settings.set("contentDirection", value)}
        />
      </SettingRow>
      <CheckRow
        testID="settings-suggest-events"
        title="Suggest calendar events from mail"
        description="Your AI agent reads a person's message that names a time, once, when opened (this spends tokens). Lists are skipped; nothing is saved until you Add."
        checked={settings.suggestEvents()}
        onChange={(e) => settings.set("suggestEvents", e.checked)}
      />
    </View>
  );
}

// ---------------------------------------------------------------- notifications

export function NotificationsSection() {
  return (
    <CheckRow
      testID="settings-notify-new-mail"
      title="New mail notifications"
      description="Send a desktop notification when new mail arrives in your inbox"
      checked={settings.notifyNewMail()}
      onChange={(e) => settings.setNotifyNewMail(e.checked)}
    />
  );
}

// ---------------------------------------------------------------- writing: undo send

export function UndoSendRow() {
  return (
    <SettingRow
      title="Undo send window"
      description="A pause before delivery, to undo with Alt+Z. 0 sends at once."
    >
      <View>
        <Stepper
          testID="settings-undo-send"
          name="Undo send window, seconds"
          value={settings.undoSendSeconds() + " s"}
          onStep={(dir) => settings.set("undoSendSeconds", Model.normalizeUndoSend(settings.undoSendSeconds() + dir))}
        />
      </View>
    </SettingRow>
  );
}

// ---------------------------------------------------------------- AI

export function AiSection() {
  const model = signal(settings.aiModel());
  const error = signal("");
  function saveModel() {
    if (settings.setModel(model())) error.set("");
    else error.set("Use a model ID without spaces or control characters (up to 200 characters).");
  }
  return (
    <View>
      <SettingRow title="Agent">
        <Select
          testID="settings-ai-agent"
          accessibilityLabel="Agent"
          items={AGENTS.map((label) => ({ value: label, label }))}
          value={settings.aiAgent()}
          onChange={(e) => settings.setAgent(e.value)}
        />
      </SettingRow>
      <SettingRow title="Model (optional)" stacked>
        <Input
          testID="settings-ai-model"
          value={model()}
          placeholder="Agent default"
          accessibilityLabel="Model"
          invalid={error() !== ""}
          onChange={(e) => model.set(e.value)}
          onSubmit={() => saveModel()}
        />
        <View class="flex-row">
          <Button size="small" label="Save model" disabled={model().trim() === settings.aiModel()} onPress={() => saveModel()} />
        </View>
        <Hint
          tone={error() !== "" ? "danger" : "default"}
          text={
            error() ||
            "System default follows Omarchy. Leave the model blank to use the agent's default. OpenCode takes provider/model or provider/model#variant; Codex and Claude take model names. Changing the agent or model starts fresh chats. Previous chats remain read-only in History."
          }
        />
      </SettingRow>
    </View>
  );
}

// ---------------------------------------------------------- default mail client

/** Linux only (omamail-native MailClient): elsewhere the desktop owns the choice, and the section is not shown. */
export function mailClientSupported(): boolean {
  try {
    return MailClient.status() !== "unsupported";
  } catch {
    return false;
  }
}

const MAIL_CLIENT_ERRORS: Record<string, string> = {
  mailto_entry_failed: "Voicermail's mailto: entry could not be written to the applications folder",
  mailto_default_failed: "xdg-mime could not make Voicermail the mailto: handler",
  bindings_unreadable: "The Hyprland bindings file could not be read",
  bindings_unwritable: "The Hyprland bindings file could not be changed",
  bindings_too_large: "The Hyprland bindings file is too large to change",
};

/**
 * Whether mailto: links and SUPER+SHIFT+E open Omamail (SettingsPage.qml's
 * default mail client row). Asked when the section opens, because either
 * half can change behind the window's back.
 */
export function MailClientSection() {
  const state = signal("");
  const busy = signal(false);
  const error = signal("");
  function refresh() {
    try {
      state.set(MailClient.status());
    } catch {
      state.set("not-default");
    }
  }
  refresh();
  const isDefault = () => state() === "default";
  function toggle() {
    if (busy() || state() === "") return;
    busy.set(true);
    error.set("");
    try {
      const said = MailClient.setDefault(!isDefault());
      toast({ title: said, kind: "success" });
    } catch (failure) {
      const code = failure instanceof Error ? failure.message : String(failure);
      error.set(MAIL_CLIENT_ERRORS[code] ?? "Could not change the default mail client");
    }
    busy.set(false);
    refresh();
  }
  return (
    <View class="gap-2">
      <SettingRow
        testID="settings-mail-client"
        title={isDefault() ? "Voicermail is the default mail client" : "Set up Voicermail as the default mail client"}
        description="For mailto: links and SUPER+SHIFT+E."
      >
        <View style={{ marginRight: -actionInset() }}>{/* a quiet button's text on the row's right edge */}
          <Button
            testID="settings-mail-client-toggle"
            size="small"
            action
            label={isDefault() ? "Undo" : "Set as default"}
            accessibilityLabel={
              isDefault()
                ? "Give SUPER+SHIFT+E back to Omarchy's own email binding"
                : "Make Voicermail open mailto: links and SUPER+SHIFT+E"
            }
            loading={busy()}
            disabled={busy() || state() === ""}
            onPress={toggle}
          />
        </View>
      </SettingRow>
      <If when={error() !== ""}>
        <Hint tone="danger" text={error()} />
      </If>
    </View>
  );
}

// ---------------------------------------------------------------- keyboard

export function KeyboardSection() {
  return (
    <SettingRow title="Keyboard shortcuts" description="Every action has a key. Press ? anywhere to see them.">
      <Button testID="settings-shortcuts" size="small" label="Show shortcuts…" onPress={() => app.push("help")} />
    </SettingRow>
  );
}

// ---------------------------------------------------------------- the Google client

/**
 * The Google client's setup: on the Gmail mailbox's setup page, or a new
 * Gmail draft's when there is none. Opened from the OAuth client section and,
 * as in Qt's openClientSetup, from the calendars' "Advanced Google setup…".
 */
export function openGoogleClientSetup() {
  const gmail = accountsStore.accounts().find((a) => a.provider === "gmail" && a.id);
  if (gmail) {
    app.push("setup", { provider: "gmail", accountId: gmail.id });
    return;
  }
  accountsStore.addDraft("gmail");
  app.push("setup", { provider: "gmail", draft: true });
}

export function GoogleClientSection() {
  const configured = signal(false);
  let live = true;
  cleanup(() => (live = false));
  void googleClient("").then((found) => live && configured.set(Google.isConfigured(found.client)));

  return (
    <SettingRow
      title={configured() ? "Google client configured" : "Google client setup required"}
      description="Advanced setup · shared by Gmail and Google Calendar accounts"
    >
      <Button testID="settings-google-client" size="small" label={configured() ? "Change…" : "Set up…"} onPress={() => openGoogleClientSetup()} />
    </SettingRow>
  );
}
