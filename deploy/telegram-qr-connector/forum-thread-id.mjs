// Telegram marks direct replies to a forum root with forumTopic and may omit
// replyToTopId. Ordinary replies must not be mistaken for forum topics.
export function forumThreadId(message) {
  const reply = message?.replyTo || {};
  return String(reply.replyToTopId || (reply.forumTopic ? reply.replyToMsgId : '') || '');
}
