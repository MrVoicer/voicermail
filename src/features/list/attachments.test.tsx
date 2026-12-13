import { expect, test } from "nsh/test";
import { attachmentsOf } from "./Row";

test("a Gmail row known to have attachments, not yet named, is a bare paperclip", () => {
  const base = { id: "a", from: { name: "Ada", email: "ada@example.com" }, subject: "s", snippet: "", dateMs: 0, unread: false, starred: false } as any;
  expect(attachmentsOf({ ...base, hasAttachments: true })).toEqual({ count: 1, files: [], unnamed: true });
  expect(attachmentsOf({ ...base, hasAttachments: true, attachmentCount: 2, attachments: [{ filename: "a.pdf", mimeType: "application/pdf" }] }))
    .toEqual({ count: 2, files: [{ filename: "a.pdf", mimeType: "application/pdf" }] });
  expect(attachmentsOf({ ...base, hasAttachments: false })).toEqual({ count: 0, files: [] });
});
