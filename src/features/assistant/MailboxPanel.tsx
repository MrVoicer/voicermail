import { Scroll, Text, View, effect } from "nsh";
import { app } from "../../app/store";
import { Button, Checkbox, FILL, LINE, RADIUS, TEXT, Textarea, ToolButton, cx, type TextareaRef } from "../../ui";
import { PAGE } from "../../mail/agent/mailbox";
import { mailbox as box } from "./mailbox";
import { assistant } from "./store";

/** The model suggests criteria. Only these controls can approve a change. */
export function MailboxPanel(props: { editing(value: boolean): void }) {
  let field: TextareaRef | null = null;
  effect(() => {
    if (box.session()?.owner) setTimeout(() => field?.focus(), 0);
  });
  const busy = () => !!box.progress() || box.writing();
  const query = () => {
    const plan = box.review()?.plan;
    return plan && "query" in plan ? plan.query : "";
  };
  const approval = () => {
    const r = box.review();
    if (!r?.label || r.done) return "";
    if (r.plan.action === "create") return "Create label";
    if (r.plan.action === "rule") return r.label.id ? "Enable rule" : "Create label and enable rule";
    return (r.label.id ? "Apply to " : "Create and apply to ") + box.chosen().length;
  };
  const ask = () => {
    const a = box.account();
    const ids = box.chosen();
    if (!a || !ids.length || busy()) return;
    if (ids.length === 1) assistant.openFor(ids[0], box.review()?.rows.find((r) => r.id === ids[0])?.subject ?? "", a.id);
    else assistant.openForSelection(ids, a.id);
  };
  const view = () => {
    const a = box.account();
    const q = query();
    if (!a || !q || busy()) return;
    assistant.close();
    app.openAccount(a.id);
    app.openMailbox("all");
    app.search(q);
  };
  return (
    <View class="flex-1">
      <Scroll class="flex-1">
        <View class="gap-3 px-4 py-3">
          <If when={!box.account()}>
            <Text class={TEXT.body}>Choose a mailbox to search</Text>
            <Each of={app.accounts()} key="index">
              {(a) => <Button label={a().email} onPress={() => box.open(a().id)} />}
            </Each>
          </If>
          <If when={box.account()}>
            {(account) => (
              <View class="gap-3">
                <Text class={TEXT.captionStrong}>{account().email}</Text>
                <View class="flex-row flex-wrap gap-2">
                  <If when={app.unified()}>
                    <Button size="small" label="Switch account…" disabled={busy()} onPress={() => box.open("")} />
                  </If>
                  <If when={assistant.target()?.accountId === account().id && !!box.session()?.selection.length}>
                    <Button size="small" label="Back to chat" disabled={busy()} onPress={() => { box.close(); assistant.show(); }} />
                  </If>
                </View>
                <Each of={box.rules()} key="index">
                  {(rule) => (
                    <View class={cx(FILL.surface, RADIUS, "gap-2 p-3")}>
                      <Text class={TEXT.body}>{"Active until quit · " + rule().label.name}</Text>
                      <Text class={TEXT.caption}>{rule().plan.field + " contains “" + rule().plan.contains + "”"}</Text>
                      <Button size="small" label="Stop rule" onPress={() => box.stop(rule())} />
                    </View>
                  )}
                </Each>
                <If when={!box.question()}>
                  <Text class={TEXT.title}>Search all mail</Text>
                  <Text class={TEXT.body}>{"Try “Find invoices from last month”" + (account().provider === "gmail" ? " or “Label job applications Recruitment”." : ".")}</Text>
                  <If when={account().provider === "gmail"}>
                    <Text class={TEXT.caption}>You can also create a label or automatically label new arrivals by sender or subject until you quit.</Text>
                  </If>
                  <Text class={TEXT.caption}>AI sees your request. Results stay in Voicermail until you ask about selected messages.</Text>
                  <If when={account().provider === "gmail" && !!box.session()?.selection.length}>
                    <Text class={TEXT.body}>{(box.session()?.selection.length ?? 0) > PAGE
                      ? "Choose at most 20 messages to label a selection. You can still search all mail."
                      : box.session()?.selection.length + " selected for labeling."}</Text>
                  </If>
                </If>
                <If when={box.question() !== ""}>
                  <Text class={TEXT.body}>{box.question()}</Text>
                </If>
                <If when={box.review()}>
                  {(r) => (
                    <View class="gap-2">
                      <If when={query() !== ""}>
                        <Text class={TEXT.section}>Search query</Text>
                        <Text class={TEXT.body}>{query()}</Text>
                        <Button size="small" label="View in mail…" disabled={busy()} onPress={view} />
                      </If>
                      <If when={r().label}>
                        {(label) => <Text class={TEXT.listTitle}>{(label().id ? "Label · " : "New label · ") + label().name}</Text>}
                      </If>
                      <If when={r().plan.action === "rule"}>
                        <Text class={TEXT.body}>{(() => {
                          const plan = r().plan;
                          return plan.action === "rule" ? "Add this label to newly detected unread Inbox messages when the " +
                            (plan.field === "from" ? "sender address" : "subject") + " contains “" + plan.contains + "”. Runs locally until you quit." : "";
                        })()}</Text>
                      </If>
                      <If when={r().warning !== ""}><Text class={TEXT.caption}>{r().warning}</Text></If>
                      <If when={!!query() || r().plan.action === "selected"}>
                        <Text class={TEXT.captionStrong}>{r().rows.length ? "Page " + r().page + " · " + box.chosen().length + " of " + r().rows.length + " selected" : "No matching messages on this page."}</Text>
                        <Each of={r().rows} key="index">
                          {(row, index) => (
                            <View class={cx("gap-1 py-2 border-b", LINE.divider)}>
                              <Checkbox
                                testID={"mailbox-result-" + index()}
                                label={row().subject}
                                checked={box.checked().includes(row().id)}
                                disabled={busy()}
                                onChange={(e) => box.checked.set(e.checked ? [...box.checked(), row().id] : box.checked().filter((id) => id !== row().id))}
                              />
                              <Text class={cx(TEXT.caption, "pl-6")}>{[row().from?.email, row().time].filter(Boolean).join(" · ")}</Text>
                            </View>
                          )}
                        </Each>
                        <If when={r().rows.length > 0}>
                          <Button size="small" label="Ask about selected…" disabled={busy() || !box.chosen().length} onPress={ask} />
                        </If>
                      </If>
                      <If when={approval() !== ""}>
                        <If when={r().rows.length > 0}>
                          <Text class={TEXT.caption}>Only checked messages on this page will change. Existing labels and Inbox placement stay intact.</Text>
                        </If>
                        <Button testID="mailbox-approve" label={approval()} disabled={busy() ||
                          (r().plan.action !== "create" && r().plan.action !== "rule" && !box.chosen().length)} onPress={() => void box.approve()} />
                      </If>
                      <If when={!!r().label && !r().done}>
                        <Button size="small" label="Dismiss" disabled={busy()} onPress={box.dismiss} />
                      </If>
                      <If when={r().next !== ""}>
                        <Button size="small" label="Next page" disabled={busy()} onPress={() => void box.submit(true)} />
                      </If>
                    </View>
                  )}
                </If>
                <If when={box.result() !== ""}><Text class={TEXT.body}>{box.result()}</Text></If>
                <If when={box.receipt()}>
                  {(change) => <Button testID="mailbox-undo" size="small" label={"Undo “" + change().label.name + "” on " + change().ids.length} disabled={busy()} onPress={() => void box.undo()} />}
                </If>
              </View>
            )}
          </If>
        </View>
      </Scroll>
      <If when={!!box.account()}>
        <View class={cx("gap-2 p-3 border-t", LINE.divider)}>
          <If when={box.error() !== ""}><Text class={cx(TEXT.caption, TEXT.danger)}>{box.error()}</Text></If>
          <If when={busy()}><Text class={TEXT.caption}>{box.progress() || "Updating Gmail…"}</Text></If>
          <View class="flex-row items-end gap-2">
            <View class="flex-1" onFocusIn={() => props.editing(true)} onFocusOut={() => props.editing(false)}>
              <Textarea ref={(r) => (field = r)} rows={2} accessibilityLabel="Ask about mailbox" placeholder="Search or organize mail"
                value={box.input()} onChange={(e) => box.input.set(e.value)} />
            </View>
            <If when={!!box.progress()} else={
              <ToolButton testID="mailbox-submit" icon="send" iconOnly label="Run mailbox request" disabled={busy() || !box.input().trim()} onPress={() => void box.submit()} />
            }>
              <ToolButton icon="stop" iconOnly label="Stop request" onPress={box.cancel} />
            </If>
          </View>
        </View>
      </If>
    </View>
  );
}
