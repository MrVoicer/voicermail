// An account's mail forgotten on this computer (signed out, removed, bound to
// another address): the stores that keep copies of its messages drop them.
// A module of its own so the accounts cache need not import those stores.
type Listener = (accountId: string) => void;
const listeners = new Set<Listener>();

export const accountEvents = {
  onForget(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  forget(accountId: string) {
    if (accountId === "") return;
    for (const fn of [...listeners]) fn(accountId);
  },
};
