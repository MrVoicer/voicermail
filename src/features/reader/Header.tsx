// The message's header: subject, sender, recipients, time. Every line is the
// sender's words and is drawn as plain text; the subject keeps its own
// direction (Direction.resolveSubject), and each line has its copy menu.
// The recipients and the time fold into one summary line by default; the
// chevron beside the sender opens them (To, Cc, Bcc, each clamped to two lines
// until asked, and the full time), and the choice is remembered.
import { fullTime } from "../../mail/listModel";
import { Clipboard, computed, signal, Text, View, effect, untracked } from "nsh";
import { ContextMenuArea, InitialAvatar, MenuItem, ToolButton, FILL, TEXT, TYPE, cx, scaled } from "../../ui";
import { readerPrefs } from "./prefs";
import * as Mime from "../../mail/message/mime";
import * as Direction from "../../mail/message/direction";
import { reader, type ReaderSummary } from "./store";

const KINDS = ["to", "cc", "bcc"] as const;
type Kind = (typeof KINDS)[number];
const PREFIX: Record<Kind, string> = { to: "To: ", cc: "Cc: ", bcc: "Bcc: " };

/** Whether a clamped line may hide recipients: more than fit two lines. */
export function recipientsOverflow(addresses: readonly Mime.Address[], width: number): boolean {
  const text = Mime.fullAddressList(addresses);
  // ~6pt per character at the caption size; two lines of the header's width.
  const perLine = Math.max(20, Math.floor(Math.max(0, width) / 6));
  return text.length > perLine * 2;
}

/** A name for each address (its email when it has none), joined. */
function names(addresses: readonly Mime.Address[] | null | undefined): string {
  return (addresses ?? []).map((a) => String(a?.display || "") || String(a?.email || "")).filter((n) => n !== "").join(", ");
}

/** The folded header's one line: "To: Ann, Bob · Cc: Carol", names only. */
export function recipientsSummary(summary: Partial<Record<Kind, readonly Mime.Address[]>>): string {
  return KINDS.map((kind) => {
    const list = names(summary[kind]);
    return list === "" ? "" : PREFIX[kind] + list;
  }).filter((part) => part !== "").join(" · ");
}

async function copy(text: string, what: string, note: (text: string) => void) {
  try {
    const written = await Clipboard.writeText(text);
    note(written === "written" ? what + " copied" : "Could not copy the " + what.toLowerCase());
  } catch {
    note("Could not copy the " + what.toLowerCase());
  }
}

function Recipients(props: { kind: Kind; summary: ReaderSummary; width: number; align: "left" | "right" | "auto"; note: (t: string) => void }) {
  const expanded = signal(false);
  const addresses = computed<Mime.Address[]>(() => (props.summary as any)[props.kind] ?? []);
  // A new message folds again.
  effect(() => {
    props.summary.id;
    untracked(() => expanded.set(false));
  });
  const line = computed(() => PREFIX[props.kind] + Mime.fullAddressList(addresses()));
  return (
    <If when={addresses().length > 0}>
      <View class="gap-0.5">
        <ContextMenuArea
          menu={<MenuItem label="Copy addresses" icon="copy" onSelect={() => copy(Mime.fullAddressList(addresses()), "Addresses", props.note)} />}
        >
          {() => (
            <Text
              testID={"reader-" + props.kind}
              class={TEXT.caption}
              style={{ numberOfLines: expanded() ? undefined : 2, textAlign: props.align }}
            >
              {line()}
            </Text>
          )}
        </ContextMenuArea>
        <If when={expanded() || recipientsOverflow(addresses(), props.width)}>
          <View class="flex-row">
            <ToolButton
              testID={"reader-" + props.kind + "-more"}
              label={expanded() ? "Show less" : "Show all " + addresses().length + " " + props.kind + " recipients"}
              onPress={() => expanded.set(!expanded())}
            />
          </View>
        </If>
      </View>
    </If>
  );
}

export interface HeaderProps {
  summary: ReaderSummary;
  width: number;
  onStar: () => void;
  onContinueDraft: () => void;
  note: (text: string) => void;
}

