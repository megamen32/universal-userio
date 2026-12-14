import { spawnSync } from "node:child_process";
import http from "node:http";
import https from "node:https";

const DEFAULT_ENDPOINT = "http://192.168.2.75:7653/v1/audio/transcriptions";
const DEFAULT_SECRET_GETTER = "/home/roomhacker/agents-projects/simple-secret-storage/bin/sss-get.mjs";
const DEFAULT_SECRET_NODE = "/usr/local/bin/node";

function value(obj, key, fallback) {
  return obj && obj[key] != null ? obj[key] : fallback;
}

export function telegramAudioDescriptor(message) {
  const media = value(message, "media", null);
  const document = value(media, "document", null);
  if (!document) return null;
  const mimeType = String(value(document, "mimeType", value(document, "mime_type", ""))).toLowerCase();
  const attributes = Array.isArray(document.attributes) ? document.attributes : [];
  const audioAttribute = attributes.find(function (attr) {
    const ctor = attr && attr.constructor ? attr.constructor.name : "";
    const name = String(value(attr, "className", ctor));
    return name.indexOf("DocumentAttributeAudio") >= 0 || value(attr, "voice", false) === true;
  });
  if (mimeType.indexOf("audio/") !== 0 && !audioAttribute) return null;
  const voice = Boolean(audioAttribute && audioAttribute.voice);
  let extension = "audio";
  if (mimeType.indexOf("ogg") >= 0) extension = "ogg";
  else if (mimeType.indexOf("mpeg") >= 0 || mimeType.indexOf("mp3") >= 0) extension = "mp3";
  else if (mimeType.indexOf("mp4") >= 0 || mimeType.indexOf("m4a") >= 0) extension = "m4a";
  else if (mimeType.indexOf("wav") >= 0) extension = "wav";
  else if (voice) extension = "ogg";
  return {
    kind: voice ? "voice" : "audio",
    contentType: mimeType || (voice ? "audio/ogg" : "application/octet-stream"),
    filename: "telegram-" + String(value(message, "id", "audio")) + "." + extension,
  };
}

export function selectStt(options = {}, env = process.env) {
  const backend = options.endpoint ? 'http' : (env.USERIO_STT_BACKEND ?? 'http');
  if (!['http', 'local', 'mesh-core'].includes(backend)) throw new Error('invalid USERIO_STT_BACKEND');
  const endpoint = new URL(options.endpoint || env.USERIO_STT_URL || env.USERIO_WHISPER_URL ||
    (env.USERIO_STT_BACKEND === undefined ? DEFAULT_ENDPOINT : ''));
  if (!['http:', 'https:'].includes(endpoint.protocol) || endpoint.username || endpoint.password ||
      (backend !== 'http' && !['127.0.0.1', '[::1]', 'localhost'].includes(endpoint.hostname))) {
    throw new Error('invalid STT endpoint');
  }
  return { endpoint, model: options.model || env.USERIO_STT_MODEL || env.USERIO_WHISPER_MODEL || 'whisper-1',
    requireKey: !options.endpoint && env.USERIO_STT_BACKEND === undefined };
}

export function loadWhisperApiKey(options) {
  options = options || {};
  const env = options.env || process.env;
  const spawn = options.spawn || spawnSync;
  const explicit = [env.USERIO_STT_API_KEY, env.USERIO_WHISPER_API_KEY,
    !env.USERIO_STT_BACKEND && env.GREPMESH_STT_API_KEY].map(key => (key || '').trim()).find(Boolean) || '';
  if (explicit || env.USERIO_STT_BACKEND !== undefined) return explicit;
  const result = spawn(options.secretNode || DEFAULT_SECRET_NODE, [options.getter || DEFAULT_SECRET_GETTER, "KANBAN_WHISPER_API_KEY"], {
    encoding: "utf8",
    timeout: 20000,
    maxBuffer: 64 * 1024,
    env: env,
  });
  if (!result || result.status !== 0) return "";
  return String(result.stdout || "").trim();
}

