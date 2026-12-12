// The confirmed-send announcement reaches every listener, survives one that
// throws, and stops reaching one that unsubscribed.
import { expect, test } from "nsh/test";
import { announceSent, onSent } from "./sentEvents";

test("every listener hears a confirmed send, even after one throws", () => {
  const heard: string[] = [];
  const stopA = onSent(() => {
    throw new Error("boom");
  });
  const stopB = onSent((id) => heard.push(id));
  announceSent("jane@example.com");
  expect(heard).toEqual(["jane@example.com"]);
  stopA();
  stopB();
  announceSent("jane@example.com");
  expect(heard).toEqual(["jane@example.com"]);
});
