import test from 'node:test';
import assert from 'node:assert/strict';
import { telegramAccountCard } from '../deploy/telegram-qr-connector/account-card.mjs';

test('revoked or missing bot session never asks for a human QR login', () => {
  for (const state of [{status:'relogin-required',sync:'relogin-required'}, {status:'reconnect-required',sync:'missing-session'}]) {
    const card = telegramAccountCard({accountId:'telegram:42',isBot:true,...state}, {display_name:'Fixture bot'});
    assert.equal(card.reconnect, false);
    assert.match(card.status, /бот/i);
    assert.match(card.note, /не.*QR|QR.*не/i);
    assert.match(card.note, /восстанов/i);
  }
});

test('disconnected person retains the QR reconnect action', () => {
  const card = telegramAccountCard({accountId:'telegram:43',isBot:false,status:'relogin-required',sync:'relogin-required'}, {display_name:'Fixture person'});
  assert.equal(card.reconnect,true);
});
