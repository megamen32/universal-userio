import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { listForumTopics, validateTopicTitle } from "./forum-topics.mjs";
import { TelegramAdminJournal, executeTelegramAdmin, prepareTelegramAdmin } from "./telegram-admin.mjs";

const req = (kind) => class { constructor(args) { Object.assign(this, args); this.kind = kind; } };
const Api = { InputPeerSelf: req("Self"), channels: {
  GetParticipant: req("Member"), GetForumTopics: req("List"), GetForumTopicsByID: req("Read"),
  CreateForumTopic: req("Create"),
}};
const accountId = "telegram:900001101";
const peerId = "-100900001700";
const topic = { className: "ForumTopic", id: 19, title: "  Exact topic  ", date: 110,
                topMessage: 25, closed: false, hidden: false, iconColor: 123 };
function fixture(options = {}) {
  const calls = [];
  const peer = { className: "Channel", id: 900001700, megagroup: true, forum: true, ...options.peer };
  const client = {
    _requestRetries: 5,
    async getMe() { return { className: "User", id: options.actor || 900001101 }; },
    async getEntity() { return peer; },
    async invoke(request) {
      calls.push(request);
      if (request.kind === "Member") return { participant: {
        className: options.role || "ChannelParticipantAdmin", userId: 900001101,
        adminRights: { manageTopics: options.manageTopics !== false },
      }};
      if (request.kind === "Create") {
        assert.equal(this._requestRetries, 1);
        if (options.fail) throw new Error("provider disconnected after submit");
        return { updates: [{ message: { id: 19, peerId: { channelId: 900001700 },
          action: { className: "MessageActionTopicCreate", title: request.title } } }] };
      }
      if (request.kind === "Read") return { topics: [{...topic, title: options.wrongTitle ? "Other" : topic.title}] };
      if (request.kind === "List") return options.empty ? { topics: [], messages: [], count: 0 } : {
        topics: [topic], messages: [{id: 25, date: 130}], count: 8, orderByCreateDate: options.byCreation,
      };
      throw new Error("unexpected request");
    },
  };
  return { client, calls };
}
test("lists real metadata, exact account and complete cursor even on a short page", async () => {
  const {client, calls} = fixture();
  const page = await listForumTopics(client, Api, {accountId, peerId, limit: 100});
  assert.equal(page.topics[0].title, topic.title);
  assert.equal(page.topics[0].thread_id, "19");
  assert.deepEqual(page.next_offset, {offset_date: 130, offset_id: 25, offset_topic: 19});
  assert.equal(calls.at(-1).limit, 100);
  const byCreate = await listForumTopics(fixture({byCreation: true}).client, Api, {accountId, peerId});
  assert.equal(byCreate.next_offset.offset_date, 110);
  assert.equal((await listForumTopics(fixture({empty: true}).client, Api, {accountId, peerId})).next_offset, null);
});
test("rejects wrong identity, wrong peer, nonforum, missing membership and invalid cursor", async () => {
  for (const options of [{actor: 900009999}, {peer: {forum: false}}, {peer: {left: true}},
                          {peer: {broadcast: true}}, {peer: {id: 1}}, {role: "ChannelParticipantLeft"}]) {
    const {client, calls} = fixture(options);
    await assert.rejects(listForumTopics(client, Api, {accountId, peerId}));
    assert.equal(calls.filter(x => x.kind === "List").length, 0);
  }
  for (const options of [{peerId: "@alias"}, {limit: 0}, {limit: true}, {offset: {offset_id: -1}},
                        {offset: {offset_topic: 2147483648}}, {offset: {account_id: "foreign"}}]) {
    await assert.rejects(listForumTopics(fixture().client, Api, {accountId, peerId, ...options}));
  }
});
test("creation preflight requires real manage_topics rights and exact title", async () => {
  for (const options of [{manageTopics: false}, {role: "ChannelParticipantSelf"}]) {
    await assert.rejects(prepareTelegramAdmin(fixture(options).client, Api, "forum_topic_create",
      {peer_id: peerId, title: topic.title}, accountId), /forum_manage_topics_required/);
  }
  for (const title of ["", " ", "x".repeat(129), "Ж".repeat(65), "bad\nname", 1, null])
    assert.throws(() => validateTopicTitle(title), /invalid_topic_title/);
  assert.equal(validateTopicTitle(topic.title), topic.title);
});
test("one verified create, durable dedup, payload conflict and stable provider random ID", async () => {
  const dir = mkdtempSync(join(tmpdir(), "uio-topic-"));
  try {
    const {client, calls} = fixture();
    const payload = {peer_id: peerId, title: topic.title};
    payload.prepared = await prepareTelegramAdmin(client, Api, "forum_topic_create", payload, accountId);
    const args = {accountId, operation: "forum_topic_create", payload, requestId: "action_" + "a".repeat(64)};
    const path = join(dir, "ledger.jsonl");
    const result = await executeTelegramAdmin(client, Api, new TelegramAdminJournal(path), args);
    assert.equal(result.status, "complete");
    assert.equal(result.verified, true);
    assert.equal(result.topic_id, "19");
    assert.equal(result.thread_id, "19");
    assert.deepEqual(await executeTelegramAdmin(client, Api, new TelegramAdminJournal(path), args), result);
    assert.equal(calls.filter(x => x.kind === "Create").length, 1);
    assert.equal(typeof calls.find(x => x.kind === "Create").randomId, "bigint");
    assert.equal(client._requestRetries, 5);
    await assert.rejects(executeTelegramAdmin(client, Api, new TelegramAdminJournal(path),
      {...args, payload: {...payload, title: "Other"}}), /idempotency_conflict/);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});
for (const options of [{fail: true}, {wrongTitle: true}]) test("UNKNOWN create or failed readback is never replayed after restart", async () => {
  const dir = mkdtempSync(join(tmpdir(), "uio-topic-unknown-"));
  try {
    const {client, calls} = fixture(options);
    const path = join(dir, "ledger.jsonl");
    const args = {accountId, operation: "forum_topic_create", payload: {peer_id: peerId, title: topic.title},
                  requestId: "action_" + "b".repeat(64)};
    assert.equal((await executeTelegramAdmin(client, Api, new TelegramAdminJournal(path), args)).status, "unknown");
    assert.equal((await executeTelegramAdmin(client, Api, new TelegramAdminJournal(path), args)).status, "unknown");
    assert.equal(calls.filter(x => x.kind === "Create").length, 1);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});

test("concurrent duplicate returns UNKNOWN without a second provider mutation", async () => {
  const dir = mkdtempSync(join(tmpdir(), "uio-topic-concurrent-"));
  try {
    const {client, calls} = fixture();
    const original = client.invoke;
    let started, release;
    const startedPromise = new Promise((resolve) => { started = resolve; });
    const releasePromise = new Promise((resolve) => { release = resolve; });
    client.invoke = async function(request) {
      if (request.kind === "Create") { started(); await releasePromise; }
      return original.call(this, request);
    };
    const journal = new TelegramAdminJournal(join(dir, "ledger.jsonl"));
    const args = {accountId, operation: "forum_topic_create", payload: {peer_id: peerId, title: topic.title},
                  requestId: "action_" + "c".repeat(64)};
    const first = executeTelegramAdmin(client, Api, journal, args);
    await startedPromise;
    const duplicate = await executeTelegramAdmin(client, Api, journal, args);
    assert.equal(duplicate.status, "unknown");
    release();
    assert.equal((await first).status, "complete");
    assert.equal(calls.filter(x => x.kind === "Create").length, 1);
  } finally { rmSync(dir, {recursive: true, force: true}); }
});
