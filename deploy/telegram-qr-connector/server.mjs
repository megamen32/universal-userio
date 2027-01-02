import {DOT_POLICY} from './dot-policy.mjs';
import {DotMediaIngress,hasSupportedImage,MAX_IMAGE_BYTES} from './dot-media.mjs';
import { createBoardDotNodeMount } from "./board-dot-mount.mjs";
import { ROOM as DOT_BOARD_ROOM } from "./dot-relay.mjs";
import { DotMirror, mirrorSendOptions, safeReplyContext, sensitiveText } from "./dot-mirror.mjs";
import {createExtensionCaller} from "./dot-extension-agent.mjs";
import {readGroupBinding,groupJournalPath} from "./dot-group-binding.mjs";
import {createGroupBotSender,createGroupBotMediaSender} from "./dot-group-send.mjs";
import {groupMemberPeer,installGroupMemberPrivate,privateReplyClarifications} from "./dot-group-private.mjs";
import {groupDotText,groupDotEntities,groupMediaKind} from "./dot-group-message.mjs";
import {routeGroupDotEvent} from "./dot-group-receive.mjs";
import {readGroupSettings,accessGroupSettings,groupTopicId,observeGroupMessage,resolveGroupTopicTitle} from "./dot-group-settings.mjs";
import {verifiedIncomingEcho,verifiedCaptionRecoveryAudit} from "./dot-incoming-reconcile.mjs";
import {validateMediaFiles} from "./dot-browser-media.mjs";
import {claimNotAccepted,validateReplayReply} from "./dot-safe-retry.mjs";
import { dotBrowserCall } from "./dot-browser-mcp.mjs";
import {createPrivateDotCaller} from './dot-private-extension.mjs';
import {AdditionalPrivateDots,readAdditionalBindings} from './dot-additional.mjs';
import { readDotBinding, isDedicatedDotBot, reserveDotBotBinding } from "./dot-binding.mjs";
import { DotRelay, OWNER as DOT_OWNER, canonicalPrivateSender, textHash } from "./dot-relay.mjs";
import http from "node:http";
import { botTokenFromMessage, assertBotIdentity, saveEncryptedBotToken, redactBotFatherToken, enrollExplicitBot, botCredentialPath } from "./bot-enrollment.mjs";
import { reconnectSavedBot } from "./bot-reconnect.mjs";
import {EnrollmentOwners,enrollmentPrincipal} from "./enrollment-owner.mjs";
import { spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, closeSync, createWriteStream, existsSync, fsyncSync, lstatSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, renameSync, rmdirSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { Api, TelegramClient } from "telegram";
import { getInputChannel } from "telegram/Utils.js";
import { CustomFile } from 'telegram/client/uploads.js';
import {dotTelegramMediaParams,dotTelegramMediaReceipts} from './dot-egress.mjs';
import {telegramFormatMatches} from './dot-format.mjs';
import {editDotText} from './dot-edit.mjs';
import { StringSession } from "telegram/sessions/index.js";
import { NewMessage, Raw } from "telegram/events/index.js";
// GramJS 2.26 events/index.js exports only Raw/NewMessage(NewEvent); the
// EditedMessage builder must come straight from its own CommonJS module.
import { EditedMessage } from "telegram/events/EditedMessage.js";
import { createHash, createHmac, timingSafeEqual } from "node:crypto";
import QRCode from "qrcode";
import { bodyAndAttachments, loadWhisperApiKey, telegramAudioDescriptor, transcribeTelegramAudio } from "./transcription.mjs";
import { bodyWithOrigin, forwardOrigin } from "./forward-origin.mjs";
import { duplicateReceipt, replyAttemptFields } from "./send-receipt.mjs";
import { telegramConversationKind, telegramGroupRoutingAttachment } from "./group-routing.mjs";
import { resolveMediaPeer } from './media-peer.mjs';
import { withTelegramAuthorClassification } from "./author-classification.mjs";
import { buildAgentDeliverEvent, isNumericTelegramPeerAllowed } from "./agent-deliver.mjs";
import { publicIngressState } from "./ingress-state.mjs";
import { syncContactProfiles } from "./contact-index.mjs";
import { resolveTelegramContact, peerProfile } from "./contact-resolve.mjs";
import { mirrorMetadata, confirmedDeletedIds, providerUnreadCount } from "./mirror-metadata.mjs";
import { loginAuthorized, normalizeLoginCode, normalizeLoginPhone } from "./login-api.mjs";
import { acknowledgeRead } from './read-receipt.mjs';
import { readDialogFolders } from './dialog-folders.mjs';
import { editOwnedTelegramText, TelegramEditRefused } from './message-edit.mjs';
import { sendTelegramReply, TelegramReplyRefused } from './message-reply.mjs';
import { scopedReactionTarget, resolveReactionPeer, readOwnReaction, setOwnReaction } from './message-reaction.mjs';
import { authRetryDelaySeconds, classifyAuthError, probeAuthorization } from './session-auth.mjs';
import { acquireSessionLock } from "./session-lock.mjs";
import { withTimeout } from "./sync-timeout.mjs";
import { acquireUnknownAdmission, acquireAccountLock } from "./ownership-lock.mjs";
import { PromisedNetSockets } from 'telegram/extensions/PromisedNetSockets.js';
import { httpConnectOptions } from './http-connect-socket.mjs';
import { ConnectionTCPObfuscated } from 'telegram/network/connection/TCPObfuscated.js';
import { telegramTransportOptions } from './transport-options.mjs';
import { logoutTelegramClient } from './account-disconnect.mjs';
import {accountLinkHandler,beginLogin,logoutVerified,openSession,sealSession} from './account-link.mjs';
import { chooseLoginSlot } from './login-slot.mjs';
import { entityLabel, entityName, resolveDialogLabel } from "./dialog-label.mjs";
import { TelegramAdminJournal, executeTelegramAdmin, prepareTelegramAdmin, readTelegramAdminStatus } from "./telegram-admin.mjs";
import { assertDeclaredMediaWithinLimit, boundedMediaLimit } from "./media-download-limit.mjs";
import { SendAttemptLedger, attemptState } from "./send-attempts.mjs";
import { captureTelegramState, confirmTelegramUpdate, confirmTelegramReplyUpdate,
  reconcileTelegramDifference, sendTelegramText, stableTelegramRandomId } from "./telegram-send-recovery.mjs";
import { attachmentResponseHeaders } from "./attachment-response.mjs";
import { historyEvidence } from './history-evidence.mjs';
import { tmpdir } from "node:os";
import { join as joinPath } from "node:path";
import { Transform, pipeline } from "node:stream";

const port = Number(process.env.PORT || 18095);
const publicPrefix = (process.env.PUBLIC_PREFIX || "").replace(/\/$/, "");
const stateDir = "/var/lib/universal-userio/telegram-qr";
const keyPath = "/var/lib/universal-userio/secrets/telegram-qr.agekey";
const sessionsDir = `${stateDir}/sessions`;
const inProgressSessionImports = new Set();
const sessionLockDir = `${stateDir}/session-locks`;
const ownershipLockDir = `${stateDir}/ownership-locks`;
const userIoUrl = process.env.UNIVERSAL_USERIO_URL || "http://127.0.0.1:18093";
// Optional non-interactive 2FA password (overpod-style): answered locally via
// SRP, never persisted. The interactive page form is the default path.
const env2faPassword = (process.env.TELEGRAM_2FA_PASSWORD || process.env.USERIO_TELEGRAM_2FA_PASSWORD || "").trim();
// Live ingestion leg: backfill recent dialogs and keep a connected client per
// saved session, pushing incoming messages into the UserIO inbox.
const routeId = (process.env.USERIO_TELEGRAM_ROUTE_ID || "telegram").trim();
const syncDialogs = Number(process.env.TG_SYNC_DIALOGS || 20);
const syncPerDialog = Number(process.env.TG_SYNC_PER_DIALOG || 5);
const unreadDialogLimit = Math.min(200, Math.max(20, Number(process.env.TG_UNREAD_DIALOGS || 100)));
const syncRetrySeconds = Number(process.env.TG_SYNC_RETRY_SECONDS || 30);
const syncOperationTimeoutMs = Math.max(10_000, Number(process.env.USERIO_TELEGRAM_SYNC_TIMEOUT_SECONDS || 45) * 1000);
const slots = new Map();
const syncs = new Map();
const syncControls = new Map();
const unreadRefreshTimers = new Map();
const unreadRefreshLast = new Map();
// Live delivery registry: slot -> { client, labelPeers: Map<chat label, entity>,
// idPeers: Map<chat id, entity> } filled during dialog sync so POST /send can
// route approved replies through the one process that owns each Telegram
// session (auth keys are never shared).
const liveSlots = new Map();
const botEnrollments = new Set();
const disconnectedSlots = new Set();
let nextSlot = 1;
let promptSeq = 0;
const accountRegistrations = new Map();
const agentDeliverUrl = String(process.env.USERIO_AGENT_DELIVER_URL || "").trim();
const agentDeliverSecret = String(process.env.USERIO_AGENT_DELIVER_HMAC_SECRET || "").trim();
const agentDeliverChatId = String(process.env.USERIO_AGENT_DELIVER_CHAT_ID || "").trim();
const agentDeliverChats = String(process.env.USERIO_AGENT_DELIVER_CHATS || agentDeliverChatId || "")
  .split(",").map((value) => value.trim()).filter(Boolean);
const agentDeliverDebounceMs = Math.max(1_000, Number(process.env.USERIO_AGENT_DELIVER_DEBOUNCE_SECONDS || 300) * 1000);
const agentDeliverName = String(process.env.USERIO_AGENT_DELIVER_NAME || "secretary-excode").trim();
const agentDeliverCwd = String(process.env.USERIO_AGENT_DELIVER_CWD || "/home/roomhacker/excode").trim();
const agentDeliverHermesSessionId = String(process.env.USERIO_AGENT_DELIVER_HERMES_SESSION_ID || "").trim();
const agentDeliverIgnoredChats = String(process.env.USERIO_AGENT_IGNORED_CHATS || "")
  .split(",").map((value) => value.trim()).filter(Boolean);
const agentDeliverCallbackSecret = String(process.env.USERIO_AGENT_DELIVER_CALLBACK_HMAC_SECRET || "").trim();
const agentDeliverReceiptPath = `${stateDir}/agent-deliver-callbacks.jsonl`;
// Durable journal of approved send attempts. It binds each attempt id to the
// provider message id, to a refusal before provider IO, or to the honest
// in-flight state, so an uncertain outcome is resolvable without a resend.
const sendAttempts = new SendAttemptLedger(`${stateDir}/send-attempts.json`);
const telegramAdminJournal = new TelegramAdminJournal(`${stateDir}/admin-actions.jsonl`);
const agentDeliverDebouncePath = `${stateDir}/agent-deliver-debounce.json`;
const agentDeliverDebounce = new Map();
const agentDeliverTimers = new Map();

const whisperApiKey = loadWhisperApiKey();
if (!whisperApiKey) console.warn("Telegram auto-transcription disabled: Whisper secret unavailable");

mkdirSync(sessionsDir, { recursive: true, mode: 0o700 });
restoreAgentDeliverDebounce();
const profilePath = `${stateDir}/slot-profiles.json`;
const slotProfiles = existsSync(profilePath) ? JSON.parse(readFileSync(profilePath, "utf8")) : {};
function saveSlotProfile(slot, accountId) {
  if (accountId) slotProfiles[slot] = accountId; else delete slotProfiles[slot];
  const next = `${profilePath}.next`;
  writeFileSync(next, JSON.stringify(slotProfiles), { mode: 0o600 });
  chmodSync(next, 0o600); renameSync(next, profilePath);
}
const enrollmentOwners=new EnrollmentOwners(`${stateDir}/slot-owners.json`,process.env.USERIO_TELEGRAM_USER_ID||"user_owner");
const registryPath = `${stateDir}/profiles.json`;
const profiles = existsSync(registryPath) ? JSON.parse(readFileSync(registryPath, "utf8")) : {};
function saveProfiles() {
  const next = `${registryPath}.next`;
  writeFileSync(next, JSON.stringify(profiles), { mode: 0o600 });
  chmodSync(next, 0o600); renameSync(next, registryPath);
}
function profileKey(owner, accountId) { return `${owner}/${accountId}`; }
function rememberProfile(slot, accountId, name) {
  const owner = enrollmentOwners.owner(slot), key = profileKey(owner, accountId);
  const previous = profiles[key];
  const number = previous?.number || Math.max(0, ...Object.values(profiles).filter(p => p.owner === owner).map(p => p.number || 0)) + 1;
  profiles[key] = { owner, accountId, number, name: previous?.name || name || accountId, slot };
  saveProfiles();
  return profiles[key];
}
async function profileState(browserOwner) {
  const owner = browserOwner.principal.user_id;
  const accounts = (await registeredAccounts(browserOwner.headers)).filter(a => a.provider === "telegram");
  const raw = enrollmentOwners.filter(publicState(), owner);
  const isBot = accountId => {
    const id = /^telegram:(\d{5,20})$/.exec(accountId || "")?.[1];
    if (!id) return false;
    return [...liveSlots.entries()].some(([slot, live]) => enrollmentOwners.allowed(slot, owner)
      && live.accountId === accountId && live.self?.bot === true)
      || existsSync(botCredentialPath(`${stateDir}/credentials/bots`, owner, id));
  };
  const rows = accounts.map(account => {
    const profile = profiles[profileKey(owner, account.id)];
    const current = raw.find(row => profile ? row.id === profile.slot : row.accountId === account.id);
    return { ...(current || { status: "reconnect-required", sync: "missing-session", qr: "" }),
      id: account.id, accountId: account.id, isBot: isBot(account.id), canReconnectBot: !!profile && isBot(account.id) && enrollmentOwners.allowed(profile.slot, owner) && !!current && current.sync === 'relogin-required', profileNumber: profile?.number || 0,
      profileName: profile?.name || account.display_name || account.id };
  });
  // Pending login challenges are enrollments, never additional account identities.
  rows.push(...raw.filter(row => !row.accountId && !["connected", "connected-unregistered"].includes(row.status)));
  return rows.sort((a, b) => (a.profileNumber || 999999) - (b.profileNumber || 999999));
}
const linkSecret=process.env.USERIO_LINK_SECRET;
const linkControls=new Map();
const linkedSlot=slot=>enrollmentOwners.owner(slot).startsWith('link_');
const linkHandler=accountLinkHandler({secret:linkSecret,origin:process.env.USERIO_LINK_ORIGIN,
  base:userIoUrl,body:readJsonBody,start:startLink,control:linkControl});
for (const file of readdirSync(sessionsDir)) {
  const grant=/^(account-\d+)\.grant$/.exec(file);
  if(grant){
    const slot=grant[1];
    nextSlot=Math.max(nextSlot,Number(slot.slice(8))+1);
    if(linkSecret && linkedSlot(slot)) void restoreGrant(slot).catch(()=>{});
    continue;
  }
  const match = /^account-(\d+)\.session$/.exec(file);
  if (!match) continue;
  const id = `account-${match[1]}`;
  slots.set(id, { status: "connected", accountId: slotProfiles[id] || "" });
  nextSlot = Math.max(nextSlot, Number(match[1]) + 1);
  void syncAccount(id);
}
// An enrollment that never finished keeps its ownership binding without a session
// file; handing its id out again reads as another user's enrollment and fails the page.
for (const id of [...Object.keys(enrollmentOwners.owners), ...Object.keys(slotProfiles)]) {
  const match = /^account-(\d+)$/.exec(id);
  if (match) nextSlot = Math.max(nextSlot, Number(match[1]) + 1);
}

function secretPath(name) {
  return `${stateDir}/credentials/${name === "telegram_qr_api_id" ? "api_id" : "api_hash"}.age`;
}

function decrypt(name) {
  const result = spawnSync("age", ["--decrypt", "-i", keyPath, secretPath(name)], { encoding: "utf-8" });
  if (result.status !== 0) throw new Error("secure Telegram credential is unavailable");
  return result.stdout.trim();
}

function credentials() {
  return { apiId: Number(decrypt("telegram_qr_api_id")), apiHash: decrypt("telegram_qr_api_hash") };
}

function registerAccount(slot, user, { headers = null, canReply = null } = {}) {
  const personalHeaders=headers || enrollmentOwners.registrationHeaders(slot);
  const displayName = (headers ? user.firstName : profiles[profileKey(enrollmentOwners.owner(slot), `telegram:${user.id}`)]?.name)
    || [user.firstName, user.lastName].filter(Boolean).join(" ") || user.username || `Telegram ${user.id}`;
  const body = JSON.stringify({
    id: `telegram:${user.id}`,
    provider: "telegram",
    display_name: displayName,
    can_read: true,
    can_reply: canReply === null ? Boolean(personalHeaders) : canReply,
    credential_ref: `telegram-qr:${slot}`,
    enabled: true,
  });
  return new Promise((resolve, reject) => {
    const target = new URL("/v1/accounts", userIoUrl);
    const request = http.request(target, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Content-Length": Buffer.byteLength(body),
        ...(personalHeaders||{Authorization:`Bearer ${process.env.USERIO_API_TOKEN || ""}`}),
      },
    }, (response) => {
      response.resume();
      response.on("end", () => response.statusCode === 202 ? resolve(displayName) : reject(new Error(`UserIO returned HTTP ${response.statusCode}`)));
    });
    request.setTimeout(10000, () => request.destroy(new Error("Account registration timeout; reconcile before retry")));
    request.once("error", reject);
    request.end(body);
  });
}

// Read through the same owner-scoped API used by the browser. Never infer
// ownership from a Telegram identity observed in another user's live slot.
function registeredAccounts(headers) {
  return new Promise((resolve, reject) => {
    const request = http.get(new URL("/v1/accounts", userIoUrl), { headers }, response => {
      let body = "";
      response.on("data", chunk => { body += chunk; if (body.length > 1024 * 1024) request.destroy(new Error("Account list too large")); });
      response.on("end", () => {
        try {
          if (response.statusCode !== 200) throw new Error(`UserIO returned HTTP ${response.statusCode}`);
          resolve(JSON.parse(body).accounts || []);
        } catch (error) { reject(error); }
      });
    });
    request.setTimeout(5000, () => request.destroy(new Error("Account lookup timeout")));
    request.on("error", reject);
  });
}

function normalizeTelegramChatId(value) {
  const raw = String(value || "").trim();
  if (raw.startsWith("-100")) return raw.slice(4);
  return raw.startsWith("-") ? raw.slice(1) : raw;
}

function normalizeChatLabel(value) {
  return String(value || "").trim().toLocaleLowerCase("ru-RU");
}

function agentDeliverEnabledFor(chatKey, label) {
  if (!agentDeliverUrl || !agentDeliverSecret || agentDeliverChats.length === 0) return false;
  return isNumericTelegramPeerAllowed(chatKey, agentDeliverChats);
}

function userIoEventAllowed({ accountId, chatKey, conversationId, envelope }) {
  const body = JSON.stringify({ source: "telegram", account_id: accountId,
    peer_id: chatKey, conversation_id: conversationId, message_id: envelope.message_id });
  return new Promise((resolve, reject) => {
    const target = new URL("/v1/workspace/policy/evaluate", userIoUrl);
    const request = http.request(target, { method: "POST", headers: {
      "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body),
      Authorization: `Bearer ${process.env.USERIO_API_TOKEN || ""}`,
    }}, (response) => {
      let data = ""; response.on("data", (chunk) => { data += chunk; });
      response.on("end", () => {
        if (response.statusCode !== 200) return reject(new Error(`UserIO policy HTTP ${response.statusCode}`));
        try { resolve(JSON.parse(data).allowed === true); } catch (error) { reject(error); }
      });
    });
    request.once("error", reject); request.setTimeout(10000, () => request.destroy(new Error("UserIO policy timeout"))); request.end(body);
  });
}

function hmacV2(secret, method, path, timestamp, idempotencyKey, body) {
  const digest = createHash("sha256").update(body).digest("hex");
  const canonical = [method.toUpperCase(), path, timestamp, idempotencyKey, digest].join("\n");
  return `sha256=${createHmac("sha256", secret).update(canonical).digest("hex")}`;
}

function postAgentDeliver(chatKey, label, envelope, messageCount = 1) {
  if (!agentDeliverEnabledFor(chatKey, label)) return Promise.resolve(null);
  const normalizedChatId = normalizeTelegramChatId(chatKey);
  const event = buildAgentDeliverEvent({
    normalizedChatId, peerId: chatKey, label, envelope, messageCount,
    accountId: envelope.account_id || "",
    quietSeconds: Math.round(agentDeliverDebounceMs / 1000),
    agentName: agentDeliverName, agentCwd: agentDeliverCwd,
    hermesSessionId: agentDeliverHermesSessionId,
    ignoredChats: agentDeliverIgnoredChats,
  });
  const eventId = event.event_id;
  const body = JSON.stringify(event);
  const target = new URL(agentDeliverUrl);
  const timestamp = String(Math.floor(Date.now() / 1000));
  const signature = hmacV2(agentDeliverSecret, "POST", target.pathname, timestamp, eventId, body);
  return new Promise((resolve, reject) => {
    const request = http.request(target, { method: "POST", headers: {
      "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body),
      "X-Webhook-Timestamp": timestamp, "X-Webhook-Signature": signature, "Idempotency-Key": eventId,
    }}, (response) => {
      let data = ""; response.on("data", (chunk) => { data += chunk; });
      response.on("end", () => response.statusCode === 202 ? resolve(data ? JSON.parse(data) : true) : reject(new Error(`agent-deliver HTTP ${response.statusCode}: ${data.slice(0,200)}`)));
    });
    request.once("error", reject); request.setTimeout(10000, () => request.destroy(new Error("agent-deliver request timeout"))); request.end(body);
  });
}

function persistAgentDeliverDebounce() {
  const state = Object.fromEntries(agentDeliverDebounce.entries());
  writeFileSync(agentDeliverDebouncePath, JSON.stringify(state, null, 2) + "\n", { mode: 0o600 });
}

function scheduleAgentDeliverTimer(key) {
  const existing = agentDeliverTimers.get(key);
  if (existing) clearTimeout(existing);
  const entry = agentDeliverDebounce.get(key);
  if (!entry) return;
  const waitMs = Math.max(0, entry.updatedAt + agentDeliverDebounceMs - Date.now());
  const timer = setTimeout(async () => {
    agentDeliverTimers.delete(key);
    const current = agentDeliverDebounce.get(key);
    if (!current) return;
    if (Date.now() < current.updatedAt + agentDeliverDebounceMs) {
      scheduleAgentDeliverTimer(key);
      return;
    }
    try {
      if (await userIoEventAllowed(current)) {
        await postAgentDeliver(current.chatKey, current.label, current.envelope, current.messageCount);
      }
      agentDeliverDebounce.delete(key);
      persistAgentDeliverDebounce();
      console.log(`agent-deliver quiet ${current.label}: ${current.messageCount} message(s), last ${current.envelope.message_id}`);
    } catch (error) {
      console.error(`agent-deliver quiet ${current.label}:`, (error && error.message) || error);
      current.updatedAt = Date.now();
      persistAgentDeliverDebounce();
      scheduleAgentDeliverTimer(key);
    }
  }, waitMs);
  if (typeof timer.unref === "function") timer.unref();
  agentDeliverTimers.set(key, timer);
}

