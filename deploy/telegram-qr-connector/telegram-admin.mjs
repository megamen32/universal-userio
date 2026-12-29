import { closeSync, existsSync, fsyncSync, openSync, readFileSync, writeSync } from "node:fs";
import { createHash } from "node:crypto";

const operations = new Set(["group_create", "group_invite", "group_remove", "channel_create", "channel_delete"]);
const normalize = (value) => Array.isArray(value) ? value.map(normalize)
  : value && typeof value === "object" ? Object.fromEntries(Object.keys(value).sort().map((key) => [key, normalize(value[key])])) : value;
const canonical = (value) => JSON.stringify(normalize(value));
const hash = (value) => createHash("sha256").update(canonical(value)).digest("hex");

export class TelegramAdminJournal {
  constructor(path) {
    this.path = path;
    this.rows = new Map();
    this.inFlight = new Map();
    if (existsSync(path)) for (const line of readFileSync(path, "utf8").split("\n")) {
      if (!line) continue;
      try { const row = JSON.parse(line); this.rows.set(row.request_id, row); } catch { /* ignore a torn final row */ }
    }
  }
  put(row) {
    const fd=openSync(this.path,"a",0o600);
    try { writeSync(fd,JSON.stringify(row)+"\n"); fsyncSync(fd); } finally { closeSync(fd); }
    this.rows.set(row.request_id, row);
  }
}

function assertPeerId(value) {
  if (typeof value !== "string" || !/^-?[1-9][0-9]*$/.test(value)) throw new Error("exact_peer_id_required");
  return value;
}

async function preflight(client, Api, operation, payload) {
  if (!operations.has(operation) || !payload || typeof payload !== "object" || Array.isArray(payload)) throw new Error("invalid_telegram_admin_operation");
  const actor=await client.getMe();
  if (!actor || actor.className!=="User" || !actor.id) throw new Error("telegram_account_identity_unavailable");
  if (operation === "group_create") {
    const title=String(payload.title || "").trim();
    if (!title || title.length>128) throw new Error("invalid_group_title");
    if (!Array.isArray(payload.participant_ids) || payload.participant_ids.length < 1 || payload.participant_ids.length > 50) throw new Error("participants_required");
    if (new Set(payload.participant_ids).size!==payload.participant_ids.length) throw new Error("duplicate_participant");
    if (new Set(payload.participant_ids).size!==payload.participant_ids.length) throw new Error("duplicate_participant");
    const participants = [];
    for (const id of payload.participant_ids) {
      if (typeof id !== "string" || !/^[1-9][0-9]*$/.test(id) || id === String(actor.id)) throw new Error("invalid_or_self_participant");
      const entity = await client.getEntity(id);
      if (entity.className !== "User") throw new Error("participant_must_be_user");
      participants.push({ id: String(entity.id), name: [entity.firstName, entity.lastName].filter(Boolean).join(" ") || entity.username || String(entity.id) });
    }
    return { operation, actor_id:String(actor.id), conversation_kind: "group", participants };
  }
  if (operation === "channel_create") {
    const title = String(payload.title || "").trim();
    if (!title || title.length > 128 || String(payload.about || "").length > 255) throw new Error("invalid_channel_title_or_about");
    return { operation, actor_id:String(actor.id), conversation_kind: "channel", title, broadcast: true, megagroup: false, private: true };
  }
  const peerId = assertPeerId(String(payload.peer_id || ""));
  const peer = await client.getEntity(peerId);
  if (operation === "channel_delete") {
    if (peer.className !== "Channel" || peer.broadcast !== true || peer.megagroup === true || peer.creator !== true) throw new Error("owned_broadcast_channel_required");
    if (payload.confirmation_phrase !== `DELETE CHANNEL ${peerId}`) throw new Error("channel_delete_phrase_mismatch");
    return { operation, actor_id:String(actor.id), peer_id: peerId, conversation_kind: "channel", title: String(peer.title || ""), creator: true };
  }
  const isBasic = peer.className === "Chat";
  const isSupergroup = peer.className === "Channel" && peer.megagroup === true;
  if (!isBasic && !isSupergroup) throw new Error("group_or_supergroup_required");
  const id = String(payload.participant_id || "");
  if (!/^[1-9][0-9]*$/.test(id)) throw new Error("exact_telegram_user_id_required");
  if (id === String(actor.id)) throw new Error("cannot_target_own_account");
  const user = await client.getEntity(id);
  if (user.className !== "User") throw new Error("participant_must_be_user");
  if (operation === "group_remove" && isSupergroup && payload.ban_on_supergroup !== true) throw new Error("supergroup_removal_is_ban_requires_explicit_flag");
  return { operation, actor_id:String(actor.id), peer_id: peerId, conversation_kind: isBasic ? "group" : "channel",
    participant: { id: String(user.id), name: [user.firstName, user.lastName].filter(Boolean).join(" ") || user.username || id },
    ...(operation === "group_remove" && isSupergroup ? { effect: "ban" } : {}) };
}

