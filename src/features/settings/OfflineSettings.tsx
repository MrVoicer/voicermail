// Settings › Downloaded mail: per mailbox, "Keep mail on this computer", its
// storage limit, what it uses and how far it got, Pause / Resume, and
// Remove downloaded mail. The backend owns the setting (offline.configure);
// this page shows what it reports.
import { Text, View } from "nsh";
import { app } from "../../app/store";
import { providerName } from "../../mail/list/providers/facts";
import {
  BUDGETS, DEFAULT_BUDGET, bytesText, errorOf, offline, startOffline, stateText, statusOf,
} from "../../mail/offline";
import { Button, confirm, cx, Select, SettingRow, Switch, TEXT } from "../../ui";

export function OfflineSettings() {
  startOffline();
  return (
    <View>
      <Text class={cx(TEXT.caption, "pb-2")}>
        Download every message so mail opens at once and you can read and search it without a connection.
        Your mail stays on the server; removing downloaded mail here deletes only this computer's copy.
      </Text>
      <Each of={app.accounts()} key={(a) => a.id}>
        {(account) => <AccountOffline id={account().id} email={account().email} provider={account().provider} />}
      </Each>
    </View>
  );
}

function AccountOffline(props: { id: string; email: string; provider: string }) {
  const status = () => statusOf(props.id);
  const on = () => status()?.enabled === true;
  const supported = () => status()?.supported !== false && status() !== null;
  const budget = () => status()?.budgetBytes ?? DEFAULT_BUDGET;
  // Paused by the person (Resume); a limit's pause lifts when there is room.
  const paused = () => status()?.state === "paused" && (status()?.reason ?? "manual") === "manual";
  const slug = () => props.id.replace(/[^a-z0-9]+/gi, "-");

  async function remove() {
    const yes = await confirm({
      title: "Remove downloaded mail for " + props.email + "?",
      description: "Voicermail stops keeping this mailbox on this computer and deletes its downloaded copy. Nothing on the server changes.",
      actionLabel: "Remove",
      cancelLabel: "Cancel",
      tone: "danger",
    });
    if (yes) await offline.remove(props.id);
  }

  return (
    <View testID={"offline-" + slug()} class="pb-3">
      <SettingRow
        title={props.email}
        description={
          !supported()
            ? (status() === null ? "Not available in this version" : "Coming later for " + providerName(props.provider) + " mailboxes")
            : on() ? stateText(status()!) : "Keep mail on this computer"
        }
        testID={"offline-row-" + slug()}
        compact
      >
        <Switch
          testID={"offline-toggle-" + slug()}
          label=""
          accessibilityLabel={"Keep mail from " + props.email + " on this computer"}
          checked={on()}
          disabled={!supported()}
          onChange={(e) => void offline.configure(props.id, e.checked, budget())}
        />
      </SettingRow>
      <If when={on()}>
        <SettingRow title="Storage limit" description={"Using " + bytesText(status()?.bytesUsed ?? 0) + ". Downloading pauses at the limit; nothing is deleted to make room."} compact>
          <Select
            testID={"offline-budget-" + slug()}
            accessibilityLabel="Storage limit"
            size="small"
            align="end"
            items={BUDGETS.map((b) => ({ value: String(b), label: bytesText(b) }))}
            value={String(budget())}
            onChange={(e) => void offline.configure(props.id, true, Number(e.value))}
          />
        </SettingRow>
        <View class="flex-row flex-wrap items-center gap-2 pt-1">
          <Button
            testID={"offline-pause-" + slug()}
            size="small"
            label={paused() ? "Resume" : "Pause"}
            onPress={() => void (paused() ? offline.resume(props.id) : offline.pause(props.id))}
          />
          <If when={(status()?.failed ?? 0) > 0}>
            <Button testID={"offline-retry-" + slug()} size="small" label="Try failed ones again" onPress={() => void offline.retry(props.id)} />
          </If>
          <Button testID={"offline-remove-" + slug()} size="small" variant="ghost" label="Remove downloaded mail…" onPress={() => void remove()} />
        </View>
      </If>
      <If when={!on() && (status()?.bytesUsed ?? 0) > 0}>
        <View class="flex-row items-center gap-2 pt-1">
          <Text class={TEXT.caption}>{bytesText(status()!.bytesUsed) + " still downloaded"}</Text>
          <Button testID={"offline-remove-" + slug()} size="small" variant="ghost" label="Remove downloaded mail…" onPress={() => void remove()} />
        </View>
      </If>
      <If when={errorOf(props.id) !== ""}>
        <Text testID={"offline-error-" + slug()} class={cx(TEXT.caption, "text-destructive pt-1")} accessibilityLiveRegion="polite">{errorOf(props.id)}</Text>
      </If>
    </View>
  );
}