function debounceAgentDeliver(chatKey, label, envelope, accountId, conversationId) {
  if (!agentDeliverEnabledFor(chatKey, label)) return;
  const key = `${accountId}:${chatKey}`;
  const previous = agentDeliverDebounce.get(key);
  agentDeliverDebounce.set(key, {
    chatKey,
    label,
    accountId,
    conversationId,
    envelope: {
      message_id: envelope.message_id,
      account_id: accountId,
      attachments: (envelope.attachments || []).filter((item) => item.kind === "telegram_routing"),
    },
    messageCount: ((previous && previous.messageCount) || 0) + 1,
    updatedAt: Date.now(),
  });
  persistAgentDeliverDebounce();
  scheduleAgentDeliverTimer(key);
}

function restoreAgentDeliverDebounce() {
  try {
    const raw = JSON.parse(readFileSync(agentDeliverDebouncePath, "utf8"));
    for (const [key, value] of Object.entries(raw || {})) {
      if (!value || !value.chatKey || !value.accountId || !value.conversationId ||
          !(value.envelope && value.envelope.message_id)) continue;
      agentDeliverDebounce.set(key, value);
      scheduleAgentDeliverTimer(key);
    }
  } catch (error) {
    if (error && error.code !== "ENOENT") console.error("agent-deliver debounce restore:", error.message || error);
  }
}

function verifyCallbackSignature(req, body) {
  if (!agentDeliverCallbackSecret) return false;
  const timestamp = String(req.headers["x-webhook-timestamp"] || "").trim();
  const supplied = String(req.headers["x-webhook-signature"] || "").trim();
  if (!timestamp || !supplied) return false;
  const expected = `sha256=${createHmac("sha256", agentDeliverCallbackSecret).update(`${timestamp}.${body}`).digest("hex")}`;
  const a = Buffer.from(supplied); const b = Buffer.from(expected);
  return a.length === b.length && timingSafeEqual(a, b);
}

function postInbox(accountId, envelope) {
  return postUserIO("/v1/messages", { route_id: routeId, account_id: accountId, message: envelope });
}
function postUserIO(path, payload) {
  const body = JSON.stringify(payload);
  return new Promise((resolve, reject) => {
    const target = new URL(path, userIoUrl);
    const request = http.request(target, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Content-Length": Buffer.byteLength(body),
        Authorization: `Bearer ${process.env.USERIO_API_TOKEN || ""}`,
      },
    }, (response) => {
      let data = "";
      response.on("data", (chunk) => { data += chunk; });
      response.on("end", () => response.statusCode === 202
        ? resolve(JSON.parse(data))
        : reject(new Error(`UserIO returned HTTP ${response.statusCode}: ${data.slice(0, 200)}`)));
    });
    request.once("error", reject);
    request.setTimeout(20000, () => request.destroy(new Error("UserIO request timeout")));
    request.end(body);
  });
}

function telegramProxy() {
  const ip = String(process.env.TELEGRAM_PROXY_IP || "").trim();
  const port = Number(process.env.TELEGRAM_PROXY_PORT || 0);
  if (!ip || !Number.isSafeInteger(port) || port <= 0) return null;
  const secret = String(process.env.TELEGRAM_PROXY_SECRET || "").trim();
  if (secret) return { ip, port, secret, MTProxy: true };
  const proxy = { ip, port, socksType: Number(process.env.TELEGRAM_PROXY_SOCKS_TYPE || 5) };
  if (process.env.TELEGRAM_PROXY_USERNAME) proxy.username = process.env.TELEGRAM_PROXY_USERNAME;
  if (process.env.TELEGRAM_PROXY_PASSWORD) proxy.password = process.env.TELEGRAM_PROXY_PASSWORD;
  return proxy;
}

function telegramClientOptions(connectionRetries, retryDelay) {
  const options = { connectionRetries, ...telegramTransportOptions(process.env.TELEGRAM_TRANSPORT, ConnectionTCPObfuscated) };
  if (retryDelay) options.retryDelay = retryDelay;
  const httpProxy = String(process.env.TELEGRAM_HTTP_PROXY_URL || '').trim();
  if (httpProxy) return { ...options, ...httpConnectOptions(httpProxy, PromisedNetSockets) };
  const proxy = telegramProxy();
  if (proxy) options.proxy = proxy;
  return options;
}

function newClient() {
  const { apiId, apiHash } = credentials();
  return new TelegramClient(new StringSession(""), apiId, apiHash, telegramClientOptions(3, 0));
}

function newSyncClient(sessionString) {
  const { apiId, apiHash } = credentials();
  return new TelegramClient(new StringSession(sessionString), apiId, apiHash, telegramClientOptions(5, 2000));
}

// Shared 2FA password prompt: env password (non-interactive) or the page form.
// Never dead-ends: the promise resolves when the form is submitted.
function passwordCallback(slot) {
  return async (hint) => {
    if (env2faPassword && !enrollmentOwners.owners[slot]) return env2faPassword;
    const state = slots.get(slot) || {};
    promptSeq += 1;
    return await new Promise((resolve) => {
      slots.set(slot, { ...state, status: "password-required", passwordHint: hint || "", passwordResolve: resolve, promptSeq });
    });
  };
}

// GramJS semantics: true stops the attempt, false retries.
function errorLogger() {
  let authErrors = 0;
  return async (error) => {
    const message = (error && (error.errorMessage || error.message)) || "unknown";
    console.error("Telegram auth error:", message);
    authErrors += 1;
    return authErrors >= 5;
  };
}

async function finishLogin(loginSlot, client, user) {
  const accountId = `telegram:${user.id}`;
  const owner = enrollmentOwners.owner(loginSlot);
  // Re-login of a known identity reuses its slot instead of allocating a new one.
  const known = new Map(Object.entries(slotProfiles));
  for (const [id, state] of slots) known.set(id, liveSlots.get(id)?.accountId || state.accountId || known.get(id) || "");
  const slot = chooseLoginSlot({ slot: loginSlot, accountId, owner,
    candidates: [...known].map(([id, acc]) => ({ id, accountId: acc })),
    allowed: (id, o) => enrollmentOwners.allowed(id, o) });
  if (slot !== loginSlot) {
    console.log(`telegram login ${loginSlot}: ${accountId} already owns ${slot}; reusing it`);
    const auth = enrollmentOwners.auth.get(loginSlot);
    if (auth) enrollmentOwners.auth.set(slot, auth);
  }
  const key = `${owner}:${accountId}`;
  const previousRegistration = accountRegistrations.get(key) || Promise.resolve();
  const pending = previousRegistration.catch(() => {}).then(async () => {
    await stopSync(slot);
    disconnectedSlots.delete(slot);
    setSync(slot, { running: false, status: 'starting', lastError: '', authCode: '', providerCode: '', lastSyncAt: 0 });
    const displayName = [user.firstName, user.lastName].filter(Boolean).join(" ") || user.username || accountId;
    const file = `${sessionsDir}/${slot}.session`;
    // Publish complete bytes before the account reference can point here.
    const temporary = `${file}.next`;
    writeFileSync(temporary, client.session.save(), { mode: 0o600 });
    chmodSync(temporary, 0o600);
    renameSync(temporary, file);
    saveSlotProfile(slot, accountId);
    try {
      const headers = enrollmentOwners.registrationHeaders(slot)
        || { Authorization: `Bearer ${process.env.USERIO_API_TOKEN || ""}` };
      const accounts = await registeredAccounts(headers);
      // Public account responses intentionally omit credential references.
      // The connector persists its own verified slot-to-profile identities.
      const previous = accounts.some(account => account.provider === "telegram" && account.id === accountId);
      const retire = new Set();
      for (const [id, state] of slots) {
        if (previous && id !== slot && enrollmentOwners.allowed(id, owner)
            && (liveSlots.get(id)?.accountId || state.accountId) === accountId) retire.add(id);
      }
      await registerAccount(slot, user);
      enrollmentOwners.registered(slot);
      rememberProfile(slot, accountId, displayName);
      slots.set(slot, { status: "connected", name: displayName, accountId });
      if (slot !== loginSlot) clearSlot(loginSlot);
      // Registration is the commit point. A failed/unknown request keeps both
      // sessions and the previous binding available for reconciliation.
      for (const id of retire) {
        try {
          const old = clearSlot(id, { preserveProfile: true });
          if (old?.client) await old.client.disconnect().catch(() => {});
        } catch (error) {
          console.error(`Telegram old session retirement failed for ${id}:`, error.message || "unknown");
        }
      }
    } catch (error) {
      console.error("Telegram account registration error:", error?.message || "unknown");
      slots.set(slot, { status: "connected-unregistered", name: displayName, accountId });
      return;
    }
    // The login client releases the key before ingestion takes ownership.
    await client.disconnect();
    await syncAccountReady(slot);
  });
  accountRegistrations.set(key, pending);
  try { await pending; }
  finally { if (accountRegistrations.get(key) === pending) accountRegistrations.delete(key); }
}

function failSlot(slot, error) {
  console.error("Telegram login error:", (error && (error.errorMessage || error.message)) || "unknown");
  const state = slots.get(slot) || {};
  const { passwordResolve, codeResolve, ...rest } = state;
  if (passwordResolve) passwordResolve("");
  if (codeResolve) codeResolve("");
  slots.set(slot, { ...rest, status: "error" });
}

async function startQr(slot) {
  const current = slots.get(slot);
  if (!current || ["connecting", "waiting", "connected"].includes(current.status)) return;
  slots.set(slot, { ...current, status: "connecting", mode: "qr" });
  let client, releaseAdmission;
  try {
    releaseAdmission = acquireUnknownAdmission(ownershipLockDir);
    if (!releaseAdmission) throw Error('telegram_admission_busy');
    client = newClient();
    await client.connect();
    slots.set(slot, { ...slots.get(slot), status: "waiting", client });
    const user = await client.signInUserWithQrCode(credentials(), {
      qrCode: async ({ token }) => {
        const encoded = token.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
        const uri = `tg://login?token=${encoded}`;
        const state = slots.get(slot) || {};
        slots.set(slot, { ...state, qr: await QRCode.toDataURL(uri) });
      },
      password: passwordCallback(slot),
      onError: errorLogger(),
    });
    await finishLogin(slot, client, user);
  } catch (error) {
    failSlot(slot, error);
  } finally {
    if (client) await disconnectAndRelease(client, releaseAdmission);
    else releaseAdmission?.();
  }
}

async function grantCore(op,slot,id){
  const response=await fetch(new URL('/v1/account-links/internal/'+op,userIoUrl),{
    method:'POST',redirect:'error',headers:{Authorization:'Bearer '+linkSecret,'Content-Type':'application/json'},
    body:JSON.stringify({request_id:id,slot}),signal:AbortSignal.timeout(10000)});
  if(!response.ok) throw Error('link_unavailable');
  return response.json();
}

async function restoreGrant(slot){
  const id=enrollmentOwners.owner(slot).slice(5);
  const {state,account_ref,reason}=await grantCore('restore',slot,id);
  if(state==='connected' && account_ref===slotProfiles[slot]) await syncAccountReady(slot);
  else if(reason==='logout_pending'||state!=='connected') await linkControl(id,true);
}

function grantSession(slot){
  return openSession(linkSecret,slot,readFileSync(`${sessionsDir}/${slot}.grant`,'utf8'));
}

async function verifiedExit(client){
  return logoutVerified(()=>probeAuthorization(client,Api),()=>logoutTelegramClient(client,Api));
}

async function startLink(state,id,core){
  const admission=acquireUnknownAdmission(ownershipLockDir);
  if(!admission) throw Error('busy');
  let client,release,slot,saved=false,authorized=false;
  try {
    client=newClient();
    client.setLogLevel('none');
    state.stop=()=>{if(!authorized) void client.disconnect().catch(()=>{})};
    await beginLogin(state,{client,credentials:credentials(),render:uri=>QRCode.toDataURL(uri),
      finish:async identity=>{
        authorized=true;
        const ref=identity.account_ref;
        if(state.cancelled) throw Error('cancelled');
        release=acquireAccountLock(ownershipLockDir,ref);
        if(!release||Object.values(slotProfiles).includes(ref)){
          await core('fail',{reason:'account_in_use'});
          return;
        }
        slot=`account-${nextSlot++}`;
        enrollmentOwners.bind(slot,{user_id:'link_'+id,can_manage:true},{});
        enrollmentOwners.registered(slot);
        saveSlotProfile(slot,ref);
        writeFileSync(`${sessionsDir}/${slot}.grant`,sealSession(linkSecret,slot,client.session.save()),{flag:'wx',mode:0o600});
        saved=true;
        const view=await core('finish',{...identity,slot,route_id:routeId}).catch(()=>core('status'));
        if(view.state!=='connected') saved=false;
      }});
  } finally {
    try {
      if(authorized&&!saved && await verifiedExit(client) && slot) removeGrant(slot);
    } finally {
      delete state.stop;
      if(client) await disconnectAndRelease(client,admission);else admission();
      release?.();
      if(saved) await restoreGrant(slot);
    }
  }
}

function removeGrant(slot){
  const path=`${sessionsDir}/${slot}.grant`;
  if(existsSync(path)) unlinkSync(path);
  clearSlot(slot);
}

async function linkControl(id,logout){
  if(!/^[a-f0-9]{32}$/.test(id)) throw Error('invalid');
  if(linkControls.has(id)){
    const result=await linkControls.get(id);
    return logout&&result==='active'?linkControl(id,true):result;
  }
  const operation=controlGrant(id,logout);
  linkControls.set(id,operation);
  try {return await operation} finally {linkControls.delete(id)}
}

async function controlGrant(id,logout){
  const slot=Object.keys(enrollmentOwners.owners).find(s=>enrollmentOwners.owner(s)==='link_'+id);
  if(!slot){
    if(existsSync(`${sessionsDir}/${id}.ended`)) return logout?'revoked':'ended';
    throw Error('unavailable');
  }
  let client=liveSlots.get(slot)?.client,release,unlock;
  try {
    if(!client){
      if(!logout) throw Error('offline');
      await stopSync(slot);
      release=acquireAccountLock(ownershipLockDir,slotProfiles[slot]);
      if(!release) throw Error('busy');
      client=newSyncClient(grantSession(slot));
      client.setLogLevel('none');
      unlock=await lockSavedTelegramSession(client);
      await client.connect();
    }
    if(logout){
      if(!await verifiedExit(client)) throw Error('logout_pending');
    } else {
      const auth=await probeAuthorization(client,Api);
      if(auth.authorized) return 'active';
      if(auth.code!=='revoked_auth_key') throw Error('unavailable');
    }
    await stopSync(slot);
    recordEnded(slot,id);
    return logout?'revoked':'ended';
  } finally {
    if(release){
      if(client) await disconnectAndRelease(client,unlock);
      release();
    }
  }
}

function recordEnded(slot,id){
  writeFileSync(`${sessionsDir}/${id}.ended`,'',{mode:0o600});
  removeGrant(slot);
}

async function startPhone(slot) {
  const current = slots.get(slot);
  const phone = (current || {}).phone || "";
  if (!phone || ["connecting", "waiting", "code-required", "connected"].includes(current.status)) return;
  slots.set(slot, { ...current, status: "connecting", mode: "phone" });
  let client, releaseAdmission;
  try {
    releaseAdmission = acquireUnknownAdmission(ownershipLockDir);
    if (!releaseAdmission) throw Error('telegram_admission_busy');
    client = newClient();
    await client.connect();
    const user = await client.signInUser(credentials(), {
      phoneNumber: async () => phone,
      phoneCode: async (isCodeViaApp) => {
        const state = slots.get(slot) || {};
        promptSeq += 1;
        return await new Promise((resolve) => {
          slots.set(slot, { ...state, status: "code-required", codeViaApp: !!isCodeViaApp, codeResolve: resolve, promptSeq });
        });
      },
      password: passwordCallback(slot),
      onError: errorLogger(),
    });
    await finishLogin(slot, client, user);
  } catch (error) {
    failSlot(slot, error);
  } finally {
    if (client) await disconnectAndRelease(client, releaseAdmission);
    else releaseAdmission?.();
  }
}

function restoreSlot(slot) {
  const match = /^account-(\d+)$/.exec(slot || "");
  if (!match) return false;
  nextSlot = Math.max(nextSlot, Number(match[1]) + 1);
  if (!slots.has(slot)) {
    slots.set(slot, { status: "idle", mode: "qr" });
    void startQr(slot);
  }
  return true;
}

// --- live ingestion ---------------------------------------------------------

function setSync(slot, patch) {
  syncs.set(slot, { ...(syncs.get(slot) || { running: false, chats: 0, lastError: "", lastSyncAt: 0 }), ...patch });
}

// Lifted from megamen32/mcp-telegram@codex/read-webpage-preview-messages
// (extractMessageText): text first, then visible webpage-preview fields.
function joinVisibleText(parts, separator = "\n\n") {
  return parts
    .map((part) => (typeof part === "string" ? part.trim() : ""))
    .filter(Boolean)
    .join(separator);
}

function messageBody(message) {
  const text = message.message || "";
  if (text.length > 0) return text;
  const media = message.media;
  if (media instanceof Api.MessageMediaWebPage && media.webpage instanceof Api.WebPage) {
    return joinVisibleText([media.webpage.title, media.webpage.description]);
  }
  return "";
}

async function envelope(chatKey, label, message, client, self, options) {
  let senderEntity = message.sender || null;
  const shouldTranscribe = !options || options.transcribeAudio !== false;
  const audio = shouldTranscribe
    ? await transcribeTelegramAudio(client, message, { apiKey: whisperApiKey })
    : null;
  const normalized = bodyAndAttachments(
    { ...message, message: messageBody(message) },
    audio,
  );
  const routing = await telegramGroupRoutingAttachment({
    chatKey, groupName: label, message,
    selfId: self && self.id, selfUsername: self && self.username,
    resolveSender: async () => {
      if (!senderEntity && typeof message.getSender === "function") senderEntity = await message.getSender();
      let id = "";
      try { id = String(await client.getPeerId(senderEntity || message.fromId, true)); } catch (_error) {}
      return { id, name: senderEntity ? entityLabel(senderEntity) : String(message.postAuthor || ""),
        firstName: senderEntity && senderEntity.firstName,
        lastName: senderEntity && senderEntity.lastName,
        username: senderEntity && senderEntity.username };
    },
    resolveReply: async (replyTo) => {
      const values = await client.getMessages(message.peerId, { ids: [Number(replyTo)] });
      const parent = Array.isArray(values) ? values[0] : values;
      return { out: !!(parent && parent.out) };
    },
  });
  const attachments = normalized.attachments.slice();
  if (routing) attachments.push(routing);
  if (audio && audio.error) console.warn(`telegram audio ${chatKey}:${message.id}: ${audio.error}`);
  let chatEntity = (options && options.chatEntity) || message.chat || null;
  if (!chatEntity && typeof message.getChat === "function") {
    try { chatEntity = await message.getChat(); } catch (_error) { /* unknown stays disabled */ }
  }
  const conversationKind = telegramConversationKind(chatEntity, chatKey);
  const senderIsBot = conversationKind === "telegram_bot" || !!(senderEntity && senderEntity.bot === true);
  // Only a real provider User entity proves a negative bot classification.
  // The legacy sender_is_bot=false default is not evidence.
  const authorEntity = senderEntity instanceof Api.User ? senderEntity
    : (!message.out && ["direct", "telegram_bot"].includes(conversationKind)
        && chatEntity instanceof Api.User ? chatEntity : null);
  if (!message.out && authorEntity) {
    const classified = withTelegramAuthorClassification(routing, {
      id: String(authorEntity.id), is_bot: authorEntity.bot === true,
    });
    if (routing) attachments[attachments.indexOf(routing)] = classified;
    else attachments.push(classified);
  }

  return {
    schema: "universal.inbox.message.v1",
    source: "telegram",
    message_id: options && options.accountId
      ? `${options.accountId}|${chatKey}:${message.id}` : `${chatKey}:${message.id}`,
    sender: label,
    peer_id: chatKey,
    provider_reply_to: String((message.replyTo || {}).replyToMsgId || ''),
    provider_thread_id: String((message.replyTo || {}).replyToTopId || ''),
    conversation_kind: conversationKind,
    sender_is_bot: senderIsBot,
    ...mirrorMetadata(message, options && options.dialog),
    ...(message.editDate ? { edited_at: Number(message.editDate) } : {}),
    ...(options && options.reconciliation ? { reconciliation: true } : {}),
    ...(entityName(chatEntity) ? { sender_name: entityName(chatEntity) } : {}),
    body: bodyWithOrigin(redactBotFatherToken(normalized.body), forwardOrigin(message)),
    ...(attachments.length ? { attachments: attachments.map((attachment, idx) => ({ ...attachment, idx })) } : {}),
  };
}

async function reconcileDialog(slot, client, accountId, labels, self, peer, chatKey, label, dialog, limit, beforeId = 0, scan = false) {
  const pageLimit = Math.min(200, Math.max(1, limit));
  // offsetId is exclusive; GetHistory never modifies Telegram read receipts.
  const messages = await client.getMessages(peer, {
    limit: pageLimit, ...(beforeId ? { offsetId: beforeId } : {}),
  });
  const unreadObservedAt = Date.now() / 1000;
  const ids = messages.filter(m => m && Number.isSafeInteger(Number(m.id)) && Number(m.id) > 0)
    .map(m => Number(m.id));
  const oldestId = ids.length ? Math.min(...ids) : 0;
  const hasMore = messages.length === pageLimit && oldestId > 0;
  let posted = 0;
  const postedIds = [];
  const messageEvidence = [];
  for (const message of messages) {
    if (!message || !message.date) continue;
    const value = await envelope(chatKey, label, message, client, self,
      { transcribeAudio: false, accountId, reconciliation: true, chatEntity: peer, dialog });
    if (!value.body && !(value.attachments && value.attachments.length)) continue;
    await postInbox(accountId, value);
    posted += 1;
    postedIds.push(Number(message.id));
    messageEvidence.push(historyEvidence(message, value.attachments || []));
  }
  const unread = providerUnreadCount(dialog);
  const state = await postUserIO("/v1/telegram/mirror-state", {
    account_id: accountId, peer_id: chatKey,
    read_inbox_max_id: Number(dialog && dialog.readInboxMaxId || 0),
    read_outbox_max_id: Number(dialog && dialog.readOutboxMaxId || 0),
    ...(unread === null ? {} : { unread_count: unread, unread_observed_at: unreadObservedAt }),
    history_ids: messages.filter(m => m && m.date).map(m => Number(m.id)),
    ...(scan ? {
      scan_before_id: beforeId, scan_oldest_id: oldestId,
      scan_has_more: hasMore, scan_fetched: messages.length,
    } : {}),
  });
  if (state.missing_ids && state.missing_ids.length) {
    const requested = state.missing_ids;
    const inputPeer = await client.getInputEntity(peer);
    const ids = requested.map(id => new Api.InputMessageID({id}));
    const response = inputPeer.className === "InputPeerChannel"
      ? await client.invoke(new Api.channels.GetMessages({
          channel:new Api.InputChannel({channelId:inputPeer.channelId,accessHash:inputPeer.accessHash}), id:ids}))
      : await client.invoke(new Api.messages.GetMessages({id:ids}));
    const exact = response.messages;
    const deleted = confirmedDeletedIds(requested, exact);
    if (deleted.length) await postUserIO("/v1/telegram/mirror-state",
      {account_id:accountId, peer_id:chatKey, deleted_ids:deleted});
  }
  return { posted, fetched: messages.length, oldest_id: oldestId, has_more: hasMore,
    message_ids: postedIds, message_evidence: messageEvidence };
}

