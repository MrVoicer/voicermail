// Whole-app acceptance entry: the real Shell with every feature mounted, on
// synthetic accounts and data only. Every backend call is answered here
// (usePreviewBackend), window.json, settings, calendars.json and credentials
// stay in memory, compose and the assistant have their own synthetic callers,
// and launch links are off. Nothing reads or writes this machine's accounts,
// configuration or mail. Shot by wholeApp.test.tsx under --target macos.
//
// Screenshot keys (fixture only): mod+shift+l light (flexoki-light),
// mod+shift+d dark (tokyo-night), mod+shift+b base size 16, mod+shift+n 14,
// mod+shift+o shows m1's content in the reader, mod+shift+h back to the inbox,
// mod+shift+i / mod+shift+p switch to Ink / Paper, mod+shift+l / mod+shift+d to
// Omarchy's flexoki-light / tokyo-night, mod+shift+k asks a synthetic question through ui confirm(),
// mod+shift+f / mod+shift+g set the interface font to Mono / Sans.
import "../../features/compose/fixtures/syntheticBackend";
import "../../features/reader/fixtures/memory";
import { batch, keymap, mount, signal, Text } from "nsh";
import { Window } from "nsh/desktop";
import { prefs } from "../../app/prefs";
import { usePreviewBackend } from "../../backend/client";
import { startOffline } from "../../mail/offline";
import { previewMode } from "../../features/accounts/flows";
import { registerAssistantHost } from "../../features/assistant/host";
import { assistant } from "../../features/assistant/store";
import { compose, discard } from "../../features/compose/store";
import { app } from "../../app/store";
import { agentCapable, runner } from "../../features/assistant/service";
import { useMemoryCalendarConfig } from "../../features/calendar/controller";
import { FIXTURE_CALENDARS, FIXTURE_EVENTS } from "../../features/calendar/testing/fixture";
import { listStore } from "../../features/list/store";
import { seedMailboxPreview } from "../../features/mailbox/store";
import { ICS, previewResource } from "../../features/reader/fixtures/sample";
import { previewMessage } from "../../features/reader/store";
import { settings } from "../../features/settings/store";
import * as Calendar from "../../mail/message/calendar";
import { hydrateSummary, type Summary } from "../../mail/listModel";
import { defaultHost, setComposeHost } from "../../mail/compose/host";
import { confirm, Omarchy, setOmarchyFont, setThemeMode } from "../../ui";
import { startTheme } from "../../ui/theme";
import { Shell } from "../Shell";

const JANE = "jane@example.com";
const SAM = "imap:sam@example.org";

const REGISTRY = {
  version: 1,
  activeId: JANE,
  accounts: [
    { id: JANE, provider: "gmail", email: JANE, label: "Jane", senderName: "Jane Doe" },
    { id: SAM, provider: "imap", email: "sam@example.org", label: "",
      imap: { host: "imap.example.org", port: 993, smtpHost: "smtp.example.org", smtpPort: 465, username: "sam@example.org" } },
  ],
};

const NOW = Date.now();
const MIN = 60000;
function row(id: string, fields: Record<string, unknown>): Summary {
  return hydrateSummary({ id, labelIds: ["INBOX"], ...fields }, new Date(NOW));
}
// Read and unread, starred, a thread, a long subject, a bare address.
const ROWS: Summary[] = [
  row("m1", { from: { name: "Ada Lovelace", email: "ada@example.com" }, subject: "Notes on the analytical engine", snippet: "I have attached the corrected tables for the second section.", dateMs: NOW - 4 * MIN, unread: true,
    labelIds: ["INBOX", "L1", "L3"], attachmentCount: 3,
    attachments: [{ filename: "engine-tables.pdf", mimeType: "application/pdf" }, { filename: "figure-3.png", mimeType: "image/png" }, { filename: "notes.txt", mimeType: "text/plain" }] }),
  row("m2", { from: { name: "Grace Hopper" }, subject: "Compiler review on Thursday", snippet: "Can we move the review to the afternoon?", dateMs: NOW - 52 * MIN, starred: true,
    thread: { id: "t2", count: 3, unread: false, flagged: true, memberIds: ["m2b", "m2c", "m2"], members: [
      { id: "m2b", from: { name: "Grace Hopper", email: "grace@example.com" }, subject: "Compiler review", snippet: "Shall we review the compiler on Thursday morning?", dateMs: NOW - 26 * 60 * MIN, unread: false, starred: false, isSent: false, isDraft: false },
      { id: "m2c", from: { name: "Jane Doe", email: "jane@example.com" }, subject: "Re: Compiler review", snippet: "Thursday works. I'll book the room.", dateMs: NOW - 5 * 60 * MIN, unread: false, starred: false, isSent: true, isDraft: false },
      { id: "m2", from: { name: "Grace Hopper", email: "grace@example.com" }, subject: "Compiler review on Thursday", snippet: "Can we move the review to the afternoon?", dateMs: NOW - 52 * MIN, unread: false, starred: true, isSent: false, isDraft: false },
    ] } }),
  row("m3", { from: { name: "Katherine Johnson" }, subject: "Trajectory figures, a very long subject line that has to elide before the time", snippet: "", dateMs: NOW - 3 * 60 * MIN, unread: true }),
  row("m4", { from: { email: "billing@example.com" }, subject: "Your invoice is ready", snippet: "Invoice 2026-11 for the period ending November 30.", dateMs: NOW - 26 * 60 * MIN,
    labelIds: ["INBOX", "L3"], attachmentCount: 1, attachments: [{ filename: "invoice-2026-11.pdf", mimeType: "application/pdf" }] }),
  row("m5", { from: { name: "Margaret Hamilton" }, subject: "Re: priority display", snippet: "The alarms behaved exactly as designed.", dateMs: NOW - 4 * 24 * 60 * MIN, starred: true }),
  row("m6", { from: { name: "Radia Perlman" }, subject: "Spanning tree poem", snippet: "I think that I shall never see a graph more lovely than a tree.", dateMs: NOW - 40 * 24 * 60 * MIN }),
];

