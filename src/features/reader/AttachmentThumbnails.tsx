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
import { actionInset, cx, FILL, RADIUS, scaled, TEXT, TYPE, ToolButton, Tooltip } from "../../ui";
import * as Images from "../../mail/message/images";
import { formatSize } from "../../mail/message/mime";
import { reader } from "./store";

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

function AttachmentCard(props: { file: Images.Attachment; picture: number; onOpen: (attachment: Images.Attachment) => void }) {
  const name = () => String(props.file.filename || "attachment");
  const id = () => String(props.file.attachmentId || "");
  return (
    <View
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
        {/* The size alone: the tile and the name already say the type. */}
        <Text class={cx(TEXT.caption, TEXT.secondary, TEXT.figures)}>{formatSize(props.file.size)}</Text>
      </View>
      <ToolButton
        label={reader.saving(id()) ? "Saving…" : "Save to Downloads"}
        icon="download"
        iconOnly
        loading={reader.saving(id())}
        onPress={() => void reader.saveAttachment(props.file)}
      />
    </View>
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
        {/* Two or more: all of them into Downloads at once. */}
        <If when={props.attachments.length > 1}>
          <View style={{ marginRight: -actionInset() }}>
            <ToolButton
              testID="attachments-save-all"
              label={reader.savingAll() ? "Saving…" : "Download all"}
              icon="download"
              size="small"
              loading={reader.savingAll()}
              onPress={() => void reader.saveAllAttachments(props.attachments, props.subject ?? "")}
            />
          </View>
        </If>
      </View>
      <View testID="attachment-thumbnails" class="flex-row flex-wrap gap-2">
        <Each of={[...props.attachments]} key={(f, i) => String(f.attachmentId || i)}>
          {(file) => <AttachmentCard file={file()} picture={pictures().indexOf(file())} onOpen={props.onOpen} />}
        </Each>
      </View>
    </View>
  );
}
