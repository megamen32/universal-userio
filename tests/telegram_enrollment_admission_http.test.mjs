import assert from 'node:assert/strict';
import http from 'node:http';
import {mkdtempSync,readFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import vm from 'node:vm';
import test from 'node:test';
import {acquireRustAdmission,acquireUnknownAdmission} from '../deploy/telegram-qr-connector/ownership-lock.mjs';

const source=readFileSync(new URL('../deploy/telegram-qr-connector/server.mjs',import.meta.url),'utf8');
const part=(a,b)=>source.slice(source.indexOf(a),source.indexOf(b,source.indexOf(a)));
const entries=part('async function startQr(', 'function restoreSlot(');
const qr=part('  if (url.pathname === "/new") {',"  if(url.pathname==='/read'");
const phone=part('  if (url.pathname === "/phone" && req.method === "POST") {','  if (url.pathname === "/code"');
const imported=part('  if (url.pathname === "/import-session"','  if (url.pathname === "/account-card.mjs"');

for(const kind of ['qr','phone','import'])test(`${kind}: native admission fences connect, errors and disconnect retain guard`,async()=>{
 const dir=mkdtempSync(join(tmpdir(),'admission-http-'));let connects=0,fail=false,disconnectResolve,disconnectStarted;
 let reached=new Promise(r=>disconnectStarted=r), gate=new Promise(r=>disconnectResolve=r);
 const slots=new Map(),imports=new Set();let serial=1;
 const client=()=>({session:{save:()=> 'x'.repeat(120)},connect:async()=>{connects++;if(fail)throw Error('fake connection failure')},
  signInUserWithQrCode:async()=>({id:42}),signInUser:async()=>({id:42}),getMe:async()=>({id:42}),
  disconnect:async()=>{disconnectStarted();await gate}});
 const env={slots,sessionLockDir:dir,ownershipLockDir:dir,acquireUnknownAdmission,console:{error(){}},QRCode:{toDataURL:async()=>''},
  newClient:client,newSyncClient:client,credentials:()=>({}),passwordCallback:()=>()=>{},errorLogger:()=>()=>{},
  finishLogin:async(_s,c)=>{await c.disconnect()},failSlot:(slot)=>slots.set(slot,{status:'error'}),
  enrollmentOwners:{bind(){}},browserOwner:{principal:{},headers:{}},nextSlot:serial,publicPrefix:'/telegram-qr',
  readBody:async()=>new URLSearchParams('phone=fixture'),readJsonBody:async()=>({session:'x'.repeat(120)}),
  sessionsDir:'/fixture',readdirSync:()=>[],readFileSync:()=>'',inProgressSessionImports:imports,
  lockSavedTelegramSession:async()=>()=>{},disconnectAndRelease:async(c,r)=>{await c.disconnect();r?.()},probeAuthorization:async()=>({authorized:true}),Api:{}};
 const context=vm.createContext(env);vm.runInContext(entries,context);
 const handler=vm.runInContext('(async function(req,res,url){'+qr+phone+imported+';res.writeHead(404);res.end()})',context);
 const server=http.createServer((req,res)=>void handler(req,res,new URL(req.url,'http://fixture')).catch(()=>{res.writeHead(500);res.end()}));
 await new Promise(r=>server.listen(0,'127.0.0.1',r));const base=`http://127.0.0.1:${server.address().port}`;
 const invoke=()=>fetch(base+(kind==='qr'?'/new':kind==='phone'?'/phone':'/import-session'),{method:kind==='qr'?'GET':'POST',redirect:'manual'});
 try{
  disconnectResolve();const native=acquireRustAdmission(dir);assert.ok(native);const denied=await invoke();assert.ok([302,409,400,503].includes(denied.status));await new Promise(r=>setTimeout(r,20));assert.equal(connects,0,'must not connect while native is admitted');native();
  fail=true;disconnectResolve();await invoke();await new Promise(r=>setTimeout(r,20));assert.equal(connects,1);const afterFailure=acquireRustAdmission(dir);assert.ok(afterFailure,'failure releases admission');afterFailure();
  fail=false;reached=new Promise(r=>disconnectStarted=r);gate=new Promise(r=>disconnectResolve=r);const pending=invoke();await reached;
  assert.equal(acquireRustAdmission(dir),null,'guard held until disconnect settles');disconnectResolve();await pending;await new Promise(r=>setTimeout(r,20));
  const after=acquireRustAdmission(dir);assert.ok(after,'completed handoff releases admission');after();assert.equal(connects,2);
 }finally{disconnectResolve();await new Promise(r=>server.close(r));rmSync(dir,{recursive:true,force:true})}
});
