// "A send was confirmed" for features other than compose (the list reloads
// Sent). Compose announces through here instead of importing those features,
// so a compose fixture never pulls in the list store's effects and backend.

type Listener = (accountId: string) => void;

const listeners = new Set<Listener>();

/** Hears every confirmed send; returns the function that stops hearing. */
export function onSent(listener: Listener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The outbox confirmed a send for `accountId`. */
export function announceSent(accountId: string): void {
  for (const listener of [...listeners]) {
    try {
      listener(accountId);
    } catch {
      // One listener's failure must not keep the others from hearing.
    }
  }
}