export async function prepareTelegramAdmin(client, Api, operation, payload) {
  return preflight(client, Api, operation, payload);
}

export function invokeTelegramAdminOnce(client, request) {
  const view=Object.create(client);
  Object.defineProperties(view,{
    _requestRetries:{value:1},
    disconnect:{value:async function(){throw new Error("admin_mutation_will_not_reconnect_shared_client");}},
    connect:{value:async function(){throw new Error("admin_mutation_will_not_reconnect_shared_client");}},
    _switchDC:{value:async function(){throw new Error("admin_mutation_will_not_switch_shared_client_dc");}},
  });
  return view.invoke(request);
}


const membership=operation=>operation==="group_invite"||operation==="group_remove";
const exactPeer=(peer,kind)=>kind==="group"&&peer?.className==="Chat"? "-"+String(peer.id):
  kind==="channel"&&peer?.className==="Channel"?"-100"+String(peer.id):"";
const exactActor=async(client,claimed)=>String((await client.getMe())?.id||"")===claimed.prepared.actor_id;

async function fullBasic(client,Api,peerId){
  const peer=await client.getEntity(peerId);
  if(exactPeer(peer,"group")!==peerId)return null;
  const response=await client.invoke(new Api.messages.GetFullChat({chatId:peer.id}));
  const full=response?.fullChat, descriptor=(response?.chats||[]).find(row=>exactPeer(row,"group")===peerId);
  const list=full?.participants;
  if(!descriptor||descriptor.left===true||descriptor.deactivated===true||String(full?.id)!==String(peer.id)||
     list?.className!=="ChatParticipants"||String(list.chatId)!==String(peer.id)||!Array.isArray(list.participants))return null;
  const ids=list.participants.map(row=>String(row.userId||""));
  if(ids.some(id=>!/^[1-9][0-9]*$/.test(id))||new Set(ids).size!==ids.length||
     (descriptor.participantsCount!=null&&Number(descriptor.participantsCount)!==ids.length))return null;
  return {descriptor,members:new Set(ids)};
}

async function memberState(client,Api,claimed){
  const p=claimed.prepared;
  if(p.conversation_kind==="group"){
    const state=await fullBasic(client,Api,p.peer_id);
    return state?{present:state.members.has(p.participant.id),banned:false}:null;
  }
  const peer=await client.getEntity(p.peer_id);
  if(exactPeer(peer,"channel")!==p.peer_id||peer.megagroup!==true)return null;
  const user=await client.getInputEntity(p.participant.id);
  if(String(user?.userId)!==p.participant.id)return null;
  try{
    const response=await client.invoke(new Api.channels.GetParticipant({channel:peer,participant:user}));
    const row=response?.participant;
    if(String(row?.userId??row?.peer?.userId??"")!==p.participant.id)return null;
    if(row.className==="ChannelParticipantBanned")return {present:row.left!==true&&row.bannedRights?.viewMessages!==true,banned:row.bannedRights?.viewMessages===true};
    if(row.className==="ChannelParticipantLeft")return {present:false,banned:false};
    if(["ChannelParticipant","ChannelParticipantSelf","ChannelParticipantAdmin","ChannelParticipantCreator"].includes(row.className))
      return {present:true,banned:false};
    return null;
  }catch(error){
    if(String(error?.errorMessage||error?.message||"")==="USER_NOT_PARTICIPANT")return {present:false,banned:false};
    throw error;
  }
}
function desiredMembership(claimed,state){
  if(!state)return null;
  if(claimed.operation==="group_invite")return state.present;
  return claimed.prepared.effect==="ban"?state.banned:!state.present;
}

function knownReceipt(claimed,title=""){
  const p=claimed.prepared;
  return {ok:true,status:"complete",account_id:claimed.account_id,operation:claimed.operation,
    peer_id:claimed.peer_id,conversation_kind:p.conversation_kind,receipt:claimed.receipt,
    ...(p.participant?{participant_id:p.participant.id}:{}),...(p.effect?{effect:p.effect}:{}),
    ...(title?{title}:{}),readback_verified:true};
}
function unknownReceipt(row){
  return {ok:true,status:"unknown",account_id:row.account_id,operation:row.operation,
    peer_id:row.peer_id||"",receipt:row.receipt,error:"provider_outcome_unknown"};
}
function commitReadback(journal,row,result){
  journal.put({...row,status:result.status,result,updated_at:Date.now()});return result;
}

