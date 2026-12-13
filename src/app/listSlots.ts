// What the list draws in the shell's header, without the header importing the
// list (whose store asks the backend for mail as soon as it loads): the list
// feature hands over its parts when it loads.
import type { JSX } from "nsh";

let position: (() => JSX.Element) | null = null;
let readerStar: (() => boolean) | null = null;

export const listSlots = {
  /** "3 of 4,417" and the previous and next message, for a message read in the list's place. */
  position: (): JSX.Element | null => (position ? position() : null),
  setPosition: (draw: () => JSX.Element) => {
    position = draw;
  },
  /** The reader's star (`s` while the reader has the keys): the message on
   * screen, which along a conversation need not be the list's row. */
  readerStar: (): boolean => (readerStar ? readerStar() : false),
  setReaderStar: (run: () => boolean) => {
    readerStar = run;
  },
};
