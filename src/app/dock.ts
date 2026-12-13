// The reader's docked answer, without the reader importing compose (whose
// store talks to the backend as soon as it loads): compose says whether a
// draft is docked and hands over the surface that draws it.
import { signal, type JSX } from "nsh";

const docked = signal(false);
/** The message the reader pane shows, as "account\u0000source id" ("" for none). */
const showing = signal("");
let surface: (() => JSX.Element) | null = null;

export const dock = {
  /** A draft answers the open message in the reader pane. */
  docked: () => docked(),
  setDocked: (on: boolean) => docked.set(on),
  /** What the reader shows; an answer docks only under its own message. */
  showing: () => showing(),
  setShowing: (key: string) => showing.set(key),
  key: (accountId: string, sourceId: string) => (sourceId === "" ? "" : accountId + "\u0000" + sourceId),
  /** Compose's docked view; the reader draws it under the message. */
  surface: (): JSX.Element | null => (surface ? surface() : null),
  setSurface: (draw: () => JSX.Element) => {
    surface = draw;
  },
};
