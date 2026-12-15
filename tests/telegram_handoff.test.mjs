import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';
import {chooseLoginSlot} from '../deploy/telegram-qr-connector/login-slot.mjs';
import {classifyAuthError,authRetryDelaySeconds} from '../deploy/telegram-qr-connector/session-auth.mjs';
import {acquireSessionLock} from '../deploy/telegram-qr-connector/session-lock.mjs';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {acquireAccountLock,acquireUnknownAdmission,acquireRustAdmission} from '../deploy/telegram-qr-connector/ownership-lock.mjs';
import {spawnSync} from 'node:child_process';

const source=readFileSync(new URL('../deploy/telegram-qr-connector/server.mjs',import.meta.url),'utf8');

test('reauthentication stops and settles the old owner before writing the replacement', () => {
  const start=source.indexOf('async function finishLogin(');
  const end=source.indexOf('function failSlot(',start);
  const body=source.slice(start,end);
  assert.match(body,/await stopSync\(slot\)/);
  assert.ok(body.indexOf('await stopSync(slot)') < body.indexOf('writeFileSync(temporary'));
  assert.match(body,/await client\.disconnect\(\);\s*await syncAccountReady\(slot\)/);
});

test('a stopped loop wakes from retry and hands off only after it settles', async () => {
  const start=source.indexOf('function createSyncControl(');
  const end=source.indexOf('async function syncAccount(',start);
  assert.ok(start>0&&end>start);
  const create=new Function(source.slice(start,end)+';return createSyncControl')();
  const control=create();let released=false;
  const old=(async()=>{await control.wait(600000);await new Promise(r=>setImmediate(r));released=true;})();
  control.done=old;
  await control.stop();
  assert.equal(released,true);
  assert.equal(control.stopped,true);
});

test('real sync loop hands terminal retry to one successor using the session lock', async () => {
  const dir=mkdtempSync(join(tmpdir(),'handoff-'));
  const slots=new Map([['account-1',{accountId:'telegram:12345'}],['account-18',{status:'waiting'}]]);
  const syncs=new Map(),syncControls=new Map(),liveSlots=new Map(),disconnectedSlots=new Set();
  const files=new Map([['/fixture/account-1.session','old']]);
  const slotProfiles={'account-1':'telegram:12345'};
  let active=0,maximum=0,started=0,oldReleased=false,unblock,paused;
  const reached=new Promise(r=>paused=r), gate=new Promise(r=>unblock=r);
  const key=Buffer.alloc(256,7);
  const env={slots,syncs,syncControls,liveSlots,disconnectedSlots,slotProfiles,sessionsDir:'/fixture',accountRegistrations:new Map(),
    enrollmentOwners:{owner:()=> 'owner',allowed:()=>true,auth:new Map(),registrationHeaders:()=>({}),registered(){}},
    chooseLoginSlot, setTimeout,clearTimeout,console:{log(){},error(){}},Date,Promise,process,
    ownershipLockDir:dir,acquireAccountLock,
    readFileSync:p=>files.get(p),writeFileSync:(p,v)=>files.set(p,v),chmodSync(){},renameSync:(a,b)=>{files.set(b,files.get(a));files.delete(a)},
    saveSlotProfile:(s,a)=>{if(a)slotProfiles[s]=a;else delete slotProfiles[s]},rememberProfile(){},
    registeredAccounts:async()=>[{id:'telegram:12345',provider:'telegram'}],registerAccount:async()=>{},
    clearSlot:s=>{slots.delete(s);delete slotProfiles[s]},
    newSyncClient:value=>({value,async connect(){started++;active++;maximum=Math.max(maximum,active)},async disconnect(){if(this.connected!==false){active--;this.connected=false}},async getMe(){return {id:12345,bot:true}},addEventHandler(){}}),
    lockSavedTelegramSession:async client=>{if(client.value==='new'){paused();await gate}const release=acquireSessionLock(dir,key);assert.ok(release,'exclusive key lock');return ()=>{release();oldReleased=true}},
    disconnectAndRelease:async(c,release)=>{await c.disconnect();release?.()},
    probeAuthorization:async(c)=>c.value==='old'?{authorized:false,terminal:true,code:'revoked',provider_code:'AUTH_KEY_DUPLICATED'}:{authorized:true},
    classifyAuthError,authRetryDelaySeconds,syncRetrySeconds:30,Api:{},NewMessage:class{},EditedMessage:class{},Raw:class{},
    ingestLive(){},ingestProviderState(){},syncContactProfiles(){},postUserIO(){},backfillDialogs(){},refreshUnreadSnapshot(){} };
  const setSync=source.slice(source.indexOf('function setSync('),source.indexOf('// Lifted from',source.indexOf('function setSync(')));
  const lifecycle=source.slice(source.indexOf('function createSyncControl('),source.indexOf('// --- operator surface'));
  const finish=source.slice(source.indexOf('async function finishLogin('),source.indexOf('function failSlot('));
  const context=vm.createContext(env);
  vm.runInContext(setSync+lifecycle+finish,context);
  try {
    void context.syncAccount('account-1');
    for(let i=0;i<100&&syncs.get('account-1')?.status!=='relogin-required';i++) await new Promise(r=>setImmediate(r));
    assert.equal(syncs.get('account-1').status,'relogin-required');
    const login={session:{save:()=> 'new'},disconnect:async()=>{}};
    const unknown=acquireUnknownAdmission(dir);assert.ok(unknown);
    const handoff=context.finishLogin('account-18',login,{id:12345,firstName:'Fixture'});
    await reached;
    const primitive=new URL('../deploy/telegram-qr-connector/ownership-lock.mjs',import.meta.url).href;
    const compete=(fn,account='telegram:12345')=>spawnSync(process.execPath,['--input-type=module','-e',`import * as p from ${JSON.stringify(primitive)};const close=p[process.argv[1]](process.argv[2],process.argv[3]);if(!close)process.exit(2);close()`,fn,dir,account]).status;
    assert.equal(compete('acquireRustAdmission'),2,'native admission denied while handoff paused');
    assert.equal(compete('acquireAccountLock'),2,'same account locked before session lock settles');
    assert.equal(compete('acquireAccountLock','telegram:45678'),0,'distinct account remains available');
    unblock();await handoff;unknown();
    for(let i=0;i<100&&syncs.get('account-1')?.status!=='live';i++) await new Promise(r=>setImmediate(r));
    assert.equal(syncs.get('account-1').status,'live');
    assert.equal(acquireAccountLock(dir,'telegram:12345'),null,'sync owns account while connected');
    assert.equal(compete('acquireAccountLock'),2,'another process cannot own connected account');
    assert.ok(syncs.get('account-1').lastSyncAt>0);
    assert.equal(files.get('/fixture/account-1.session'),'new');
    assert.equal(started,2);assert.equal(maximum,1);assert.equal(oldReleased,true);
    assert.equal(acquireSessionLock(dir,key),null,'successor still holds exclusive lock');
    assert.equal(slots.has('account-18'),false);
    await new Promise(r=>setImmediate(r));assert.equal(syncs.get('account-1').status,'live');
    await context.stopSync('account-1');assert.equal(active,0);assert.equal(compete('acquireAccountLock'),0,'shutdown releases account');
  } finally {unblock();await context.stopSync('account-1');rmSync(dir,{recursive:true,force:true});}
});
