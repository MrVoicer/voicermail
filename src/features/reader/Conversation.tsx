// The open conversation around the message being read: the messages before it
// above, the ones after it below, each collapsed to one card (sender, a line
// of its text, its date). Pressing a card opens that message in its place;
// n and p do the same in order. Only the open message is read and drawn: a
// collapsed card asks the server for nothing.
import { Text, View } from "nsh";
import * as M from "../../mail/listModel";
import { cx, Icon, LINE, TEXT, scaled } from "../../ui";
import { reader, type ConversationCard } from "./store";

function nameOf(card: ConversationCard): string {
  if (card.isSent) return "Me";
  const from = card.from;
  return String(from?.name || from?.email || "Unknown sender");
}

/** The conversation's cards before (older) or after (newer) the open message. */
export function ConversationCards(props: { side: "before" | "after" }) {
  const cards = () => {
    const all = reader.conversation();
    const at = all.findIndex((c) => c.id === reader.id());
    if (at < 0) return [];
    return props.side === "before" ? all.slice(0, at) : all.slice(at + 1);
  };
  return (
    <If when={cards().length > 0}>
      <View testID={"conversation-" + props.side} class="gap-1.5">
        <Each of={cards()} key={(c) => c.id}>
          {(card) => <Card card={card()} />}
        </Each>
      </View>
    </If>
  );
}

/** "Plan for Thursday · 4 messages": over the conversation, when there is one. */
export function ConversationTitle() {
  const count = () => reader.conversation().length;
  return (
    <If when={count() >= M.MINIMUM_MEMBERS}>
      <Text testID="conversation-count" class={cx(TEXT.caption, TEXT.figures)}>
        {count() + " messages in this conversation"}
      </Text>
    </If>
  );
}

function Card(props: { card: ConversationCard }) {
  const c = () => props.card;
  const when = () => (c().dateMs > 0 ? M.relativeTime(new Date(c().dateMs), new Date()) : "");
  const label = () =>
    (c().unread ? "Unread message from " : "Message from ") + nameOf(c()) + (when() ? ", " + when() : "") + ". Open it";
  return (
    <View
      testID={"conversation-card-" + c().id}
      role="button"
      accessibilityLabel={label()}
      focusable
      onPress={() => reader.openMemberId(c().id)}
      class={cx("flex-row items-center gap-3 rounded-lg border px-3 hover:bg-foreground/5", LINE.divider)}
      style={{ minHeight: scaled(44) }}
    >
      {/* The unread lane, as in the list. */}
      <View class={cx("rounded-full", c().unread ? "bg-primary" : "")} style={{ width: scaled(6), height: scaled(6) }} />
      <Text class={cx(TEXT.body, "shrink-0 line-clamp-1", c().unread ? "font-semibold text-bright" : "text-foreground/75")}>
        {c().known ? nameOf(c()) : "Earlier message"}
      </Text>
      <Text class={cx(TEXT.caption, "flex-1 min-w-0 line-clamp-1")}>
        {c().snippet}
      </Text>
      <If when={c().starred}>
        <Icon name="star" filled size={12} label="Starred" class="text-primary" />
      </If>
      <Text class={cx(TEXT.caption, TEXT.figures, "shrink-0")}>{when()}</Text>
    </View>
  );
}
