// The message's attachments as cards, always in view under its body: a
// preview (a picture's miniature, else a tile naming the file's type), the
// name, the size, and Save. A press on a card opens the file: a
// picture in the viewer, anything else in its application.
//
// A miniature is drawn only from bytes the backend prepares out of the message
// it already downloaded: opening a message never fetches an attachment for a
// thumbnail. Larger files (> 4 MiB), formats the viewer cannot draw (HEIC) and
// messages whose download carries only part locators show a file-type tile.
import { cleanup, effect, Image, signal, Text, untracked, View } from "nsh";
import { actionInset, cx, FILL, Icon, RADIUS, scaled, SQUARE, TEXT, TYPE, ToolButton, Tooltip } from "../../ui";
import * as Images from "../../mail/message/images";
import { formatSize } from "../../mail/message/mime";
import { reader } from "./store";
import { downloads, shortPath, type FileState } from "./downloads";

/** A card's preview square: a picture's miniature (ids by its place among the
 * pictures, as the strip had them), else a tile naming the file's type. */
function Preview(props: { file: Images.Attachment; picture: number }) {
  const picture = signal("");
  const failed = signal(false);

  effect(() => {
    const file = props.file;
    let alive = true;
    cleanup(() => {
      alive = false;
    });
    untracked(() => {
      picture.set("");
      failed.set(false);
      if (props.picture < 0 || !Images.thumbnailable(file)) return;
      void reader.attachmentThumbnail(file).then((data) => {
        if (alive && data !== "") picture.set(data);
      });
    });
  });

  const name = () => String(props.file.filename || "attachment");
  const size = () => scaled(40);
  const id = (part: string) => (props.picture >= 0 ? `attachment-thumbnail-${part}${props.picture}` : undefined);

  return (
    <View
      testID={props.picture >= 0 ? "attachment-thumbnail-" + props.picture : undefined}
      class={cx("items-center justify-center overflow-hidden", RADIUS, "bg-surface")}
      style={{ width: size(), height: size() }}
    >
      <If
        when={picture() !== "" && !failed()}
        else={
          <View testID={id("type-")} class="items-center justify-center">
            <Text class={cx(TYPE.xs, "text-text-secondary font-medium tracking-[0.04em]")}>{Images.typeLabel(props.file)}</Text>
          </View>
        }
      >
        <Image
          testID={id("image-")}
          src={picture()}
          accessibilityLabel={name()}
          onError={() => failed.set(true)}
          style={{ width: size(), height: size() }}
          class="object-cover"
        />
      </If>
    </View>
  );
}

/** A card's state line: the size, then what a save is doing ("· Saved"). */
const STATE_WORD: Record<FileState, string> = { queued: "Waiting", saving: "Saving…", saved: "Saved", failed: "Not saved" };

function AttachmentCard(props: { file: Images.Attachment; picture: number; onOpen: (attachment: Images.Attachment) => void }) {
  const name = () => String(props.file.filename || "attachment");
  const id = () => String(props.file.attachmentId || "");
  const entry = () => downloads.fileState(reader.source(), id());
  const state = () => entry()?.state ?? null;
  const missing = signal(false);
  const sizeLine = () => {
    const size = formatSize(props.file.size);
    if (missing() && state() === "saved") return size + " · File no longer found";
    return state() ? size + " · " + STATE_WORD[state()!] : size;
  };
  const showInFolder = () => {
    const path = entry()?.path ?? "";
    if (path === "") return;
    if (downloads.showInFolder(path) === "missing") missing.set(true);
  };
  return (
    <View
      testID={"attachment-card-" + id()}
      role="button"
      focusable
      accessibilityLabel={"Open " + name()}
      tooltip={<Tooltip label={name()} />}
      onPress={() => props.onOpen(props.file)}
      // A filled panel, as the invitation card is (no box of its own); the
      // cards share each row and end on the reading column's right edge.
      class={cx("flex-row items-center gap-2.5 p-1.5 max-w-full", RADIUS, FILL.inset, FILL.hover, FILL.pressed, "cursor-pointer")}
      style={{ flexGrow: 1, flexBasis: scaled(240) }}
    >
      <Preview file={props.file} picture={props.picture} />
      <View class="flex-1 min-w-0 gap-0.5">
        <Text class={cx(TYPE.sm, "text-foreground font-medium line-clamp-1")}>{name()}</Text>
        {/* The size, and what a save did: never colour alone. */}
        <Text testID={"attachment-state-" + id()} class={cx(TEXT.caption, TEXT.secondary, TEXT.figures, "line-clamp-1")}>{sizeLine()}</Text>
      </View>
      {/* The trailing control says the state: Save; a clock while waiting; a
          spinner; a tick (Show in folder); Retry after a failure. */}
      <If when={state() === "saved" && !missing()} else={
        <If when={state() === "queued"} else={
          <ToolButton
            testID={"attachment-save-" + id()}
            label={state() === "failed" ? "Retry saving " + name() : state() === "saving" ? "Saving " + name() : missing() ? "Download " + name() + " again" : "Save " + name() + " to Downloads"}
            icon={state() === "failed" ? "refresh" : "download"}
            iconOnly
            loading={state() === "saving"}
            onPress={() => {
              missing.set(false);
              void reader.saveAttachment(props.file);
            }}
          />
        }>
          <View class={cx(SQUARE.medium, "items-center justify-center")} accessibilityLabel={name() + " is waiting to be saved"}>
            <Icon name="clock" size={14} class={TEXT.secondary} />
          </View>
        </If>
      }>
        <ToolButton
          testID={"attachment-saved-" + id()}
          label={"Saved · show " + name() + " in its folder"}
          icon="check"
          iconOnly
          selected
          onPress={showInFolder}
        />
      </If>
    </View>
  );
}

