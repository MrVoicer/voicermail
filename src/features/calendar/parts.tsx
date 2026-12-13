// Small pieces every calendar view draws: an event's tone, its labels and
// the chip a month cell or the agenda shows. Titles, places and guest names
// are the organizer's text and always render as plain text.
import { Text, View } from "nsh";
import * as Calendar from "../../mail/calendar/calendar";
import { formatDate } from "../../mail/calendar/format";
import { CLASS, cx, TEXT } from "../../ui";
import { toneFor, type EventTone } from "./palette";
import { controller } from "./service";
import { localeHourCycle } from "./time";
import type { CalendarEvent } from "./controller";


export function eventTone(event: CalendarEvent | null | undefined): EventTone {
  return toneFor(event ? controller.colorKeyFor(String(event.sourceId || "")) : "accent");
}

export function eventTitle(event: CalendarEvent | null | undefined): string {
  return String(event?.summary || "Untitled event");
}

export function isAllDay(event: CalendarEvent | null | undefined): boolean {
  return !!event?.start?.allDay;
}

/** "09:30" for a timed event, "" for an all-day one. */
export function startLabel(event: CalendarEvent): string {
  return isAllDay(event) ? "" : Calendar.timeLabel(event.start.ms, localeHourCycle());
}

/** "09:30–10:00", or "All day", or a multi-day "3 Nov – 5 Nov". */
export function rangeLabel(event: CalendarEvent): string {
  if (!event?.start) return "";
  const start = Number(event.start.ms);
  const end = event.end ? Number(event.end.ms) : start;
  if (Calendar.spansMultipleDays(event)) {
    const last = isAllDay(event) ? end - 1 : end;
    return formatDate(new Date(start), "d MMM") + " – " + formatDate(new Date(last), "d MMM");
  }
  if (isAllDay(event)) return "All day";
  return Calendar.timeRangeLabel(start, end, localeHourCycle());
}

/** A timed card's range, short: "2–3:30 PM" (one meridiem, no ":00"),
 * "09:00–10:30" on a 24-hour clock; otherwise the full `rangeLabel`. */
export function cardRangeLabel(event: CalendarEvent): string {
  if (!event?.start || isAllDay(event) || Calendar.spansMultipleDays(event)) return rangeLabel(event);
  const start = new Date(Number(event.start.ms));
  const end = new Date(event.end ? Number(event.end.ms) : Number(event.start.ms));
  const cycle = localeHourCycle();
  if (cycle !== "h12" && cycle !== "h11") return Calendar.timeRangeLabel(start.getTime(), end.getTime(), cycle);
  const part = (d: Date) => {
    const hour = d.getHours() % 12 || 12;
    return d.getMinutes() === 0 ? String(hour) : hour + ":" + String(d.getMinutes()).padStart(2, "0");
  };
  const meridiem = (d: Date) => (d.getHours() < 12 ? "AM" : "PM");
  return meridiem(start) === meridiem(end)
    ? part(start) + "–" + part(end) + " " + meridiem(end)
    : part(start) + " " + meridiem(start) + "–" + part(end) + " " + meridiem(end);
}

/** A timed card's start alone ("2:30 PM", "14:30"): where the range does not fit. */
export function cardStartLabel(event: CalendarEvent): string {
  if (!event?.start || isAllDay(event) || Calendar.spansMultipleDays(event)) return cardRangeLabel(event);
  const start = new Date(Number(event.start.ms));
  const cycle = localeHourCycle();
  if (cycle !== "h12" && cycle !== "h11") return String(start.getHours()).padStart(2, "0") + ":" + String(start.getMinutes()).padStart(2, "0");
  const hour = start.getHours() % 12 || 12;
  return (start.getMinutes() === 0 ? String(hour) : hour + ":" + String(start.getMinutes()).padStart(2, "0")) + " " + (start.getHours() < 12 ? "AM" : "PM");
}

/** The calendar an event is on, by name: its color bar says the same, and
 * color alone must not carry it. */
export function calendarName(event: CalendarEvent | null | undefined): string {
  const source = event ? controller.findSource(String(event.sourceId || "")) : null;
  return source ? String(source.name || source.id || "") : "";
}

/** What a screen reader says for an event: its title, when, and its calendar. */
export function eventLabel(event: CalendarEvent, when?: string): string {
  const name = calendarName(event);
  return eventTitle(event) + ", " + (when ?? rangeLabel(event)) + (name ? ", " + name : "");
}

/** The agenda's and the overflow's second line. */
export function agendaWhen(event: CalendarEvent): string {
  if (isAllDay(event)) return formatDate(new Date(Number(event.start.ms)), "ddd, MMM d") + " · All day";
  return Calendar.dateTimeLabel(event.start.ms, "ddd, MMM d", localeHourCycle(), " · ");
}

/** An event in a list: the calendar's bar, the title and when. */
export function EventLine(props: {
  event: CalendarEvent;
  selected?: boolean;
  when?: string;
  testID?: string;
  onPress: () => void;
}) {
  const tone = () => eventTone(props.event);
  return (
    <View
      testID={props.testID}
      role="button"
      focusable
      accessibilityLabel={eventLabel(props.event, props.when)}
      onPress={() => props.onPress()}
      style={{ cursor: "pointer" }}
      class={cx("flex-row items-stretch gap-2 rounded-(--radius) overflow-hidden border", CLASS.wash,
        "border-transparent", props.selected ? tone().fillSelected : tone().fill,
        "hover:border-rule-strong focus-visible:border-primary")}
    >
      <View class={cx("w-[3px] my-[3px] ml-[3px] rounded-full", tone().bar)} />
      <View class="flex-1 gap-0.5 py-2 pr-3">
        <Text class={cx(TEXT.listTitle, "line-clamp-1", props.selected ? "text-bright font-semibold" : "font-medium")}>{eventTitle(props.event)}</Text>
        <Text class={cx(TEXT.caption, TEXT.figures, "line-clamp-1")}>{props.when ?? rangeLabel(props.event)}</Text>
      </View>
    </View>
  );
}