let offlineSam = {
  accountId: SAM, enabled: true, supported: true, state: "downloading", reason: null, downloaded: 1240, total: 8500, totalExact: true,
  failed: 0, bytesUsed: 482344960, budgetBytes: 10 * 1024 ** 3, retryAt: null, lastSyncedAt: null, sequence: 1,
};

// Most scenes intentionally exercise missing message bodies. The AI
// context tests opt into synthetic bodies for individual conversation cards.
let withBodies = false;
const contextRequests = signal<string[]>([]);

function answer(method: string, params: any): unknown {
  switch (method) {
    case "reader.open":
      if (!withBodies) return null;
      return { nativeSummary: { id: params.id, subject: "Opened " + params.id }, nativeContent: { body: { text: "Read " + params.id }, attachments: [] }, hasHtml: false };
    case "agent.context":
      contextRequests.set([...contextRequests(), params.accountId + "/" + params.ids.join(",") + "/" + params.summaries.map((s: any) => s.id).join(",")]);
      throw new Error("preview_offline");
    case "system.info":
      return { name: "omamail", version: "0.13.0", protocol: 1, apiVersion: 10, methods: [], capabilities: { agent: true } };
    case "accounts.read":
      return { revision: "whole-app", registry: REGISTRY };
    case "credentials.get":
      return { found: false };
    case "calendar.request":
      if (params?.operation === "list") return { status: 200, body: JSON.stringify({ items: FIXTURE_EVENTS }) };
      return { status: 200, body: JSON.stringify(FIXTURE_EVENTS.find((e) => e.id === params?.eventId) ?? FIXTURE_EVENTS[0]) };
    case "calendar.reminders":
      return { records: [], due: [] };
    case "contacts.suggest":
      return [{ name: "Ann Lee", email: "ann@example.net" }];
    // Keep mail on this computer: Sam's IMAP mailbox downloading, Jane's Gmail not yet supported.
    case "offline.status":
      return { accounts: [offlineSam, { ...offlineSam, accountId: JANE, supported: false, enabled: false, state: "disabled", downloaded: 0, total: 0, bytesUsed: 0 }] };
    case "offline.pause":
      offlineSam = { ...offlineSam, state: "paused", sequence: offlineSam.sequence + 1 };
      return offlineSam;
    case "offline.resume":
      offlineSam = { ...offlineSam, state: "downloading", sequence: offlineSam.sequence + 1 };
      return offlineSam;
    case "offline.configure":
      offlineSam = { ...offlineSam, enabled: params?.enabled === true, state: params?.enabled ? "downloading" : "disabled",
        budgetBytes: Number(params?.budgetBytes ?? offlineSam.budgetBytes), sequence: offlineSam.sequence + 1 };
      return offlineSam;
    case "offline.environment":
      return {};
    default:
      return null;
  }
}

// Cut off before anything mounts.
prefs.useMemory();
useMemoryCalendarConfig(FIXTURE_CALENDARS);
previewMode();
settings.preview();
usePreviewBackend(answer);
// Its preview backend answers downloaded mail's status.
startOffline();
listStore.preview({ [JANE]: ROWS, [SAM]: [] });
seedMailboxPreview({
  labels: {
    [JANE]: [
      { id: "INBOX", name: "INBOX", system: true, unread: 2 },
      { id: "L1", name: "Clients", unread: 3 },
      { id: "L2", name: "Clients/Northwind", unread: 1 },
      { id: "L3", name: "Receipts", unread: 0 },
      { id: "L4", name: "Travel", unread: 2 },
    ],
    [SAM]: [],
  },
});
setComposeHost({
  ...defaultHost,
  providerFor: () => "gmail",
  ownAddressFor: () => JANE,
  aliasesFor: () => [{ email: JANE, displayName: "Jane Doe", isPrimary: true }],
  signatureFor: () => ({ text: "", html: "" }),
  identities: async () => [{ accountId: JANE, email: JANE, displayName: "Jane Doe", isPrimary: true }],
  saveDraft: async () => ({}),
  attachment: async () => "",
});