function multipartBody(bytes, descriptor, boundary, model) {
  const prefix = Buffer.from(
    "--" + boundary + "\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n" + model + "\r\n" +
    "--" + boundary + "\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n" +
    "--" + boundary + "\r\nContent-Disposition: form-data; name=\"file\"; filename=\"" + descriptor.filename.replace(/[\"\r\n]/g, "") + "\"\r\n" +
    "Content-Type: " + descriptor.contentType + "\r\n\r\n",
  );
  const suffix = Buffer.from("\r\n--" + boundary + "--\r\n");
  return Buffer.concat([prefix, Buffer.from(bytes), suffix]);
}

function parseTranscript(contentType, body) {
  const text = body.toString("utf8");
  if (String(contentType || "").indexOf("application/json") >= 0) {
    const parsed = JSON.parse(text || "{}");
    return String(parsed.text || parsed.transcript || "").trim();
  }
  return text.trim();
}

export function requestWhisper(bytes, descriptor, options) {
  options = options || {};
  const { endpoint, model } = selectStt(options);
  const apiKey = String(options.apiKey || "");
  const timeoutMs = Number(options.timeoutMs || 600000);
  const boundary = "----userio-" + Date.now().toString(16) + Math.random().toString(16).slice(2);
  const body = multipartBody(bytes, descriptor, boundary, model);
  const transport = endpoint.protocol === "http:" ? http : https;
  return new Promise(function (resolve, reject) {
    const request = transport.request(endpoint, {
      method: "POST",
      headers: {
        ...(apiKey ? { Authorization: "Bearer " + apiKey } : {}),
        "Content-Type": "multipart/form-data; boundary=" + boundary,
        "Content-Length": String(body.length),
      },
    }, function (response) {
      const chunks = [];
      response.on("data", function (chunk) { chunks.push(chunk); });
      response.on("end", function () {
        const responseBody = Buffer.concat(chunks);
        if (response.statusCode < 200 || response.statusCode >= 300) {
          resolve({ transcript: "", error: "whisper_http_" + response.statusCode });
          return;
        }
        try {
          const transcript = parseTranscript(response.headers["content-type"], responseBody);
          resolve({ transcript: transcript, error: transcript ? "" : "whisper_empty_transcript" });
        } catch (error) {
          resolve({ transcript: "", error: "whisper_invalid_response" });
        }
      });
    });
    request.setTimeout(timeoutMs, function () { request.destroy(new Error("timeout")); });
    request.on("error", reject);
    request.end(body);
  });
}

export async function transcribeTelegramAudio(client, message, options) {
  options = options || {};
  const descriptor = telegramAudioDescriptor(message);
  if (!descriptor) return null;
  let model, requireKey;
  try {
    ({ model, requireKey } = selectStt(options));
  } catch {
    return { ...descriptor, transcript: '', status: 'unavailable', model: '', error: 'invalid_stt_provider' };
  }
  if (requireKey && !options.apiKey) return Object.assign({}, descriptor, { transcript: "", status: "unavailable", model: model, error: "whisper_api_key_unavailable" });
  let bytes;
  try {
    bytes = await client.downloadMedia(message, {});
  } catch (error) {
    return Object.assign({}, descriptor, { transcript: "", status: "failed", model: model, error: "telegram_download_failed" });
  }
  if (!bytes || !bytes.length) return Object.assign({}, descriptor, { transcript: "", status: "failed", model: model, error: "telegram_download_empty" });
  try {
    const result = options.requestImpl
      ? await options.requestImpl(bytes, descriptor, options)
      : await requestWhisper(bytes, descriptor, options);
    return Object.assign({}, descriptor, result, {
      status: result.transcript ? "completed" : (result.error === "whisper_empty_transcript" ? "empty" : "failed"),
      model: model,
    });
  } catch (error) {
    return Object.assign({}, descriptor, { transcript: "", status: "failed", model: model, error: "whisper_failed" });
  }
}

export function bodyAndAttachments(message, audioResult) {
  const visible = String(value(message, "message", ""));
  if (!audioResult) {
    // History reconciliation does not transcribe audio. Preserve media and
    // service messages instead of silently losing every empty-caption item.
    const media = value(message, "media", null);
    const action = value(message, "action", null);
    if (!media && !action) return { body: visible, attachments: [] };
    const mediaClass = String(value(media, "className", ""));
    if (mediaClass === "MessageMediaEmpty" && !action) return { body: visible, attachments: [] };
    if (mediaClass === "MessageMediaUnsupported" && !action) {
      return { body: visible || "[Telegram unsupported media]", attachments: [
        { kind: "unsupported", provider_ref: String(value(message, "id", "")) },
      ] };
    }
    const document = value(media, "document", null);
    const attributes = document && Array.isArray(document.attributes) ? document.attributes : [];
    const audio = telegramAudioDescriptor(message);
    const filenameAttribute = attributes.find(a => a && a.fileName);
    let kind = action ? "service" : (audio ? audio.kind : "document");
    if (!action && !audio) {
      if (mediaClass === "MessageMediaPhoto") kind = "photo";
      else if (mediaClass === "MessageMediaWebPage") kind = "webpage";
      else if (mediaClass === "MessageMediaPoll") kind = "poll";
      else if (mediaClass === "MessageMediaContact") kind = "contact";
      else if (mediaClass.includes("Geo") || mediaClass.includes("Venue")) kind = "location";
      else if (attributes.some(a => String(a.className).includes("Sticker"))) kind = "sticker";
      else if (attributes.some(a => String(a.className).includes("Video"))) kind = "video";
    }
    const item = {
      kind,
      content_type: audio ? audio.contentType : String(value(document, "mimeType",
        kind === "photo" ? "image/jpeg" : "application/octet-stream")),
      filename: audio ? audio.filename : String(value(filenameAttribute, "fileName",
        "telegram-" + String(value(message, "id", "")) + (kind === "photo" ? ".jpg" : ".bin"))),
      provider_ref: String(value(message, "id", "")),
    };
    if (audio) item.transcription_status = "not_requested";
    const label = action ? "service: " + String(value(action, "className", "event")) : kind;
    return { body: visible || "[Telegram " + label + "]", attachments: [item] };
  }
  const attachment = {
    kind: audioResult.kind,
    content_type: audioResult.contentType,
    filename: audioResult.filename,
    provider_ref: String(value(message, "id", "")),
    transcript: String(audioResult.transcript || ""),
    transcription_status: String(audioResult.status || (audioResult.transcript ? "completed" : "failed")),
    transcription_model: String(audioResult.model || ""),
  };
  if (audioResult.transcript) {
    return {
      body: visible ? visible + "\n\n" + audioResult.transcript : audioResult.transcript,
      attachments: [attachment],
    };
  }
  return {
    body: visible || "[Telegram " + audioResult.kind + ": transcription unavailable]",
    attachments: [attachment],
  };
}
