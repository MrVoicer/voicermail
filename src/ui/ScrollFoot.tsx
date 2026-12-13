// One rule for a scroll view's foot: while more lies below, its last lines
// fade into the pane's fill, so a row cut by the edge reads as "scrolls",
// not as clipped. Stepped bands of the fill (nsh draws no gradients), drawn
// over the content and passing presses through. The scroll view's parent
// must be `relative`; the foot sits on its bottom edge.
import { signal, View, type ScrollEvent } from "nsh";
import { scaled } from "./font";

/** Tracks whether a scroll view has more below its viewport. */
export function scrollMore() {
  let offset = 0;
  let viewport = 0;
  let content = 0;
  const more = signal(false);
  const measure = () => more.set(content - viewport - offset > 2);
  return {
    more: () => more(),
    /** The scroll view's onScroll. */
    scrolled: (e: ScrollEvent) => {
      offset = e.offset.y;
      viewport = e.size.height;
      content = e.contentSize.height;
      measure();
    },
    /** The scroll view's own height (its onLayout). */
    viewport: (height: number) => {
      viewport = height;
      measure();
    },
    /** The content's height (its onLayout), padding included. */
    content: (height: number) => {
      content = height;
      measure();
    },
  };
}

const BANDS = {
  surface: ["bg-surface/20", "bg-surface/40", "bg-surface/60", "bg-surface/80"],
  background: ["bg-background/20", "bg-background/40", "bg-background/60", "bg-background/80"],
} as const;

/** The fade itself, over the bottom of a `relative` parent, shown while `show`. */
export function ScrollFoot(props: { show: boolean; fill: keyof typeof BANDS; testID?: string }) {
  return (
    <If when={props.show}>
      <View testID={props.testID} class="pointer-events-none absolute left-0 right-0 bottom-0" style={{ height: scaled(40) }}>
        {BANDS[props.fill].map((band) => <View class={`flex-1 ${band}`} />)}
      </View>
    </If>
  );
}
