import { expect, test } from "nsh/test";
import { categoryOf } from "./store";

test("a notified message opens the inbox tab Gmail filed it under", () => {
  expect(categoryOf(["UNREAD", "CATEGORY_UPDATES", "INBOX"])).toBe("updates");
  expect(categoryOf(["CATEGORY_PROMOTIONS"])).toBe("promotions");
  expect(categoryOf(["CATEGORY_SOCIAL"])).toBe("social");
  expect(categoryOf(["CATEGORY_PERSONAL", "INBOX"])).toBe("primary");
  expect(categoryOf(["CATEGORY_FORUMS"])).toBe("primary");
  expect(categoryOf(undefined)).toBe("primary");
});
