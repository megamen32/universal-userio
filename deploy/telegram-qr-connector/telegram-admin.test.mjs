import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as admin from "./telegram-admin.mjs";
const { TelegramAdminJournal, executeTelegramAdmin, invokeTelegramAdminOnce, prepareTelegramAdmin, readTelegramAdminStatus }=admin;

class Request { constructor(args) { Object.assign(this, args); } }
const kind=()=>class extends Request {};
const Api = { messages: { CreateChat: kind(), AddChatUser: kind(), DeleteChatUser: kind(), GetFullChat: kind() },
  channels: { CreateChannel: kind(), InviteToChannel: kind(), EditBanned: kind(), DeleteChannel: kind(),
    GetFullChannel: kind(),GetParticipant:kind() },
  ChatBannedRights: Request };

function harness({ fail = false, channel = { className: "Channel", id: 700, title: "Existing", broadcast: true, megagroup: false, creator: true } } = {}) {
  const calls = [], writes=[], members=new Set(["1"]);
  let groupTitle="Basic", channelTitle="Private";
  const client = {
    async getMe() { return { className: "User", id: 1, firstName: "Owner" }; },
    async getEntity(id) {
      if (String(id) === "-100700") return channel;
      if(String(id)==="-100701")return {className:"Channel",id:701,title:channelTitle,broadcast:true,megagroup:false,creator:true};
      if(String(id)==="-42")return {className:"Chat",id:42,title:groupTitle,creator:true};
      return { className: "User", id: Number(id), firstName: `User${id}` };
    },
    async getInputEntity(id) { return { className: "InputUser", userId: Number(id), accessHash: 55 }; },
    async invoke(request) {
      calls.push(request);
      if(request instanceof Api.messages.GetFullChat)return {fullChat:{id:42,participants:{className:"ChatParticipants",chatId:42,participants:[...members].map(userId=>({userId}))}},chats:[{className:"Chat",id:42,title:groupTitle,creator:true}]};
      if(request instanceof Api.channels.GetFullChannel)return {fullChat:{id:701,about:""},chats:[{className:"Channel",id:701,title:channelTitle,broadcast:true,megagroup:false,creator:true}]};
      writes.push(request);
      if (fail) throw new Error("connection dropped after submit");
      if (request instanceof Api.messages.CreateChat) {groupTitle=request.title;return { chats: [{ className: "Chat", id: 42 }], missingInvitees: [{ userId: 9 }] };}
      if (request instanceof Api.channels.CreateChannel) {channelTitle=request.title;return { chats: [{ className: "Channel", id: 701, title: request.title, broadcast: true }] };}
      if(request instanceof Api.messages.AddChatUser)members.add(String(request.userId.userId));
      if(request instanceof Api.messages.DeleteChatUser)members.delete(String(request.userId.userId));
      return { className: "Updates" };
    },
  };
  return { client, calls, writes, members };
}

test("preflight distinguishes group types, refuses self-target and requires explicit supergroup ban", async () => {
  const { client } = harness();
  const group = { className: "Chat", id: 42, title: "Basic" };
  client.getEntity = async (id) => String(id) === "-42" ? group : { className: "User", id: Number(id), firstName: "Other" };
  await assert.rejects(prepareTelegramAdmin(client, Api, "group_remove", {
    peer_id: "-42", participant_id: "1", conversation_kind: "group",
  }), /cannot_target_own_account/);
  const supergroup = { className: "Channel", id: 42, title: "Super", broadcast: false, megagroup: true };
  client.getEntity = async (id) => String(id) === "-42" ? supergroup : { className: "User", id: Number(id), firstName: "Other" };
  await assert.rejects(prepareTelegramAdmin(client, Api, "group_remove", {
    peer_id: "-42", participant_id: "9", conversation_kind: "channel",
  }), /requires_explicit_flag/);
  const prepared = await prepareTelegramAdmin(client, Api, "group_remove", {
    peer_id: "-42", participant_id: "9", conversation_kind: "channel", ban_on_supergroup: true,
  });
  assert.equal(prepared.effect, "ban");
});