async function ingestProviderState(slot, client, accountId, update) {
  const name = update.className;
  if (name === "UpdateMessageID") {
    // Authenticated Raw update binds a durable random_id to the provider ID.
    const outcome = confirmTelegramUpdate(sendAttempts, accountId, update);
    if (outcome.status === "not_found") {
      const live = liveSlots.get(slot);
      await confirmTelegramReplyUpdate(sendAttempts, accountId, update, {
        client, peer: null, // Never infer another account or peer from a bare message ID.
        ...(live ? {peer: [...sendAttempts.entries.values()]
          .filter(row => row.kind === "reply" && row.account_id === accountId
            && row.random_id === String(update.randomId))
          .map(row => live.labelPeers.idPeers.get(row.peer_id)).find(Boolean)} : {}),
      });
    }
    if (outcome.status === "delivered") console.log("Telegram send receipt recovered");
    return;
  }
  if (name === "UpdateUserName") {
    const live = liveSlots.get(slot);
    if (live) {
      try {
        const user = await client.getEntity(update.userId);
        const peerKey = String(await client.getPeerId(user, true));
        const label = resolveDialogLabel(user, "");
        for (const [chatKey, peer] of live.labelPeers.idPeers) {
          if (chatKey !== peerKey || !peer || peer.className !== "User" || !label || label === peerKey) continue;
          live.dialogLabels.set(chatKey, label);
          live.labelPeers.labelPeers.set(label, user);
        }
        if (label && label !== peerKey) {
          await postUserIO("/v1/contact-profiles", { account_id: accountId, profiles: [{
            peer_id: peerKey, username: String(user.username || ""),
            first_name: String(user.firstName || ""), last_name: String(user.lastName || ""),
            phone: String(user.phone || ""),
          }] });
        }
      } catch (error) {
        console.warn(`telegram name update ${slot}:`, (error && error.message) || error);
      }
    }
    return;
  }
  const inbox = name === "UpdateReadHistoryInbox" || name === "UpdateReadChannelInbox";
  const outbox = name === "UpdateReadHistoryOutbox" || name === "UpdateReadChannelOutbox";
  if (inbox || outbox) {
    const peer = update.peer || new Api.PeerChannel({channelId:update.channelId});
    const chatKey = String(await client.getPeerId(peer, true));
      await postUserIO("/v1/telegram/mirror-state", {account_id:accountId, peer_id:chatKey,
        [inbox ? "read_inbox_max_id" : "read_outbox_max_id"]:Number(update.maxId)});
      scheduleUnreadCountRefresh(slot, client, accountId, chatKey, peer);
  } else if (name === "UpdateDeleteChannelMessages") {
    const peer = new Api.PeerChannel({channelId:update.channelId});
    await postUserIO("/v1/telegram/mirror-state", {account_id:accountId,
      peer_id:String(await client.getPeerId(peer,true)), deleted_ids:update.messages.slice(0,200)});
  } else if (name === "UpdateDeleteMessages") {
    // Non-channel IDs are account-global; apply only to known non-channel
    // peers on this account. Unknown peers are repaired by reconciliation.
    const live = liveSlots.get(slot);
    if (live) for (const [chatKey, entity] of live.labelPeers.idPeers) {
      if (entity && entity.className === "Channel") continue;
      await postUserIO("/v1/telegram/mirror-state", {account_id:accountId,
        peer_id:chatKey, deleted_ids:update.messages.slice(0,200)});
    }
  }
}

async function refreshOneUnreadCount(client, accountId, chatKey, peer) {
  const input = await client.getInputEntity(peer);
  const detail = await client.invoke(new Api.messages.GetPeerDialogs({
    peers: [new Api.InputDialogPeer({ peer: input })],
  }));
  const dialog = detail.dialogs && detail.dialogs[0];
  if (!dialog) return;
  const unread = providerUnreadCount(dialog);
  if (unread === null) return;
  await postUserIO("/v1/telegram/mirror-state", {
    account_id: accountId, peer_id: chatKey, unread_count: unread,
    unread_observed_at: Date.now() / 1000,
    read_inbox_max_id: Number(dialog.readInboxMaxId || 0),
    read_outbox_max_id: Number(dialog.readOutboxMaxId || 0),
  });
}

function scheduleUnreadCountRefresh(slot, client, accountId, chatKey, peer) {
  if (!peer || !chatKey) return;
  const key = accountId + "|" + chatKey;
  if (unreadRefreshTimers.has(key)) return;
  const nextAllowed = (unreadRefreshLast.get(key) || 0) + 15000;
  const delay = Math.max(2500, nextAllowed - Date.now());
  const timer = setTimeout(async () => {
    unreadRefreshTimers.delete(key);
    unreadRefreshLast.set(key, Date.now());
    if (unreadRefreshLast.size > 500) {
      unreadRefreshLast.delete(unreadRefreshLast.keys().next().value);
    }
    try {
      await refreshOneUnreadCount(client, accountId, chatKey, peer);
    } catch (error) {
      console.error("Telegram unread refresh:", (error && error.message) || error);
    }
  }, delay);
  if (typeof timer.unref === "function") timer.unref();
  unreadRefreshTimers.set(key, timer);
}

async function refreshUnreadSnapshot(client, accountId) {
  const dialogs = await client.getDialogs({ limit: unreadDialogLimit });
  const observedAt = Date.now() / 1000;
  const rows = dialogs.flatMap(dialog => {
    const raw = dialog.dialog || dialog;
    const unread = providerUnreadCount(raw);
    if (unread === null || !String(dialog.id || "").replace(/^-/, "").match(/^\d+$/)) return [];
    return [{
      peer_id: String(dialog.id), unread_count: unread,
      read_inbox_max_id: Number(raw.readInboxMaxId || 0),
      read_outbox_max_id: Number(raw.readOutboxMaxId || 0),
    }];
  });
  return postUserIO("/v1/telegram/unread-snapshot", {
    account_id: accountId, dialogs: rows, observed_at: observedAt,
  });
}

async function backfillDialogs(slot, client, accountId, dialogLabels, labelPeers, self, limit) {
  const dialogs = await client.getDialogs({ limit: limit || syncDialogs });
  let chats = 0;
  for (const dialog of dialogs) {
    try {
      const chatKey = String(dialog.id);
      const label = resolveDialogLabel(dialog.entity, dialogLabels.get(chatKey));
      dialogLabels.set(chatKey, label);
      if (labelPeers) {
        if (!labelPeers.idPeers.has(chatKey)) labelPeers.idPeers.set(chatKey, dialog.entity);
        if (dialog.entity && !labelPeers.labelPeers.has(label)) labelPeers.labelPeers.set(label, dialog.entity);
      }
          const page = await reconcileDialog(slot, client, accountId, dialogLabels, self,
        dialog.entity, chatKey, label, dialog.dialog, syncPerDialog);
      chats += 1;
      setSync(slot, { status: `backfill ${chats}/${dialogs.length}`, chats, lastSyncAt: Date.now() });
      if (page.posted) console.log(`sync ${slot}: ${label} +${page.posted} messages`);
      await new Promise((resolve) => setTimeout(resolve, 250));
    } catch (error) {
      console.error(`sync ${slot} dialog error:`, (error && error.message) || error);
    }
  }
  return chats;
}

const dotRelays = new Map();
const dotMediaIngresses = new Map();
const dotMirrors = new Map();
function getDotRelay(accountId,binding) {
  if (!dotRelays.has(accountId)) {
    const boundLive = () => {
      const current = readDotBinding();
      if (!current || current.mirrorEnabled !== true ||
          current.botAccountId !== accountId || current.pageId !== binding.pageId)
        throw new Error("dot_mirror_disabled");
      const live = [...liveSlots.values()].find(item => item.accountId === accountId);
      if (!live || live.self?.bot !== true) throw new Error("dot_bot_disconnected");
      return live;
    };
    const relay = new DotRelay({
      statePath: `${stateDir}/dot-relay-${accountId.split(":")[1]}.json`,
      botAccountId:accountId,agentId:"existing-mac-mini-mcp",tabId:binding.pageId,
      questionApproval:async source=>{
        boundLive();
        const response=await fetch(new URL('/v1/questions/mirror-answer',userIoUrl),{
          method:'POST',redirect:'error',signal:AbortSignal.timeout(30000),
          headers:{'Content-Type':'application/json',Authorization:`Bearer ${process.env.USERIO_API_TOKEN || ''}`},
          body:JSON.stringify(source),
        });
        if(response.status===409){
          const {error}=await response.json();
          const reasons=new Map([['mirror_answer_requires_original_approval','pending'],
            ['source_revision_changed','stale'],['original_question_source_mismatch','stale'],
            ['not_bound_dot_owner_question','foreign_account'],['stale_holder_or_epoch','stale']]);
          if(reasons.has(error))return {status:'held',reason:reasons.get(error)};
        }
        if(response.status!==200)throw Error('mirror_question_not_confirmed');
        return response.json();
      },
      browserCall:createPrivateDotCaller({binding,legacyCall:dotBrowserCall,loadExtension:()=>{
        const path=stateDir+'/dot-private-agent-token.age',info=lstatSync(path);
        if(!info.isFile()||(info.mode&0o777)!==0o600||info.uid!==process.getuid())throw Error('unsafe_private_agent_credential');
        const dec=spawnSync('age',['--decrypt','-i',keyPath,path],{encoding:'utf8',maxBuffer:16384});
        if(dec.status!==0||!dec.stdout.trim())throw Error('private_agent_credential_unavailable');
        return createExtensionCaller({base:userIoUrl,agentId:binding.agentId,connectionId:binding.connectionId,accountScope:binding.accountScope,url:DOT_POLICY.browserUrl,room:binding.room,token:dec.stdout.trim()});
      }}),
      send:async(owner,text,replyReceipt=null,entities=[])=>{
        if(owner!==DOT_OWNER)throw new Error("wrong_dot_owner");
        const live=boundLive();
        const options=mirrorSendOptions(text,replyReceipt,entities,Api);
        const sent=await live.client.sendMessage(BigInt(owner),options);
        if(!sent?.id)throw new Error("dot_bot_send_unknown");
        if(!telegramFormatMatches(options.formattingEntities,sent.entities))throw Error('dot_bot_format_unknown');
        return sent.id;
      },
      sendMedia:async(owner,media,caption,replyReceipt=null,origin=null,entities=[])=>{
        if(owner!==DOT_OWNER||typeof origin?.source_message_id!=='string'
          ||!origin.source_message_id.startsWith(DOT_BOARD_ROOM+'~'+DOT_BOARD_ROOM+'~CalpicoMessage~'))
          throw Error('wrong_dot_media_owner_or_source');
        const live=boundLive();
        const params=dotTelegramMediaParams(media,caption,replyReceipt,CustomFile,entities,Api);
        // The one existing account-scoped GramJS client performs the operation.
        // The durable mirror journal already claimed this exact source before
        // invocation. Shared backend claim/fence integration is a separate owner.
        const sent=await live.client.sendFile(BigInt(owner),params);
        const first=Array.isArray(sent)?sent[0]:sent;
        if(!telegramFormatMatches(params.formattingEntities,first?.entities))throw Error('dot_bot_media_format_unknown');
        return dotTelegramMediaReceipts(sent,media.length);
      },
      edit:async(owner,receipt,text,expectedHash,entities,previousEntities)=>{
        if(owner!==DOT_OWNER||!expectedHash)throw new Error("wrong_dot_edit");
        const live=boundLive(),peer=await live.client.getInputEntity(BigInt(owner));
        return editDotText({client:live.client,api:Api,peer,messageId:Number(receipt),expectedHash,text,entities,previousEntities});
      },
    });
    dotRelays.set(accountId,relay);
    dotMirrors.set(accountId,new DotMirror(relay));
  }
  const relay=dotRelays.get(accountId);
  if(relay.tabId!==binding.pageId)throw new Error("dot_page_binding_changed");
  return relay;
}
// The second binding uses the same connector and DotRelay/DotMirror engine;
// no second Telegram client or process is created.
const groupBindingPath=stateDir+'/dot-group-binding.json';
const groupTokenPath=stateDir+'/dot-group-agent-token.age';
const groupSettingsPath=stateDir+'/dot-group-settings.json';
let groupRelay=null,groupMirror=null,groupIdentity='',groupPending=null,groupPendingIdentity='';
async function getGroupRelay(binding){
 const identity=JSON.stringify(binding);
 if(groupRelay){if(groupIdentity!==identity)throw Error('group_binding_changed_requires_review');return groupRelay;}
 if(groupPending){if(groupPendingIdentity!==identity)throw Error('group_binding_changed_requires_review');return groupPending;}
 groupPendingIdentity=identity;groupPending=initializeGroupRelay(binding,identity);
 try{return await groupPending;}finally{groupPending=null;groupPendingIdentity='';}
}
async function initializeGroupRelay(binding,identity){
 const file=lstatSync(groupTokenPath);if(!file.isFile()||(file.mode&0o777)!==0o600||file.uid!==process.getuid())throw Error('unsafe_group_agent_credential');
 const dec=spawnSync('age',['--decrypt','-i',keyPath,groupTokenPath],{encoding:'utf8',maxBuffer:16384});
 if(dec.status!==0||!dec.stdout.trim())throw Error('group_agent_credential_unavailable');
 const token=dec.stdout.trim();
 const check=await fetch(new URL('/v1/connection-principal',userIoUrl),{headers:{Authorization:'Bearer '+token},signal:AbortSignal.timeout(5000)});
 if(!check.ok||(await check.json()).user_id!==binding.owner)throw Error('group_agent_owner_mismatch');
 const browserCall=createExtensionCaller({base:userIoUrl,agentId:binding.agentId,connectionId:binding.connectionId,accountScope:binding.accountScope,url:binding.url,room:binding.room,token});
 const boundLive=()=>{
  const current=readGroupBinding(groupBindingPath);
  if(JSON.stringify(current)!==identity)throw Error('group_binding_changed');
  const pair=[...liveSlots.entries()].find(([slot,item])=>item.accountId===binding.botAccountId&&item.self?.bot===true&&enrollmentOwners.allowed(slot,binding.owner));
  if(!pair)throw Error('group_bot_disconnected');
  return pair[1];
 };
 const botId=binding.botAccountId.split(':')[1];
 const botPath=botCredentialPath(stateDir+'/credentials/bots',binding.owner,botId),botFile=lstatSync(botPath);
 if(!botFile.isFile()||(botFile.mode&0o777)!==0o600||botFile.uid!==process.getuid())throw Error('unsafe_group_bot_credential');
 const decryptedBot=spawnSync('age',['--decrypt','-i',keyPath,botPath],{encoding:'utf8',maxBuffer:16384});
 if(decryptedBot.status!==0)throw Error('group_bot_credential_unavailable');
 const providerSend=createGroupBotSender({token:decryptedBot.stdout.trim(),peerId:binding.peerId,botId});
 const providerSendMedia=createGroupBotMediaSender({token:decryptedBot.stdout.trim(),peerId:binding.peerId,botId});
 const send=async(peer,text,replyTo,entities)=>{boundLive();return providerSend(peer,text,replyTo,entities);};
 const sendMedia=async(peer,media,caption,replyTo,origin,entities)=>{boundLive();if(typeof origin?.source_message_id!=='string'||!origin.source_message_id.startsWith(binding.room+'~'+binding.room+'~CalpicoMessage~'))throw Error('wrong_group_media_source');return providerSendMedia(peer,media,caption,replyTo,entities);};
 const edit=async(peer,receipt,text,expectedHash,entities,previousEntities)=>{
  if(peer!==binding.peerId&&(!relay.memberPrivateEnabled||!await relay.checkPrivateMember(peer)))throw Error('wrong_group_edit_peer');
  const live=boundLive(),target=await live.client.getInputEntity(peer);
  if(peer!==binding.peerId&&(!(target instanceof Api.InputPeerUser)||String(target.userId)!==peer))throw Error('wrong_private_edit_peer');
  boundLive();
  return editDotText({client:live.client,api:Api,peer:target,messageId:Number(receipt),expectedHash,text,entities,previousEntities});
 };
 const relay=new DotRelay({statePath:groupJournalPath(stateDir,binding),botAccountId:binding.botAccountId,agentId:binding.agentId,tabId:binding.pageId,room:binding.room,peerId:binding.peerId,group:true,browserCall,send,sendMedia,edit});
 relay.groupOptions=()=>readGroupSettings(groupSettingsPath,binding);
 relay.labels={ownerLabel:'Пользователь',assistantLabel:'Dot'};
 if(binding.privateMembers===true)installGroupMemberPrivate({relay,binding,token:decryptedBot.stdout.trim(),boundLive});
 groupIdentity=identity;groupRelay=relay;groupMirror=new DotMirror(relay);return relay;
}
function relayGroupMessage(client,accountId,self,message,chatKey,isEdit,chatEntity){
 let binding;try{binding=readGroupBinding(groupBindingPath)}catch{return false}
 if(!binding||accountId!==binding.botAccountId)return false;
 if(!self.bot||isEdit)return true;
 if(chatKey!==binding.peerId){
  if(binding.privateMembers===true&&!message.out&&groupMemberPeer(chatKey)&&String(message.peerId?.userId||'')===chatKey)
   void relayPrivateGroupMember(client,binding,message,chatKey).catch(()=>console.error('group private relay requires review'));
  return true;
 }
 void (async()=>{
  const relay=await getGroupRelay(binding);
  const topicId=groupTopicId(message,chatEntity?.forum===true);
  if(chatEntity&&observeGroupMessage(relay.state,{messageId:String(message.id),topicId}))relay.save();
  if(message.out)return;
  const sender=await message.getSender();
  if(!sender||sender.className!=='User'||sender.bot===true||!sender.id)return;
  const text=String(message.message||'');
  const kind=groupMediaKind(message);
  if((!text.trim()&&kind==='text')||sensitiveText(text))return;
  const options=relay.groupOptions(),topicTitle=options.showTopic&&topicId?await resolveGroupTopicTitle({client,api:Api,peer:message.peerId,topicId,getInputChannel}):null;
  const context={showTopic:options.showTopic,topicId,topicTitle};
  const event={accountId,peerId:chatKey,senderId:String(sender.id),senderIsBot:false,private:false,out:false,isEdit:false,messageId:String(message.id),topicId,text:groupDotText(sender,message,context),entities:groupDotEntities(sender,message,context),replyTo:message.replyTo?.replyToMsgId?String(message.replyTo.replyToMsgId):null};
  if(['image','document'].includes(kind)&&!dotMediaIngresses.has(accountId)){
   const identity=JSON.stringify(binding);
   dotMediaIngresses.set(accountId,new DotMediaIngress({stateDir,botAccountId:accountId,journalId:binding.journalId??null,allowDocuments:true,
    allowEvent:e=>e.peerId===binding.peerId&&e.private===false&&e.senderIsBot===false&&/^[1-9][0-9]*$/.test(e.senderId),
    download:async source=>{
     if(JSON.stringify(readGroupBinding(groupBindingPath))!==identity)throw Error('group_binding_changed');
     return client.downloadMedia(source,{progressCallback:(received,total)=>{if(Number(received)>MAX_IMAGE_BYTES||Number(total)>MAX_IMAGE_BYTES)throw Error('image_size_refused');}});
    },
    deliver:prepared=>relay.prepareReceive(prepared,async()=> '[Контекст недоступен]'),
   }));
  }
  const ingress=dotMediaIngresses.get(accountId)||{waitForPending:async()=>{}};
  await routeGroupDotEvent({event,message,relay,ingress});
 })().catch(()=>console.error('group dot relay requires review'));
 return true;
}
async function relayPrivateGroupMember(client,binding,message,peer){
 const sender=await message.getSender();
 if(!sender||sender.className!=='User'||sender.bot===true||String(sender.id)!==peer)return;
 const relay=await getGroupRelay(binding);
 const text=String(message.message||''),kind=groupMediaKind(message);
 if((!text.trim()&&kind==='text')||sensitiveText(text)||!await relay.checkPrivateMember(peer))return;
 const prefix='[Личное сообщение участника группы. Ответьте на исходное сообщение, чтобы направить ответ только ему.]\\n';
 const event={accountId:binding.botAccountId,peerId:peer,senderId:peer,senderIsBot:false,private:true,membershipVerified:true,
  out:false,isEdit:false,messageId:String(message.id),text:prefix+groupDotText(sender,message),
  entities:groupDotEntities(sender,message).map(entity=>({...entity,offset:entity.offset+prefix.length})),
  replyTo:message.replyTo?.replyToMsgId?String(message.replyTo.replyToMsgId):null};
 const key=binding.botAccountId+':private:'+binding.peerId+':'+peer;
 if(['image','document'].includes(kind)&&!dotMediaIngresses.has(key)){
  dotMediaIngresses.set(key,new DotMediaIngress({stateDir,botAccountId:binding.botAccountId,
   journalId:'group-'+binding.peerId.slice(4)+'-private-'+peer,allowDocuments:true,
   allowEvent:e=>relay.privateMemberEvent(e)&&e.peerId===peer,
   download:async source=>{
    if(!await relay.checkPrivateMember(peer))throw Error('private_group_member_required');
    return client.downloadMedia(source,{progressCallback:(received,total)=>{if(Number(received)>MAX_IMAGE_BYTES||Number(total)>MAX_IMAGE_BYTES)throw Error('image_size_refused');}});
   },
   deliver:prepared=>relay.prepareReceive(prepared,async()=> '[Контекст недоступен]'),
  }));
 }
 await routeGroupDotEvent({event,message,relay,ingress:dotMediaIngresses.get(key)||{waitForPending:async()=>{}}});
}
let groupMirrorRunning=false,groupMirrorNext=0;
async function tickGroupMirror(){
 if(groupMirrorRunning||Date.now()<groupMirrorNext)return;
 groupMirrorRunning=true;
 try{
  const binding=readGroupBinding(groupBindingPath);if(!binding)return;
  await getGroupRelay(binding);
  const result=await groupMirror.tick();
  groupMirrorNext=Date.now()+(['idle','cursor_not_visible','snapshot_unavailable'].includes(result.status)?30000:15000);
  if(!['idle','incoming_busy','stabilizing'].includes(result.status))console.log('group dot mirror',result.status);
 }catch{groupMirrorNext=Date.now()+30000;console.error('group dot mirror requires review');}
 finally{groupMirrorRunning=false;}
}
const additionalBindingPath=stateDir+'/dot-additional-bindings.json';
const readExtraDots=()=>readAdditionalBindings(additionalBindingPath,{peerId:DOT_OWNER,
 reservedRooms:[DOT_POLICY?.room,readGroupBinding(groupBindingPath)?.room].filter(Boolean),
 reserved:[...new Set([DOT_POLICY?.sourceAccountId,'telegram:'+DOT_OWNER,
  readDotBinding(undefined,true)?.botAccountId,readGroupBinding(groupBindingPath)?.botAccountId].filter(Boolean))]});