export function Header(props: HeaderProps) {
  const subjectDirection = computed(() => String(props.summary.subjectDirection || Direction.resolveSubject(props.summary.subject || "")));
  const align = computed<"left" | "right" | "auto">(() => {
    const d = subjectDirection();
    return d === "rtl" ? "right" : d === "ltr" ? "left" : "auto";
  });
  const from = computed(() => Mime.fullAddress(props.summary.from as Mime.Address));
  // The sender as a person: the name strong, the address under it, muted
  // and without brackets; an address alone is the name line.
  const fromName = computed(() => String((props.summary.from as any)?.name || "").trim());
  const fromEmail = computed(() => String((props.summary.from as any)?.email || "").trim());
  const details = computed(() => readerPrefs.headerDetails());
  const summaryLine = computed(() => recipientsSummary(props.summary as any));
  // The system's clock (12- or 24-hour), as the list and the calendar show it.
  const time = computed(() => {
    const date = (props.summary as any).date;
    return date instanceof Date && isFinite(date.getTime()) ? fullTime(date) : String(props.summary.fullTime || "");
  });
  // The folded line's date: without this year's number ("Dec 13, 1:56 AM"),
  // so the recipients keep the room; the details show it whole.
  const shortTime = computed(() => {
    const year = String(new Date().getFullYear());
    return time().replace(", " + year + " ", ", ");
  });
  const hasRecipients = computed(() => KINDS.some((kind) => (((props.summary as any)[kind] ?? []) as Mime.Address[]).length > 0));
  return (
    <View testID="reader-header" class="gap-1" selectable>
      <View class="flex-row items-start gap-2 pb-1">
        <View class="flex-1 min-w-0">
          <ContextMenuArea
            menu={<MenuItem label="Copy subject" icon="copy" onSelect={() => copy(props.summary.subject || "", "Subject", props.note)} />}
          >
            {(open) => (
              <Text
                testID="reader-subject"
                role="header"
                class={cx(TEXT.subject, open() && FILL.selected)}
                style={{ writingDirection: subjectDirection() === "rtl" ? "rtl" : subjectDirection() === "ltr" ? "ltr" : "auto", textAlign: align() }}
              >
                {props.summary.subject || "(no subject)"}
              </Text>
            )}
          </ContextMenuArea>
        </View>
        {/* The glyphs, not their 30pt hit boxes, end on the content's right
            edge (with the date and the cards): the button's 7pt inset hangs out. */}
        <View class="flex-row items-center gap-1" selectable={false} style={{ marginRight: -scaled(7) }}>
          {/* Where this message sits in its conversation (n / p move along). */}
          <If when={reader.memberPosition()}>
            <Text testID="reader-thread-position" tooltip="n next · p previous" class={cx(TEXT.caption, TEXT.figures, "pr-1")}>
              {(reader.memberPosition()!.index + 1) + " of " + reader.memberPosition()!.count}
            </Text>
          </If>
          <If when={props.summary.isDraft === true}>
            <ToolButton testID="reader-continue-draft" label="Continue editing" icon="edit" onPress={props.onContinueDraft} />
          </If>
          <ToolButton
            testID="reader-star"
            label={props.summary.starred ? "Unstar" : "Star"}
            icon="star"
            iconOnly
            selected={props.summary.starred === true}
            shortcut="s"
            onPress={props.onStar}
          />
        </View>
      </View>
      {/* The sender: initial, name and address, then the date at the line's
          end (the recipients keep their own line under the name). */}
      <View class="flex-row items-center gap-3">
        <View selectable={false}>
          <InitialAvatar name={fromName() || fromEmail()} email={fromEmail()} size="large" decorative />
        </View>
        <View class="flex-1 min-w-0">
          <ContextMenuArea
            menu={<MenuItem label="Copy address" icon="copy" onSelect={() => copy(fromEmail() || from(), "Address", props.note)} />}
          >
            {() => (
              <View testID="reader-from" accessibilityLabel={from()}>
                <Text class={cx(TYPE.md, "text-bright font-semibold line-clamp-1")} style={{ textAlign: align() }}>
                  {fromName() || fromEmail() || from()}
                </Text>
                <If when={fromName() !== "" && fromEmail() !== ""}>
                  <Text testID="reader-from-address" class={cx(TEXT.caption, "line-clamp-1")} style={{ textAlign: align() }}>
                    {fromEmail()}
                  </Text>
                </If>
              </View>
            )}
          </ContextMenuArea>
        </View>
        <If when={time() !== ""}>
          <Text testID="reader-time" tooltip={time()} class={cx(TEXT.caption, TEXT.figures, "shrink-0")}>
            {details() ? time() : shortTime()}
          </Text>
        </If>
        <If when={hasRecipients()}>
          <View selectable={false} style={{ marginRight: -scaled(7) }}>
            <ToolButton
              testID="reader-details"
              label={details() ? "Hide details" : "Show details"}
              icon={details() ? "chevronUp" : "chevronDown"}
              iconOnly
              onPress={() => readerPrefs.setHeaderDetails(!details())}
            />
          </View>
        </If>
      </View>
      {/* Under the name: the initial (32pt, scaled) and its 12pt gap. */}
      <View class="gap-1" style={{ marginLeft: scaled(32) + 12 }}>
      <If when={details()}>
        <Each of={KINDS} key={(k) => k}>
          {(kind) => <Recipients kind={kind()} summary={props.summary} width={props.width} align={align()} note={props.note} />}
        </Each>
      </If>
      <If when={!details() && summaryLine() !== ""}>
        <View testID="reader-recipients" class="flex-row items-baseline gap-4">
          <If when={summaryLine() !== ""}>
            <View class="flex-1 min-w-0">
              <ContextMenuArea
                menu={<MenuItem label="Copy addresses" icon="copy" onSelect={() => copy(KINDS.map((k) => Mime.fullAddressList((props.summary as any)[k])).filter((t) => t !== "").join(", "), "Addresses", props.note)} />}
              >
                {() => (
                  <Text testID="reader-recipients-summary" class={TEXT.caption} style={{ numberOfLines: 1, textAlign: align() }}>
                    {summaryLine()}
                  </Text>
                )}
              </ContextMenuArea>
            </View>
          </If>
        </View>
      </If>
      </View>
    </View>
  );
}
