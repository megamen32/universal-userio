import test from 'node:test';
import assert from 'node:assert/strict';
import { beginLogin, logoutVerified, openSession, sealSession } from './account-link.mjs';

test('consent precedes scan and password retry; only public identity reaches finish',async()=>{
  const steps=[];
  const client={connect:async()=>steps.push('connect'),async signInUserWithQrCode(_,cb){
    await cb.qrCode({token:Buffer.alloc(12)});
    steps.push('scan');
    if(await cb.password()!=='first') throw Error();
    assert.equal(cb.onError({errorMessage:'PASSWORD_HASH_INVALID'}),false);
    if(await cb.password()!=='second') throw Error();
    return {id:2,firstName:'Fixture',premium:true};
  }};
  const options={client,credentials:{},render:async()=> 'image',finish:async data=>steps.push(Object.keys(data).sort())};
  await assert.rejects(beginLogin({},options));
  assert.equal(steps.length,0);
  const state={consent:true};
  const login=beginLogin(state,options);
  await new Promise(setImmediate);
  assert.equal(typeof state.answer,'function');
  state.answer('first');
  await new Promise(setImmediate);
  assert.equal(state.retry,true);
  state.answer('second');
  await login;
  assert.deepEqual(steps,['connect','scan',['account_ref','display_name','premium']]);
  assert.equal(state.image,undefined);
  assert.equal(state.answer,undefined);
});

test('logout requires provider readback and never repeats after confirmation',async()=>{
  const calls=[];
  const probe=async()=>{calls.push('read');return calls.length===1?{authorized:true}:{code:'revoked_auth_key'}};
  const logout=async()=>calls.push('logout');
  assert.equal(await logoutVerified(probe,logout),true);
  assert.equal(await logoutVerified(probe,logout),true);
  assert.deepEqual(calls,['read','logout','read','read']);
  assert.equal(await logoutVerified(async()=>({authorized:false}),logout),false);
});

test('encrypted session cannot move to another slot',()=>{
  const sealed=sealSession('fixture','slot','synthetic-material');
  assert.ok(!sealed.includes('synthetic-material'));
  assert.ok(openSession('fixture','slot',sealed)==='synthetic-material');
  assert.throws(()=>openSession('fixture','other',sealed));
});