/** The caption's right: Download all; while saving, "3 of 10 saved" and
 * Cancel; then Open folder (or Retry for what failed). */
function BatchControl(props: { attachments: readonly Images.Attachment[]; subject: string }) {
  const batch = () => downloads.batch(reader.source());
  const total = () => props.attachments.length;
  const unsaved = () => (batch() ? batch()!.ids.length - batch()!.saved : total());
  return (
    <View class="flex-row items-center gap-1" style={{ marginRight: -actionInset() }}>
      <If when={batch()?.running} else={
        <If when={batch() && batch()!.folderPath !== "" && unsaved() === 0} else={
          <ToolButton
            testID="attachments-save-all"
            label={batch() && unsaved() > 0 && batch()!.saved > 0 ? "Save the other " + unsaved() : "Download all"}
            icon={batch() && unsaved() > 0 && batch()!.saved > 0 ? "refresh" : "download"}
            size="small"
            onPress={() => void reader.saveAllAttachments(props.attachments, props.subject)}
          />
        }>
          <ToolButton
            testID="attachments-open-folder"
            label="Open folder"
            icon="folder"
            size="small"
            onPress={() => downloads.openFolder(batch()!.folderPath)}
          />
        </If>
      }>
        <Text testID="attachments-progress" class={cx(TEXT.caption, TEXT.figures)} accessibilityLiveRegion="polite">
          {batch()!.saved + " of " + batch()!.ids.length + " saved"}
        </Text>
        <ToolButton testID="attachments-cancel" label="Cancel" size="small" onPress={() => downloads.cancel(reader.source())} />
      </If>
    </View>
  );
}

/** Under the caption once a batch has run, for the session: where the files
 * went, or what is left. */
function BatchSummary() {
  const batch = () => downloads.batch(reader.source());
  const where = () => (batch()?.folderPath ? shortPath(batch()!.folderPath) : "");
  const text = () => {
    const b = batch();
    if (!b || b.running) return "";
    const total = b.ids.length;
    if (b.saved === 0) return b.cancelled ? "Stopped before anything was saved" : "Could not save the attachments";
    if (b.saved === total) return (total === 1 ? "Saved 1 attachment" : "Saved all " + total + " attachments") + " to " + where();
    if (b.cancelled) return "Stopped · " + b.saved + " of " + total + " saved to " + where();
    return "Saved " + b.saved + " of " + total + " to " + where() + " · " + (total - b.saved) + " not saved";
  };
  return (
    <If when={text() !== ""}>
      <View testID="attachments-summary" class="flex-row items-center gap-1.5" accessibilityLiveRegion="polite">
        <If when={batch()!.saved === batch()!.ids.length}>
          <Icon name="check" size={14} class="text-primary" />
        </If>
        <Text class={cx(TEXT.caption, "flex-1 min-w-0 line-clamp-1")} tooltip={batch()?.folderPath || undefined}>{text()}</Text>
      </View>
    </If>
  );
}

/** Every attachment as a card, wrapping across the reading column, under a
 * caption that counts them. */
export function AttachmentCards(props: {
  attachments: readonly Images.Attachment[];
  onOpen: (attachment: Images.Attachment) => void;
  /** The message's subject: "Download all" names its folder after it. */
  subject?: string;
}) {
  const pictures = () => Images.thumbnailAttachments(props.attachments);
  const total = () => props.attachments.reduce((n, f) => n + (Math.floor(Number(f.size ?? 0)) || 0), 0);
  const count = () => props.attachments.length + (props.attachments.length === 1 ? " attachment" : " attachments");
  return (
    <View testID="attachments" class="gap-2">
      <View class="flex-row items-center gap-2">
        <Text class={cx(TEXT.section, "flex-1")}>{total() > 0 ? count() + " · " + formatSize(total()) : count()}</Text>
        {/* Two or more: all of them into one folder at once. */}
        <If when={props.attachments.length > 1}>
          <BatchControl attachments={props.attachments} subject={props.subject ?? ""} />
        </If>
      </View>
      <BatchSummary />
      <View testID="attachment-thumbnails" class="flex-row flex-wrap gap-2">
        <Each of={[...props.attachments]} key={(f, i) => String(f.attachmentId || i)}>
          {(file) => <AttachmentCard file={file()} picture={pictures().indexOf(file())} onOpen={props.onOpen} />}
        </Each>
      </View>
    </View>
  );
}
