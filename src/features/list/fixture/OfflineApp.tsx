// Drive the real list through a failed server request and a flaky local page.
import "../../compose/fixtures/syntheticBackend";
import "../../reader/fixtures/memory";
import { signal, mount, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { app } from "../../../app/store";
import { usePreviewBackend } from "../../../backend/client";
import { startOffline, statusOf } from "../../../mail/offline";
import { listStore } from "../store";

const sam = { id: "imap:sam@example.org", provider: "imap", email: "sam@example.org", label: "Sam" };
const jane = { id: "imap:jane@example.org", provider: "imap", email: "jane@example.org", label: "Jane" };
const request = signal("");
let failNext = true;
usePreviewBackend((method, params: any) => {
  if (method === "offline.status") return {
    accounts: app.accounts().map((a) => ({ accountId: a.id, enabled: true, supported: true, downloaded: 51 })),
  };
  if (method === "providers.resolve") return { value: 'search:TEXT "budget"' };
  if (method === "imap.list") throw new Error("offline");
  if (method === "offline.list") {
    request.set([params.mailbox, params.query, params.cursor].filter(Boolean).join(" / "));
    if (params.cursor && failNext) {
      failNext = false;
      throw new Error("offline_store_unavailable");
    }
    const id = params.cursor ? "1.2:INBOX" : "1.1:INBOX";
    return { messages: [{ id, subject: "Minutes" }], total: 2, nextCursor: params.cursor ? "" : "next" };
  }
  return null;
});
app.setAccounts([sam]);
startOffline();

mount(() => <Window id="main">{() => (
  <View>
    <Text>{request()}</Text>
    <Text>{listStore.loadingMore() ? "Loading" : listStore.error() || listStore.messages().map((r) => r.id).join(",")}</Text>
    <Text>{listStore.warning()}</Text>
    <Text>{statusOf(jane.id)?.supported ? "Jane supported" : "Jane unknown"}</Text>
    <View testID="add" onPress={() => { app.setAccounts([sam, jane]); app.openAccount(sam.id); }}><Text>Add</Text></View>
    <View testID="search" onPress={() => app.search("budget")}><Text>Search</Text></View>
    <View testID="more" onPress={() => listStore.loadMore()}><Text>More</Text></View>
  </View>
)}</Window>);
