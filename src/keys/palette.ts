// Ctrl+K's command finder: what it lists is taken when it opens, from where
// the person was (the commands live there then), so it is a snapshot here and
// not worked out under the open dialog. The shell gives the source
// (src/shell/CommandPalette.tsx builds it from the application menu).
import { signal, untracked } from "nsh";

export interface PaletteItem {
  /** "Archive", "Inbox". */
  label: string;
  /** Where it lives: "Message", "Go › Mailbox". */
  path: string;
  /** Its key as the table spells it ("e", "Ctrl+1"). */
  sequence: string;
  /** Runs it once the finder has closed; false when it no longer applies. */
  run: () => boolean;
}

let source: (() => PaletteItem[]) | null = null;
const items = signal<PaletteItem[] | null>(null);

export function setPaletteSource(build: (() => PaletteItem[]) | null): void {
  source = build;
}

/** Opens the finder on what is available now; nothing when no source is set. */
export function openPalette(): void {
  if (!source || untracked(items) !== null) return;
  items.set(source());
}

export function closePalette(): void {
  items.set(null);
}

/** The open finder's commands, or null while it is closed. */
export const paletteItems = () => items();

/** Items matching `query`: every word in the name or its place; names that
 * start with the query first, then the menu's order. */
export function matchPalette(all: readonly PaletteItem[], query: string): PaletteItem[] {
  const words = query.toLowerCase().split(/\s+/).filter((w) => w !== "");
  if (words.length === 0) return [...all];
  const hits = all.filter((item) => {
    const hay = (item.label + " " + item.path).toLowerCase();
    return words.every((w) => hay.includes(w));
  });
  const first = words.join(" ");
  const starts = (item: PaletteItem) => (item.label.toLowerCase().startsWith(first) ? 0 : 1);
  return hits.map((item, at) => ({ item, at })).sort((a, b) => starts(a.item) - starts(b.item) || a.at - b.at).map((x) => x.item);
}
