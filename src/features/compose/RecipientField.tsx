// One recipient line (To, Cc, Bcc, Reply-To): the addresses as chips, the
// text being typed after them, and the contact book's matches under it while
// the field has the keyboard. Port of ComposeView's recipient rows and
// RecipientSuggestions.qml.
//
// The draft keeps each line as one address list ("Ann <a@x>, b@y, typ"): the
// chips are its finished entries and the input shows what follows the last
// separator, so recovery and the send see exactly what the user sees.
// Names and addresses come from mail: they are shown as plain text.
import { cleanup, computed, effect, signal, Text, untracked, View, type InputRef } from "nsh";
import { ChipInput, cx, FILL, LINE, PickerRow, RADIUS, type ChipToken } from "../../ui";
import * as Recipients from "../../mail/compose/recipients";
import type { Contact } from "../../mail/compose/recipients";
import { wrappedIndex } from "../../mail/labels";
import { pushKeyLayer, registerEscape } from "../../keys/commands";
import { compose } from "./store";

/**
 * How long the matches outlive the field's focus, so a press on one lands
 * first. A suggestion row takes the focus on pointer down, and a touchpad tap
 * (libinput tap-to-click) sends its release about 180 ms after its press while
 * it waits to see whether the tap becomes a drag: a shorter wait hid the list
 * before the release, and the tap chose nothing.
 */
export const SUGGESTION_BLUR_MS = 400;

export interface RecipientFieldProps {
  label: string;
  value: string;
  onChange: (value: string) => void;
  /** Return in the empty input moves on (to Subject). */
  onSubmitEmpty?: () => void;
  /** Take the keyboard when it appears (To on a new message). */
  autoFocus?: boolean;
  /** Its input, for moving the keyboard to it. */
  inputRef?: (ref: InputRef) => void;
  /** No border or fill: a line of a form that draws its own rules (a phone's compose). */
  plain?: boolean;
  testID?: string;
}

function head(text: string): string {
  const { done } = Recipients.tokens(text);
  return done.length === 0 ? "" : done.map((t) => t.text).join(", ") + ", ";
}

export function RecipientField(props: RecipientFieldProps) {
  /** The list shows: true from focus until SUGGESTION_BLUR_MS after blur. */
  const focused = signal(false);
  /** The input really has the keyboard (no grace period): the keys follow this. */
  const hasFocus = signal(false);
  let blurTimer: ReturnType<typeof setTimeout> | null = null;
  cleanup(() => {
    if (blurTimer !== null) clearTimeout(blurTimer);
  });
  /**
   * The highlighted suggestion, by address: contacts arrive from several
   * books at different moments and re-rank the list, so an index could point
   * at another person by the time Return or a tap lands. "" is the first row.
   */
  const highlighted = signal("");
  /** Escape hid the matches for this text; typing brings them back. */
  const dismissed = signal<string | null>(null);
  const parsed = computed(() => Recipients.tokens(props.value));
  const chips = computed<ChipToken[]>(() =>
    parsed().done.map((t, i) => ({
      id: `${i}:${t.text}`,
      label: t.label || t.text,
      detail: t.email && t.label !== t.email ? t.email : undefined,
      invalid: t.invalid,
    })),
  );
  const matches = computed<Contact[]>(() =>
    focused() && dismissed() !== parsed().pending ? compose.suggestions("to", parsed().pending) : [],
  );
  /** The highlighted row's index in the list as it is now (0 when it left). */
  const cursor = computed(() => {
    const at = matches().findIndex((c) => c.email === highlighted());
    return at < 0 ? 0 : at;
  });
  // Escape closes the matches first, before compose's own Back; only while
  // this field has the keyboard (not in the grace period after it left).
  registerEscape(() => {
    if (!hasFocus() || matches().length === 0) return false;
    dismissed.set(parsed().pending);
    return true;
  });

  // While the field has the keyboard and the matches show, Up / Down (and
  // Ctrl+N / P, Ctrl+J / K) walk them and Return takes the highlighted one
  // through onCommit. The layer goes the moment the field loses the focus
  // (not after the list's grace period), so another field's keys are never
  // taken, and with no matches Down moves on to Subject as before.
  const step = (delta: number) => () => {
    const list = matches();
    if (list.length > 0) highlighted.set(list[wrappedIndex(cursor(), delta, list.length)]!.email);
  };
  effect(() => {
    if (!hasFocus() || matches().length === 0) return;
    return untracked(() => pushKeyLayer({
      down: step(1), up: step(-1),
      "ctrl+n": step(1), "ctrl+p": step(-1),
      "ctrl+j": step(1), "ctrl+k": step(-1),
    }));
  });

  // A chosen contact is a chip at once (the Qt field kept it as text to edit
  // on; here the line is chips, and a chip is removed or replaced whole).
  const choose = (contact: Contact) => {
    props.onChange(Recipients.accept(props.value, contact) + ", ");
    highlighted.set("");
  };

  return (
    <View class="flex-1 gap-1">
      <ChipInput
        testID={props.testID}
        label={props.label}
        showLabel={false}
        plain={props.plain}
        autoFocus={props.autoFocus}
        inputRef={(ref) => props.inputRef?.(ref)}
        tokens={chips()}
        value={parsed().pending}
        onChange={(rest) => {
          props.onChange(head(props.value) + rest);
          highlighted.set("");
        }}
        onCommit={(entry) => {
          // A typed name that matches one contact takes its address.
          const list = matches();
          if (list.length > 0 && cursor() < list.length && Recipients.currentToken(props.value).trim() === entry.trim()) {
            choose(list[cursor()]!);
            return;
          }
          props.onChange(head(props.value) + entry + ", ");
        }}
        onRemove={(id) => {
          const index = chips().findIndex((c) => c.id === id);
          if (index >= 0) props.onChange(Recipients.removeToken(props.value, index));
        }}
        onSubmitEmpty={() => props.onSubmitEmpty?.()}
        onFocusChange={(f) => {
          // Let a press on a suggestion land before the list goes.
          hasFocus.set(f);
          if (blurTimer !== null) clearTimeout(blurTimer);
          blurTimer = null;
          if (f) focused.set(true);
          else blurTimer = setTimeout(() => {
            blurTimer = null;
            focused.set(false);
          }, SUGGESTION_BLUR_MS);
        }}
      />
      <If when={matches().length > 0}>
        <View
          role="list"
          accessibilityLabel={`Suggestions for ${props.label}`}
          class={cx("py-1", RADIUS, LINE.border, FILL.surface)}
        >
          <Each of={matches()} key={(c) => c.email}>
            {(contact, index) => (
              <PickerRow
                testID={`${props.testID ?? "recipient"}-suggestion-${index()}`}
                label={contact().name || contact().email}
                detail={contact().name ? contact().email : undefined}
                cursor={index() === cursor()}
                onPress={() => choose(contact())}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}
