// The production dock, key router and request bridge with synthetic accounts.
import { mount, View, Text } from "nsh";
import { Window } from "nsh/desktop";
import { app } from "../../../app/store";
import { useKeyRouter } from "../../../keys/router";
import { hydrateSummary } from "../../../mail/listModel";
import { AssistantDock, askAboutCurrent } from "../AssistantDock";
import { assistant } from "../store";
import { labelArrivals } from "../mailbox";
import { runner } from "../service";

const owner = "owner@example.org";
app.setAccounts([owner, "other@example.org"].map((id) => ({ id, email: id, label: id, provider: "gmail" })));
app.openAccount(owner);

function Root() {
  useKeyRouter();
  return (
    <View class="flex-1 flex-row bg-background">
      <View class="flex-1">
        <Text>{runner.providerAvailable() ? "Ready" : "Starting"}</Text>
        <View testID="ask" onPress={askAboutCurrent}><Text>Mailbox</Text></View>
        <View testID="selected" onPress={() => assistant.openFor("one", "Invoice A", owner)}><Text>Message</Text></View>
        <View testID="switch" onPress={() => app.openAccount("other@example.org")}><Text>Switch</Text></View>
        <View testID="arrival" onPress={() => void labelArrivals(owner, ["Invoice A", "A different subject"].map((subject, i) =>
          hydrateSummary({ id: i ? "two" : "one", subject, unread: true, inInbox: true })))}><Text>New mail</Text></View>
      </View>
      <AssistantDock />
    </View>
  );
}

mount(() => <Window id="main">{() => <Root />}</Window>);
