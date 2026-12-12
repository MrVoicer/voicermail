// A titled panel (docs/DESIGN.md, "Visual language v3: after Folio"):
// grouped content that floats in a pane, as a soft rounded block with a
// small letter-spaced heading inside its top edge. No frame at rest.
import { context, Text, View, type AccessibilityRole, type JSX } from "nsh";
import { cx, RADIUS, TEXT } from "./tokens";

/** What a titled panel sits on: its fill and the title's knockout. */
export type TitledSurface = "background" | "muted" | "surface" | "popover" | "raised";

/** The panel's soft fill on each surface: a step above what it sits on. */
const SOFT: Record<TitledSurface, string> = {
  background: "bg-surface-raised/50",
  muted: "bg-surface-raised/60",
  surface: "bg-surface-raised/60",
  popover: "bg-surface-raised/60",
  raised: "bg-background/40",
};

/** The surface the nearest titled panel sits on: a nested panel's default, so its knockouts match. */
const SurfaceContext = context<(() => TitledSurface) | null>(null);

export interface TitledProps {
  /** The title on the top edge. Plain text. */
  title: string;
  /**
   * The fill it sits on, shared by the panel, the title's knockout and the
   * trailing slot's (default: the surface of the titled panel or finder
   * dialog it is in, else `background`). One token for all three, so a
   * knockout never reads as a chip of another shade.
   */
  surface?: TitledSurface;
  /** Its frame turns primary while the keyboard focus is inside (a finder's filter field: the one focus border). */
  focusWithin?: boolean;
  /** Content on the top edge at the right, 12pt in, on the same knockout (an "N / M" count). */
  trailing?: JSX.Element;
  /** Sizes and places the panel. */
  class?: string;
  /** Lays out its content. */
  bodyClass?: string;
  testID?: string;
  role?: AccessibilityRole;
  children?: JSX.Element;
}

/**
 * A titled panel (Folio): a soft rounded block with its title as a small
 * letter-spaced heading inside the top edge, no frame at rest. With
 * `focusWithin` the frame shows in primary while the keyboard focus is inside
 * (a finder's filter field: the one focus border).
 */
export function Titled(props: TitledProps) {
  const parent = SurfaceContext();
  const surface = () => props.surface ?? parent?.() ?? "background";
  return (
    <View
      class={cx("group", SOFT[surface()], RADIUS, "border border-transparent", props.focusWithin ? "group-focus-within:border-primary focus-within:border-primary" : "", props.class ?? "")}
      testID={props.testID}
      role={props.role}
      accessibilityLabel={props.role ? props.title : undefined}
    >
      <View
        testID={props.testID ? `${props.testID}-title` : undefined}
        class={cx("flex-row items-center gap-2 px-3 pt-2.5 pointer-events-none")}
      >
        <Text class={cx(TEXT.section, "flex-1 min-w-0 line-clamp-1")}>{props.title}</Text>
        <If when={props.trailing}>
          <View testID={props.testID ? `${props.testID}-trailing` : undefined} class="flex-row items-center">
            {props.trailing}
          </View>
        </If>
      </View>
      <View testID={props.testID ? `${props.testID}-frame` : undefined} class={cx("flex-1", props.bodyClass ?? "")}>
        <SurfaceContext.Provider value={surface}>{props.children}</SurfaceContext.Provider>
      </View>
    </View>
  );
}

export interface FinderPanelProps extends Omit<TitledProps, "trailing"> {
  // `focusWithin` defaults to true here: a finder's field draws no border of
  // its own (Input `variant="plain"`), so the panel's line is its focus.
  /** The count on the heading's line at the right ("3 / 12"), a caption in even-width figures. */
  count?: string | null;
}

/** A finder's titled panel (a field, or the results) with its count on the border. */
export function FinderPanel(props: FinderPanelProps) {
  return (
    <Titled
      {...props}
      focusWithin={props.focusWithin ?? true}
      trailing={
        props.count ? (
          <Text testID={props.testID ? `${props.testID}-count` : undefined} class={cx(TEXT.caption, TEXT.figures)}>
            {props.count}
          </Text>
        ) : undefined
      }
    />
  );
}