// The assistant: one finished job on m1, answered by a fixed caller.
const JOB = "0123456789abcdef0123456789abcdef";
const now = Math.floor(Date.now() / 1000);
const job = {
  id: JOB, conversationId: JOB, accountId: JANE, messageId: "m1", state: "done", resultReady: true, canContinue: true,
  provider: "opencode", model: "", created: now, createdOrder: now * 1000000, subject: "Notes on the analytical engine", requestPreview: "Summarize",
};
const projection = {
  byMessage: { m1: job },
  byAccount: { [JANE]: { m1: job } },
  scopesByAccount: { [JANE]: { [JSON.stringify(["m1"])]: { job, history: [job], jobs: [job] } } },
};
runner.useCaller(async (method) => {
  if (method === "agent.jobsProjection") return projection;
  throw new Error("preview_offline");
});
runner.refresh = () => {};
runner.refreshAvailability = () => {
  batch(() => {
    runner.providerAvailable.set(true);
    runner.resolvedProvider.set("opencode");
  });
};
runner.show = (id: string) => {
  batch(() => {
    runner.shownId.set(id);
    runner.shownTranscript.set([
      { role: "user", text: "Summarize this message." },
      { role: "assistant", text: "**Summary.** Ada sends corrected tables for section two and asks for a review by Friday." },
    ] as any);
    runner.shownProposals.set([]);
  });
};
batch(() => {
  runner.apiVersion.set(10);
  runner.ready.set(true);
  runner.accountId.set(JANE);
  runner.jobs.set([job] as any);
  runner.byMessage.set(projection.byMessage as any);
  runner.byAccount.set(projection.byAccount as any);
  runner.scopesByAccount.set(projection.scopesByAccount as any);
  agentCapable.set(true);
});
registerAssistantHost({ hasAccount: (id) => id === JANE, composer: { routingChanged: () => false } });

/** Opens m1 (an HTML message with an invitation) in the reader. */
export function showMessage(): void {
  previewMessage("m1", previewResource(Calendar.invitationFrom(ICS, "REQUEST")));
}

/** The Omarchy mode with one of its palettes, applied once the mode has
 * switched (the mode's own effect runs first). */
function omarchyPalette(name: Parameters<typeof Omarchy.applyTheme>[0]): void {
  setThemeMode("omarchy");
  setTimeout(() => Omarchy.applyTheme(name), 0);
}

mount(() => {
  startTheme();
  omarchyPalette("tokyo-night");
  // Omarchy palettes, and Omamail's own Ink (dark) and Paper (light).
  keymap.bind("mod+shift+l", () => omarchyPalette("flexoki-light"), { when: "always" });
  keymap.bind("mod+shift+d", () => omarchyPalette("tokyo-night"), { when: "always" });
  keymap.bind("mod+shift+i", () => setThemeMode("dark"), { when: "always" });
  keymap.bind("mod+shift+p", () => setThemeMode("light"), { when: "always" });
  keymap.bind("mod+shift+b", () => setOmarchyFont({ family: null, baseSize: 16 }), { when: "always" });
  keymap.bind("mod+shift+n", () => setOmarchyFont({ family: null, baseSize: 14 }), { when: "always" });
  keymap.bind("mod+shift+r", () => { withBodies = true; }, { when: "always" });
  keymap.bind("mod+shift+u", () => app.openAccount(""), { when: "always" });
  keymap.bind("mod+shift+o", () => showMessage(), { when: "always" });
  // Interface font for the polish shots: mono (Folio) and the system's sans.
  keymap.bind("mod+shift+f", () => settings.setInterfaceFont("Mono"), { when: "always" });
  keymap.bind("mod+shift+g", () => settings.setInterfaceFont("Sans"), { when: "always" });
  // The Typeface setting: iA Writer Quattro S, then back to Inter.
  keymap.bind("mod+shift+q", () => settings.setTypeface("iA Writer Quattro S"), { when: "always" });
  keymap.bind("mod+shift+t", () => settings.setTypeface("Inter"), { when: "always" });
  // A synthetic question through ui's confirm(), to see where it asks.
  keymap.bind("mod+shift+k", () => {
    void confirm({ title: "Delete the synthetic draft?", actionLabel: "Delete", tone: "danger" });
  }, { when: "always" });
  // Back to the inbox from any scene, without Escape's "close the window".
  keymap.bind("mod+shift+h", () => {
    if (compose.opened()) discard();
    assistant.close();
    app.resetNav([{ kind: "list" } as any]);
  }, { when: "always" });
  return (
    <Window id="main" title="Omamail" defaultSize={{ width: 1280, height: 800 }}>
      {() => <>
        <Shell launchLinks={false} />
        <If when={contextRequests().length > 0}><Text>{"Context " + contextRequests().join(" ")}</Text></If>
      </>}
    </Window>
  );
});
