import { createHash } from "node:crypto";

// Provider reads and mutations reuse the connector-owned account client.
export function validateTopicTitle(title) {
  if (typeof title !== "string" || !title.trim() || Buffer.byteLength(title, "utf8") > 128
      || Array.from(title).some((char) => char.codePointAt(0) < 32 || char.codePointAt(0) === 127)) throw new Error("invalid_topic_title");
  return title; // Preserve the exact requested title, including spaces.
}

export function topicOffset(value = {}) {
  if (!value || typeof value !== "object" || Array.isArray(value)
      || Object.keys(value).some((key) => !["offset_date", "offset_id", "offset_topic"].includes(key)))
    throw new Error("invalid_topic_offset");
  const result = {};
  for (const key of ["offset_date", "offset_id", "offset_topic"]) {
    const number = value[key] ?? 0;
    if (!Number.isSafeInteger(number) || number < 0 || number > 2147483647)
      throw new Error("invalid_topic_offset");
    result[key] = number;
  }
  return result;
}

export async function forumContext(client, Api, accountId, peerId, create = false) {
  if (typeof accountId !== "string" || !/^telegram:[1-9][0-9]*$/.test(accountId))
    throw new Error("stable_telegram_account_ref_required");
  if (typeof peerId !== "string" || !/^-100[1-9][0-9]*$/.test(peerId))
    throw new Error("exact_forum_peer_id_required");
  const actor = await client.getMe();
  if (actor?.className !== "User" || accountId !== `telegram:${actor.id}`)
    throw new Error("telegram_account_identity_conflict");
  const peer = await client.getEntity(peerId);
  if (peer?.className !== "Channel" || peer.megagroup !== true || peer.forum !== true
      || peer.broadcast === true || peer.monoforum === true || peer.left === true
      || `-100${peer.id}` !== peerId) throw new Error("joined_forum_supergroup_required");
  const { participant } = await client.invoke(new Api.channels.GetParticipant({
    channel: peer, participant: new Api.InputPeerSelf(),
  }));
  if (!["ChannelParticipant", "ChannelParticipantSelf", "ChannelParticipantAdmin",
        "ChannelParticipantCreator"].includes(participant?.className)
      || String(participant.userId) !== String(actor.id)) throw new Error("forum_membership_required");
  const canCreate = participant.className === "ChannelParticipantCreator"
    || participant.className === "ChannelParticipantAdmin" && participant.adminRights?.manageTopics === true;
  if (create && !canCreate) throw new Error("forum_manage_topics_required");
  return { peer, actorId: String(actor.id), canCreate };
}

export async function prepareForumTopic(client, Api, accountId, payload) {
  validateTopicTitle(payload.title);
  const { actorId } = await forumContext(client, Api, accountId, payload.peer_id, true);
  return { operation: "forum_topic_create", actor_id: actorId, peer_id: payload.peer_id,
    conversation_kind: "channel", title: payload.title, forum: true };
}

function topicMetadata(topic) {
  if (topic?.className !== "ForumTopic" || !Number.isSafeInteger(topic.id) || topic.id < 1
      || typeof topic.title !== "string") throw new Error("forum_topic_metadata_unavailable");
  return { topic_id: String(topic.id), thread_id: String(topic.id), title: topic.title,
    date: topic.date, top_message_id: String(topic.topMessage), closed: topic.closed === true,
    hidden: topic.hidden === true, pinned: topic.pinned === true,
    icon_color: topic.iconColor, ...(topic.iconEmojiId ? { icon_emoji_id: String(topic.iconEmojiId) } : {}) };
}

export async function listForumTopics(client, Api, { accountId, peerId, limit = 100, offset = {} }) {
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > 100) throw new Error("invalid_topic_limit");
  const cursor = topicOffset(offset);
  const { peer, canCreate } = await forumContext(client, Api, accountId, peerId);
  const result = await client.invoke(new Api.channels.GetForumTopics({
    channel: peer, limit, offsetDate: cursor.offset_date,
    offsetId: cursor.offset_id, offsetTopic: cursor.offset_topic,
  }));
  const raw = result.topics || [];
  const topics = raw.filter((topic) => topic.className === "ForumTopic").map(topicMetadata);
  const last = raw.at(-1);
  let next = null;
  if (last) {
    const date = result.orderByCreateDate ? last.date
      : (result.messages || []).find((message) => message.id === last.topMessage)?.date;
    if (!Number.isSafeInteger(date) || date < 0 || !Number.isSafeInteger(last.topMessage))
      throw new Error("forum_topic_pagination_unavailable");
    next = topicOffset({ offset_date: date, offset_id: last.topMessage, offset_topic: last.id });
    if (JSON.stringify(next) === JSON.stringify(cursor)) throw new Error("forum_topic_pagination_stalled");
  }
  // A short page is not EOF: Telegram may return fewer rows than requested.
  return { ok: true, account_id: accountId, peer_id: peerId, forum: true,
    can_create_topic: canCreate, topics, total_count: result.count, next_offset: next };
}

export async function createForumTopicOnce(client, Api, invokeOnce, { accountId, payload, requestId }) {
  const peer = await client.getEntity(payload.peer_id);
  // The durable request also binds Telegram's provider-level deduplication key.
  const randomId = BigInt.asIntN(64, BigInt("0x" + createHash("sha256").update(requestId).digest("hex").slice(0, 16)));
  const updates = await invokeOnce(client, new Api.channels.CreateForumTopic({
    channel: peer, title: payload.title, randomId,
  }));
  const candidates = (updates.updates || []).map((update) => update.message).filter((message) =>
    message?.action?.className === "MessageActionTopicCreate" && message.action.title === payload.title
      && String(message.peerId?.channelId) === String(peer.id) && Number.isSafeInteger(message.id) && message.id > 0);
  if (candidates.length !== 1) throw new Error("forum_topic_creation_result_unverifiable");
  const topicId = candidates[0].id;
  const readback = await client.invoke(new Api.channels.GetForumTopicsByID({ channel: peer, topics: [topicId] }));
  const topic = (readback.topics || []).find((item) => item.id === topicId && item.className === "ForumTopic");
  if (!topic || topic.title !== payload.title) throw new Error("forum_topic_readback_conflict");
  return { ok: true, status: "complete", account_id: accountId, operation: "forum_topic_create",
    peer_id: payload.peer_id, conversation_kind: "channel", ...topicMetadata(topic), verified: true };
}
