import test from "node:test";
import assert from "node:assert/strict";
import { withTimeout } from "./sync-timeout.mjs";

test("a slow fake Telegram operation is bounded and labelled", async () => {
  await assert.rejects(
    withTimeout(() => new Promise(() => {}), "account-7:connect", 5),
    /telegram_sync_timeout:account-7:connect/,
  );
});

test("a completed fake Telegram operation returns its result", async () => {
  assert.equal(await withTimeout(async () => "authorized", "account-7:authorization", 50), "authorized");
});