// Exact counter-reads. Never search by title, never send a mutation during status.
async function reconcile(client,Api,journal,row){
  if(row.status==="complete"||row.status==="partial")return {result:row.result,condition:null};
  if(!row.prepared||!row.peer_id)return {result:unknownReceipt(row),condition:null};
  let condition=null;
  try{
    if(!await exactActor(client,row))return {result:unknownReceipt(row),condition:null};
    if(membership(row.operation)){
      const observation=await memberState(client,Api,row);
      condition=desiredMembership(row,observation);
      if(condition===true)return {result:commitReadback(journal,row,knownReceipt(row)),condition};
    }else if(row.operation==="group_create"&&row.candidate){
      const read=await fullBasic(client,Api,row.peer_id);
      if(read&&read.descriptor.creator===true&&read.descriptor.title===row.title&&read.members.has(row.prepared.actor_id)){
        const missing=row.prepared.participants.map(x=>x.id).filter(id=>!read.members.has(id));
        if(missing.every(id=>row.candidate.missing_invitees.includes(id))){
          const result={...knownReceipt(row,row.title),status:missing.length?"partial":"complete",missing_invitees:missing};
          return {result:commitReadback(journal,row,result),condition:true};
        }
      }
    }else if(row.operation==="channel_create"&&row.candidate){
      const peer=await client.getEntity(row.peer_id);
      if(exactPeer(peer,"channel")===row.peer_id){
        const response=await client.invoke(new Api.channels.GetFullChannel({channel:peer}));
        const descriptor=(response?.chats||[]).find(item=>exactPeer(item,"channel")===row.peer_id);
        if(descriptor?.creator===true&&descriptor.broadcast===true&&descriptor.megagroup!==true&&
           !descriptor.username&&!(descriptor.usernames||[]).some(item=>item.active===true)&&descriptor.title===row.title&&
           String(response?.fullChat?.id)===String(peer.id)&&String(response?.fullChat?.about||"")===row.about)
          return {result:commitReadback(journal,row,knownReceipt(row,row.title)),condition:true};
      }
    }
  }catch{/* No conclusive remote read. The durable claim/candidate survives. */}
  return {result:unknownReceipt(row),condition};
}

export async function readTelegramAdminStatus(client,Api,journal,{accountId,requestId}){
  if(typeof requestId!=="string"||!/^action_[0-9a-f]{64}$/.test(requestId))throw Error("valid_request_id_required");
  const row=journal.rows.get(requestId);
  if(!row||row.account_id!==accountId)throw Error("telegram_admin_request_not_found");
  if(journal.inFlight.has(requestId))return unknownReceipt(row);
  return (await reconcile(client,Api,journal,row)).result;
}

async function invokeMembership(client,Api,claimed){
  if(!await exactActor(client,claimed))throw Error("telegram_admin_actor_changed");
  const p=claimed.prepared,peer=await client.getEntity(p.peer_id),user=await client.getInputEntity(p.participant.id);
  if(exactPeer(peer,p.conversation_kind)!==p.peer_id||String(user?.userId)!==p.participant.id)throw Error("telegram_admin_target_changed");
  if(claimed.operation==="group_invite"){
    if(p.conversation_kind==="group")await invokeTelegramAdminOnce(client,new Api.messages.AddChatUser({chatId:peer.id,userId:user,fwdLimit:0}));
    else await invokeTelegramAdminOnce(client,new Api.channels.InviteToChannel({channel:peer,users:[user]}));
  }else if(p.conversation_kind==="group"){
    await invokeTelegramAdminOnce(client,new Api.messages.DeleteChatUser({chatId:peer.id,userId:user,revokeHistory:false}));
  }else{
    await invokeTelegramAdminOnce(client,new Api.channels.EditBanned({channel:peer,participant:user,
      bannedRights:new Api.ChatBannedRights({viewMessages:true,untilDate:0})}));
  }
}
async function runMembership(client,Api,journal,row,allowFirst){
  // Absolute target membership/ban state can be checked before a write, and
  // a lost ACK can be resolved without a second mutation. On a confirmed
  // opposite state only, reapply the same desired state once.
  let checked=await reconcile(client,Api,journal,row);
  if(checked.result.status==="complete")return checked.result;
  while((!row.attempts&&allowFirst||checked.condition===false&&!row.candidate)&&(row.attempts||0)<2){
    row={...row,attempts:(row.attempts||0)+1,status:"sending",updated_at:Date.now()};
    journal.put(row);
    try{
      await invokeMembership(client,Api,row);
      row={...row,candidate:{acknowledged:true},updated_at:Date.now()};
      journal.put(row);
    }catch{/* Query actual exact state before considering any reapply. */}
    checked=await reconcile(client,Api,journal,row);
    if(checked.result.status==="complete")return checked.result;
  }
  journal.put({...row,status:"unknown",updated_at:Date.now()});return unknownReceipt(row);
}

