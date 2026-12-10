#!/usr/bin/env node
// Stream one 16 kHz mono WAV through ElevenLabs Scribe Realtime for T01.
//
// Usage:
//   tools/spikes/realtime_wav.mjs <file.wav> [--model scribe_v3_live]
//       [--threshold 1.0] [--strategy vad|turn_prediction]
//
// The key comes from ELEVENLABS_API_KEY, ~/.config/omarchy-scribe/api-key or
// ~/.config/elevenlabs/api-key. A pre-minted single-use token can be supplied
// in ELEVENLABS_TOKEN instead. Nothing prints the key.
//
// This is a throwaway measurement tool, not the product client. It needs
// Node 26's built-in WebSocket with the non-standard { headers } option.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { performance } from "node:perf_hooks";

const SAMPLE_RATE = 16000;
const CHUNK_BYTES = 3200; // 100 ms of s16le mono
const COMMIT_QUIET_MS = 1500;
const CONNECT_TIMEOUT_MS = 10000;

function usage(status = 2) {
  const stream = status === 0 ? process.stdout : process.stderr;
  stream.write(
    "Usage: realtime_wav.mjs <file.wav> [--model <id>] [--threshold <secs>]\n" +
      "                           [--strategy vad|turn_prediction] [--dry-run]\n",
  );
  process.exit(status);
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function readKey() {
  if (process.env.ELEVENLABS_API_KEY?.trim()) return process.env.ELEVENLABS_API_KEY.trim();
  const configHome = process.env.XDG_CONFIG_HOME || path.join(os.homedir(), ".config");
  for (const candidate of [
    path.join(configHome, "omarchy-scribe", "api-key"),
    path.join(configHome, "elevenlabs", "api-key"),
  ]) {
    try {
      const value = fs.readFileSync(candidate, "utf8").trim();
      if (value) return value;
    } catch {
      // Try the next path.
    }
  }
  return "";
}

function readWav(file) {
  const buffer = fs.readFileSync(file);
  if (buffer.toString("ascii", 0, 4) !== "RIFF" || buffer.toString("ascii", 8, 12) !== "WAVE") {
    throw new Error("not a RIFF/WAVE file");
  }
  let format;
  let data;
  let offset = 12;
  while (offset + 8 <= buffer.length) {
    const id = buffer.toString("ascii", offset, offset + 4);
    const size = buffer.readUInt32LE(offset + 4);
    const start = offset + 8;
    if (start + size > buffer.length) throw new Error(`truncated ${id.trim()} chunk`);
    if (id === "fmt ") {
      if (size < 16) throw new Error("fmt chunk is too short");
      const audioFormat = buffer.readUInt16LE(start);
      const channels = buffer.readUInt16LE(start + 2);
      const sampleRate = buffer.readUInt32LE(start + 4);
      const bits = buffer.readUInt16LE(start + 14);
      format = { audioFormat, channels, sampleRate, bits };
    } else if (id === "data") {
      data = buffer.subarray(start, start + size);
    }
    offset = start + size + (size % 2);
  }
  if (!format) throw new Error("no fmt chunk");
  if (!data) throw new Error("no data chunk");
  if (format.audioFormat !== 1) throw new Error("only integer PCM is supported");
  if (format.channels !== 1) throw new Error(`expected mono, got ${format.channels} channels`);
  if (format.sampleRate !== SAMPLE_RATE) throw new Error(`expected 16 kHz, got ${format.sampleRate}`);
  if (format.bits !== 16) throw new Error(`expected s16le, got ${format.bits} bits`);
  return data;
}

function parseArgs(argv) {
  const options = {
    file: "",
    model: "scribe_v3_live",
    threshold: 1.0,
    strategy: "vad",
    dryRun: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    switch (arg) {
      case "-h":
      case "--help":
        usage(0);
        break;
      case "--model":
        options.model = argv[++i] || "";
        break;
      case "--threshold":
        options.threshold = Number(argv[++i]);
        break;
      case "--strategy":
        options.strategy = argv[++i] || "";
        break;
      case "--dry-run":
        options.dryRun = true;
        break;
      default:
        if (arg.startsWith("-")) usage();
        if (options.file) usage();
        options.file = arg;
    }
  }
  if (!options.file) usage();
  if (!Number.isFinite(options.threshold) || options.threshold < 0) {
    throw new Error("--threshold must be a non-negative number");
  }
  if (!["vad", "turn_prediction"].includes(options.strategy)) {
    throw new Error("--strategy must be vad or turn_prediction");
  }
  return options;
}

async function streamAudio(ws, pcm) {
  const started = performance.now();
  for (let offset = 0; offset < pcm.length; offset += CHUNK_BYTES) {
    const target = started + (offset / CHUNK_BYTES) * 100;
    const wait = target - performance.now();
    if (wait > 0) await sleep(wait);
    ws.send(
      JSON.stringify({
        message_type: "input_audio_chunk",
        audio_base_64: pcm.subarray(offset, offset + CHUNK_BYTES).toString("base64"),
        commit: false,
        sample_rate: SAMPLE_RATE,
      }),
    );
  }
  // The server acts on commit:true in an audio chunk; a bare commit message
  // does not finalize a segment that ends on speech.
  ws.send(
    JSON.stringify({
      message_type: "input_audio_chunk",
      audio_base_64: "",
      commit: true,
      sample_rate: SAMPLE_RATE,
    }),
  );
  return started;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const pcm = readWav(options.file);
  if (options.dryRun) {
    console.log(
      `dry-run: ${pcm.length} bytes, ${pcm.length / (SAMPLE_RATE * 2)} s, ` +
        `${Math.ceil(pcm.length / CHUNK_BYTES)} chunks, model=${options.model}`,
    );
    return;
  }

  const token = process.env.ELEVENLABS_TOKEN?.trim() || "";
  const key = token ? "" : readKey();
  if (!token && !key) {
    throw new Error(
      "no ElevenLabs key in ELEVENLABS_API_KEY, ~/.config/omarchy-scribe/api-key or ~/.config/elevenlabs/api-key, and no ELEVENLABS_TOKEN",
    );
  }

  const url = new URL(
    process.env.SCRIBE_REALTIME_URL || "wss://api.elevenlabs.io/v1/speech-to-text/realtime",
  );
  url.searchParams.set("model_id", options.model);
  url.searchParams.set("audio_format", "pcm_16000");
  url.searchParams.set("commit_strategy", options.strategy);
  url.searchParams.set("vad_silence_threshold_secs", String(options.threshold));
  url.searchParams.set("include_timestamps", "false");
  url.searchParams.set("language_code", "tr");
  if (token) url.searchParams.set("token", token);

  const started = performance.now();
  const headers = token ? {} : { "xi-api-key": key };
  const ws = new WebSocket(url, { headers });
  let sessionStarted = false;
  let commitSent = false;
  let finished = false;
  let lastText = "";
  let quietTimer;

  const stamp = () => `${(performance.now() - started).toFixed(0)}ms`;

  const finish = (code = 0) => {
    if (finished) return;
    finished = true;
    clearTimeout(quietTimer);
    process.exitCode = code;
    try {
      ws.close();
    } catch {
      // Already closed.
    }
    setTimeout(() => process.exit(code), 50);
  };

  const perhapsFinish = () => {
    if (!commitSent) return;
    clearTimeout(quietTimer);
    quietTimer = setTimeout(() => finish(0), COMMIT_QUIET_MS);
  };

  ws.addEventListener("open", () => {
    console.error(`connected ${stamp()}`);
  });

  ws.addEventListener("message", (event) => {
    const raw = typeof event.data === "string" ? event.data : Buffer.from(event.data).toString("utf8");
    let message;
    try {
      message = JSON.parse(raw);
    } catch {
      console.error(`ignored non-JSON message at ${stamp()}`);
      return;
    }
    switch (message.message_type) {
      case "session_started":
        sessionStarted = true;
        console.error(`session started ${stamp()}`);
        streamAudio(ws, pcm)
          .then(() => {
            commitSent = true;
            console.log(`commit ${stamp()}`);
            perhapsFinish();
          })
          .catch((error) => {
            console.error(`stream failed: ${error.message}`);
            finish(1);
          });
        break;
      case "partial_transcript":
        console.log(`partial ${stamp()} ${message.text ?? ""}`);
        break;
      case "committed_transcript":
      case "committed_transcript_with_timestamps":
        lastText = message.text ?? "";
        console.log(`committed ${stamp()} ${lastText}`);
        perhapsFinish();
        break;
      case "final_transcript":
        lastText = message.text ?? "";
        console.log(`final ${stamp()} ${lastText}`);
        perhapsFinish();
        break;
      case "error": {
        const code =
          typeof message.error === "string" ? message.error : message.error?.code || "unknown";
        console.error(`server error ${code} at ${stamp()}`);
        finish(1);
        break;
      }
      default:
        break;
    }
  });

  ws.addEventListener("error", () => {
    console.error(`websocket error at ${stamp()}`);
    finish(1);
  });

  ws.addEventListener("close", () => {
    if (!sessionStarted) {
      console.error("closed before session_started");
      finish(1);
      return;
    }
    console.log(`closed ${stamp()} last=${JSON.stringify(lastText)}`);
    finish(0);
  });

  setTimeout(() => {
    if (!sessionStarted) {
      console.error("timed out waiting for session_started");
      finish(1);
    }
  }, CONNECT_TIMEOUT_MS);
}

main().catch((error) => {
  console.error(`realtime_wav: ${error.message}`);
  process.exit(1);
});