const extraDots=new AdditionalPrivateDots({read:readExtraDots,create:async(binding,assertCurrent)=>{
 const tokenPath=stateDir+'/dot-agent-'+binding.botAccountId.split(':')[1]+'.age';
 const info=lstatSync(tokenPath);
 if(!info.isFile()||(info.mode&0o777)!==0o600||info.uid!==process.getuid())throw Error('unsafe_additional_agent_credential');
 const dec=spawnSync('age',['--decrypt','-i',keyPath,tokenPath],{encoding:'utf8',maxBuffer:16384});
 if(dec.status!==0||!dec.stdout.trim())throw Error('additional_agent_credential_unavailable');
 const token=dec.stdout.trim();
 const check=await fetch(new URL('/v1/connection-principal',userIoUrl),{headers:{Authorization:'Bearer '+token},signal:AbortSignal.timeout(5000)});
 if(!check.ok||(await check.json()).user_id!==binding.owner)throw Error('additional_agent_owner_mismatch');
 const boundLive=()=>{
  assertCurrent();
  const pair=[...liveSlots.entries()].find(([slot,item])=>item.accountId===binding.botAccountId&&item.self?.bot===true&&enrollmentOwners.allowed(slot,binding.owner));
  if(!pair)throw Error('additional_bot_disconnected');return pair[1];
 };
 const transport=createExtensionCaller({base:userIoUrl,agentId:binding.agentId,connectionId:binding.connectionId,accountScope:binding.accountScope,url:binding.url,room:binding.room,token,assertAllowed:()=>{boundLive();}});
 const browserCall=(action,args)=>{boundLive();return transport(action,args);};
 const relay=new DotRelay({statePath:stateDir+'/dot-relay-'+binding.botAccountId.split(':')[1]+'.json',
  botAccountId:binding.botAccountId,agentId:binding.agentId,tabId:binding.pageId,room:binding.room,peerId:binding.peerId,browserCall,
  send:async(peer,text,replyTo,entities)=>{
   if(peer!==binding.peerId)throw Error('wrong_additional_peer');
   const options=mirrorSendOptions(text,replyTo,entities,Api);
   const sent=await boundLive().client.sendMessage(BigInt(peer),options);
   if(!sent?.id||!telegramFormatMatches(options.formattingEntities,sent.entities))throw Error('additional_send_unknown');return sent.id;
  },
  sendMedia:async(peer,media,caption,replyTo,origin,entities)=>{
   if(peer!==binding.peerId||!origin?.source_message_id?.startsWith(binding.room+'~'+binding.room+'~CalpicoMessage~'))throw Error('wrong_additional_media_source');
   const options=dotTelegramMediaParams(media,caption,replyTo,CustomFile,entities,Api);
   const sent=await boundLive().client.sendFile(BigInt(peer),options),first=Array.isArray(sent)?sent[0]:sent;
   if(!telegramFormatMatches(options.formattingEntities,first?.entities))throw Error('additional_media_unknown');return dotTelegramMediaReceipts(sent,media.length);
  },
  edit:async(peer,receipt,text,expectedHash,entities,previousEntities)=>{
   if(peer!==binding.peerId)throw Error('wrong_additional_edit_peer');const live=boundLive();
   return editDotText({client:live.client,api:Api,peer:await live.client.getInputEntity(BigInt(peer)),messageId:Number(receipt),expectedHash,text,entities,previousEntities});
  }});
 relay.labels={ownerLabel:'Никита Розанов',assistantLabel:'Dot Apple'};
 const prepare=event=>relay.prepareReceive(event,async(replyTo)=>{
  const live=boundLive();const referenced=(await live.client.getMessages(BigInt(binding.peerId),{ids:[Number(replyTo)]}))?.[0];
  return safeReplyContext(referenced,replyTo);
 });
 const ingress=new DotMediaIngress({stateDir,botAccountId:binding.botAccountId,allowDocuments:true,
  download:source=>boundLive().client.downloadMedia(source,{progressCallback:(received,total)=>{if(Number(received)>MAX_IMAGE_BYTES||Number(total)>MAX_IMAGE_BYTES)throw Error('image_size_refused');}}),deliver:prepare});
 return {mirror:new DotMirror(relay),receive:async(event,message)=>{
  boundLive();const sender=await message.getSender();
  if(!sender||sender.bot||String(sender.id)!==binding.peerId)return;
  event={...event,text:groupDotText(sender,message),entities:groupDotEntities(sender,message)};
  const kind=groupMediaKind(message);
  if(kind==='image'||kind==='document')return ingress.receive(event,message);
  if(kind==='other_media')return relay.holdIncoming({...event,media:[{kind:'provider_attachment'}]},'media_requires_review');
  await ingress.waitForPending();return prepare(event);
 }};
}});
function relayAdditionalDotMessage(accountId,self,message,chatKey,isEdit){
 if(!extraDots.matches(accountId))return false;
 if(!self.bot)return true;
 const event={accountId,peerId:chatKey,senderId:canonicalPrivateSender(message,chatKey),
  private:String(message.peerId?.userId||'')===DOT_OWNER,out:!!message.out,isEdit,messageId:String(message.id),
  text:String(message.message||''),replyTo:message.replyTo?.replyToMsgId?String(message.replyTo.replyToMsgId):null};
 void extraDots.receive(event,message).catch(()=>console.error('additional dot relay requires review'));return true;
}
function relayDotMessage(client,accountId,self,message,chatKey,isEdit) {
  const binding=readDotBinding(undefined,true);
  if(!isDedicatedDotBot(accountId,binding))return false;
  if(binding.enabled!==true||!self.bot)return true;
  const senderId=canonicalPrivateSender(message,chatKey);
  const privatePeer=String(message.peerId?.userId||"")===DOT_OWNER;
  const relay=getDotRelay(accountId,binding);
  const event={accountId,peerId:chatKey,senderId,
    private:privatePeer,out:!!message.out,isEdit,messageId:String(message.id),
    text:String(message.message||""),replyTo:message.replyTo?.replyToMsgId?String(message.replyTo.replyToMsgId):null};
  const deliver=prepared=>relay.prepareReceive(prepared,async(replyTo)=>{
    let context='[Контекст недоступен]';
    if(/^[1-9][0-9]*$/.test(replyTo)){
      try{
        const referenced=(await client.getMessages(BigInt(DOT_OWNER),{ids:[Number(replyTo)]}))?.[0];
        context=safeReplyContext(referenced,replyTo);
      }catch{}
    }
    const current=readDotBinding();
    if(!current||!current.enabled||current.botAccountId!==accountId)throw Error('dot_disabled');
    return context;
  });
  if(hasSupportedImage(message)){
    if(!dotMediaIngresses.has(accountId))dotMediaIngresses.set(accountId,new DotMediaIngress({
      stateDir,botAccountId:accountId,
      download:async(source)=>{
        const current=readDotBinding();
        if(!current?.enabled||current.botAccountId!==accountId)throw Error('dot_disabled');
        return client.downloadMedia(source,{progressCallback:(received,total)=>{
          if(Number(received)>MAX_IMAGE_BYTES||Number(total)>MAX_IMAGE_BYTES)throw Error('image_size_refused');
        }});
      },
      deliver:async(prepared)=>{
        const current=readDotBinding();
        if(!current?.enabled||current.botAccountId!==accountId)throw Error('dot_disabled');
        return deliver(prepared);
      },
    }));
    if(!relay.state.incoming[accountId+':'+DOT_OWNER+':'+event.messageId])
      dotMediaIngresses.get(accountId).receive(event,message);
  }else Promise.resolve(dotMediaIngresses.get(accountId)?.waitForPending()).then(()=>deliver(event)).then(result=>console.log("dot relay",result.status))
    .catch(()=>console.error("dot relay requires review"));
  return true;
}
let dotMirrorRunning=false,dotMirrorNext=0;
async function tickDotMirror(){
  if(dotMirrorRunning||Date.now()<dotMirrorNext)return;
  dotMirrorRunning=true;
  try{
    const binding=readDotBinding();
    if(!binding||binding.mirrorEnabled!==true)return;
    const live=[...liveSlots.values()].find(item=>item.accountId===binding.botAccountId);
    if(!live||live.self?.bot!==true)return;
    getDotRelay(binding.botAccountId,binding);
    const result=await dotMirrors.get(binding.botAccountId).tick();
    dotMirrorNext=Date.now()+(['idle','cursor_not_visible','snapshot_unavailable'].includes(result.status)?30000:15000);
    if(!['idle','incoming_busy','stabilizing'].includes(result.status))console.log("dot mirror",result.status);
  }catch(_){dotMirrorNext=Date.now()+30000;console.error("dot mirror requires review");}
  finally{dotMirrorRunning=false;}
}

async function ingestLive(slot, client, accountId, dialogLabels, self, event, isEdit = false) {
  const message = event.message;
  if (!message) return;
  let chatKey = "";
  try {
    chatKey = String(await client.getPeerId(message.peerId, true));
  } catch (error) { /* fall back to the event chat id below */ }
  if (!chatKey || chatKey === "undefined") chatKey = String(event.chatId != null ? event.chatId : "");
  if (!chatKey) return;
  let chatEntity = message.chat || null;
  if (!chatEntity && typeof message.getChat === "function") chatEntity = await message.getChat();
  const label = resolveDialogLabel(chatEntity, dialogLabels.get(chatKey));
  dialogLabels.set(chatKey, label);
  const live = liveSlots.get(slot);
  if (live && chatEntity && label && label !== "telegram") {
    live.labelPeers.labelPeers.set(label, chatEntity);
    live.labelPeers.idPeers.set(chatKey, chatEntity);
  }
  const inboxMessage = await envelope(chatKey, label, message, client, self, { accountId, chatEntity });
  if (!inboxMessage.body) return;
  const posted = await postInbox(accountId, inboxMessage);
  if (!isEdit && !message.out && !self.bot) {
    const peer = chatEntity || (live && live.labelPeers.idPeers.get(chatKey));
    scheduleUnreadCountRefresh(slot, client, accountId, chatKey, peer);
  }
  // An edit rewrites an existing mirror message; it is not a new arrival and
  // must not reschedule agent delivery for the chat.
  const isDotBot = relayAdditionalDotMessage(accountId,self,message,chatKey,isEdit) || relayGroupMessage(client, accountId, self, message, chatKey, isEdit, chatEntity) || relayDotMessage(client, accountId, self, message, chatKey, isEdit);
  if (!isDotBot && !isEdit && !message.out) debounceAgentDeliver(chatKey, label, inboxMessage, accountId, posted.conversation_id);
  setSync(slot, { lastSyncAt: Date.now() });
  console.log(`sync ${slot}: ${isEdit ? "live edit" : "live"} ${label} msg ${message.id}`);
}

async function lockSavedTelegramSession(client) {
  await client.session.load();
  const release = acquireSessionLock(sessionLockDir, client.session.authKey?.getKey());
  if (!release) throw new Error("telegram_session_owned_by_another_worker");
  return release;
}

async function disconnectAndRelease(client, release) {
  try {
    await client.disconnect();
  } catch {
    if (release) {
      // Do not hand the key to another worker while this transport may be live.
      console.error("Telegram session disconnect failed; stopping connector");
      process.exit(1);
    }
  } finally {
    release?.();
  }
}

function createSyncControl() {
  const control = { stopped: false, wake: null, done: null };
  control.wait = ms => new Promise(resolve => {
    if (control.stopped) return resolve();
    const timer = setTimeout(() => { control.wake = null; resolve(); }, ms);
    control.wake = () => { clearTimeout(timer); control.wake = null; resolve(); };
  });
  control.stop = async () => { control.stopped = true; control.wake?.(); await control.done; };
  return control;
}

async function stopSync(slot) {
  const control = syncControls.get(slot);
  if (!control) return;
  control.stopped = true;
  control.wake?.();
  if (control.client) await control.client.disconnect();
  await control.stop();
  if (syncControls.get(slot) === control) syncControls.delete(slot);
  if (syncs.has(slot)) setSync(slot, { running: false });
}

async function syncAccountReady(slot, lease = null) {
  let resolveReady;
  const ready = new Promise(resolve => { resolveReady=resolve; });
  void syncAccount(slot,resolveReady,lease);
  if (!await ready) throw Error('telegram_sync_admission_unavailable');
}

async function syncAccount(slot, resolveReady = () => {}, lease = null) {
  const running = syncs.get(slot);
  if (running && running.running) { resolveReady(false); return; }
  const control = createSyncControl();
  syncControls.set(slot, control);
  control.done = runSyncAccount(slot, control, resolveReady,lease);
  try { await control.done; }
  finally {
    resolveReady(false);
    if (syncControls.get(slot) === control) {
      syncControls.delete(slot);
      if (syncs.has(slot)) setSync(slot, { running: false });
    }
  }
}

async function runSyncAccount(slot, control, resolveReady = () => {}, lease = null) {
  setSync(slot, { running: true, status: "starting" });
  const file = `${sessionsDir}/${slot}.session`;
  while (!control.stopped && !disconnectedSlots.has(slot)) {
    let client, releaseSession, releaseAccount;
    let authTerminal = false;
    try {
      const known=slotProfiles[slot];
      releaseAccount=lease ? lease.take(known) : known ? acquireAccountLock(ownershipLockDir,known) : acquireUnknownAdmission(ownershipLockDir);
      lease=null;
      if (!releaseAccount) throw Error('telegram_account_owned_by_another_worker');
      client = newSyncClient(linkedSlot(slot)?grantSession(slot):readFileSync(file, "utf8"));
      if(linkedSlot(slot)) client.setLogLevel('none');
      releaseSession = await lockSavedTelegramSession(client);
      control.client = client;
      if (control.stopped) break;
      resolveReady(true);
      setSync(slot, { status: "connecting" });
      await withTimeout(() => client.connect(), `${slot}:connect`, syncOperationTimeoutMs, () => client.disconnect());
      // A revoked auth key and a slow network both make the GramJS boolean
      // false. Classify the real provider answer so the owner gets a relogin
      // instruction instead of an endless "not connected" retry loop.
      const auth = await withTimeout(() => probeAuthorization(client, Api), `${slot}:authorization`, syncOperationTimeoutMs, () => client.disconnect());
      if (!auth.authorized) {
        setSync(slot, { status: auth.terminal ? "relogin-required" : "connecting",
          lastError: `auth ${auth.code}`, authCode: auth.code });
        const failure = new Error(`session is not authorized (${auth.provider_code || auth.code})`);
        failure.authTerminal = auth.terminal;
        failure.authCode = auth.code;
        authTerminal = auth.terminal;
        throw failure;
      }
      const me = await withTimeout(() => client.getMe(), `${slot}:identity`, syncOperationTimeoutMs, () => client.disconnect());
      if (control.stopped || disconnectedSlots.has(slot)) break;
      const accountId = `telegram:${me.id}`;
      if(linkedSlot(slot)&&accountId!==slotProfiles[slot]) throw Error('identity mismatch');
      saveSlotProfile(slot, accountId);
      const displayName = [me.firstName, me.lastName].filter(Boolean).join(" ") || me.username || accountId;
      rememberProfile(slot, accountId, displayName);
      const dialogLabels = new Map();
      const labelPeers = { labelPeers: new Map(), idPeers: new Map() };
      liveSlots.set(slot, { client, labelPeers, accountId, dialogLabels, self: me });
      slots.set(slot, { ...(slots.get(slot) || {}), status: "connected", name: displayName, accountId });
      // Attach push ingestion before reconciliation. A slow historical media
      // item must not postpone delivery of genuinely new messages.
      client.addEventHandler(
        (event) => { ingestLive(slot, client, accountId, dialogLabels, me, event).catch((error) => console.error(`sync ${slot} live error:`, (error && error.message) || error)); },
        new NewMessage({}),
      );
      // Edited messages never fire NewMessage; without this handler a bot
      // editing its own status text stays stale in the mirror forever.
      client.addEventHandler(
        (event) => { ingestLive(slot, client, accountId, dialogLabels, me, event, true).catch((error) => console.error(`sync ${slot} live edit error:`, (error && error.message) || error)); },
        new EditedMessage({}),
      );
      client.addEventHandler((update) => {
        ingestProviderState(slot, client, accountId, update).catch(error =>
          console.error(`sync ${slot} state error:`, error.message || error));
      }, new Raw({}));
      let chats = 0;
      // Bots receive push updates but cannot enumerate user dialogs/contacts.
      if (!me.bot) {
        await withTimeout(() => syncContactProfiles(client, accountId, postUserIO), `${slot}:contacts`, syncOperationTimeoutMs, () => client.disconnect()).catch(error => console.error("contact index failed"));
        chats = await withTimeout(() => backfillDialogs(slot, client, accountId, dialogLabels, labelPeers, me), `${slot}:dialogs`, syncOperationTimeoutMs, () => client.disconnect());
        await withTimeout(() => refreshUnreadSnapshot(client, accountId), `${slot}:unread`, syncOperationTimeoutMs, () => client.disconnect()).catch(error => console.error("unread snapshot failed"));
      }
      if (control.stopped || disconnectedSlots.has(slot)) break;
      setSync(slot, { status: "live", chats, lastError: "", lastSyncAt: Date.now() });
      console.log(`sync ${slot}: live as ${accountId}, ${chats} chats backfilled`);
      // GramJS 2.26 has no runUntilDisconnected; the client keeps itself
      // connected (auto-reconnect) and the server event loop keeps the
      // process alive. Watch liveness with a light periodic call and
      // reconcile recent messages every few minutes: push updates can be
      // lost when another client shares the session auth key.
      for (let beat = 1; ; beat += 1) {
        await control.wait(60000);
        if (control.stopped || disconnectedSlots.has(slot)) break;
        await client.getMe();
        if (!me.bot && beat % 60 === 0) await syncContactProfiles(client, accountId, postUserIO).catch(error => console.error(`contact index: ${error.message || error}`));
        if (!me.bot && beat % 5 === 0) {
              await refreshUnreadSnapshot(client, accountId).catch(error =>
                console.error(`unread snapshot periodic: ${error.message || error}`));
              await backfillDialogs(slot, client, accountId, dialogLabels, (liveSlots.get(slot) || {}).labelPeers || null, me, 20);
            }
        if (control.stopped || disconnectedSlots.has(slot)) break;
        setSync(slot, { status: "live", lastError: "", lastSyncAt: Date.now() });
      }
    } catch (error) {
      resolveReady(false);
      if (control.stopped || disconnectedSlots.has(slot)) break;
      const authFailure = classifyAuthError(error);
      if(linkedSlot(slot) && (error.authCode==='revoked_auth_key'||authFailure.code==='revoked_auth_key')){
        const id=enrollmentOwners.owner(slot).slice(5);
        recordEnded(slot,id);
        void grantCore('session-ended',slot,id).catch(()=>{});
        break;
      }
      if(linkedSlot(slot)) error=new Error('linked account unavailable');
      authTerminal ||= authFailure.terminal;
      setSync(slot, { status: authTerminal ? "relogin-required" : "retrying",
        lastError: String((error && error.message) || error),
        authCode: (error && error.authCode) || (authFailure.terminal ? authFailure.code : ""),
        providerCode: authFailure.provider_code || "" });
      slots.set(slot, { ...(slots.get(slot) || {}),
        status: authTerminal ? "relogin-required" : "retrying",
        lastError: String((error && error.message) || error),
        authCode: (error && error.authCode) || (authFailure.terminal ? authFailure.code : ""),
        providerCode: authFailure.provider_code || "" });
      console.error(`sync ${slot} error:`, (error && error.message) || error);
      if (authTerminal) console.error(`sync ${slot}: saved session needs a fresh login; no send can use it`);
    } finally {
      liveSlots.delete(slot);
      if (client) await disconnectAndRelease(client, releaseSession);
      releaseAccount?.();
      control.client = null;
    }
    // A revoked session never heals by reconnecting: only a new login can
    // replace it, so wait long instead of repeating the same refusal.
    await control.wait(authRetryDelaySeconds(syncRetrySeconds, { terminal: authTerminal }) * 1000);
  }
}

// --- operator surface -------------------------------------------------------

function readBody(req) {
  return new Promise((resolve) => {
    let body = "";
    req.on("data", (chunk) => { body += chunk; });
    req.on("end", () => resolve(new URLSearchParams(body)));
  });
}

