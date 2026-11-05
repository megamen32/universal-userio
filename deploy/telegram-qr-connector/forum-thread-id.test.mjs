import test from 'node:test';
import assert from 'node:assert/strict';
import { forumThreadId } from './forum-thread-id.mjs';

test('preserves the forum topic for a direct root reply and nested replies', () => {
  assert.equal(forumThreadId({replyTo: {forumTopic: true, replyToMsgId: 117}}), '117');
  assert.equal(forumThreadId({replyTo: {forumTopic: true, replyToMsgId: 193, replyToTopId: 117}}), '117');
  assert.equal(forumThreadId({replyTo: {replyToMsgId: 117}}), '');
  assert.equal(forumThreadId({}), '');
});
