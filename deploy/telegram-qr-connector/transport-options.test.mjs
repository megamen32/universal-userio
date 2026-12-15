import assert from 'node:assert/strict';
import test from 'node:test';
import { createRequire } from 'node:module';
import { randomBytes } from 'node:crypto';
import { telegramTransportOptions } from './transport-options.mjs';
const require = createRequire(process.env.USERIO_TELEGRAM_PACKAGE || '/opt/userio-telegram-qr/package.json');
// Load the public entry point before connection modules (GramJS CJS cycle).
const { TelegramClient } = require('telegram');
const { StringSession } = require('telegram/sessions/index.js');
const { ConnectionTCPObfuscated } = require('telegram/network/connection/TCPObfuscated.js');
const { PromisedNetSockets } = require('telegram/extensions/PromisedNetSockets.js');
import { httpConnectOptions } from './http-connect-socket.mjs';

test('selected obfuscated HTTP transport uses 443 on the installed GramJS client', async () => {
  const options = {
    ...telegramTransportOptions('obfuscated', ConnectionTCPObfuscated),
    ...httpConnectOptions('http://127.0.0.1:3127', PromisedNetSockets),
  };
  const client = new TelegramClient(new StringSession(''), 1, 'test-only', options);
  let captured;
  if (typeof client._createConnection === 'function') {
    captured = client._createConnection({ id: 1, ipAddress: '149.154.167.41', port: 80 });
    assert.ok(captured instanceof ConnectionTCPObfuscated);
    assert.equal(captured.port, 443);
    assert.equal(client._transport.proxied, true);
    return;
  }
  // Exercise the actual connect constructor path without opening a socket,
  // using credentials, creating an auth key or starting a provider session.
  client._sender = { connect: async connection => { captured = connection; return true; }, send: async () => ({}), isConnected: () => true };
  client._loopStarted = true;
  await client.connect();
  assert.ok(captured instanceof ConnectionTCPObfuscated);
  assert.equal(captured._port, 443);
  assert.equal(captured._proxy.port, 3127);
  assert.equal(client.useWSS, false);
});

test('default full transport is preserved and invalid selection fails closed', () => {
  assert.deepEqual(telegramTransportOptions(undefined, ConnectionTCPObfuscated), {});
  assert.deepEqual(telegramTransportOptions('full', ConnectionTCPObfuscated), {});
  assert.throws(() => telegramTransportOptions('typo', ConnectionTCPObfuscated), /Unsupported TELEGRAM_TRANSPORT/);
});

test('saved sessions remain readable by the installed client after a round trip', async () => {
  const original = createRequire('/opt/userio-telegram-qr/package.json');
  const OldSession = original('telegram/sessions/index.js').StringSession;
  const AuthKey = original('telegram/crypto/AuthKey.js').AuthKey;
  const old = new OldSession('');
  old.setDC(2, '149.154.167.51', 443);
  const key = new AuthKey();
  await key.setKey(randomBytes(256));
  old.setAuthKey(key);
  const next = new StringSession(old.save());
  await next.load();
  const restored = new OldSession(next.save());
  await restored.load();
  assert.equal(restored.dcId, old.dcId);
  assert.equal(restored.serverAddress, old.serverAddress);
  assert.equal(restored.port, old.port);
  assert.deepEqual(restored.authKey.getKey(), key.getKey());
});