test("channel deletion is restricted to the exact privately owned broadcast peer", async () => {
  const { client } = harness();
  await assert.rejects(prepareTelegramAdmin(client,Api,"channel_delete",{
    peer_id:"-100700",confirmation_phrase:"DELETE CHANNEL -100701",
  }),/channel_delete_phrase_mismatch/);
  const wrongOwner={className:"Channel",id:700,title:"Existing",broadcast:true,megagroup:false,creator:false};
  client.getEntity=async()=>wrongOwner;
  await assert.rejects(prepareTelegramAdmin(client,Api,"channel_delete",{
    peer_id:"-100700",confirmation_phrase:"DELETE CHANNEL -100700",
  }),/owned_broadcast_channel_required/);
});

test("group creation preserves partial invite result and replay returns the stored receipt", async () => {
  const dir = mkdtempSync(join(tmpdir(), "uio-admin-"));
  try {
    const journal = new TelegramAdminJournal(join(dir, "actions.jsonl"));
    const { client, writes } = harness();
    const payload = { title: "Group", participant_ids: ["9"], prepared: {
      operation: "group_create", actor_id:"1", conversation_kind: "group", participants: [{ id: "9", name: "User9" }],
    } };
    const requestId = "action_" + "a".repeat(64);
    const args = { accountId: "telegram:1", operation: "group_create", payload, requestId };
    const first = await executeTelegramAdmin(client, Api, journal, args);
    assert.equal(first.status, "partial");
    assert.deepEqual(first.missing_invitees, ["9"]);
    const second = await executeTelegramAdmin(client, Api, journal, args);
    assert.deepEqual(second, first);
    assert.equal(writes.length, 1);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("basic-group invite/removal use zero history forwarding and preserve old history", async () => {
  const dir=mkdtempSync(join(tmpdir(),"uio-admin-group-"));
  try {
    const journal=new TelegramAdminJournal(join(dir,"actions.jsonl"));
    const {client,writes}=harness();
    client.getEntity=async(id)=>String(id)==="-42"?{className:"Chat",id:42,title:"Basic"}:
      {className:"User",id:Number(id),firstName:"Member"};
    const invitePayload={peer_id:"-42",participant_id:"9",conversation_kind:"group",
      prepared:{operation:"group_invite",actor_id:"1",peer_id:"-42",conversation_kind:"group",
        participant:{id:"9",name:"Member"}}};
    const invite=await executeTelegramAdmin(client,Api,journal,{accountId:"telegram:1",operation:"group_invite",
      payload:invitePayload,requestId:"action_"+"c".repeat(64)});
    assert.equal(invite.status,"complete");
    assert.equal(writes[0].fwdLimit,0);
    const removePayload={...invitePayload,prepared:{...invitePayload.prepared,operation:"group_remove"}};
    const remove=await executeTelegramAdmin(client,Api,journal,{accountId:"telegram:1",operation:"group_remove",
      payload:removePayload,requestId:"action_"+"d".repeat(64)});
    assert.equal(remove.status,"complete");
    assert.equal(writes[1].revokeHistory,false);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});

test("unknown provider outcome remains durable and is never replayed", async () => {
  const dir = mkdtempSync(join(tmpdir(), "uio-admin-"));
  try {
    const path = join(dir, "actions.jsonl");
    const journal = new TelegramAdminJournal(path);
    const { client, writes } = harness({ fail: true });
    const payload = { title: "Private", about: "", private: true, broadcast: true,
      prepared: { operation: "channel_create", actor_id:"1", conversation_kind: "channel", title: "Private", broadcast: true, megagroup: false, private: true } };
    const requestId = "action_" + "b".repeat(64);
    const args = { accountId: "telegram:1", operation: "channel_create", payload, requestId };
    const first = await executeTelegramAdmin(client, Api, journal, args);
    assert.equal(first.status, "unknown");
    const afterRestart = new TelegramAdminJournal(path);
    const replay = await executeTelegramAdmin(client, Api, afterRestart, args);
    assert.equal(replay.status, "unknown");
    assert.equal(writes.length, 1);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("admin TL invocation disables GramJS RPC retries only on a request-local view", async () => {
  const calls=[];const client={_requestRetries:5,calls,async invoke(){this.calls.push(this._requestRetries);assert.equal(this._requestRetries,1);throw new Error("RPC failure");}};
  await assert.rejects(invokeTelegramAdminOnce(client,{}),/RPC failure/);
  assert.equal(client._requestRetries,5);
  assert.deepEqual(calls,[1]);
});

function inviteArgs(requestId="action_"+"e".repeat(64),operation="group_invite"){
 return {accountId:"telegram:1",operation,requestId,payload:{peer_id:"-42",participant_id:"9",conversation_kind:"group",
  prepared:{operation,actor_id:"1",peer_id:"-42",conversation_kind:"group",participant:{id:"9",name:"User9"}}}};
}

test("lost membership ACK is reconciled from exact full chat without replay",async()=>{
 const dir=mkdtempSync(join(tmpdir(),"uio-admin-readback-"));
 try{
  const path=join(dir,"journal"),journal=new TelegramAdminJournal(path),{client,writes,members}=harness();
  const original=client.invoke;let lost=false;
  client.invoke=async function(request){const got=await original(request);if(request instanceof Api.messages.AddChatUser&&!lost){lost=true;throw Error("synthetic ACK loss");}return got;};
  const args=inviteArgs(),result=await executeTelegramAdmin(client,Api,journal,args);
  assert.equal(result.status,"complete");assert.equal(result.readback_verified,true);assert.equal(writes.length,1);assert.ok(members.has("9"));
  const status=await readTelegramAdminStatus(client,Api,new TelegramAdminJournal(path),{accountId:args.accountId,requestId:args.requestId});
  assert.equal(status.status,"complete");assert.equal(writes.length,1);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

test("ACK retained before unavailable readback is reconciled after restart without POST",async()=>{
 const dir=mkdtempSync(join(tmpdir(),"uio-admin-readback-"));
 try{
  const path=join(dir,"journal"),journal=new TelegramAdminJournal(path),{client,writes}=harness();
  const args={accountId:"telegram:1",operation:"group_create",requestId:"action_"+"f".repeat(64),
   payload:{title:"Group",participant_ids:["9"]}};
  const original=client.invoke;let unavailable=true;
  client.invoke=async function(request){if(unavailable&&request instanceof Api.messages.GetFullChat)throw Error("synthetic read outage");return original(request);};
  const first=await executeTelegramAdmin(client,Api,journal,args);assert.equal(first.status,"unknown");assert.equal(first.peer_id,"-42");assert.equal(writes.length,1);
  unavailable=false;
  const status=await readTelegramAdminStatus(client,Api,new TelegramAdminJournal(path),{accountId:args.accountId,requestId:args.requestId});
  assert.equal(status.status,"partial");assert.deepEqual(status.missing_invitees,["9"]);assert.equal(status.readback_verified,true);assert.equal(writes.length,1);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

test("before-effect membership drop allows one exact-state retry, never blind retry",async()=>{
 const dir=mkdtempSync(join(tmpdir(),"uio-admin-readback-"));
 try{
  const journal=new TelegramAdminJournal(join(dir,"journal")),{client,members}=harness();
  const original=client.invoke;let mutations=0,reads=0;
  client.invoke=async function(request){if(request instanceof Api.messages.GetFullChat)reads++;
   if(request instanceof Api.messages.AddChatUser&&++mutations===1)throw Error("synthetic before effect");return original(request);};
  const result=await executeTelegramAdmin(client,Api,journal,inviteArgs());
  assert.equal(result.status,"complete");assert.equal(mutations,2);assert.ok(reads>=2);assert.ok(members.has("9"));
 }finally{rmSync(dir,{recursive:true,force:true});}
});

test("partial/inaccessible participant list cannot prove membership absence",async()=>{
 const dir=mkdtempSync(join(tmpdir(),"uio-admin-readback-"));
 try{
  const journal=new TelegramAdminJournal(join(dir,"journal")),{client,writes}=harness();
  const original=client.invoke;
  client.invoke=async function(request){if(request instanceof Api.messages.GetFullChat)return {fullChat:{id:42,participants:{className:"ChatParticipantsForbidden",chatId:42}},chats:[{className:"Chat",id:42,creator:true,title:"Basic"}]};return original(request);};
  const result=await executeTelegramAdmin(client,Api,journal,inviteArgs());
  assert.equal(result.status,"unknown");assert.equal(writes.length,1);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
