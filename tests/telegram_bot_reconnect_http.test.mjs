import assert from 'node:assert/strict';
import http from 'node:http';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';
import test from 'node:test';
import {reconnectSavedBot} from '../deploy/telegram-qr-connector/bot-reconnect.mjs';
import {acquireAccountLock} from '../deploy/telegram-qr-connector/ownership-lock.mjs';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const source=readFileSync(new URL('../deploy/telegram-qr-connector/server.mjs',import.meta.url),'utf8');
const route=source.slice(source.indexOf("  if (url.pathname === '/bot/reconnect'"),source.indexOf("  if(url.pathname==='/dot-group/settings'"));
assert.ok(route.includes('await reconnectSavedBot'));

test('authenticated HTTP reconnect validates provider, retries and registration before adoption',async()=>{
  let mode='success',auths=0,adoptions=0,old='old-session',release;
  let gate=new Promise(r=>release=r);
  const profiles={'owner/telegram:12345':{slot:'account-7',name:'fixture'}};
  const slotProfiles={'account-7':'telegram:12345'},syncs=new Map([['account-7',{status:'relogin-required'}]]),liveSlots=new Map(),slots=new Map(),accountRegistrations=new Map();
  const inFlight=new Set(),lockDir=mkdtempSync(join(tmpdir(),'bot-admission-'));let syncRelease;
  const context=vm.createContext({reconnectSavedBot, profiles,slotProfiles,syncs,liveSlots,slots,accountRegistrations,botEnrollments:inFlight,
    profileKey:(o,a)=>o+'/'+a,enrollmentOwners:{allowed:(_s,o)=>o==='owner'},stateDir:'/fixture',sessionsDir:'/fixture',keyPath:'/fixture/key',
    registeredAccounts:async()=>mode==='registration-refusal'?[]:[{provider:'telegram',id:'telegram:12345'}],
    botCredentialPath:()=>'/fixture/credential',lstatSync:()=>({isFile:()=>true,mode:0o600,uid:0}),
    process:{getuid:()=>0},spawnSync:()=>({status:0,stdout:'12345:'+ 'x'.repeat(35)}),
    mkdirSync(){},openSync:()=>1,writeFileSync:(p,v)=>{if(String(p).includes('bot-reconnect-next'))old='staged:'+v},fsyncSync(){},closeSync(){},chmodSync(){},renameSync:()=>{old='new-session';adoptions++},
    createHash:()=>({update(){return this},digest:()=> 'synthetic'}),credentials:()=>({}),
    newClient:()=>({connect:async()=>{},disconnect:async()=>{},session:{save:()=> 'synthetic'},signInBot:async()=>{auths++;await gate;if(mode==='token-refusal')throw Error('refused');return {id:mode==='wrong-identity'?12346:12345,bot:mode!=='non-bot'}}}),
    stopSync:async()=>{},disconnectedSlots:new Set(),setSync(){},ownershipLockDir:lockDir,acquireAccountLock,
    syncAccountReady:async(_slot,lease)=>{assert.equal(acquireAccountLock(lockDir,'telegram:12345'),null);syncRelease=lease.take('telegram:12345');},
    readJsonBody:async req=>JSON.parse(await new Promise(resolve=>{let b='';req.on('data',v=>b+=v);req.on('end',()=>resolve(b));}))});
  const handler=vm.runInContext('(async function(req,res,browserOwner,url){'+route+'})',context);
  const server=http.createServer((req,res)=>{const owner=req.headers.cookie==='fixture=owner'?'owner':'other';void handler(req,res,{principal:{user_id:owner,can_manage:true},headers:{}},new URL(req.url,'http://fixture'));});
  await new Promise(r=>server.listen(0,'127.0.0.1',r));const url=`http://127.0.0.1:${server.address().port}/bot/reconnect`;
  const post=(cookie='fixture=owner')=>fetch(url,{method:'POST',headers:{cookie,'content-type':'application/json'},body:JSON.stringify({account_id:'telegram:12345'})});
  try{
    assert.equal((await post('fixture=other')).status,409);assert.equal(auths,0);
    mode='registration-refusal';assert.equal((await post()).status,409);assert.equal(auths,0);assert.equal(old,'old-session');
    mode='wrong-identity';release();assert.equal((await post()).status,409);assert.equal(adoptions,0);assert.equal(old,'old-session');
    mode='non-bot';assert.equal((await post()).status,409);assert.equal(adoptions,0);
    mode='token-refusal';assert.equal((await post()).status,409);assert.equal(adoptions,0);
    mode='success';gate=new Promise(r=>release=r);const first=post();
    for(let i=0;i<100&&auths<4;i++)await new Promise(r=>setImmediate(r));
    assert.equal((await post()).status,409);release();assert.equal((await first).status,202);
    assert.equal(adoptions,1);assert.equal(old,'new-session');
    assert.equal(acquireAccountLock(lockDir,'telegram:12345'),null,'sync owns transferred lease');syncRelease();
    const unlocked=acquireAccountLock(lockDir,'telegram:12345');assert.ok(unlocked);unlocked();
  }finally{syncRelease?.();await new Promise(r=>server.close(r));rmSync(lockDir,{recursive:true,force:true});}
});
