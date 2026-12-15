import test from 'node:test';import assert from 'node:assert/strict';import http from 'node:http';import vm from 'node:vm';
import {readFileSync,mkdtempSync,rmSync} from 'node:fs';import {tmpdir} from 'node:os';import {join} from 'node:path';
import {acquireUnknownAdmission,acquireRustAdmission,acquireAccountLock} from '../deploy/telegram-qr-connector/ownership-lock.mjs';
import {enrollExplicitBot} from '../deploy/telegram-qr-connector/bot-enrollment.mjs';
const source=readFileSync(new URL('../deploy/telegram-qr-connector/server.mjs',import.meta.url),'utf8');
const route=source.slice(source.indexOf('  if (url.pathname === "/bot/enroll"'),source.indexOf('  if (url.pathname === "/agent-deliver-callback"'));
for(const method of ['explicit','botfather'])test(`${method} HTTP bot enrollment admission and handoff`,async()=>{
 const dir=mkdtempSync(join(tmpdir(),'fresh-bot-'));let connects=0,heldAtFinish=false,fail=false;const slots=new Map(),inFlight=new Set();
 const user={id:12345,bot:true,username:'fixturebot'};const client=()=>({connect:async()=>{connects++;if(fail)throw Error('synthetic failure')},disconnect:async()=>{},signInBot:async()=>user});
 const sourceClient={getMe:async()=>({username:'source'}),getEntity:async()=>({}),getMessages:async()=>[{}]};
 const ctx=vm.createContext({enrollExplicitBot,slots,slotProfiles:{},botEnrollments:inFlight,enrollmentOwners:{allowed:()=>true,bind(){}},newClient:client,credentials:()=>({}),ownershipLockDir:dir,acquireUnknownAdmission,
  readJsonBody:async()=>method==='explicit'?{token:'12345:'+ 'x'.repeat(35),username:'fixturebot'}:{source_account_id:'telegram:11111',source_username:'source',message_id:1,bot_username:'fixturebot'},
  stateDir:'/none',existsSync:()=>false,readdirSync:()=>[],mkdirSync(){},openSync:()=>1,writeFileSync(){},fsyncSync(){},closeSync(){},saveEncryptedBotToken(){},reserveDotBotBinding(){},keyPath:'/none',nextSlot:1,
  DOT_POLICY:{sourceUsername:'source',sourceAccountId:'telegram:11111'},liveSlots:new Map([['account-9',{accountId:'telegram:11111',client:sourceClient}]]),botTokenFromMessage:()=>({botId:'12345',token:'fixture',username:'fixturebot'}),assertBotIdentity(){},
  finishLogin:async slot=>{heldAtFinish=acquireRustAdmission(dir)===null;slots.set(slot,{status:'connected',accountId:'telegram:12345'})},
  disconnectAndRelease:async(c,r)=>{await c.disconnect();r?.()}});
 const handler=vm.runInContext('(async function(req,res,browserOwner,url){'+route+'})',ctx);
 const server=http.createServer((req,res)=>void handler(req,res,{principal:{user_id:'owner',can_manage:true},headers:{}},new URL(req.url,'http://fixture')));
 await new Promise(r=>server.listen(0,'127.0.0.1',r));const post=()=>fetch(`http://127.0.0.1:${server.address().port}/bot/${method==='explicit'?'enroll':'enroll-from-botfather'}`,{method:'POST'});
 try{const native=acquireRustAdmission(dir);assert.ok(native);assert.equal((await post()).status,400);assert.equal(connects,0);native();
 fail=true;assert.equal((await post()).status,400);const after=acquireRustAdmission(dir);assert.ok(after);after();fail=false;
 assert.equal((await post()).status,method==='explicit'?200:201);assert.equal(connects,2);assert.equal(heldAtFinish,true);const distinct=acquireAccountLock(dir,'telegram:67890');assert.ok(distinct);distinct();const final=acquireRustAdmission(dir);assert.ok(final);final();
 }finally{await new Promise(r=>server.close(r));rmSync(dir,{recursive:true,force:true})}
});