function safeFilename(value, fallback = "telegram-media") {
  const name = String(value || "").trim().replace(/[\\/\r\n\0"]/g, "_");
  return name || fallback;
}

function mediaDownloadDescriptor(message) {
  const audio = telegramAudioDescriptor(message);
  if (audio) return { contentType: audio.contentType, filename: audio.filename };
  const document = message && message.media ? message.media.document : null;
  if (document) {
    const attributes = Array.isArray(document.attributes) ? document.attributes : [];
    const filenameAttribute = attributes.find((attr) =>
      String((attr && attr.className) || (attr && attr.constructor && attr.constructor.name) || "").includes("DocumentAttributeFilename")
    );
    return {
      contentType: String(document.mimeType || document.mime_type || "application/octet-stream"),
      filename: safeFilename((filenameAttribute && (filenameAttribute.fileName || filenameAttribute.file_name)) || "", `telegram-${(message && message.id) || "document"}`),
    };
  }
  if (message && message.media && message.media.photo) {
    return { contentType: "image/jpeg", filename: `telegram-${(message && message.id) || "photo"}.jpg` };
  }
  return { contentType: "application/octet-stream", filename: `telegram-${(message && message.id) || "media"}` };
}

function readJsonBody(req, maxBytes = 64 * 1024) {
  return new Promise((resolve, reject) => {
    let raw = "";
    req.on("data", (chunk) => {
      raw += chunk;
      if (raw.length > maxBytes) req.destroy(new Error("request body too large"));
    });
    req.once("error", reject);
    req.on("end", () => {
      try { resolve(JSON.parse(raw || "{}")); }
      catch (error) { reject(error); }
    });
  });
}

function appConfigNumber(node, key) {
  if (!node || typeof node !== "object") return null;
  if (node.key === key && node.value && node.value.className === "JsonNumber") {
    const value = Number(node.value.value);
    return Number.isSafeInteger(value) && value > 0 ? value : null;
  }
  const values = Array.isArray(node.value) ? node.value : [];
  for (const item of values) {
    const found = appConfigNumber(item, key);
    if (found) return found;
  }
  if (node.config) return appConfigNumber(node.config, key);
  return null;
}

async function telegramUploadLimit(client) {
  const [me, result] = await Promise.all([
    client.getMe(), client.invoke(new Api.help.GetAppConfig({ hash: 0 })),
  ]);
  const key = me && me.premium ? "upload_max_fileparts_premium" : "upload_max_fileparts_default";
  const parts = appConfigNumber(result && result.config, key);
  const captionKey = me && me.premium ? "caption_length_limit_premium" : "caption_length_limit_default";
  const captionLength = appConfigNumber(result && result.config, captionKey);
  if (!parts || !captionLength) throw new Error("Telegram account media limits are unavailable");
  return { maxBytes: parts * 524288, captionLength };
}

function telegramMessageLocator(payload) {
  const ref = String((payload && payload.message_id) || "").trim();
  let chatKey = "";
  let messageId = 0;
  const split = ref.lastIndexOf(":");
  if (split > 0) {
    chatKey = ref.slice(0, split);
    messageId = Number(ref.slice(split + 1));
  } else {
    messageId = Number(ref);
  }
  if (!Number.isSafeInteger(messageId) || messageId <= 0) throw new Error("valid message_id is required");
  const accountSplit = chatKey.lastIndexOf("|");
  const scopedAccountId = accountSplit >= 0 ? chatKey.slice(0, accountSplit) : "";
  if (accountSplit >= 0) chatKey = chatKey.slice(accountSplit + 1);
  return {
    chatKey,
    messageId,
    chat: String((payload && payload.chat) || "").trim(),
    chatId: String((payload && payload.chat_id) || "").trim(),
    accountId: scopedAccountId || String((payload && payload.account_id) || "").trim(),
  };
}

async function downloadTelegramMedia(payload) {
  const locator = telegramMessageLocator(payload);
  const maxBytes = boundedMediaLimit(payload?.max_bytes);
  const candidates = [...liveSlots].filter(([, item]) =>
    !locator.accountId || item.accountId === locator.accountId
  );
  for (const [slot, item] of candidates) {
    if (!item.client) continue;
    const peers = item.labelPeers;
    const peer = locator.accountId && locator.chatKey
      ? await resolveMediaPeer(item,locator)
      : (locator.chatKey && peers.idPeers.get(locator.chatKey))
        || (locator.chatId && peers.idPeers.get(locator.chatId))
        || (locator.chat && peers.labelPeers.get(locator.chat)) || null;
    if (!peer) continue;
    const messages = await item.client.getMessages(peer, { ids: [locator.messageId] });
    const message = messages && messages[0];
    if (!message) continue;
    if (locator.accountId && locator.chatKey && (String(message.id)!==String(locator.messageId)
      || String(await item.client.getPeerId(message.peerId,true))!==locator.chatKey))
      throw new Error('Telegram media message source mismatch');
    if (!message.media) throw new Error(`message ${locator.messageId} has no media`);
    assertDeclaredMediaWithinLimit(message, maxBytes);
    const bytes = await item.client.downloadMedia(message);
    if (!bytes || !bytes.length) throw new Error(`message ${locator.messageId} media download returned empty data`);
    if (maxBytes !== null && bytes.length > maxBytes) throw new Error("Telegram media exceeds the bounded download limit");
    return { slot, bytes: Buffer.from(bytes), ...mediaDownloadDescriptor(message) };
  }
  throw new Error(`no connected Telegram account can resolve message ${locator.messageId}`);
}

function publicState() {
  return publicIngressState(slots, syncs, liveSlots);
}

function accountNotLiveError(accountId) {
  const entry = [...slots.entries()].find(([, value]) => value.accountId === accountId);
  const sync = entry ? syncs.get(entry[0]) || {} : {};
  const providerCode = String(sync.providerCode || "").trim();
  const error = new Error(providerCode
    ? `requested account is not connected: ${providerCode}`
    : "requested account is not connected");
  error.providerCode = providerCode;
  error.httpStatus = providerCode === "AUTH_KEY_DUPLICATED" || providerCode === "AUTH_KEY_UNREGISTERED"
    ? 409 : 503;
  return error;
}

function clearSlot(slotId, { preserveProfile = false } = {}) {
  disconnectedSlots.add(slotId);
  const control = syncControls.get(slotId);
  if (control) { control.stopped = true; control.wake?.(); }
  const timer = unreadRefreshTimers.get(slotId);
  if (timer) clearTimeout(timer);
  unreadRefreshTimers.delete(slotId);
  const live = liveSlots.get(slotId);
  liveSlots.delete(slotId);
  slots.delete(slotId);
  syncs.delete(slotId);
  if (!preserveProfile) {
    enrollmentOwners.remove(slotId);
    saveSlotProfile(slotId, "");
  }
  try { unlinkSync(`${sessionsDir}/${slotId}.session`); }
  catch (error) { if (error?.code !== "ENOENT") throw error; }
  return live;
}

const pageShell = `<!doctype html><html lang="ru"><head><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1"><title>Аккаунты Telegram · UserIO</title><link rel="stylesheet" href="/assets/userio-onboarding.css"><script src="/assets/userio-onboarding-theme.js"></script></head><body class="userio-setup-page"><div class="userio-setup-shell"><header class="userio-setup-header"><a class="userio-brand" href="/accounts?service=telegram"><span class="userio-brand-mark" aria-hidden="true">U</span><span>UserIO</span></a><nav class="userio-setup-nav"><a href="/accounts?service=telegram">&#8592; Все аккаунты</a></nav></header><main class="userio-setup-main"><h1 class="userio-setup-title">Аккаунты и сеансы Telegram</h1><p class="userio-setup-lead">Каждый профиль сохраняет постоянный Telegram ID при любом повторном входе.</p><p class="userio-note" id="account-summary" aria-live="polite"></p><section class="userio-setup-panel"><h2>Добавить аккаунт</h2><form method=post action="__PREFIX__/phone" data-async=1><input name=phone type=tel placeholder="+79990001111" autocomplete=off aria-label="Номер телефона"><button class="userio-setup-button" type=submit>Войти по номеру</button></form><p><a class="userio-setup-button userio-setup-secondary" href="__PREFIX__/new">Показать QR-код</a></p><details><summary>Импортировать существующий сеанс</summary><p class="userio-note">Локально преобразуйте файл через <code>tg-convert путь-к-файлу --to gramjs-string --print</code> и вставьте результат. Остановите другие клиенты этого аккаунта перед импортом: одну Telegram-сессию должен обслуживать один живой владелец.</p><form id="import-session-form"><textarea name="session" required autocomplete="off" spellcheck="false" aria-label="GramJS session string" rows="4"></textarea><button class="userio-setup-button" type="submit">Проверить и сохранить</button><p class="userio-note" id="import-session-status" aria-live="polite"></p></form></details></section><div id=cards aria-live="polite"></div><details id="old-sessions" hidden><summary>Старые отключённые сеансы</summary><p class="userio-note">Эти входы уже отозваны Telegram. Привязанные профили показаны выше; история сохранена.</p><div id="old-cards"></div></details></main></div><script type="module">
import { telegramAccountCard } from "__PREFIX__/account-card.mjs";
var prefix = location.pathname.replace(/\\/$/, "");
var seen = new Map();
var accounts = new Map();
var accountsRefreshAt = 0;
async function loadGroupMirrorSettings(){
  try{
    var response=await fetch(prefix+'/dot-group/settings',{cache:'no-store'});if(!response.ok)return;
    var current=await response.json(),panel=document.createElement('section');panel.className='userio-setup-panel';
    panel.innerHTML='<h2>Зеркало Dot в группе</h2><p class="userio-note">Эти настройки относятся к подключённой группе и применяются к новым сообщениям.</p><form id="dot-group-settings"><p><label><input type="checkbox" name="showTopic"> Показывать название топика в Dot</label></p><p><label><input type="checkbox" name="chainPrevious"> Отвечать на последнее полученное сообщение этого топика, если явного ответа нет</label></p><button class="userio-setup-button" type="submit">Сохранить настройки зеркала</button><p class="userio-note" role="status" aria-live="polite"></p></form>';
    document.getElementById('cards').before(panel);var form=panel.querySelector('form'),status=form.querySelector('[role=status]');
    var clarifications=document.createElement('ul');
    clarifications.setAttribute('aria-label','Уточнение получателя');
    for(var pending of current.private_reply_clarifications||[]){
      var item=document.createElement('li');
      item.textContent=pending.question+' (сообщение Dot: '+pending.source_message_id+')';
      clarifications.append(item);
    }
    if(clarifications.childElementCount)panel.append(clarifications);
    form.elements.showTopic.checked=current.showTopic;form.elements.chainPrevious.checked=current.chainPrevious;
    form.addEventListener('submit',async function(event){event.preventDefault();var button=form.querySelector('button');button.disabled=true;status.textContent='Сохраняю…';
      try{var r=await fetch(prefix+'/dot-group/settings',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({revision:current.revision,showTopic:form.elements.showTopic.checked,chainPrevious:form.elements.chainPrevious.checked})});var data=await r.json();if(!r.ok)throw Error(data.error||'Не удалось сохранить');current=data;status.textContent='Настройки сохранены.';}
      catch(error){status.textContent=error.message||'Не удалось сохранить настройки.';}finally{button.disabled=false;}
    });
  }catch{}
}
loadGroupMirrorSettings();
function esc(v){return String(v==null?"":v).replace(/[&<>"]/g,function(c){return {"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c];});}
function card(s){
  var a = function(p){ return prefix + p; };
  var view = telegramAccountCard(s, accounts.get(s.accountId));
  var html = '<section class="userio-setup-panel" id="card-'+esc(s.id)+'"><h2>'+esc(view.title)+'</h2><p class="userio-status" role="status">'+esc(view.status)+'</p>';
  if (view.sessionLabel) html += '<p class="userio-note">'+esc(view.sessionLabel)+'</p>';
  if (view.note) html += '<p class="userio-note">'+esc(view.note)+'</p>';
  if (view.reconnect) html += '<a class="userio-setup-button" href="'+a('/new')+'">Переподключить Telegram</a>';
  if (view.action) html += '<div class="userio-setup-actions"><button class="userio-setup-button userio-setup-secondary" type="button" data-account-action="'+esc(view.action.kind)+'" data-account-id="'+esc(view.action.accountId||'')+'" data-slot="'+esc(view.action.slot||'')+'" data-label="'+esc(view.title)+'">'+esc(view.action.label)+'</button><p class="userio-note" data-action-status aria-live="polite"></p></div>';
  if (s.qr && !s.isBot) html += '<img class="userio-qr" src="'+s.qr+'" alt="QR-код входа в Telegram"><p class="userio-note">Telegram \\u2192 Настройки → Устройства → Подключить устройство</p>';
  if (s.status === "code-required") html += '<form method=post action="'+a('/code?slot='+encodeURIComponent(s.id))+'" data-async=1><p>Введите код входа'+(s.codeViaApp?" (пришёл в Telegram)":" (SMS)")+'</p><input name=code inputmode=numeric autocomplete=one-time-code autofocus><button class="userio-setup-button" type=submit>Подтвердить код</button></form>';
  if (s.status === "password-required") html += '<form method=post action="'+a('/password?slot='+encodeURIComponent(s.id))+'" data-async=1><p>Облачный пароль'+(s.passwordHint?" (подсказка: "+esc(s.passwordHint)+")":"")+'</p><input type=password name=password autocomplete=off><button class="userio-setup-button" type=submit>Подтвердить</button></form>';
  if (s.status === "error" && !s.isBot) html += '<a class="userio-setup-button userio-setup-secondary" href="'+a('/start?slot='+encodeURIComponent(s.id))+'">Начать заново</a>';
  html += '</section>';
  return html;
}
async function refreshAccounts(force){
  if(!force&&Date.now()<accountsRefreshAt)return;
  accountsRefreshAt=Date.now()+10000;
  try{const response=await fetch('/v1/accounts',{cache:'no-store'});if(!response.ok)return;const data=await response.json();accounts=new Map((data.accounts||[]).filter(function(row){return row.provider==='telegram';}).map(function(row){return [row.id,row];}));}
  catch{}
}
function render(list){
  var box = document.getElementById("cards");
  var oldBox = document.getElementById("old-cards");
  accounts.forEach(function(account){
    var session=list.find(function(s){return s.accountId===account.id;});
    if(session){session.accountId=account.id;return;}
    list.push({id:'missing-'+account.id.replace(/[^a-zA-Z0-9]/g,'-'),accountId:account.id,status:'reconnect-required',sync:'missing-session',qr:''});
  });
  var connected = list.filter(function(s){return s.status==='connected'&&s.sync!=='relogin-required';}).length;
  var revoked = list.filter(function(s){return accounts.has(s.accountId)&&(s.sync==='relogin-required'||s.status==='reconnect-required');}).length;
  document.getElementById('old-sessions').hidden=!list.some(function(s){return s.sync==='relogin-required'&&!accounts.has(s.accountId);});
  document.getElementById('account-summary').textContent='Подключено аккаунтов: '+connected+' · требуют переподключения: '+revoked;
  var live = new Set(list.map(function(s){return s.id;}));
  list.forEach(function(s){
    var account=accounts.get(s.accountId)||{};
    var target=s.sync==='relogin-required'&&!accounts.has(s.accountId)?oldBox:box;
    // PNG headers can match across rotated QR codes; compare the whole image.
    var sig = [s.status,s.name,s.accountId,s.isBot,s.canReconnectBot,s.profileNumber,s.profileName,account.display_name,account.can_disconnect,(s.qr||" "),s.passwordHint,s.phone,s.codeViaApp?1:0,s.promptSeq,s.mode,s.sync,s.syncChats,s.syncError].join("|");
    if (seen.get(s.id) === sig) return;
    seen.set(s.id, sig);
    var el = document.getElementById("card-"+s.id);
    var html = card(s);
    if (el) el.remove(); target.insertAdjacentHTML("beforeend", html);
  });
  [...seen.keys()].forEach(function(id){
    if (!live.has(id)) { var el = document.getElementById("card-"+id); if (el) el.remove(); seen.delete(id); }
  });
}
async function poll(){ await refreshAccounts(false); fetch(prefix+"/state").then(function(r){if(!r.ok)throw Error('state unavailable');return r.json();}).then(render).catch(function(){}); }
setInterval(poll, 1500);
document.addEventListener("submit", function(e){
  var f = e.target;
  if (f.dataset.async !== "1") return;
  e.preventDefault();
  fetch(f.getAttribute("action"), {method:"POST", body:new URLSearchParams(new FormData(f))}).catch(function(){}).then(poll);
});
document.getElementById('import-session-form').addEventListener('submit',async function(event){
  event.preventDefault();var form=event.currentTarget,field=form.elements.session,status=document.getElementById('import-session-status');
  var session=String(field.value||'').trim();if(!session)return;status.textContent='Проверяю сеанс…';
  try{
    var response=await fetch(prefix+'/import-session',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({session:session})});
    var result=await response.json().catch(function(){return {};});
    if(!response.ok)throw Error(result.error||'Сеанс не подключён.');
    status.textContent='Сеанс проверен и сохранён. Аккаунт: '+result.account_id;
    field.value='';await poll();
  }catch(error){status.textContent=error.message||'Сеанс не подключён.';field.value='';}
});
document.addEventListener('click',async function(event){
  var button=event.target.closest('[data-account-action]');if(!button)return;
  var kind=button.dataset.accountAction,label=button.dataset.label||'этот аккаунт';
  var question=kind==='bot-reconnect'?'Восстановить подключение «'+label+'» с сохранённым токеном?':kind==='profile'?'Отключить вход «'+label+'»? Профиль и история сохранятся, затем можно будет переподключиться.':kind==='account'
    ? (button.textContent==='Отключить аккаунт'?'Отключить «'+label+'»? Сохранённая история останется в UserIO.':'Убрать отключённый аккаунт «'+label+'» из UserIO? История останется.')
    : 'Убрать отключённую сессию «'+label+'» из UserIO? Сохранённая история останется.';
  if(!confirm(question))return;
  button.disabled=true;var status=button.parentElement.querySelector('[data-action-status]');status.textContent='Выполняем…';
  try{
    var response=kind==='bot-reconnect'
      ? await fetch(prefix+'/bot/reconnect',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({account_id:button.dataset.accountId})})
      : kind==='profile'
      ? await fetch(prefix+'/profiles/logout',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({account_id:button.dataset.accountId})})
      : kind==='account'
      ? await fetch('/v1/accounts/'+encodeURIComponent(button.dataset.accountId),{method:'DELETE'})
      : await fetch(prefix+'/remove',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({slot:button.dataset.slot})});
    var data=await response.json().catch(function(){return {};});
    if(!response.ok)throw Error(data.error||'Не удалось убрать аккаунт. Запись сохранена.');
    await refreshAccounts(true);await poll();
  }catch(error){status.textContent=error.message||'Не удалось убрать аккаунт.';button.disabled=false;}
});
poll();
</script>`;

const boardDotHandler = createBoardDotNodeMount({
  stateDir,
  binding: {owner: DOT_OWNER, room: DOT_BOARD_ROOM},
  resolveRelay: () => {
    const binding = readDotBinding();
    if (!binding || binding.enabled !== true || binding.mirrorEnabled !== true)
      throw new Error("dot_board_binding_disabled");
    return getDotRelay(binding.botAccountId, binding);
  },
});

// Every Telegram session lives in this worker: a failing request gets an answer
// instead of an unhandled rejection, which exits the process (nginx then answers 502).
function respondSafely(handler) {
  return (req, res) => handler(req, res).catch((error) => {
    console.error(`request failed: ${req.method} ${String(req.url || "").split("?")[0]} ${(error && error.message) || error}`);
    if (res.headersSent) return res.destroy();
    res.writeHead(500, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "Не удалось обработать запрос. Повторите попытку." }));
  });
}

