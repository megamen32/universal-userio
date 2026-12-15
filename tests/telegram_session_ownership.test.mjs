import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { classifyAuthError } from "../deploy/telegram-qr-connector/session-auth.mjs";

const source = readFileSync(new URL("../deploy/telegram-qr-connector/server.mjs", import.meta.url), "utf8");
const route = source.slice(source.indexOf('  if (url.pathname === "/import-session"'), source.indexOf('  if (url.pathname === "/account-card.mjs"'));
const AsyncFunction = (async () => {}).constructor;
const session = "a".repeat(120);

function harness({ stored = [], connect = async () => {}, lock = async () => () => {} } = {}) {
  let connects = 0;
  const env = {
    url: { pathname: "/import-session" }, req: { method: "POST" },
    sessionsDir: "/synthetic", readdirSync: () => stored.map((_, i) => `account-${i}.session`),
    readFileSync: (p) => stored[Number(p.match(/account-(\d+)/)[1])],
    readJsonBody: async () => ({ session }), inProgressSessionImports: new Set(),
    lockSavedTelegramSession: lock,
    disconnectAndRelease: async (client, release) => { await client.disconnect(); release?.(); },
    newSyncClient: () => ({
      connect: async () => { connects++; await connect(); },
      disconnect: async () => {},
      getMe: async () => ({ id: 1 }),
      session: { save: () => session },
    }),
    probeAuthorization: async () => ({ authorized: true }), Api: {},
    nextSlot: 2, enrollmentOwners: { bind() {} }, browserOwner: {}, slots: new Map(),
    ownershipLockDir: '/synthetic-lock', acquireUnknownAdmission: () => () => {},
    finishLogin: async () => { stored.push(session); },
  };
  return {
    get connects() { return connects; },
    async run() {
      let status;
      const res = { writeHead: (s) => { status = s; }, end() {} };
      await new AsyncFunction(...Object.keys(env), "res", route)(...Object.values(env), res);
      return status;
    },
  };
}

test("a saved duplicate is refused before opening a Telegram connection", async () => {
  const h = harness({ stored: [session] });
  assert.equal(await h.run(), 409);
  assert.equal(h.connects, 0);
});

test("concurrent imports for the same new session cannot both connect", async () => {
  let unblock;
  const gate = new Promise((r) => { unblock = r; });
  const h = harness({ connect: () => gate });
  const first = h.run();
  await Promise.resolve();
  const second = h.run();
  await new Promise((r) => setImmediate(r));
  unblock();
  assert.deepEqual(await Promise.all([first, second]), [201, 409]);
  assert.equal(h.connects, 1);
});

test("ordinary failure releases the import reservation for a later retry", async () => {
  let fail = true;
  const h = harness({ connect: async () => { if (fail) throw Error("timeout"); } });
  assert.equal(await h.run(), 400);
  fail = false;
  assert.equal(await h.run(), 201);
  assert.equal(h.connects, 2);
});

test("a wrapped duplicate RPC error during startup or heartbeat requires login", () => {
  assert.equal(classifyAuthError(new Error("406: AUTH_KEY_DUPLICATED (caused by InvokeWithLayer)")).terminal, true);
  const sync = source.slice(source.indexOf("async function syncAccount"), source.indexOf("// --- operator surface"));
  assert.match(sync, /catch \(error\) \{\s*resolveReady\(false\);\s*if \(control.stopped \|\| disconnectedSlots.has\(slot\)\) break;\s*const authFailure = classifyAuthError\(error\)/);
});



test("an auth key held by another worker blocks import before connect", async () => {
  const h = harness({ lock: async () => { throw Error("telegram_session_owned_by_another_worker"); } });
  assert.equal(await h.run(), 409);
  assert.equal(h.connects, 0);
});
