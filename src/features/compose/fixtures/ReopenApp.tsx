// A test entry for a saved draft reopened by its id alone, as the list's
// Continue editing and the reader open one. Its read and its file can be held,
// to act while they are in flight. The probe shows the draft id the last
// provider save and the last recovery record carried (empty: a new draft), and
// whether Send is open. Synthetic backend only.
//
// Each mailbox keeps its drafts the way IMAP does: a save appends a new copy
// and removes the draft it replaces from the mailbox the save went to. Both
// mailboxes start with a draft at the same id, as two IMAP folders can.
import { syntheticComposed, syntheticRecovery } from "./syntheticBackend";
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { app } from "../../../app/store";
import { defaultHost, setComposeHost } from "../../../mail/compose/host";
import { Button, Toaster } from "../../../ui";
import { compose, ComposeSurface, openCompose } from "..";
import { chooseFrom, update } from "../store";

const SAM = { id: "imap:sam@example.org", email: "sam@example.org", provider: "imap", label: "Sam" };
const JANE = { id: "jane@example.com", email: "jane@example.com", provider: "gmail", label: "Jane" };
const DRAFT_ID = "7:Drafts";
const FILE = { attachmentId: "a1", filename: "plan.pdf", mimeType: "application/pdf", size: 3 };
const NOTE = { filename: "notes.txt", mimeType: "text/plain", size: 5, data: "bm90ZXM=" };

const readHeld = signal(false);
const withFile = signal(false);
const saved = signal("none");
const drafts = signal<Record<string, string[]>>({ [SAM.id]: [DRAFT_ID], [JANE.id]: [DRAFT_ID] });
/** The message each attachment fetch read its part from. */
const fileFrom = signal<string[]>([]);
let nextUid = 8;
let holdSave = false;
let releaseSave = () => {};
let failSave = () => {};
let releaseRead = () => {};
let releaseFile = () => {};
let failFile = () => {};

setComposeHost({
  ...defaultHost,
  providerFor: (id) => (id === JANE.id ? "gmail" : "imap"),
  ownAddressFor: (id) => (id === JANE.id ? JANE.email : SAM.email),
  aliasesFor: (id) => [{ email: id === JANE.id ? JANE.email : SAM.email, displayName: id === JANE.id ? "Jane Doe" : "Sam Roe", isPrimary: true }],
  signatureFor: () => ({ text: "", html: "" }),
  identities: () => Promise.resolve([]),
  readMessage: async () => {
    if (readHeld()) await new Promise<void>((resolve) => (releaseRead = resolve));
    return {
      summary: {
        from: { name: "Sam Roe", email: SAM.email },
        to: [{ name: "Ann Lee", email: "ann@example.net" }],
        bcc: [{ name: "Bo Kim", email: "bo@example.net" }],
        replyTo: [{ name: "Team", email: "team@example.net" }],
        subject: "Saved subject",
      },
      body: "Saved body",
      attachments: withFile() ? [FILE] : [],
    };
  },
  attachment: async (_accountId: string, messageId: string) => {
    fileFrom.set([...fileFrom(), messageId]);
    await new Promise<void>((resolve, reject) => {
      releaseFile = resolve;
      failFile = () => reject(new Error("the server dropped it"));
    });
    return "UERG";
  },
  saveDraft: async (accountId, payload) => {
    const replaced = String(payload?.draftId ?? "");
    saved.set(replaced);
    if (holdSave) {
      holdSave = false;
      await new Promise<void>((resolve, reject) => {
        releaseSave = resolve;
        failSave = () => reject(new Error("offline"));
      });
    }
    const mine = (drafts()[accountId] ?? []).filter((id) => id !== replaced);
    drafts.set({ ...drafts(), [accountId]: [...mine, `${nextUid++}:Drafts`] });
    return {};
  },
});

function Harness() {
  return (
    <View class="flex-1 bg-background gap-1">
      <Text testID="probe">
        {`saved=[${saved()}] recovered=[${syntheticRecovery()?.draft?.sourceDraftId ?? "none"}] typed=${String(syntheticRecovery()?.draft?.body ?? "").endsWith(" and more")} loading=${compose.forwardLoading()} send=${compose.canSend()} files=${compose.draft().draftAttachments.map((f) => f.filename).join(",")}`}
      </Text>
      <Text>{`Recovery ${syntheticRecovery()?.draft?.subject ?? "-"} / ${(syntheticRecovery()?.parked ?? []).map((d: any) => d.subject).join(",") || "-"}`}</Text>
      <Text testID="file-from">{`fileFrom=[${fileFrom().join(",")}]`}</Text>
      <Text testID="mailboxes">{`sam=[${(drafts()[SAM.id] ?? []).join(",")}] jane=[${(drafts()[JANE.id] ?? []).join(",")}]`}</Text>
      <Text testID="composed">
        {`bcc=${String(syntheticComposed()?.bcc ?? "")} replyTo=${String(syntheticComposed()?.replyTo ?? "")} files=${(syntheticComposed()?.attachments ?? []).map((f: any) => `${f.filename}:${f.data ?? ""}`).join(",")}`}
      </Text>
      <View class="flex-row flex-wrap gap-1">
        <Button testID="load-accounts" label="Load accounts" onPress={() => app.setAccounts([SAM, JANE])} />
        <Button testID="hold-save" label="Hold save" onPress={() => { holdSave = true; }} />
        <Button testID="fail-save" label="Fail save" onPress={() => failSave()} />
        <Button testID="release-save" label="Release save" onPress={() => releaseSave()} />
        <Button testID="hold-read" label="Hold the read" onPress={() => readHeld.set(true)} />
        <Button testID="release-read" label="Release the read" onPress={() => releaseRead()} />
        <Button testID="with-file" label="Draft with a file" onPress={() => withFile.set(true)} />
        <Button testID="release-file" label="Release the file" onPress={() => releaseFile()} />
        <Button testID="fail-file" label="Fail the file" onPress={() => failFile()} />
        <Button testID="from-jane" label="Send from Jane" onPress={() => chooseFrom({ accountId: JANE.id, email: JANE.email, displayName: "Jane Doe" })} />
        <Button testID="attach-note" label="Attach a note" onPress={() => update({ draftAttachments: [...compose.draft().draftAttachments, NOTE] })} />
        <Button testID="forward-row" label="Forward from the list" onPress={() => openCompose({ accountId: SAM.id, replyTo: { accountId: SAM.id, messageId: "9", mode: "forward", summary: { subject: "Row subject", from: { name: "Sam Roe", email: SAM.email } } } })} />
        <Button testID="reply-row" label="Reply from the list" onPress={() => openCompose({ accountId: SAM.id, replyTo: { accountId: SAM.id, messageId: "9", mode: "reply", summary: { subject: "Row subject", from: { name: "Ann Lee", email: "ann@example.net" } } } })} />
        <Button testID="new-message" label="New message" onPress={() => openCompose({ accountId: SAM.id })} />
        <Button testID="select-other" label="Read another message" onPress={() => app.select("4")} />
        <Button testID="reopen" label="Continue editing" onPress={() => openCompose({ accountId: SAM.id, draftId: DRAFT_ID })} />
      </View>
      <View class="flex-1">
        <If when={app.composing()}>
          <ComposeSurface />
        </If>
      </View>
      <Toaster />
    </View>
  );
}

mount(() => <Window id="main" title="Omamail">{() => <Harness />}</Window>);