http.createServer(respondSafely(async (req, res) => {
  if (await boardDotHandler(req, res)) return;
  const url = new URL(req.url, `http://${req.headers.host}`);
  if(url.pathname.startsWith('/link/')) return linkHandler(req,res,url.pathname);
  const slot = url.searchParams.get("slot");
  let browserOwner=null;
  if(['/','/state','/new','/phone','/code','/password','/start','/remove','/import-session','/profiles/logout','/bot/reconnect','/bot/enroll-from-botfather','/bot/enroll','/dot-group/settings','/dot-group/replay','/dot-group/reconcile-incoming','/dot/replay','/dot/resync-preview','/dot/resync'].includes(url.pathname)){
    try{
      browserOwner=await enrollmentPrincipal(userIoUrl,req.headers,(target,auth)=>new Promise((resolve,reject)=>{
        const check=http.get(target,{headers:auth},response=>{
          let data='';response.on('data',chunk=>{data+=chunk;if(data.length>8192)check.destroy();});
          response.on('end',()=>{try{if(response.statusCode!==200)throw Error('login');resolve(JSON.parse(data));}catch(error){reject(error);}});
        });check.setTimeout(4000,()=>check.destroy(Error('login timeout')));check.on('error',reject);
      }));
      if(slot&&!enrollmentOwners.allowed(slot,browserOwner.principal.user_id))throw Error('Not your enrollment');
      if(!['/','/state'].includes(url.pathname)&&!browserOwner.principal.can_manage)throw Error('Personal login required');
    }catch(error){res.writeHead(403,{'content-type':'application/json'});return res.end(JSON.stringify({error:'Войдите в свой UserIO для подключения аккаунта'}));}
  }

  if (url.pathname === '/bot/reconnect' && req.method === 'POST') {
    try {
      const payload=await readJsonBody(req,4096), accountId=String(payload.account_id || '');
      if (Object.keys(payload).some(k=>k!=='account_id')) throw Error('invalid_request');
      const owner=browserOwner.principal.user_id, profile=profiles[profileKey(owner,accountId)], slot=profile?.slot;
      await reconnectSavedBot({principal:browserOwner.principal,accountId,slot,inFlight:botEnrollments,
        acquireLease:account=>{
          const release=acquireAccountLock(ownershipLockDir,account);if(!release)return null;
          let held=true;return {take:id=>{if(!held||id!==account)throw Error('account_lease_mismatch');held=false;return release;},release:()=>{if(held){held=false;release();}}};
        },
        owns:(id,user)=>enrollmentOwners.allowed(id,user) && slotProfiles[id]===accountId,
        registered:async id=>(await registeredAccounts(browserOwner.headers)).some(a=>a.provider==='telegram'&&a.id===id),
        disconnected:id=>syncs.get(id)?.status==='relogin-required' && !liveSlots.has(id),
        loadToken:(user,id)=>{
          const path=botCredentialPath(stateDir+'/credentials/bots',user,id), st=lstatSync(path);
          if(!st.isFile() || (st.mode&0o777)!==0o600 || st.uid!==process.getuid()) throw Error('credential_unavailable');
          const result=spawnSync('age',['--decrypt','-i',keyPath,path],{encoding:'utf8',maxBuffer:16384});
          if(result.status!==0)throw Error('credential_unavailable');return result.stdout.trim();
        },
        reserve:(user,id)=>{
          const dir=stateDir+'/bot-reconnect-attempts';mkdirSync(dir,{recursive:true,mode:0o700});
          const fd=openSync(dir+'/'+createHash('sha256').update(user+':'+id).digest('hex')+'.json','wx',0o600);
          try{writeFileSync(fd,JSON.stringify({created_at:Date.now()}));fsyncSync(fd);}finally{closeSync(fd);}
          const d=openSync(dir,'r');try{fsyncSync(d);}finally{closeSync(d);}
        },
        newClient,credentials,
        confirmRegistration:async(id)=>{
          if (profiles[profileKey(owner,accountId)]?.slot!==id || !enrollmentOwners.allowed(id,owner) || slotProfiles[id]!==accountId || syncs.get(id)?.status!=='relogin-required' || liveSlots.has(id)) throw Error('account_changed');
          if (!(await registeredAccounts(browserOwner.headers)).some(a=>a.provider==='telegram' && a.id===accountId)) throw Error('registration_unconfirmed');
        },
        adopt:async(id,client,user,lease)=>{
          const key=owner+':'+accountId;
          if(accountRegistrations.has(key))throw Error('account_busy');
          const pending=(async()=>{
            if (profiles[profileKey(owner,accountId)]?.slot!==id || !enrollmentOwners.allowed(id,owner) || syncs.get(id)?.status!=='relogin-required' || liveSlots.has(id) || slotProfiles[id]!==accountId) throw Error('account_changed');
            await stopSync(id);
            if (profiles[profileKey(owner,accountId)]?.slot!==id || !enrollmentOwners.allowed(id,owner) || slotProfiles[id]!==accountId || liveSlots.has(id)) throw Error('account_changed');
            const file=sessionsDir+'/'+id+'.session', temporary=file+'.bot-reconnect-next';
            writeFileSync(temporary,client.session.save(),{mode:0o600,flag:'wx'});
            chmodSync(temporary,0o600);renameSync(temporary,file);
            disconnectedSlots.delete(id);
            slots.set(id,{status:'connected',name:profile.name,accountId});
            setSync(id,{running:false,status:'starting',lastError:'',authCode:'',providerCode:'',lastSyncAt:0});
            await client.disconnect();await syncAccountReady(id,lease);
          })();
          accountRegistrations.set(key,pending);
          try{await pending;}finally{if(accountRegistrations.get(key)===pending)accountRegistrations.delete(key);}
        }});
      res.writeHead(202,{'content-type':'application/json','cache-control':'no-store'});
      return res.end(JSON.stringify({ok:true,status:'starting'}));
    } catch (_) {
      res.writeHead(409,{'content-type':'application/json','cache-control':'no-store'});
      return res.end(JSON.stringify({error:'Восстановление не подтверждено. Повторно не запускайте; обратитесь к администратору UserIO.'}));
    }
  }

  if(url.pathname==='/dot-group/settings'&&['GET','POST'].includes(req.method)){
    try{
      const binding=readGroupBinding(groupBindingPath),input=req.method==='POST'?await readJsonBody(req,4096):undefined;
      const result=accessGroupSettings({path:groupSettingsPath,binding,principal:browserOwner.principal,method:req.method,input,
        readPrivateClarifications:binding?.privateMembers!==true?undefined:()=>{
          const path=groupJournalPath(stateDir,binding);
          let stat;try{stat=lstatSync(path);}catch(error){if(error.code==='ENOENT')return [];throw error;}
          if(!stat.isFile()||(stat.mode&0o777)!==0o600||stat.uid!==process.getuid())throw Error('unsafe_group_journal');
          const state=JSON.parse(readFileSync(path,'utf8'));
          const expected={botAccountId:binding.botAccountId,agentId:binding.agentId,tabId:binding.pageId,room:binding.room,owner:binding.peerId};
          if(JSON.stringify(state.binding)!==JSON.stringify(expected))throw Error('group_binding_changed_requires_review');
          return privateReplyClarifications(state);
        },
      });
      res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify(result));
    }catch(error){const reason=String(error?.message||'');const status=reason==='group_settings_forbidden'?403:reason==='group_settings_revision_changed'?409:400;
      res.writeHead(status,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({error:status===403?'Доступ к настройкам отсутствует':status===409?'Настройки изменились, обновите страницу':'Не удалось сохранить настройки'}));}
  }

  if(url.pathname==='/dot-group/reconcile-incoming' && req.method==='POST'){
    let relay=null,claimed=false;
    try{
      const binding=readGroupBinding(groupBindingPath),input=await readJsonBody(req,4096);
      if(!binding||browserOwner.principal.user_id!==binding.owner||!Number.isSafeInteger(input.message_id)||input.message_id<=0||!/^[a-f0-9]{64}$/.test(input.expected_hash||'')||!/^[a-f0-9]{32}$/.test(input.request_id||''))throw Error('incoming_reconcile_invalid');
      relay=await getGroupRelay(binding);
      if(relay.busy||groupMirror.running)throw Error('incoming_reconcile_busy');
      relay.busy=true;claimed=true;
      const id=binding.botAccountId+':'+binding.peerId+':'+input.message_id,record=relay.state.incoming[id];
      if(record?.status==='accepted'&&record.text_hash===input.expected_hash){res.writeHead(200,{'content-type':'application/json'});return res.end(JSON.stringify({status:'accepted',duplicate:true}));}
      const before=JSON.stringify(relay.state),snap=await relay.browserCall('dot_snapshot',{tab_id:binding.pageId,after:record?.cursor});
      if(before!==JSON.stringify(relay.state))throw Error('incoming_reconcile_changed');
      const captionRecovery=record?.status==='requires_review'&&record?.reason==='caption_unverified';
      const echo=verifiedIncomingEcho(record,snap,binding.room,input.expected_hash,{captionRecovery});
      let mediaState=null,mediaPath=null,mediaBefore=null,ingress=null,mediaGroup=null;
      if(captionRecovery){
        if(!/^[a-f0-9]{32}$/.test(input.recovery_id||''))throw Error('incoming_reconcile_invalid');
        const readProof=suffix=>{
          const path=stateDir+'/dot-media-recovery-'+input.recovery_id+suffix,stat=lstatSync(path);
          if(!stat.isFile()||(stat.mode&0o777)!==0o600||stat.uid!==process.getuid()||stat.size>20*1024*1024)throw Error('incoming_reconcile_invalid');
          return JSON.parse(readFileSync(path,'utf8'));
        };
        const proof=readProof('.json'),intent=readProof('.intent'),result=readProof('.result'),visible=readProof('.verified');
        verifiedCaptionRecoveryAudit({proof,intent,result,record,id,requestId:input.recovery_id,echo,hash:input.expected_hash,messageId:input.message_id});
        if(visible.status!=='visible_in_dot'||visible.file_label_count!==1||visible.draft_remove_button_count!==0||visible.caption_label_count!==1)throw Error('incoming_reconcile_invalid');
        validateMediaFiles(record.media);
        mediaPath=groupJournalPath(stateDir,binding).replace('/dot-relay-','/dot-media-');
        const stat=lstatSync(mediaPath);if(!stat.isFile()||(stat.mode&0o777)!==0o600||stat.uid!==process.getuid())throw Error('incoming_reconcile_invalid');
        ingress=dotMediaIngresses.get(binding.botAccountId)||null;
        const groupKey='message:'+input.message_id;
        if(ingress&&(ingress.file!==mediaPath||ingress.pending.has(groupKey)))throw Error('incoming_reconcile_busy');
        mediaBefore=readFileSync(mediaPath,'utf8');mediaState=ingress?ingress.state:JSON.parse(mediaBefore);
        if(ingress&&JSON.stringify(mediaState)!==JSON.stringify(JSON.parse(mediaBefore)))throw Error('incoming_reconcile_changed');
        mediaGroup=mediaState.groups?.[groupKey];
        if(!mediaGroup||JSON.stringify(mediaGroup.media)!==JSON.stringify(record.media)||!((mediaGroup.status==='requires_review'&&!mediaGroup.echo)||(mediaGroup.status==='accepted'&&mediaGroup.echo===echo)))throw Error('incoming_reconcile_changed');
      }
      const backup=stateDir+'/dot-group-reconcile-'+input.request_id+'.json';
      const fd=openSync(backup,'wx',0o600);try{writeFileSync(fd,captionRecovery?JSON.stringify({relay:JSON.parse(before),media:JSON.parse(mediaBefore),recovery_id:input.recovery_id}):before);fsyncSync(fd)}finally{closeSync(fd)}
      const dir=openSync(stateDir,'r');try{fsyncSync(dir)}finally{closeSync(dir)}
      if(captionRecovery&&mediaGroup.status!=='accepted'){
        if(readFileSync(mediaPath,'utf8')!==mediaBefore)throw Error('incoming_reconcile_changed');
        mediaGroup.status='accepted';mediaGroup.echo=echo;mediaGroup.reconciled={request_id:input.request_id,recovery_id:input.recovery_id,at:Date.now(),backup};
        if(ingress)ingress.save();
        else{
          const temp=mediaPath+'.reconcile-'+input.request_id+'.tmp',fd=openSync(temp,'wx',0o600);
          try{writeFileSync(fd,JSON.stringify(mediaState));fsyncSync(fd)}finally{closeSync(fd)}
          renameSync(temp,mediaPath);
          const dir=openSync(stateDir,'r');try{fsyncSync(dir)}finally{closeSync(dir)}
        }
      }
      record.echo=echo;record.status='accepted';record.reconciled={request_id:input.request_id,at:Date.now(),backup};relay.save();
      res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({status:'accepted',duplicate:false}));
    }catch{res.writeHead(409,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({error:'incoming_reconcile_refused'}));}
    finally{if(claimed)relay.busy=false;}
  }

  if(url.pathname==='/dot-group/replay' && req.method==='POST'){
    try{
      const binding=readGroupBinding(groupBindingPath),input=await readJsonBody(req,4096);
      if(!binding||browserOwner.principal.user_id!==binding.owner||!Number.isSafeInteger(input.message_id)||input.message_id<=0||!/^[1-9][0-9]*$/.test(String(input.sender_id||''))||!/^[a-f0-9]{64}$/.test(input.text_hash||''))throw Error('group_replay_invalid');
      const pair=[...liveSlots.entries()].find(([slot,item])=>item.accountId===binding.botAccountId&&item.self?.bot===true&&enrollmentOwners.allowed(slot,binding.owner));
      if(!pair)throw Error('group_bot_disconnected');
      const approvalPath=stateDir+'/dot-group-replay-approval.json',approvalStat=lstatSync(approvalPath);
      if(!approvalStat.isFile()||(approvalStat.mode&0o777)!==0o600||approvalStat.uid!==process.getuid())throw Error('group_replay_approval_unsafe');
      const allowed=JSON.parse(readFileSync(approvalPath,'utf8'));
      if(!allowed||allowed.bot_account!==binding.botAccountId||allowed.peer_id!==binding.peerId||input.message_id!==allowed.message_id||String(input.sender_id)!==allowed.sender_id||input.text_hash!==allowed.text_hash)throw Error('group_replay_not_authorized');
      const sources=[...liveSlots.entries()].filter(([slot,item])=>item.accountId===allowed.source_account&&enrollmentOwners.allowed(slot,'user_owner'));
      const source=(sources.find(([,item])=>item.labelPeers.idPeers.has(binding.peerId))||sources[0])?.[1];
      if(!source)throw Error('group_source_not_observed');
      let target=source.labelPeers.idPeers.get(binding.peerId);
      if(!target){try{target=await source.client.getEntity(binding.peerId)}catch{throw Error('group_source_not_observed')}}
      const message=(await source.client.getMessages(target,{ids:[input.message_id]}))?.[0];
      if(!message||String(await source.client.getPeerId(message.peerId,true))!==binding.peerId||message.media||textHash(String(message.message||''))!==input.text_hash)throw Error('group_replay_source_mismatch');
      const sender=await message.getSender();
      if(!sender||sender.className!=='User'||sender.bot===true||String(sender.id)!==String(input.sender_id))throw Error('group_replay_sender_mismatch');
      const relay=await getGroupRelay(binding),event={accountId:binding.botAccountId,peerId:binding.peerId,senderId:String(sender.id),senderIsBot:false,private:false,out:false,isEdit:false,messageId:String(message.id),text:String(message.message||''),replyTo:message.replyTo?.replyToMsgId?String(message.replyTo.replyToMsgId):null};
      if(sensitiveText(event.text))throw Error('group_replay_sensitive');
      const recordId=binding.botAccountId+':'+binding.peerId+':'+input.message_id,existing=relay.state.incoming[recordId];
      let result;
      if(existing?.status==='not_accepted'){
        if(relay.busy||groupMirror.running||!/^[a-f0-9]{32}$/.test(allowed.request_id||''))throw Error('group_replay_busy_or_unsupported');
        validateReplayReply(existing,event.replyTo,reply=>relay.replyTarget(reply));
        const original=JSON.stringify(relay.state),backup=stateDir+'/dot-group-retry-'+allowed.request_id+'.json';
        // Validate before creating any backup or changing journal state.
        claimNotAccepted({...existing},input.text_hash,allowed.request_id,backup);
        const fd=openSync(backup,'wx',0o600);try{writeFileSync(fd,original);fsyncSync(fd)}finally{closeSync(fd)}
        const dir=openSync(stateDir,'r');try{fsyncSync(dir)}finally{closeSync(dir)}
        claimNotAccepted(existing,input.text_hash,allowed.request_id,backup);relay.save();
        relay.busy=true;const run=()=>relay.deliver(recordId,event.text);relay.tail=relay.tail.then(run,run);result=await relay.tail;
      }else result=await relay.prepareReceive(event,async()=> '[Контекст недоступен]');
      res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({status:result.status,duplicate:!!result.duplicate}));
    }catch(error){const reason=/^(?:group_[a-z_]+|retry_not_proven_safe)$/.test(String(error?.message||''))?error.message:'group_replay_refused';res.writeHead(409,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({error:reason}));}
  }

  if ((url.pathname === '/dot/resync-preview' && req.method === 'GET') ||
      (url.pathname === '/dot/resync' && req.method === 'POST')) {
    try {
      const binding=readDotBinding();
      if(!binding || binding.mirrorEnabled!==true)throw Error('binding_disabled');
      const source=[...liveSlots].find(([id,item])=>item.accountId===binding.botAccountId &&
        item.self?.bot===true && enrollmentOwners.allowed(id,browserOwner.principal.user_id));
      if(!source)throw Error('owned_bot_required');
      const relay=getDotRelay(binding.botAccountId,binding),mirror=dotMirrors.get(binding.botAccountId);
      if(url.pathname==='/dot/resync-preview'){
        if(mirror.running||relay.busy||relay.state.mirror?.status!=='cursor_not_visible')throw Error('not_ready');
        const snap=await relay.browserCall('dot_snapshot',{tab_id:binding.pageId});
        if(!snap.ok||snap.room!==DOT_BOARD_ROOM||!snap.cursor||!snap.messages?.length||
           snap.messages.at(-1)?.id!==snap.cursor)throw Error('snapshot_unavailable');
        res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});
        return res.end(JSON.stringify({expectedCursor:relay.state.mirror.cursor,targetCursor:snap.cursor,
          visibleMessages:snap.messages.length,gap:'not_delivered'}));
      }
      const payload=await readJsonBody(req,4096);
      if(payload.confirm!=='skip_unavailable_gap')throw Error('confirmation_required');
      const result=await mirror.resync(payload);
      if(result.status!=='resynced')throw Error('resync_refused');
      res.writeHead(200,{'content-type':'application/json','cache-control':'no-store'});
      return res.end(JSON.stringify({status:result.status,gap:'not_delivered'}));
    }catch(_){res.writeHead(409,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({error:'resync_refused'}));}
  }

  if (url.pathname === "/dot/replay" && req.method === "POST") {
    try {
      const payload = await readJsonBody(req, 1024);
      const binding = readDotBinding();
      const messageId = Number(payload.message_id);
      if (!binding || payload.account_id !== binding.botAccountId ||
          !Number.isSafeInteger(messageId) || messageId < 1) throw Error("invalid_replay");
      const source = [...liveSlots].find(([id,item]) => item.accountId === binding.botAccountId &&
        enrollmentOwners.allowed(id, browserOwner.principal.user_id));
      if (!source) throw Error("owned_bot_required");
      const me = await source[1].client.getMe();
      if (!me.bot || "telegram:" + String(me.id) !== binding.botAccountId) throw Error("wrong_bot");
      const messages = await source[1].client.getMessages(BigInt(DOT_OWNER), {ids:[messageId]});
      const message = messages?.[0];
      if (!message || Number(message.id) !== messageId ||
          canonicalPrivateSender(message,DOT_OWNER) !== DOT_OWNER) throw Error("wrong_message");
      relayDotMessage(source[1].client,binding.botAccountId,me,message,DOT_OWNER,false);
      res.writeHead(202, {"content-type":"application/json"});
      return res.end(JSON.stringify({accepted:true,account_id:binding.botAccountId,message_id:messageId,status:"replay_requested"}));
    } catch (_) {
      res.writeHead(400, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"dot_replay_refused"}));
    }
  }

  if (url.pathname === "/bot/enroll" && req.method === "POST") {
    try {
      const input=await readJsonBody(req,4096), root=stateDir+'/credentials/bots';
      const result=await enrollExplicitBot({input,principal:browserOwner.principal,headers:browserOwner.headers,
        slots,slotProfiles,inFlight:botEnrollments,owners:enrollmentOwners,newClient,credentials,
        acquireAdmission:()=>acquireUnknownAdmission(ownershipLockDir),
        hasSavedToken:(_owner,id)=>existsSync(root)&&readdirSync(root).some(name=>name.endsWith('-bot-'+id+'.age')),
        reserve:(owner,id)=>{const dir=stateDir+'/bot-enrollments';mkdirSync(dir,{recursive:true,mode:0o700});
          const fd=openSync(dir+'/'+id+'.json','wx',0o600);try{writeFileSync(fd,JSON.stringify({owner,account_id:'telegram:'+id,created_at:Date.now()}));fsyncSync(fd);}finally{closeSync(fd);}
          const d=openSync(dir,'r');try{fsyncSync(d);}finally{closeSync(d);}},
        saveToken:(owner,expected)=>saveEncryptedBotToken(root,keyPath,owner,expected),
        allocateSlot:()=>"account-"+nextSlot++,finishLogin});
      res.writeHead(result.ok?200:202,{'content-type':'application/json','cache-control':'no-store'});
      return res.end(JSON.stringify(result));
    }catch(_){res.writeHead(400,{'content-type':'application/json','cache-control':'no-store'});return res.end(JSON.stringify({error:'bot_enrollment_failed',token_returned:false}));}
  }

  if (url.pathname === "/bot/enroll-from-botfather" && req.method === "POST") {
    let botClient = null, releaseAdmission = null;
    try {
      const payload = await readJsonBody(req, 4096);
      if (!DOT_POLICY?.sourceUsername || payload.source_account_id !== DOT_POLICY.sourceAccountId || payload.source_username !== DOT_POLICY.sourceUsername) throw Error("authorized_botfather_source_required");
      const source = [...liveSlots].find(([id, item]) =>
        item.accountId === payload.source_account_id && enrollmentOwners.allowed(id, browserOwner.principal.user_id));
      if (!source) throw Error("owned_source_account_required");
      const sourceMe = await source[1].client.getMe();
      if (String(sourceMe.username || "").toLowerCase() !== String(payload.source_username || "").replace(/^@/, "").toLowerCase()
          || !payload.source_username) throw Error("source_username_mismatch");
      const messageId = Number(payload.message_id);
      if (!Number.isSafeInteger(messageId) || messageId < 1) throw Error("exact_botfather_message_required");
      const father = await source[1].client.getEntity("BotFather");
      const messages = await source[1].client.getMessages(father, { ids: [messageId] });
      const expected = botTokenFromMessage(messages[0], father, payload.bot_username);
      const botAccountId = "telegram:" + expected.botId;
      const owner = browserOwner.principal.user_id;
      const existing = [...slots].find(([id, item]) => item.accountId === botAccountId);
      if (existing) {
        if (!enrollmentOwners.allowed(existing[0], owner)) throw Error("bot_account_owned_elsewhere");
        res.writeHead(200, {"content-type":"application/json"});
        return res.end(JSON.stringify({ok:existing[1].status === "connected", account_id:botAccountId, status:existing[1].status === "connected" ? "already_registered" : "registration_incomplete", token_returned:false}));
      }
      if (botEnrollments.has(botAccountId)) throw Error("bot_enrollment_in_progress");
      botEnrollments.add(botAccountId);
      try {
        releaseAdmission=acquireUnknownAdmission(ownershipLockDir);
        if(!releaseAdmission)throw Error('telegram_admission_busy');
        botClient = newClient();
        await botClient.connect();
        const user = await botClient.signInBot(credentials(), { botAuthToken: expected.token });
        assertBotIdentity(user, expected);
        saveEncryptedBotToken(stateDir + "/credentials/bots", keyPath, owner, expected);
        reserveDotBotBinding(botAccountId);
        const newSlot = "account-" + nextSlot++;
        enrollmentOwners.bind(newSlot, browserOwner.principal, browserOwner.headers);
        slots.set(newSlot, {status:"connecting", mode:"bot"});
        await finishLogin(newSlot, botClient, user);
        const state = slots.get(newSlot);
        res.writeHead(state?.status === "connected" ? 201 : 202, {"content-type":"application/json"});
        return res.end(JSON.stringify({ok:state?.status === "connected", account_id:botAccountId,
          username:expected.username, status:state?.status || "unknown", token_stored:true, token_returned:false}));
      } finally { botEnrollments.delete(botAccountId); }
    } catch (error) {
      // Provider/auth errors may embed the credential. Never return or log them.
      res.writeHead(400, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"bot_enrollment_failed", token_returned:false}));
    } finally { if (botClient) await disconnectAndRelease(botClient,releaseAdmission); else releaseAdmission?.(); }
  }

  if (url.pathname === "/agent-deliver-callback" && req.method === "POST") {
    let raw = ""; req.on("data", (chunk) => { raw += chunk; });
    req.on("end", () => {
      if (!verifyCallbackSignature(req, raw)) { res.writeHead(401, { "content-type": "application/json" }); return res.end(JSON.stringify({ error: "invalid callback signature" })); }
      try { const payload = JSON.parse(raw || "{}"); appendFileSync(agentDeliverReceiptPath, JSON.stringify({ received_at: new Date().toISOString(), ...payload }) + "\n", { mode: 0o600 }); res.writeHead(202, { "content-type": "application/json" }); return res.end(JSON.stringify({ ok: true })); }
      catch (error) { res.writeHead(400, { "content-type": "application/json" }); return res.end(JSON.stringify({ error: String((error && error.message) || error) })); }
    });
    return;
  }
  if (url.pathname === "/state") {
    res.setHeader("content-type", "application/json");
    try { return res.end(JSON.stringify(await profileState(browserOwner))); }
    catch { res.writeHead(503); return res.end(JSON.stringify({ error: "Не удалось проверить профили Telegram" })); }
  }
  if (url.pathname === "/import-session" && req.method === "POST") {
    let importedClient=null, reservedSession=null, releaseSession=null, releaseAdmission=null;
    try {
      const payload=await readJsonBody(req,16*1024);
      const session=String(payload.session||"").trim();
      if (session.length<100 || session.length>8192 || /[\r\n\0]/.test(session)) {
        throw new Error("GramJS session string is invalid");
      }
      // Reject a known key before GramJS can make a second main connection.
      const hasStoredSession = (candidate) => readdirSync(sessionsDir).some(file=>/^account-\d+\.session$/.test(file)
        && readFileSync(`${sessionsDir}/${file}`,"utf8").trim()===candidate);
      const duplicateSession = () => new Error("Telegram account or session is already connected in UserIO");
      if (inProgressSessionImports.has(session) || hasStoredSession(session)) throw duplicateSession();
      inProgressSessionImports.add(session);
      reservedSession=session;
      releaseAdmission=acquireUnknownAdmission(ownershipLockDir);
      if(!releaseAdmission)throw Error('telegram_admission_busy');
      importedClient=newSyncClient(session);
      releaseSession = await lockSavedTelegramSession(importedClient);
      await importedClient.connect();
      const auth=await probeAuthorization(importedClient,Api);
      if (!auth.authorized) throw new Error("Telegram session is not authorized");
      const user=await importedClient.getMe();
      const accountId=`telegram:${user.id}`;
      const savedSession=importedClient.session.save();
      if (hasStoredSession(savedSession)) throw duplicateSession();
      await disconnectAndRelease(importedClient, releaseSession);
      releaseSession = null;
      const slotId=`account-${nextSlot++}`;
      enrollmentOwners.bind(slotId,browserOwner.principal,browserOwner.headers);
      slots.set(slotId,{status:"connected",mode:"imported"});
      await finishLogin(slotId,importedClient,user);
      importedClient=null;
      const state=slots.get(slotId)||{};
      if (state.status==="connected-unregistered") {
        res.writeHead(502,{"content-type":"application/json"});
        return res.end(JSON.stringify({error:"Сеанс сохранён, но UserIO не подтвердил регистрацию аккаунта. Перепроверьте список аккаунтов."}));
      }
      res.writeHead(201,{"content-type":"application/json"});
      return res.end(JSON.stringify({ok:true,account_id:state.accountId||accountId,slot:slotId}));
    } catch (error) {
      if (importedClient) await disconnectAndRelease(importedClient, releaseSession);
      const message=String(error&&error.message||"");
      const duplicate=message.includes("already connected in UserIO") || message === "telegram_session_owned_by_another_worker";
      res.writeHead(duplicate?409:400,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:duplicate?"Этот Telegram-аккаунт или сеанс уже подключён в UserIO.":"Не удалось проверить сеанс Telegram. Проверьте, что он авторизован и преобразован в формат GramJS."}));
    } finally {
      if (reservedSession) inProgressSessionImports.delete(reservedSession);
      releaseAdmission?.();
    }
  }
  if (url.pathname === "/account-card.mjs" && req.method === "GET") {
    res.setHeader("content-type", "text/javascript; charset=utf-8");
    res.setHeader("cache-control", "no-cache");
    return res.end(readFileSync(new URL("./account-card.mjs", import.meta.url)));
  }
  if (url.pathname === "/remove" && req.method === "POST") {
    if (!browserOwner.principal.can_manage) {
      res.writeHead(403, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "Нет права управлять аккаунтами" }));
    }
    try {
      const payload = await readJsonBody(req);
      const slotId = String(payload.slot || "");
      if (!/^account-\d+$/.test(slotId)) throw new Error("invalid session");
      if (!enrollmentOwners.allowed(slotId, browserOwner.principal.user_id)) {
        res.writeHead(403, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Сессия принадлежит другому пользователю" }));
      }
      if (syncs.get(slotId)?.status !== "relogin-required") {
        res.writeHead(409, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Сессию можно убрать только после подтверждённого отзыва входа" }));
      }
      const live = clearSlot(slotId);
      if (live?.client) await live.client.disconnect().catch(() => {});
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ removed: true, provider_already_revoked: true }));
    } catch {
      res.writeHead(400, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "Не удалось убрать отключённую сессию" }));
    }
  }
  if (url.pathname === "/profiles/logout" && req.method === "POST") {
    try {
      const payload = await readJsonBody(req);
      const accountId = String(payload.account_id || "");
      const owner = browserOwner.principal.user_id;
      const profile = profiles[profileKey(owner, accountId)];
      if (!profile || !enrollmentOwners.allowed(profile.slot, owner)) throw new Error("profile not owned");
      const live = liveSlots.get(profile.slot);
      if (live?.client) await logoutTelegramClient(live.client, Api);
      else if (existsSync(`${sessionsDir}/${profile.slot}.session`) && syncs.get(profile.slot)?.status !== "relogin-required") {
        throw new Error("session is offline, logout is not confirmed");
      }
      saveSlotProfile(profile.slot, accountId);
      const removed = clearSlot(profile.slot, { preserveProfile: true });
      if (removed?.client) await removed.client.disconnect().catch(() => {});
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ account_id: accountId, reconnect_required: true }));
    } catch {
      res.writeHead(409, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "Отключение не подтверждено; профиль и вход сохранены" }));
    }
  }
  if (["/profiles/configure", "/profiles/cleanup"].includes(url.pathname) && req.method === "POST") {
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== `Bearer ${process.env.USERIO_API_TOKEN}`) {
      res.writeHead(401); return res.end();
    }
    try {
      const payload = await readJsonBody(req), owner = String(payload.user_id || "");
      if (!owner || owner !== enrollmentOwners.legacyUser) throw new Error("owner-scoped maintenance required");
      if (url.pathname === "/profiles/configure") {
        if (owner !== enrollmentOwners.legacyUser) throw new Error("owner-scoped maintenance required");
        const registrationHeaders = { Authorization: `Bearer ${process.env.USERIO_API_TOKEN}` };
        const accounts = await registeredAccounts(registrationHeaders);
        const rows = payload.profiles;
        if (!Array.isArray(rows) || !rows.length || new Set(rows.map(p => p.number)).size !== rows.length) throw new Error("unique profile numbers required");
        const updates = [];
        for (const row of rows) {
          if (!Number.isSafeInteger(row.number) || row.number < 1 || typeof row.name !== "string" || !row.name.trim()) throw new Error("invalid profile label");
          const current = [...liveSlots].find(([slot, live]) => enrollmentOwners.allowed(slot, owner) && live.accountId === row.account_id);
          if (!current) throw new Error("verified live owned profile required");
          updates.push({ owner, accountId: row.account_id, number: row.number, name: row.name.trim(), slot: current[0] });
        }
        for (const profile of updates) {
          const account = accounts.find(a => a.id === profile.accountId && a.provider === "telegram");
          if (!account) throw new Error("registered profile required");
          await registerAccount(profile.slot, { id: profile.accountId.split(":")[1], firstName: profile.name },
            { headers: registrationHeaders, canReply: (account.capabilities || []).includes("reply") });
        }
        for (const profile of updates) profiles[profileKey(owner, profile.accountId)] = profile;
        saveProfiles();
      } else {
        if (!Array.isArray(payload.slots) || !payload.slots.length) throw new Error("slots required");
        // Validate the complete batch before persisting aliases or removing bytes.
        for (const row of payload.slots) {
          if (!/^account-\d+$/.test(row.slot) || !enrollmentOwners.allowed(row.slot, owner)) throw new Error("slot not owned");
          const profile = profiles[profileKey(owner, row.account_id)];
          if (!profile || profile.slot === row.slot || liveSlots.get(profile.slot)?.accountId !== row.account_id) throw new Error("verified replacement required");
          if (slotProfiles[row.slot] && slotProfiles[row.slot] !== row.account_id) throw new Error("legacy identity mismatch");
          if (liveSlots.has(row.slot) || syncs.get(row.slot)?.status !== "relogin-required") throw new Error("revoked slot required");
        }
        for (const row of payload.slots) {
          saveSlotProfile(row.slot, row.account_id);
          enrollmentOwners.bind(row.slot, { user_id: owner, can_manage: true }, {});
          enrollmentOwners.registered(row.slot);
          clearSlot(row.slot, { preserveProfile: true });
          for (const file of readdirSync(sessionsDir)) {
            if (file.startsWith(`${row.slot}.session.`)) unlinkSync(`${sessionsDir}/${file}`);
          }
        }
      }
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ ok: true, profiles: Object.values(profiles).filter(p => p.owner === owner).map(({ slot, owner, ...p }) => p) }));
    } catch (error) {
      res.writeHead(409, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: error.message || "profile maintenance refused" }));
    }
  }
  if (url.pathname === "/disconnect" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const slotId = String(payload.slot || "");
      const accountId = String(payload.account_id || "");
      const userId = String(payload.user_id || "");
      if (!/^account-\d+$/.test(slotId) || !/^telegram:\d+$/.test(accountId) || !userId) {
        res.writeHead(400, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "invalid Telegram account reference" }));
      }
      if (!enrollmentOwners.allowed(slotId, userId) && enrollmentOwners.owner(slotId) !== enrollmentOwners.legacyUser) {
        res.writeHead(403, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram account belongs to another UserIO user" }));
      }
      const sessionFile = `${sessionsDir}/${slotId}.session`;
      const live = liveSlots.get(slotId);
      const state = slots.get(slotId);
      const knownAccount = live?.accountId || state?.accountId || "";
      if (knownAccount && knownAccount !== accountId) {
        res.writeHead(409, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram account reference does not match this session" }));
      }
      if (!existsSync(sessionFile) && !live?.client) {
        clearSlot(slotId);
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(JSON.stringify({ disconnected: true, already_disconnected: true }));
      }
      if (syncs.get(slotId)?.status === "relogin-required") {
        const removed = clearSlot(slotId);
        if (removed?.client) await removed.client.disconnect().catch(() => {});
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(JSON.stringify({ disconnected: true, already_disconnected: true }));
      }
      if (!live?.client || knownAccount !== accountId) {
        res.writeHead(503, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram session is offline; account was kept" }));
      }
      try {
        await logoutTelegramClient(live.client, Api);
      } catch (error) {
        console.error(`Telegram logout not confirmed for ${slotId}:`, error?.errorMessage || error?.message || "unknown");
        res.writeHead(503, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram did not confirm logout; account was kept" }));
      }
      const removed = clearSlot(slotId);
      await removed?.client?.disconnect().catch(() => {});
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ disconnected: true }));
    } catch {
      res.writeHead(400, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "invalid disconnect request" }));
    }
  }
  if (url.pathname === "/new") {
    const created = `account-${nextSlot++}`;
    enrollmentOwners.bind(created,browserOwner.principal,browserOwner.headers);
    slots.set(created, { status: "idle", mode: "qr" });
    void startQr(created);
    res.writeHead(302, { Location: `${publicPrefix}/?slot=${created}` });
    return res.end();
  }
  if(url.pathname==='/read'&&req.method==='POST') {
    if(!process.env.USERIO_API_TOKEN||req.headers.authorization!==`Bearer ${process.env.USERIO_API_TOKEN}`){res.writeHead(401,{'content-type':'application/json'});return res.end(JSON.stringify({error:'unauthorized'}));}
    try {
      const result=await acknowledgeRead({slots:liveSlots,Api,payload:await readJsonBody(req)});
      res.writeHead(200,{'content-type':'application/json'});return res.end(JSON.stringify(result));
    }catch(error){res.writeHead(400,{'content-type':'application/json'});return res.end(JSON.stringify({error:String(error.message||error)}));}
  }
  if (url.pathname === "/folders" && req.method === "GET") {
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== `Bearer ${process.env.USERIO_API_TOKEN}`) {
      res.writeHead(401, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"unauthorized"}));
    }
    try {
      const accountId = String(url.searchParams.get("account_id") || "");
      if (![...liveSlots.values()].some(value => value.accountId === accountId)) {
        throw accountNotLiveError(accountId);
      }
      const result=await readDialogFolders({slots:liveSlots,Api,
        accountId,
        folderIds:(url.searchParams.get("folder_ids")||"").split(",").map(Number),
        resolve:url.searchParams.get("resolve")==="1"});
      res.writeHead(200,{"content-type":"application/json"});
      return res.end(JSON.stringify(result));
    } catch(error) {
      const status = Number.isInteger(error.httpStatus) ? error.httpStatus : 400;
      res.writeHead(status,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:String(error.message||"folder metadata unavailable"),
        code:String(error.providerCode||"")}));
    }
  }
  // REMOVE_AFTER 2027-02-14: retire QR history reconciliation after Rust fresh scoped page/cursor parity.
  if (url.pathname === "/reconcile" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"unauthorized"}));
    }
    try {
      const payload = await readJsonBody(req);
      const item = [...liveSlots.values()].find(v => v.accountId === payload.account_id);
      if (!item) throw accountNotLiveError(String(payload.account_id || ""));
      const chatKey = String(payload.peer_id || "");
      if (!/^-?[0-9]+$/.test(chatKey)) throw new Error("exact peer_id required");
      const peer = item.labelPeers.idPeers.get(chatKey) || await item.client.getEntity(chatKey);
      const input = await item.client.getInputEntity(peer);
      const detail = await item.client.invoke(new Api.messages.GetPeerDialogs({
        peers:[new Api.InputDialogPeer({peer:input})],
      }));
      if (!detail.dialogs || !detail.dialogs.length) throw new Error("provider dialog is unavailable");
      const me = await item.client.getMe();
      const requestedLimit = payload.limit == null ? 200 : payload.limit;
      if (!Number.isInteger(requestedLimit) || requestedLimit < 1 || requestedLimit > 200) {
        throw new Error("limit must be an integer from 1 to 200");
      }
          const beforeId = payload.before_id == null ? 0 : payload.before_id;
          if (!Number.isSafeInteger(beforeId) || beforeId < 0 || beforeId > 2147483647) {
            throw new Error("before_id must be a nonnegative Telegram message ID");
          }
          const scan = payload.scan === true;
          if (payload.scan != null && typeof payload.scan !== "boolean") {
            throw new Error("scan must be a boolean");
          }
          const page = await reconcileDialog("operator", item.client, item.accountId, null, me,
            peer, chatKey, entityLabel(peer), detail.dialogs[0], requestedLimit, beforeId, scan);
      res.writeHead(200, {"content-type":"application/json"});
      return res.end(JSON.stringify({account_id:item.accountId, peer_id:chatKey,
            mirrored:page.posted, fetched:page.fetched, oldest_id:page.oldest_id,
            has_more:page.has_more, message_ids:page.message_ids, message_evidence:page.message_evidence,
            provider_read_acknowledged:false, scan}));
    } catch (error) {
      const status = Number.isInteger(error.httpStatus) ? error.httpStatus : 400;
      res.writeHead(status, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:String(error.message || error),
        code:String(error.providerCode||"")}));
    }
  }
  // REMOVE_AFTER 2027-03-21: retire QR admin routes only after Rust group/channel mutation readback parity.
  if ((url.pathname === "/admin/prepare" || url.pathname === "/admin/execute" || url.pathname === "/admin/status") && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const accountId = String(payload.account_id || "");
      const item = [...liveSlots.values()].find((entry) => entry.accountId === accountId);
      if (!item) throw new Error("telegram_account_not_connected");
      const operation = String(payload.operation || "");
      let result;
      if(url.pathname==="/admin/status"){
        result=await readTelegramAdminStatus(item.client,Api,telegramAdminJournal,{accountId,requestId:payload.request_id});
      }else if (url.pathname === "/admin/prepare") {
        const resolved = await prepareTelegramAdmin(item.client, Api, operation, payload.payload);
        result = { ok: true, account_id: accountId, operation, resolved };
      } else {
        result = await executeTelegramAdmin(item.client, Api, telegramAdminJournal, {
          accountId, operation, payload: payload.payload, requestId: payload.request_id,
        });
      }
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify(result));
    } catch (error) {
      res.writeHead(400, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: String(error.message || "telegram_admin_failed") }));
    }
  }
  if (url.pathname === "/download" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const media = await downloadTelegramMedia(payload);
      const filename = safeFilename(media.filename);
      res.writeHead(200, {
        "content-type": media.contentType || "application/octet-stream",
        "content-length": String(media.bytes.length),
        ...attachmentResponseHeaders(filename),
        "x-telegram-slot": media.slot,
      });
      return res.end(media.bytes);
    } catch (error) {
      console.error("download error:", (error && error.message) || error);
      res.writeHead(404, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: (error && error.message) || "download failed" }));
    }
  }
  // REMOVE_AFTER 2027-02-14: retire QR contact resolver after native username/phone parity.
  if (url.pathname === "/resolve" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    let raw = "";
    req.on("data", (chunk) => { raw += chunk; });
    req.on("end", async () => {
      try {
        const payload = JSON.parse(raw || "{}");
        const accountId = String(payload.account_id || "").trim();
        const identifier = String(payload.identifier || "").trim();
        if (!accountId || !identifier || identifier.length > 64) {
          res.writeHead(400, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: "account and identifier are required",
            code: "invalid_contact_scope" }));
        }
        const chosen = [...liveSlots].find(([, item]) => item.accountId === accountId);
        if (!chosen) {
          res.writeHead(404, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: "Telegram account is not connected",
            code: "account_not_connected" }));
        }
        const [slot, item] = chosen;
        const entity = await resolveTelegramContact(item.client, identifier, Api);
        if (!entity) {
          res.writeHead(404, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: `Telegram did not resolve "${identifier}"`,
            code: "contact_not_found" }));
        }
        const peerId = String(await item.client.getPeerId(entity, true));
        const profile = peerProfile(entity);
        // Register the peer so the approved send can address it by its id.
        item.labelPeers.idPeers.set(peerId, entity);
        if (profile.username) item.labelPeers.labelPeers.set(profile.username, entity);
        if (profile.name) item.labelPeers.labelPeers.set(profile.name, entity);
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(JSON.stringify({ ok: true, slot, account_id: accountId, peer_id: peerId,
          username: profile.username, name: profile.name, phone: profile.phone }));
      } catch (error) {
        console.error("resolve error:", (error && error.message) || error);
        res.writeHead(502, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: (error && error.message) || "resolve failed",
          code: "resolve_failed" }));
      }
    });
    return;
  }
  // REMOVE_AFTER 2027-03-14: retire QR send/reply and attempt ledger after Rust anchored, formatted, correlated readback parity.
  if (url.pathname === "/send" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    let raw = "";
    req.on("data", (chunk) => { raw += chunk; });
    req.on("end", async () => {
      // Error receipts need these bindings even when parsing or sending fails.
      let chatId = "", wantAccount = "", attemptId = "";
      try {
        const payload = JSON.parse(raw || "{}");
        const chat = String(payload.chat || "").trim();
        chatId = String(payload.chat_id || "").trim();
        wantAccount = String(payload.account_id || "").trim();
        const wantSlot = String(payload.slot || "").trim();
        attemptId = String(payload.attempt_id || payload.request_id || "").trim();
        // An approved send is idempotent per attempt id. A recorded delivery
        // returns its receipt without sending again, and an attempt that may
        // already be on the wire is never replayed. The unknown answer is a
        // 502 on purpose: UserIO treats 4xx as a refusal that releases the
        // claim, and a release here could duplicate a delivered message.
        if (attemptId) {
          const recorded = sendAttempts.get(attemptId);
          const state = attemptState(recorded);
          if (state === "sent") {
            res.writeHead(200, { "content-type": "application/json" });
            return res.end(JSON.stringify(duplicateReceipt(recorded)));
          }
          if (state === "pending" || state === "unknown") {
            res.writeHead(502, { "content-type": "application/json" });
            return res.end(JSON.stringify({ error: "this approved send may already be on the wire",
              code: "send_outcome_unknown", submitted: "unknown" }));
          }
        }
        if (!attemptId) {
          res.writeHead(400, { "content-type": "application/json" });
          return res.end(JSON.stringify({error: "stable attempt_id is required",
            code: "attempt_id_required", submitted: false}));
        }
        const rawText = String(payload.body || "");
        const replyToId = String(payload.reply_to_id || "").trim();
        const threadId = String(payload.thread_id || "").trim();
        const expectedText = payload.expected_text;
        const format = payload.format;
        if (format !== undefined && (format !== 'telegram_markdown' || !replyToId)) {
          res.writeHead(400, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: "unsupported reply format", submitted: false }));
        }
        const text = replyToId ? rawText : rawText.trim();
        if ((replyToId || threadId || expectedText !== undefined) && (!replyToId || !wantAccount || !chatId || !/^[1-9][0-9]*$/.test(replyToId)
            || Number(replyToId) > 0x7fffffff || threadId && (!/^[1-9][0-9]*$/.test(threadId)
            || Number(threadId) > 0x7fffffff) || typeof expectedText !== "string")) {
          res.writeHead(400, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: "account, exact chat, source message and source text are required for replies",
            code: "invalid_reply_scope", submitted: false }));
        }
        if ((!chat && !chatId) || !text) {
          res.writeHead(400, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: "chat (or chat_id) and body are required" }));
        }
        // The stable account identity is authoritative after reconnect. An
        // obsolete same-owner slot may resolve to its new session, while a
        // live mismatched slot or a different owner must never be substituted.
        const candidates = wantAccount || wantSlot ? [] : [...liveSlots];
        let chosen = null;
        if (wantSlot) {
          const live = liveSlots.get(wantSlot);
          if (live && (!wantAccount || live.accountId === wantAccount)) chosen = [wantSlot, live];
          if (!live && wantAccount && (!slotProfiles[wantSlot] || slotProfiles[wantSlot] === wantAccount)
              && (slots.has(wantSlot) || Object.hasOwn(enrollmentOwners.owners, wantSlot) || Object.hasOwn(slotProfiles, wantSlot))) {
            chosen = [...liveSlots].find(([id, item]) => item.accountId === wantAccount
              && enrollmentOwners.owner(id) === enrollmentOwners.owner(wantSlot)) || null;
          }
        } else if (wantAccount) {
          chosen = [...liveSlots].find(([, item]) => item.accountId === wantAccount) || null;
        }
        const trySend = async (slot, item) => {
          const peers = item.labelPeers;
          const peer = replyToId
            ? peers.idPeers.get(chatId)
            : (chat && peers.labelPeers.get(chat)) || (chatId && peers.idPeers.get(chatId)) || null;
          if (!peer || !item.client) return false;
          const peerId = chatId || String(await item.client.getPeerId(peer, true));
          if (replyToId) {
            const randomId = stableTelegramRandomId(attemptId, item.accountId, peerId);
          const sent = await sendTelegramReply({ client: item.client, peer, messageId: replyToId,
              threadId, expectedText, text, format, Api, randomId,
              beforeSend: async ({formattedText, replyToId: sourceId, threadId: topicId}) => {
                const updateState = await captureTelegramState(item.client, Api);
                sendAttempts.record(attemptId, {state:"pending", slot, account_id:item.accountId,
                  peer_id:peerId, kind:"reply", random_id:randomId, update_state:updateState,
                  reply_to_id:sourceId, thread_id:topicId,
                  body_sha256:createHash("sha256").update(formattedText).digest("hex")});
              }});
            console.log(`reply ${slot}: ${chatId} msg ${sent.messageId} to ${replyToId}`);
            sendAttempts.record(attemptId, { state: "sent", slot, account_id: item.accountId,
              peer_id: peerId, message_id: String(sent.messageId), date: sent.date, kind: "reply",
              ...replyAttemptFields(sent) });
            res.writeHead(200, { "content-type": "application/json" });
            res.end(JSON.stringify({ ok: true, slot, account_id: item.accountId, peer_id: chatId,
              message_id: sent.messageId, reply_to_id: sent.replyToId, thread_id: sent.threadId,
              text: sent.text, date: sent.date, out: sent.out,
              ...(format ? {input_text: text, formatting_verified: true} : {}) }));
            return true;
          }
          // Record the attempt before the provider call, so an outcome that
          // never comes back stays honestly in flight instead of unknown.
          const randomId = stableTelegramRandomId(attemptId, item.accountId, peerId);
          const updateState = await captureTelegramState(item.client, Api);
          sendAttempts.record(attemptId, { state: "pending", slot, account_id: item.accountId,
            peer_id: peerId, kind: "send", random_id: randomId, update_state: updateState });
          const sent = await sendTelegramText({client: item.client, Api, peer, text, randomId});
          console.log(`send ${slot}: "${chat || chatId}" msg ${sent && sent.id}`);
          sendAttempts.record(attemptId, { state: "sent", slot, account_id: item.accountId,
            peer_id: peerId, message_id: String(sent.id), date: sent.date });
          res.writeHead(200, { "content-type": "application/json" });
          res.end(JSON.stringify({ ok: true, slot, account_id: item.accountId, message_id: String(sent && sent.id) }));
          return true;
        };
        if (chosen) {
          if (await trySend(chosen[0], chosen[1])) return;
          sendAttempts.record(attemptId, { state: "refused", code: "chat_not_known",
            account_id: wantAccount, peer_id: chatId });
          res.writeHead(404, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: `account ${wantAccount} does not know chat "${chat || chatId}"`,
            code: "chat_not_known", submitted: false }));
        }
        if (wantSlot || wantAccount) {
          // Name the real reason so the caller can tell the owner what to do:
          // a revoked saved session needs a fresh login, an offline one is
          // worth retrying. Both answers happen before any provider call, so
          // nothing was submitted either way.
          const pinned = wantAccount
            ? [...slots.entries()].find(([, item]) => String(item.accountId || "") === wantAccount)?.[0] || wantSlot
            : wantSlot;
          const sync = pinned ? syncs.get(pinned) : null;
          const relogin = Boolean(sync && (sync.status === "relogin-required" || sync.authCode));
          sendAttempts.record(attemptId, { state: "refused",
            code: relogin ? "account_relogin_required" : "account_not_connected",
            account_id: wantAccount, peer_id: chatId });
          res.writeHead(404, { "content-type": "application/json" });
          return res.end(JSON.stringify({
            error: `account ${wantAccount || wantSlot} is not connected`, submitted: false,
            code: relogin ? "account_relogin_required" : "account_not_connected",
          }));
        }
        for (const [slot, item] of candidates) {
          if (await trySend(slot, item)) return;
        }
        sendAttempts.record(attemptId, { state: "refused", code: "chat_not_known", peer_id: chatId });
        res.writeHead(404, { "content-type": "application/json" });
        res.end(JSON.stringify({ error: `no connected account knows chat "${chat || chatId}"`,
          code: "chat_not_known", submitted: false }));
      } catch (error) {
        if (error instanceof TelegramReplyRefused || error?.submitted === false) {
          try {
            sendAttempts.record(attemptId, { state: "refused", code: error.code || "reply_refused",
              account_id: wantAccount, peer_id: chatId });
          } catch { console.error("Telegram delivery journal is unavailable"); }
          res.writeHead(409, { "content-type": "application/json" });
          return res.end(JSON.stringify({ error: error.message || "Telegram reply refused before send",
            code: error.code || "reply_refused", submitted: false }));
        }
        console.error("send error:", (error && error.message) || error);
        // Raw updateMessageID may have recovered this attempt while invoke failed.
        if (attemptState(sendAttempts.get(attemptId)) !== "sent") {
          try {
            sendAttempts.record(attemptId, { state: "unknown", code: "send_outcome_unknown",
              account_id: wantAccount, peer_id: chatId });
          } catch { console.error("Telegram delivery journal is unavailable"); }
        }
        res.writeHead(502, { "content-type": "application/json" });
        // An exception can arrive with a message already on the wire, so the
        // caller must keep its durable claim instead of assuming non-delivery.
        res.end(JSON.stringify({ error: (error && error.message) || "send failed",
          code: "send_outcome_unknown", submitted: "unknown" }));
      }
    });
    return;
  }
  if (url.pathname === "/upload-limit" && req.method === "GET") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const accountId=String(url.searchParams.get("account_id")||"");
      const liveEntry=[...liveSlots.entries()].find(([,value])=>value.accountId===accountId);
      const item=liveEntry&&liveEntry[1];
      if (!item) {
        res.writeHead(409,{"content-type":"application/json"});
        return res.end(JSON.stringify({error:"account_not_connected",submitted:false}));
      }
      const limits=await telegramUploadLimit(item.client);
      res.writeHead(200,{"content-type":"application/json"});
      return res.end(JSON.stringify({account_id:accountId,max_bytes:limits.maxBytes,
        caption_max_bytes:limits.captionLength}));
    } catch (error) {
      res.writeHead(503,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"account_upload_limits_unavailable"}));
    }
  }
  // REMOVE_AFTER 2027-03-31: retire QR upload/send after Rust media byte/digest and receipt recovery parity.
  if (url.pathname === "/send-file" && req.method === "POST") {
    const expected=`Bearer ${process.env.USERIO_API_TOKEN||""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization!==expected) {
      res.writeHead(401,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"unauthorized",submitted:false}));
    }
    let metadata;
    try {
      const encoded=String(req.headers["x-userio-file-metadata"]||"");
      if (!encoded || encoded.length>12000) throw new Error("invalid file metadata");
      const normalized=encoded.replace(/-/g,"+").replace(/_/g,"/");
      metadata=JSON.parse(Buffer.from(normalized,"base64").toString("utf8"));
      if (!metadata || !/^telegram:[1-9][0-9]*$/.test(String(metadata.account_id||""))
          || !/^-?[1-9][0-9]*$/.test(String(metadata.peer_id||""))
          || !/^action_[a-f0-9]{64}$/.test(String(metadata.attempt_id||""))
          || typeof metadata.filename!=="string" || metadata.filename.length<1 || metadata.filename.length>128
          || metadata.filename==="." || metadata.filename===".."
          || /[\\/\r\n\0\x00-\x1f\x7f]/.test(metadata.filename)
          || typeof metadata.mime_type!=="string"
          || !/^[A-Za-z0-9!#$&^_.+-]+\/[A-Za-z0-9!#$&^_.+-]+$/.test(metadata.mime_type)
          || typeof metadata.caption!=="string" || typeof metadata.force_document!=="boolean"
          || !Number.isSafeInteger(metadata.size) || metadata.size<1
          || !/^[a-f0-9]{64}$/.test(String(metadata.sha256||""))) throw new Error("invalid file metadata");
      const declared=Number(req.headers["content-length"]||0);
      if (declared!==metadata.size) throw new Error("file size declaration mismatch");
    } catch (error) {
      res.writeHead(400,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"invalid_file_upload",submitted:false}));
    }
    const prior=sendAttempts.get(metadata.attempt_id);
    const state=attemptState(prior);
    if (state==="sent") {
      if (prior.kind!=="file" || prior.account_id!==metadata.account_id
          || prior.peer_id!==metadata.peer_id || prior.sha256!==metadata.sha256
          || prior.size!==metadata.size || prior.force_document!==metadata.force_document) {
        res.writeHead(409,{"content-type":"application/json"});
        return res.end(JSON.stringify({error:"send_attempt_identity_conflict",submitted:false}));
      }
      res.writeHead(200,{"content-type":"application/json"});
      return res.end(JSON.stringify({ok:true,duplicate:true,slot:prior.slot,account_id:prior.account_id,
        peer_id:prior.peer_id,message_id:prior.message_id,date:prior.date,size:prior.size,
        sha256:prior.sha256,filename:prior.filename,mime_type:prior.mime_type}));
    }
    if (state==="pending" || state==="unknown") {
      res.writeHead(502,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"this approved file upload may already be on the wire",
        code:"send_outcome_unknown",submitted:"unknown"}));
    }
    if (state==="refused") {
      res.writeHead(409,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"this approved file upload was already refused",
        code:"send_was_refused",submitted:false}));
    }
    const liveEntry=[...liveSlots.entries()].find(([,value])=>value.accountId===metadata.account_id);
    const item=liveEntry&&liveEntry[1];
    if (!item) {
      res.writeHead(409,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"account_not_connected",submitted:false}));
    }
    let limits;
    try { limits=await telegramUploadLimit(item.client); }
    catch {
      res.writeHead(503,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"account_upload_limits_unavailable",submitted:false}));
    }
    if (metadata.size>limits.maxBytes
        || Buffer.byteLength(metadata.caption,"utf8")>limits.captionLength) {
      res.writeHead(413,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"telegram_account_file_or_caption_limit",submitted:false}));
    }
    let peer=item.labelPeers.idPeers.get(metadata.peer_id);
    if (!peer) {
      try { peer=await item.client.getEntity(metadata.peer_id); }
      catch { peer=null; }
    }
    if (!peer) {
      res.writeHead(409,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"chat_not_known",submitted:false}));
    }
    const directory=mkdtempSync(joinPath(tmpdir(),"userio-telegram-upload-"));
    const filePath=joinPath(directory,metadata.filename);
    const hasher=createHash("sha256");
    let received=0;
    const meter=new Transform({transform(chunk,encoding,callback){
      received+=chunk.length;
      if (received>metadata.size || received>limits.maxBytes) return callback(new Error("upload size exceeded"));
      hasher.update(chunk);callback(null,chunk);
    }});
    try {
      await new Promise((resolve,reject)=>pipeline(req,meter,
        createWriteStream(filePath,{flags:"wx",mode:0o600}),error=>error?reject(error):resolve()));
      const digest=hasher.digest("hex");
      if (received!==metadata.size || digest!==metadata.sha256 || statSync(filePath).size!==metadata.size) {
        throw new Error("uploaded file digest or size conflict");
      }
      sendAttempts.record(metadata.attempt_id,{state:"pending",kind:"file",account_id:metadata.account_id,
        peer_id:metadata.peer_id,size:metadata.size,sha256:metadata.sha256,filename:metadata.filename,
        mime_type:metadata.mime_type,force_document:metadata.force_document});
      const sendOptions={file:filePath,caption:metadata.caption,fileSize:metadata.size};
      if (metadata.force_document) sendOptions.forceDocument=true;
      const sent=await item.client.sendFile(peer,sendOptions);
      const messageId=String(sent&&sent.id||"");
      const date=Number(sent&&sent.date||0);
      if (!/^[1-9][0-9]*$/.test(messageId) || Number(messageId)>0x7fffffff || !sent.out || !date) {
        throw new Error("Telegram file response has no confirmed message id");
      }
      sendAttempts.record(metadata.attempt_id,{state:"sent",kind:"file",slot:liveEntry[0],
        account_id:metadata.account_id,peer_id:metadata.peer_id,message_id:messageId,date,
        size:metadata.size,sha256:metadata.sha256,filename:metadata.filename,mime_type:metadata.mime_type,
        force_document:metadata.force_document});
      res.writeHead(200,{"content-type":"application/json"});
      return res.end(JSON.stringify({ok:true,slot:liveEntry[0],account_id:metadata.account_id,
        peer_id:metadata.peer_id,message_id:messageId,date,size:metadata.size,sha256:metadata.sha256,
        filename:metadata.filename,mime_type:metadata.mime_type,out:true}));
    } catch (error) {
      const priorState=attemptState(sendAttempts.get(metadata.attempt_id));
      if (priorState==="pending") sendAttempts.record(metadata.attempt_id,{state:"unknown",code:"send_outcome_unknown"});
      console.error("Telegram file upload error:",error&&error.message||"unknown");
      if (priorState==="absent") {
        res.writeHead(400,{"content-type":"application/json"});
        return res.end(JSON.stringify({error:"Telegram file upload refused before submission",submitted:false}));
      }
      res.writeHead(502,{"content-type":"application/json"});
      return res.end(JSON.stringify({error:"Telegram file upload outcome is unknown",
        code:"send_outcome_unknown",submitted:"unknown"}));
    } finally {
      try { if (existsSync(filePath)) unlinkSync(filePath); } catch {}
      try { rmdirSync(directory); } catch {}
    }
  }
  if (url.pathname === "/send-attempt" && req.method === "POST") {
    // Read-only reconciliation of one approved send attempt. It never sends
    // anything: it only reports what the connector durably recorded for that
    // exact attempt id.
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const attemptId = String(payload.attempt_id || "").trim();
      if (!attemptId) {
        res.writeHead(400, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "attempt_id is required" }));
      }
      let entry = sendAttempts.get(attemptId);
      if (entry && ["pending", "unknown"].includes(entry.state)
          && entry.random_id && entry.update_state) {
        const live = [...liveSlots.values()].find(item => item.accountId === entry.account_id);
        if (live?.client) {
          try {
            // This is updates.getDifference only: no provider send or retry.
            await reconcileTelegramDifference({client: live.client, Api,
              ledger: sendAttempts, attemptId,
              resolvePeer: row => live.labelPeers.idPeers.get(row.peer_id)});
            entry = sendAttempts.get(attemptId);
          } catch (error) {
            console.warn("Telegram read-only delivery difference unavailable",
              error?.constructor?.name || "unknown");
          }
        }
      }
      if (!entry) {
        res.writeHead(404, { "content-type": "application/json" });
        return res.end(JSON.stringify({ state: "absent", attempt_id: attemptId,
          epoch: sendAttempts.startedAt }));
      }
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({
        state: attemptState(entry), attempt_id: attemptId, epoch: sendAttempts.startedAt,
        slot: entry.slot || "", account_id: entry.account_id || "", peer_id: entry.peer_id || "",
        message_id: entry.message_id ? String(entry.message_id) : "",
        date: entry.date || 0, code: entry.code || "", kind: entry.kind || "send",
        ...(entry.kind === "reply" ? {reply_to_id:entry.reply_to_id || "",
          thread_id:entry.thread_id || "", body_sha256:entry.body_sha256 || ""} : {}),
        recorded_at: entry.updated_at || 0,
      }));
    } catch (error) {
      res.writeHead(400, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: String(error.message || error) }));
    }
  }
  // REMOVE_AFTER 2027-03-14: retire QR edit after Rust exact owned message and entity readback parity.
  if (url.pathname === "/edit" && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized", submitted: false }));
    }
    try {
      const payload = await readJsonBody(req);
      const accountId = String(payload.account_id || "").trim();
      const messageRef = String(payload.message_id || "").trim();
      const chatId = String(payload.chat_id || "").trim();
      if (!accountId || !chatId || !messageRef || typeof payload.expected_text !== "string"
          || typeof payload.text !== "string" || !payload.text.trim() || payload.text.length > 4096
          || payload.format !== undefined && payload.format !== 'telegram_markdown') {
        throw new TelegramEditRefused("invalid_edit", "Account, chat, message and text are required");
      }
      const separator = messageRef.indexOf("|");
      if (separator <= 0 || messageRef.slice(0, separator) !== accountId) {
        throw new TelegramEditRefused("account_scope_conflict", "Message does not belong to this Telegram account");
      }
      const scoped = messageRef.slice(separator + 1);
      const lastColon = scoped.lastIndexOf(":");
      const peerId = lastColon > 0 ? scoped.slice(0, lastColon) : "";
      const messageId = Number(lastColon > 0 ? scoped.slice(lastColon + 1) : "");
      if (peerId !== chatId || !Number.isSafeInteger(messageId) || messageId <= 0) {
        throw new TelegramEditRefused("message_scope_conflict", "Message does not belong to this Telegram chat");
      }
      const chosen = [...liveSlots].find(([, item]) => item.accountId === accountId);
      if (!chosen) {
        res.writeHead(404, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram account is not connected", code: "account_not_connected", submitted: false }));
      }
      const [slot, item] = chosen;
      const peer = item.labelPeers.idPeers.get(chatId);
      if (!peer || !item.client) {
        res.writeHead(404, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "Telegram chat is not connected", code: "chat_not_known", submitted: false }));
      }
      const edited = await editOwnedTelegramText({
        client: item.client, api: Api, peer, messageId,
        expectedText: payload.expected_text, text: payload.text, format: payload.format,
      });
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ ok: true, slot, account_id: accountId, peer_id: chatId,
        message_id: edited.messageId, text: edited.text, edit_date: edited.editDate, out: edited.out,
        ...(payload.format ? {input_text: payload.text, formatting_verified: true} : {}) }));
    } catch (error) {
      if (error?.submitted === false) {
        res.writeHead(409, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: error.message, code: error.code || "edit_refused", submitted: false }));
      }
      // The API call may have reached Telegram; leave the durable UserIO action
      // uncertain instead of suggesting a retry that could overwrite newer text.
      console.error("Telegram edit outcome is unknown:", error?.name || "Error");
      res.writeHead(502, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "Telegram edit outcome is unknown", submitted: "unknown" }));
    }
  }
  // REMOVE_AFTER 2027-03-31: retire QR typing after native scoped ephemeral acceptance parity.
  if (url.pathname === "/typing" && req.method === "POST") {
    if (!loginAuthorized(req.headers, process.env.USERIO_API_TOKEN)) {
      res.writeHead(401, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"unauthorized"}));
    }
    try {
      const payload = await readJsonBody(req);
      const accountId = String(payload.account_id || "");
      const peerId = String(payload.peer_id || "");
      const threadId = String(payload.thread_id || "");
      if (!/^telegram:[1-9][0-9]*$/.test(accountId) || !/^-?[1-9][0-9]*$/.test(peerId)
          || typeof payload.active !== "boolean" || (threadId && !/^[1-9][0-9]*$/.test(threadId))
          || (threadId && (!Number.isSafeInteger(Number(threadId)) || Number(threadId) > 0x7fffffff))) {
        res.writeHead(400, {"content-type":"application/json"});
        return res.end(JSON.stringify({error:"exact account, peer, active boolean and optional thread required",submitted:false}));
      }
      const chosen = [...liveSlots].find(([, item]) => item.accountId === accountId);
      const item = chosen && chosen[1];
      let peer = item && item.labelPeers.idPeers.get(peerId);
      if (!item || !peer) {
        res.writeHead(404, {"content-type":"application/json"});
        return res.end(JSON.stringify({error:"account_peer_not_connected",submitted:false}));
      }
      // Android rejects broadcast channels; typing applies to users/groups/megagroups.
      if (peer.className === "InputPeerChannel") peer = await item.client.getEntity(peer);
      if (peer.className === "Channel" && !peer.megagroup) {
        res.writeHead(400, {"content-type":"application/json"});
        return res.end(JSON.stringify({error:"broadcast_typing_not_supported",submitted:false}));
      }
      const action = payload.active ? new Api.SendMessageTypingAction() : new Api.SendMessageCancelAction();
      const accepted = await item.client.invoke(new Api.messages.SetTyping({peer,
        ...(threadId ? {topMsgId:Number(threadId)} : {}), action}));
      if (accepted !== true) throw new Error("typing_not_accepted");
      res.writeHead(200, {"content-type":"application/json"});
      return res.end(JSON.stringify({ok:true,account_id:accountId,peer_id:peerId,
        thread_id:threadId,active:payload.active,provider_read_acknowledged:false}));
    } catch {
      res.writeHead(502, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"typing_outcome_unknown",submitted:"unknown"}));
    }
  }
  // REMOVE_AFTER 2027-03-14: retire QR reaction routes after production Rust own reaction/remove readback.
  if ((url.pathname === "/react" || url.pathname === "/react/readback") && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"unauthorized"}));
    }
    const readOnly=url.pathname === "/react/readback";
    let target;
    try {
      target=scopedReactionTarget(await readJsonBody(req));
    } catch {
      res.writeHead(400, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"exact_reaction_target_required",submitted:false}));
    }
    const {accountId,peerId,messageId,emoji}=target;
    const selected=[...liveSlots].find(([,item])=>item.accountId===accountId);
    const item=selected?.[1];
    // Exact native peer only. Display labels are non-unique and must never
    // override this binding or redirect an account-scoped mutation.
    try {
      const peer=await resolveReactionPeer(item,peerId);
      if (!peer) {
        res.writeHead(404, {"content-type":"application/json"});
        return res.end(JSON.stringify({error:"exact_reaction_target_unavailable",submitted:false}));
      }
      const args={client:item.client,api:Api,peer,messageId,emoji};
      const chosen=readOnly ? await readOwnReaction(args) : await setOwnReaction(args);
      if (chosen===null) throw Error("own reaction readback unavailable");
      res.writeHead(200, {"content-type":"application/json"});
      return res.end(JSON.stringify({ok:true,slot:selected[0],account_id:accountId,
        peer_id:peerId,message_id:String(messageId),own_reactions:chosen,
        provider_readback_verified:true,...(!readOnly?{reacted:true,removed:emoji===""}:{})}));
    } catch(error) {
      res.writeHead(error?.submitted===false?400:502, {"content-type":"application/json"});
      return res.end(JSON.stringify({error:"native_reaction_readback_unavailable",
        submitted:readOnly||error?.submitted===false?false:"unknown"}));
    }
  }
  // REMOVE_AFTER 2027-03-31: retire QR button routes after native exact callback and receipt parity.
  if ((url.pathname === "/button/prepare" || url.pathname === "/button") && req.method === "POST") {
    const expected = `Bearer ${process.env.USERIO_API_TOKEN || ""}`;
    if (!process.env.USERIO_API_TOKEN || req.headers.authorization !== expected) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const accountId = String(payload.account_id || "").trim();
      const peerId = String(payload.peer_id || "").trim();
      const messageId = String(payload.message_id || "").trim();
      const row = payload.row, column = payload.column;
      const buttonText = payload.button_text;
      const requestId = String(payload.request_id || "");
      if (!accountId || !/^-?[1-9][0-9]*$/.test(peerId) || !/^[1-9][0-9]*$/.test(messageId)
          || !Number.isSafeInteger(row) || row < 0 || row > 99
          || !Number.isSafeInteger(column) || column < 0 || column > 99
          || typeof buttonText !== "string" || !buttonText.trim() || buttonText.length > 256
          || url.pathname === "/button" && !/^[a-zA-Z0-9:_-]{16,128}$/.test(requestId)) {
        res.writeHead(400, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "exact Telegram button identity is required", submitted: false }));
      }
      const selected = [...liveSlots].find(([, item]) => item.accountId === accountId);
      const item = selected?.[1];
      const peer = item?.labelPeers?.idPeers?.get(peerId);
      if (!item?.client || !peer) {
        res.writeHead(404, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "account does not own the selected Telegram peer", submitted: false }));
      }
      const messages = await item.client.getMessages(peer, { ids: [Number(messageId)] });
      const message = Array.isArray(messages) ? messages[0] : messages;
      const buttons = message?.replyMarkup?.rows?.[row]?.buttons;
      const button = Array.isArray(buttons) ? buttons[column] : null;
      if (!button || button.className !== "KeyboardButtonCallback" || button.text !== buttonText
          || !(button.data instanceof Uint8Array) || button.data.length < 1 || button.data.length > 64) {
        res.writeHead(409, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "visible callback button identity changed or not found", submitted: false }));
      }
      const callbackDataBase64 = Buffer.from(button.data).toString("base64");
      if (url.pathname === "/button/prepare") {
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(JSON.stringify({ ok: true, account_id: accountId, peer_id: peerId,
          message_id: messageId, row, column, button_text: buttonText,
          callback_data_base64: callbackDataBase64 }));
      }
      if (payload.callback_data_base64 !== callbackDataBase64) {
        res.writeHead(409, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "callback data no longer matches selected visible button", submitted: false }));
      }
      let answer;
      try {
        answer = await item.client.invoke(new Api.messages.GetBotCallbackAnswer({
          peer, msgId: Number(messageId), data: Buffer.from(callbackDataBase64, "base64")
        }));
      } catch {
        res.writeHead(502, { "content-type": "application/json" });
        return res.end(JSON.stringify({ error: "button outcome unknown; do not replay", submitted: "unknown" }));
      }
      const providerReceipt = `telegram-qr-button:${selected[0]}:${messageId}:${requestId}`;
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ ok: true, account_id: accountId, peer_id: peerId,
        message_id: messageId, row, column, button_text: buttonText, status: "accepted",
        provider_receipt: providerReceipt, callback_answer: {
          class_name: answer?.className || "MessagesBotCallbackAnswer", alert: answer?.alert === true,
          has_url: answer?.hasUrl === true, cache_time: Number(answer?.cacheTime || 0)
        }}));
    } catch {
      res.writeHead(502, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: url.pathname === "/button" ?
        "button outcome unknown; do not replay" : "button preflight unavailable", submitted: url.pathname === "/button" ? "unknown" : false }));
    }
  }
  if (url.pathname === "/login/phone" && req.method === "POST") {
    if (!loginAuthorized(req.headers, process.env.USERIO_API_TOKEN)) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const phone = normalizeLoginPhone(payload.phone);
      const created = `account-${nextSlot++}`;
      slots.set(created, { status: "idle", mode: "phone", phone });
      void startPhone(created);
      res.writeHead(202, { "content-type": "application/json" });
      return res.end(JSON.stringify({ ok: true, slot: created, status: "connecting" }));
    } catch (error) {
      res.writeHead(400, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: (error && error.message) || "invalid phone" }));
    }
  }
  if (url.pathname === "/login/code" && req.method === "POST") {
    if (!loginAuthorized(req.headers, process.env.USERIO_API_TOKEN)) {
      res.writeHead(401, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: "unauthorized" }));
    }
    try {
      const payload = await readJsonBody(req);
      const slot = String(payload.slot || "").trim();
      const code = normalizeLoginCode(payload.code);
      const state = slots.get(slot);
      if (!state || !state.codeResolve) throw new Error("slot is not waiting for a code");
      const resolve = state.codeResolve;
      const { codeResolve, codeViaApp, promptSeq: _promptSeq, ...rest } = state;
      slots.set(slot, { ...rest, status: "connecting" });
      resolve(code);
      res.writeHead(202, { "content-type": "application/json" });
      return res.end(JSON.stringify({ ok: true, slot, status: "connecting" }));
    } catch (error) {
      res.writeHead(409, { "content-type": "application/json" });
      return res.end(JSON.stringify({ error: (error && error.message) || "code rejected" }));
    }
  }
  if (url.pathname === "/phone" && req.method === "POST") {
    const params = await readBody(req);
    const phone = (params.get("phone") || "").trim();
    if (phone) {
      const created = `account-${nextSlot++}`;
      enrollmentOwners.bind(created,browserOwner.principal,browserOwner.headers);
      slots.set(created, { status: "idle", mode: "phone", phone });
      void startPhone(created);
      res.writeHead(302, { Location: `${publicPrefix}/?slot=${created}` });
      return res.end();
    }
    res.writeHead(302, { Location: `${publicPrefix}/` });
    return res.end();
  }
  if (url.pathname === "/code" && req.method === "POST") {
    const params = await readBody(req);
    const code = (params.get("code") || "").trim();
    const state = slots.get(slot);
    if (state && state.codeResolve) {
      const resolve = state.codeResolve;
      const { codeResolve, codeViaApp, promptSeq, ...rest } = state;
      slots.set(slot, { ...rest, status: "connecting" });
      resolve(code);
    }
    res.writeHead(302, { Location: `${publicPrefix}/?slot=${encodeURIComponent(slot || "")}` });
    return res.end();
  }
  if (url.pathname === "/password" && req.method === "POST") {
    const params = await readBody(req);
    const password = (params.get("password") || "").trim();
    const state = slots.get(slot);
    if (state && state.passwordResolve) {
      const resolve = state.passwordResolve;
      const { passwordResolve, passwordHint, promptSeq, ...rest } = state;
      slots.set(slot, { ...rest, status: "connecting" });
      resolve(password);
    }
    res.writeHead(302, { Location: `${publicPrefix}/?slot=${encodeURIComponent(slot || "")}` });
    return res.end();
  }
  if (url.pathname === "/start" && slots.has(slot)) {
    const state = slots.get(slot);
    if (state.mode === "phone" && state.phone) void startPhone(slot);
    else void startQr(slot);
    res.writeHead(302, { Location: `${publicPrefix}/?slot=${slot}` });
    return res.end();
  }
  if (url.pathname === "/" && slot) restoreSlot(slot);
  res.setHeader("content-type", "text/html; charset=utf-8");
  return res.end(pageShell.split("__PREFIX__").join(publicPrefix));
})).listen(port, "127.0.0.1");

// One observer loop for all explicitly bound rooms; no extra provider client.
setInterval(()=>{void tickDotMirror();void tickGroupMirror();void extraDots.tick().catch(()=>console.error('additional dot mirror requires review'));},15000).unref();
