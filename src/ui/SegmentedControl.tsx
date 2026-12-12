// A small set of named, mutually exclusive options in a row: a view's
// density, the reader's "Original / Plain" switch. Built on nsh/base Tabs, so
// the arrows move between options and screen readers hear a tab list with a
// selected tab. Visual language v3 (after Folio): a soft track, the chosen
// option a page-colored chip in accent text, sliding natively to it. Never
// color alone: the chip also stands out by fill, and screen readers hear
// "selected".
//
// Every option has a word. An icon may stand beside it, not for it.
import { Text } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { ControlFill } from "./Field";
import { Tooltip as OmTooltip } from "./Tooltip";
import { Icon, type IconKey } from "./Icon";
import { CLASS } from "./motion";
import { cx, HEIGHT, RADIUS, TEXT_SIZE, type Size } from "./tokens";
import { scaled } from "./font";

export interface SegmentOption<T extends string = string> {
  value: T;
  label: string;
  icon?: IconKey;
  disabled?: boolean;
  /** What choosing it does, shown on hover and focus ("Shows the sender's layout and images you allowed"). */
  tooltip?: string;
  /** A chord that chooses it, shown in the tooltip ("mod-1"). */
  shortcut?: string;
}

export interface SegmentedControlProps<T extends string = string> {
  /** What screen readers call the set ("Density"). */
  label: string;
  options: readonly SegmentOption<T>[];
  /** The chosen option. Controlled: write `onChange`'s value back. */
  value: T;
  onChange: (value: T) => void;
  /** `small` (26pt, default) or `medium` (30pt). */
  size?: Extract<Size, "small" | "medium">;
  /** Options share the width (`fill`), or each takes its label's (`hug`); unset, `fill` in a `ControlFill` column, else `hug`. */
  width?: "hug" | "fill";
  /** On a raised card: the track is cut from the page color, or it vanishes. */
  onRaised?: boolean;
  testID?: string;
}

export function SegmentedControl<T extends string = string>(props: SegmentedControlProps<T>) {
  const size = () => props.size ?? "small";
  // Unset, it fills where its column asks for that (`ControlFill`: a settings
  // row with its control under the words) and hugs elsewhere.
  const fillColumn = ControlFill();
  const width = () => props.width ?? (fillColumn() ? "fill" : "hug");
  const unchosen = () => !props.options.some((option) => option.value === props.value);
  return (
    <Tabs
      testID={props.testID}
      orientation="horizontal"
      accessibilityLabel={props.label}
      // The chosen fill, sliding from one option to the next natively (and at
      // once under reduced motion, which the core honors for indicators).
      // Folio: a soft track with the pick as a raised chip in accent text, not a primary slab.
      // The pick in the list's selection: the accent fill and accent text.
      indicatorClass={cx("bg-selection", RADIUS)}
      indicatorStyle={{ top: scaled(2), bottom: scaled(2) }}
      // No frame of its own: each segment draws its part of the one outline,
      // and the pick draws its part in primary, so the fill reaches the
      // silhouette (never an inset box). Hugging, it leaves its cross-axis
      // placement to the parent (a row's items-center centres it).
      class={cx(
        "flex-row items-stretch overflow-hidden px-[2px]",
        // A recessed track (the inset color) under the selection fill: the
        // pick stands about 1.3:1 off it, not a step of one grey on another.
        props.onRaised ? "bg-background/80" : "bg-muted",
        HEIGHT[size()],
        RADIUS,
        width() === "fill" ? "w-full" : "",
      )}
    >
      <Each of={props.options} key={(o) => o.value}>
        {(option) => (
          <Tab
            testID={props.testID ? `${props.testID}-${option().value}` : undefined}
            selected={props.value === option().value}
            disabled={!!option().disabled}
            accessibilityLabel={option().label}
            tooltip={
              option().tooltip || option().shortcut ? (
                <OmTooltip label={option().tooltip ?? option().label} shortcut={option().shortcut ?? null} />
              ) : undefined
            }
            onPress={() => {
              if (props.value !== option().value) props.onChange(option().value);
            }}
            class={cx(
              "group flex-row items-center justify-center gap-1.5 px-3 h-full",
              width() === "fill" ? "flex-1" : "",
              RADIUS,
              // Nothing chosen yet (an unanswered invitation): every option
              // is an action, in full text, not three dim and disabled-looking.
              unchosen() ? "text-foreground hover:text-bright" : "text-foreground/75 hover:text-foreground",
              "selected:text-primary selected:hover:bg-transparent",
              "focus-visible:outline focus-visible:outline-primary disabled:opacity-40",
              CLASS.wash,
            )}
          >
            <If when={option().icon}>
              <Icon name={option().icon!} size={14} class={props.value === option().value ? "text-primary" : unchosen() ? "text-foreground" : "text-foreground/75"} />
            </If>
            <Text
              class={cx(
                TEXT_SIZE[size()],
                props.value === option().value ? "text-primary"
                  : unchosen() ? "text-foreground group-hover:text-bright" : "text-foreground/75 group-hover:text-foreground",
              )}
            >
              {option().label}
            </Text>
          </Tab>
        )}
      </Each>
    </Tabs>
  );
}

/** The heights of a SegmentedControl's frame, for laying it beside other controls. */
export const SEGMENTED_HEIGHT = {
  get small(): string { return HEIGHT.small; },
  get medium(): string { return HEIGHT.medium; },
};