export async function executeTelegramAdmin(client, Api, journal, { accountId, operation, payload, requestId }) {
  if(typeof requestId!=="string"||!/^action_[0-9a-f]{64}$/.test(requestId))throw Error("valid_request_id_required");
  const fingerprint=hash({accountId,operation,payload}),prior=journal.rows.get(requestId);
  if(prior&&prior.fingerprint!==fingerprint)throw Error("telegram_admin_idempotency_conflict");
  if(journal.inFlight.has(requestId)){
    if(journal.inFlight.get(requestId)!==fingerprint)throw Error("telegram_admin_idempotency_conflict");
    return unknownReceipt(prior||{account_id:accountId,operation,peer_id:String(payload.peer_id||""),receipt:"telegram-admin:"+requestId});
  }
  journal.inFlight.set(requestId,fingerprint);
  try{
    if(prior){
      if(prior.status==="complete"||prior.status==="partial")return prior.result;
      if(prior.prepared&&membership(operation))return await runMembership(client,Api,journal,prior,false);
      return (await reconcile(client,Api,journal,prior)).result;
    }
    const prepared=await preflight(client,Api,operation,payload);
    if(accountId!=="telegram:"+prepared.actor_id)throw Error("telegram_admin_actor_changed");
    if(payload.prepared&&hash(payload.prepared)!==hash(prepared))throw Error("telegram_admin_target_changed");
    let row={request_id:requestId,fingerprint,status:"sending",account_id:accountId,operation,
      peer_id:prepared.peer_id||"",receipt:"telegram-admin:"+requestId,prepared,
      title:String(payload.title||prepared.title||"").trim(),about:String(payload.about||""),attempts:0,updated_at:Date.now()};
    journal.put(row);
    if(membership(operation))return await runMembership(client,Api,journal,row,true);
    try{
      if(operation==="group_create"){
        const users=[];
        for(const participant of prepared.participants)users.push(await client.getInputEntity(participant.id));
        const updates=await invokeTelegramAdminOnce(client,new Api.messages.CreateChat({users,title:row.title}));
        const matches=(updates.chats||[]).filter(item=>item.className==="Chat");
        if(matches.length!==1||!/^[1-9][0-9]*$/.test(String(matches[0].id)))throw Error("group_creation_result_unverifiable");
        row={...row,peer_id:"-"+String(matches[0].id),candidate:{missing_invitees:(updates.missingInvitees||[]).map(user=>String(user.userId||user.id||""))}};
      }else if(operation==="channel_create"){
        const updates=await invokeTelegramAdminOnce(client,new Api.channels.CreateChannel({broadcast:true,megagroup:false,title:row.title,about:row.about}));
        const matches=(updates.chats||[]).filter(item=>item.className==="Channel"&&item.broadcast===true);
        if(matches.length!==1||!/^[1-9][0-9]*$/.test(String(matches[0].id)))throw Error("channel_creation_result_unverifiable");
        row={...row,peer_id:"-100"+String(matches[0].id),candidate:{acknowledged:true}};
      }else{
        const peer=await client.getEntity(prepared.peer_id);
        if(exactPeer(peer,"channel")!==prepared.peer_id||peer.broadcast!==true||peer.megagroup===true||peer.creator!==true)throw Error("channel_ownership_changed");
        await invokeTelegramAdminOnce(client,new Api.channels.DeleteChannel({channel:peer}));
        // An ACK is retained for legacy deletion. The API does not expose
        // authoritative tombstones: subsequent unavailable access is not proof.
        return commitReadback(journal,row,{...knownReceipt(row,prepared.title),readback_verified:false});
      }
      // Persist the provider's exact assigned ID before a potentially failed read.
      journal.put({...row,status:"unknown",updated_at:Date.now()});
      return (await reconcile(client,Api,journal,row)).result;
    }catch{
      journal.put({...row,status:"unknown",updated_at:Date.now()});
      return unknownReceipt(row);
    }
  }finally{journal.inFlight.delete(requestId);}
}
