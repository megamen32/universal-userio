import test from 'node:test';
import assert from 'node:assert/strict';
import { reconnectSavedBot } from './bot-reconnect.mjs';

function fixture(user={id:12345,bot:true}) {
  let adopted=0,auths=0,release;
  const gate=new Promise(r=>release=r);
  const args={principal:{user_id:'owner',can_manage:true},accountId:'telegram:12345',slot:'account-7',
    owns:()=>true,registered:()=>true,disconnected:()=>true,reserve:()=>{},loadToken:()=> '12345:'+ 'x'.repeat(35),
    newClient:()=>({connect:async()=>{},signInBot:async()=>{auths++;await gate;return user},disconnect:async()=>{}}),
    credentials:()=>({}),confirmRegistration:async()=>{},adopt:async()=>{adopted++},inFlight:new Set(),acquireLease:()=>({release(){}})};
  return {args,release,get adopted(){return adopted},get auths(){return auths}};
}
test('existing owner reconnect validates identity and duplicate clicks cannot start two authorizations',async()=>{
  const f=fixture();const first=reconnectSavedBot(f.args);
  await new Promise(r=>setImmediate(r));
  await assert.rejects(reconnectSavedBot(f.args));f.release();await first;
  assert.equal(f.auths,1);assert.equal(f.adopted,1);
});
for(const user of [{id:12346,bot:true},{id:12345,bot:false}])test('wrong provider identity is never adopted',async()=>{
  const f=fixture(user);f.release();await assert.rejects(reconnectSavedBot(f.args));assert.equal(f.adopted,0);
});
test('another owner cannot start a login',async()=>{
  const f=fixture();f.args.owns=()=>false;await assert.rejects(reconnectSavedBot(f.args));assert.equal(f.auths,0);
});
test('registration failure preserves the old session and never adopts',async()=>{
  const f=fixture();f.release();let old='original';f.args.confirmRegistration=async()=>{throw Error('unknown')};
  f.args.adopt=async()=>{old='new'};await assert.rejects(reconnectSavedBot(f.args));assert.equal(old,'original');
});
