// The reader's docked answer, without the reader importing compose (whose
// store talks to the backend as soon as it loads): compose says whether a
// draft is docked and hands over the surface that draws it.
import { signal, type JSX } from "nsh";

const docked = signal(false);
let surface: (() => JSX.Element) | null = null;

export const dock = {
  /** A draft answers the open message in the reader pane. */
  docked: () => docked(),
  setDocked: (on: boolean) => docked.set(on),
  /** Compose's docked view; the reader draws it under the message. */
  surface: (): JSX.Element | null => (surface ? surface() : null),
  setSurface: (draw: () => JSX.Element) => {
    surface = draw;
  },
};
