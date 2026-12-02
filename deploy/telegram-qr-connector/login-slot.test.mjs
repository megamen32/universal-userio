import test from "node:test";
import assert from "node:assert/strict";
import { chooseLoginSlot } from "./login-slot.mjs";
const allowed = (id, owner) => ({ "account-14": "u1", "account-6": "u1", "account-20": "u2" }[id] || "u1") === owner;
const base = { owner: "u1", allowed };
test("re-login of a known identity reuses its old slot", () => {
  const candidates = [{ id: "account-14", accountId: "telegram:540" }, { id: "account-6", accountId: "telegram:881" }];
  assert.equal(chooseLoginSlot({ ...base, slot: "account-15", accountId: "telegram:540", candidates }), "account-14");
});
test("a new identity keeps the freshly allocated slot", () => {
  const candidates = [{ id: "account-14", accountId: "telegram:540" }];
  assert.equal(chooseLoginSlot({ ...base, slot: "account-15", accountId: "telegram:999", candidates }), "account-15");
});
test("never takes over another owner's slot", () => {
  const candidates = [{ id: "account-20", accountId: "telegram:540" }];
  assert.equal(chooseLoginSlot({ ...base, slot: "account-15", accountId: "telegram:540", candidates }), "account-15");
});
test("with several old slots the lowest is reused; own slot is ignored", () => {
  const candidates = [{ id: "account-15", accountId: "telegram:540" }, { id: "account-14", accountId: "telegram:540" }, { id: "account-6", accountId: "telegram:540" }];
  assert.equal(chooseLoginSlot({ ...base, slot: "account-15", accountId: "telegram:540", candidates }), "account-6");
});
