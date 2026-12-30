import test from "node:test";
import assert from "node:assert/strict";
import { withTimeout } from "./sync-timeout.mjs";

test("a slow fake Telegram operation is bounded and labelled", async () => {
  await assert.rejects(
    withTimeout(() => new Promise(() => {}), "account-7:connect", 5),
    /telegram_sync_timeout:account-7:connect/,
  );
});

test("a timed-out operation is cancelled and settled before timeout returns", async () => {
  let finish;
  let cancelled = false;
  let settled = false;
  const operation = new Promise(resolve => { finish = resolve; }).then(() => { settled = true; });
  const timedOut = withTimeout(() => operation, "account-7:dialogs", 5, async () => {
    cancelled = true;
    finish();
  });

  await assert.rejects(timedOut, /telegram_sync_timeout:account-7:dialogs/);
  assert.equal(cancelled, true);
  assert.equal(settled, true);
});

test("a completed fake Telegram operation returns its result", async () => {
  assert.equal(await withTimeout(async () => "authorized", "account-7:authorization", 50), "authorized");
});
