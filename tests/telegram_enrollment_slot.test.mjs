import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { EnrollmentOwners } from "../deploy/telegram-qr-connector/enrollment-owner.mjs";

// Synthetic registries only: no Telegram client, network or real session is touched.
const source = readFileSync(new URL("../deploy/telegram-qr-connector/server.mjs", import.meta.url), "utf8");
const AsyncFunction = (async () => {}).constructor;
const startupStart = source.indexOf('for (const file of readdirSync(sessionsDir)) {\n  const match = /^account-(\\d+)\\.session$/.exec(file);');
const startupEnd = source.indexOf("function secretPath(name) {", startupStart);
const newRoute = source.slice(source.indexOf('  if (url.pathname === "/new") {'), source.indexOf("  if(url.pathname==='/read'&&req.method==='POST')"));
assert.ok(startupStart > 0 && startupEnd > startupStart && newRoute.includes('url.pathname === "/new"'));

function owners() {
  const directory = mkdtempSync(join(process.env.TMPDIR || tmpdir(), "enrollment-slot-"));
  const path = join(directory, "owners.json");
  // account-11: an enrollment another user started and never finished (no session file).
  // account-12..17: abandoned enrollments of the deployment owner.
  writeFileSync(path, JSON.stringify({
    "account-11": "user_other", "account-12": "user_owner", "account-17": "user_owner",
  }), { mode: 0o600 });
  return { registry: new EnrollmentOwners(path), cleanup: () => rmSync(directory, { recursive: true, force: true }) };
}

// The module-level counter the worker derives at start, exactly as server.mjs computes it.
function startedNextSlot({ registry, profiles = {} } = {}) {
  return new AsyncFunction("readdirSync", "sessionsDir", "slots", "syncAccount", "nextSlot", "enrollmentOwners", "slotProfiles",
    source.slice(startupStart, startupEnd) + "\nreturn nextSlot;")(
    () => ["account-1.session", "account-3.session", "account-6.session", "account-7.session", "account-8.session", "account-9.session", "account-10.session"],
    "/synthetic", new Map(), async () => {}, 1, registry, profiles);
}

test("the worker's next slot passes every persisted enrollment, not only saved sessions", async () => {
  const { registry, cleanup } = owners();
  try {
    assert.equal(await startedNextSlot({ registry }), 18, "account-11 and account-17 are taken even without a session file");
  } finally { cleanup(); }
  // A saved-session id is also never handed out twice.
  const { registry: empty, cleanup: drop } = (() => {
    const directory = mkdtempSync(join(process.env.TMPDIR || tmpdir(), "enrollment-slot-empty-"));
    const registry = new EnrollmentOwners(join(directory, "owners.json"));
    return { registry, cleanup: () => rmSync(directory, { recursive: true, force: true }) };
  })();
  try {
    assert.equal(await startedNextSlot({ registry: empty, profiles: { "account-21": "telegram:1" } }), 22);
  } finally { drop(); }
});

test("GET /new redirects to a fresh QR enrollment instead of ending the worker", async () => {
  const { registry, cleanup } = owners();
  try {
    const started = [];
    let status, location;
    const res = { writeHead: (code, headers) => { status = code; location = headers.Location; }, end() {} };
    const slots = new Map();
    await new AsyncFunction("url", "nextSlot", "enrollmentOwners", "browserOwner", "slots", "startQr", "publicPrefix", "res", newRoute)(
      { pathname: "/new" }, await startedNextSlot({ registry }), registry,
      { principal: { user_id: "user_owner", can_manage: true }, headers: { Cookie: "fixture-owner" } },
      slots, async (slot) => { started.push(slot); }, "/telegram-qr", res);
    // Before the fix this line never ran: bind() threw "Enrollment belongs to another user"
    // out of the async handler, Node exited, nginx answered 502 and every Telegram session dropped.
    assert.deepEqual({ status, location, started }, {
      status: 302, location: "/telegram-qr/?slot=account-18", started: ["account-18"],
    });
    assert.equal(registry.allowed("account-11", "user_other"), true, "the other user's binding is left alone");
  } finally { cleanup(); }
});

function respondSafely() {
  const guardStart = source.indexOf("function respondSafely(handler) {");
  const guardEnd = source.indexOf("http.createServer(", guardStart);
  assert.ok(guardStart > 0 && guardEnd > guardStart, "the request guard sits right before the server");
  return new Function("console", source.slice(guardStart, guardEnd) + "\nreturn respondSafely;")({ error() {} });
}

function recorder({ headersSent = false } = {}) {
  return {
    headersSent, status: undefined, body: "", destroyed: false,
    writeHead(status) { this.status = status; },
    end(body) { this.body = body || ""; },
    destroy() { this.destroyed = true; },
  };
}

test("the server answers every request through the guard", () => {
  assert.match(source, /http\.createServer\(respondSafely\(async \(req, res\) => \{/);
  assert.match(source, /\}\)\)\.listen\(port, "127\.0\.0\.1"\);/);
});

test("a rejected handler becomes a 500 answer, not an unhandled rejection", async () => {
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on("unhandledRejection", onUnhandled);
  try {
    const res = recorder();
    respondSafely()(async () => { throw Error("Enrollment belongs to another user"); })({ method: "GET", url: "/new?slot=x" }, res);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(res.status, 500);
    assert.deepEqual(JSON.parse(res.body), { error: "Не удалось обработать запрос. Повторите попытку." });
    assert.equal(res.destroyed, false);
    assert.deepEqual(unhandled, []);
  } finally { process.off("unhandledRejection", onUnhandled); }
});

test("a response already started is closed, a healthy one passes through", async () => {
  const res = recorder({ headersSent: true });
  const guard = respondSafely();
  guard(async () => { throw Error("late failure"); })({ method: "POST", url: "/send" }, res);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(res.destroyed, true);
  assert.equal(res.status, undefined);

  const fine = recorder();
  await guard(async (_req, out) => { out.writeHead(302, { Location: "/telegram-qr/?slot=account-18" }); out.end(); })({ method: "GET", url: "/new" }, fine);
  assert.deepEqual([fine.status, fine.destroyed], [302, false]);
});
