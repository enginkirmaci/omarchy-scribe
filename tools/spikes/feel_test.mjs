#!/usr/bin/env node
// Feel prototype for T03: microphone -> Scribe Realtime -> fcitx5 addon.
//
// Usage:
//   tools/spikes/feel_test.mjs [--threshold 1.0] [--strategy vad|turn_prediction]
//       [--model scribe_v3_live] [--seconds 180] [--preflight]
//
// This is the interaction test, not the product. It captures with pw-record,
// streams 100 ms chunks, shows partials as fcitx5 preedit (or OSD only when
// preedit is refused) and commits final segments through the /scribe addon.
// It never pastes and never uses wtype.
//
// The key comes from ELEVENLABS_API_KEY, ~/.config/omarchy-scribe/api-key or
// ~/.config/elevenlabs/api-key; ELEVENLABS_TOKEN is accepted for a pre-minted
// single-use token. The key is never printed.
//
// Stop with Ctrl-C or let --seconds elapse; the script commits and closes.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { performance } from "node:perf_hooks";

const SAMPLE_RATE = 16000;
const CHUNK_BYTES = 3200; // 100 ms s16le mono
const PREEDIT_INTERVAL_MS = 250;
const OSD_INTERVAL_MS = 250;
const COMMIT_QUIET_MS = 1500;

function usage(status = 2) {
  const stream = status === 0 ? process.stdout : process.stderr;
  stream.write(
    "Usage: feel_test.mjs [--threshold 1.0] [--strategy vad|turn_prediction]\n" +
      "                    [--model scribe_v3_live] [--seconds 180] [--preflight]\n",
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

function parseArgs(argv) {
  const options = {
    model: "scribe_v3_live",
    threshold: 1.0,
    strategy: "vad",
    seconds: 180,
    preflight: false,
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
      case "--seconds":
        options.seconds = Number(argv[++i]);
        break;
      case "--preflight":
        options.preflight = true;
        break;
      default:
        usage();
    }
  }
  if (!Number.isFinite(options.threshold) || options.threshold < 0) {
    throw new Error("--threshold must be a non-negative number");
  }
  if (!["vad", "turn_prediction"].includes(options.strategy)) {
    throw new Error("--strategy must be vad or turn_prediction");
  }
  if (!Number.isFinite(options.seconds) || options.seconds <= 0) {
    throw new Error("--seconds must be positive");
  }
  return options;
}

function commandExists(name) {
  return spawnSync("sh", ["-c", `command -v ${name}`], { stdio: "ignore" }).status === 0;
}

// Check everything a session depends on before a participant sits down, so a
// missing addon or a muted source does not waste the session. Nothing here
// opens the microphone or talks to the API.
function preflight(options) {
  const lines = [];
  const failures = [];
  const record = (ok, label, detail = "", required = true) => {
    lines.push(`  ${ok ? "ok  " : required ? "FAIL" : "warn"}  ${label}${detail ? `: ${detail}` : ""}`);
    if (!ok && required) failures.push(label);
  };

  record(
    Number(process.versions.node.split(".")[0]) >= 22,
    "Node.js >= 22 for the built-in WebSocket",
    process.versions.node,
  );
  const token = process.env.ELEVENLABS_TOKEN?.trim() || "";
  const key = token ? "" : readKey();
  record(
    Boolean(token || key),
    "ElevenLabs key",
    token
      ? "single-use token in ELEVENLABS_TOKEN"
      : key
        ? "ELEVENLABS_API_KEY or a config key file"
        : "not in ELEVENLABS_API_KEY, ~/.config/omarchy-scribe/api-key or ~/.config/elevenlabs/api-key",
  );
  const hasPwRecord = commandExists("pw-record");
  record(
    hasPwRecord,
    "pw-record",
    hasPwRecord ? "" : "not on PATH; install pipewire-tools",
  );
  if (commandExists("busctl")) {
    const probe = spawnSync(
      "busctl",
      ["--user", "introspect", "org.fcitx.Fcitx5", "/scribe"],
      { encoding: "utf8" },
    );
    const ready = probe.status === 0 && /CommitString/.test(probe.stdout || "");
    record(
      ready,
      "fcitx5 /scribe addon",
      ready
        ? "CommitString is exported"
        : "not reachable; install or restart it with bin/install",
    );
  } else {
    record(false, "busctl", "not on PATH");
  }
  const hasOmarchy = commandExists("omarchy");
  record(hasOmarchy, "omarchy (OSD)", hasOmarchy ? "" : "partials will not appear on screen", false);
  if (commandExists("pactl")) {
    const source = spawnSync("pactl", ["get-default-source"], { encoding: "utf8" });
    const name = (source.stdout || "").trim();
    record(
      source.status === 0 && Boolean(name),
      "default microphone",
      name || "none; is PipeWire running?",
      false,
    );
  } else {
    lines.push("  skip  default microphone: pactl is not installed");
  }

  process.stdout.write(`preflight for the T03 feel test\n${lines.join("\n")}\n`);
  if (failures.length > 0) {
    process.stdout.write(`\n${failures.length} required check(s) failed; fix them before a session.\n`);
    return 1;
  }
  process.stdout.write(
    "\nAll required checks passed. A session would run:\n" +
      `  node tools/spikes/feel_test.mjs --threshold ${options.threshold} ` +
      `--strategy ${options.strategy} --model ${options.model}\n`,
  );
  return 0;
}

function fcitx(method, text) {
  const result = spawnSync(
    "busctl",
    ["--user", "call", "org.fcitx.Fcitx5", "/scribe", "io.github.omarchy.Scribe1", method, "s", text],
    { encoding: "utf8" },
  );
  return result.status === 0;
}

function osd(message) {
  const child = spawn(
    "omarchy",
    ["osd", "-i", "microphone-sensitivity-high", "-m", message, "-d", "0"],
    { stdio: "ignore" },
  );
  child.on("error", () => {});
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.preflight) process.exit(preflight(options));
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

  const capture = spawn("pw-record", [
    "--rate",
    "16000",
    "--channels",
    "1",
    "--raw",
    "--format",
    "s16",
    "--latency",
    "20ms",
    "-",
  ]);
  capture.stderr.on("data", (data) => process.stderr.write(`pw-record: ${data}`));
  capture.on("error", (error) => {
    console.error(`cannot start pw-record: ${error.message}`);
    process.exitCode = 1;
  });

  const started = performance.now();
  const ws = new WebSocket(url, { headers: token ? {} : { "xi-api-key": key } });
  let sessionStarted = false;
  let stopping = false;
  let finished = false;
  let committedSoFar = "";
  let lastCommitText = "";
  let lastCommitAt = 0;
  let preeditWorks = true;
  let lastPreeditAt = 0;
  let lastOsdAt = 0;
  let pending = Buffer.alloc(0);
  let queuedAudio = [];
  let quietTimer;

  const stamp = () => `${(performance.now() - started).toFixed(0)}ms`;

  const stop = (reason, code = 0) => {
    if (finished) return;
    stopping = true;
    console.error(`stopping (${reason}) at ${stamp()}`);
    try {
      // A bare commit message does not finalize a segment that ends on
      // speech; commit:true in an (empty) audio chunk does.
      ws.send(
        JSON.stringify({
          message_type: "input_audio_chunk",
          audio_base_64: "",
          commit: true,
          sample_rate: SAMPLE_RATE,
        }),
      );
    } catch {
      // The socket may already be closed.
    }
    if (preeditWorks) fcitx("SetPreedit", "");
    capture.kill("SIGTERM");
    quietTimer = setTimeout(() => finish(code), COMMIT_QUIET_MS);
  };

  const finish = (code = 0) => {
    if (finished) return;
    finished = true;
    clearTimeout(quietTimer);
    if (preeditWorks) fcitx("SetPreedit", "");
    capture.kill("SIGTERM");
    process.exitCode = code;
    try {
      ws.close();
    } catch {
      // Already closed.
    }
    setTimeout(() => process.exit(code), 50);
  };

  const flush = (chunk) => {
    if (!sessionStarted || finished) return;
    if (ws.readyState !== WebSocket.OPEN) return;
    ws.send(
      JSON.stringify({
        message_type: "input_audio_chunk",
        audio_base_64: chunk.toString("base64"),
        commit: false,
        sample_rate: SAMPLE_RATE,
      }),
    );
  };

  capture.stdout.on("data", (data) => {
    pending = Buffer.concat([pending, data]);
    while (pending.length >= CHUNK_BYTES) {
      const chunk = pending.subarray(0, CHUNK_BYTES);
      pending = pending.subarray(CHUNK_BYTES);
      if (!sessionStarted) {
        queuedAudio.push(Buffer.from(chunk));
        if (queuedAudio.length > 50) queuedAudio.shift(); // cap at 5 s
      } else {
        flush(chunk);
      }
    }
  });

  capture.on("close", (code) => {
    if (!stopping && !finished) {
      console.error(`pw-record exited unexpectedly with ${code}`);
      finish(1);
    }
  });

  ws.addEventListener("open", () => console.error(`connected ${stamp()}`));

  ws.addEventListener("message", (event) => {
    const raw = typeof event.data === "string" ? event.data : Buffer.from(event.data).toString("utf8");
    let message;
    try {
      message = JSON.parse(raw);
    } catch {
      return;
    }
    switch (message.message_type) {
      case "session_started":
        sessionStarted = true;
        console.error(`session started ${stamp()}`);
        for (const chunk of queuedAudio) flush(chunk);
        queuedAudio = [];
        setTimeout(() => stop(`--seconds ${options.seconds}`), options.seconds * 1000);
        break;
      case "partial_transcript": {
        const text = message.text ?? "";
        console.log(`partial ${stamp()} ${text}`);
        const now = performance.now();
        if (preeditWorks && now - lastPreeditAt >= PREEDIT_INTERVAL_MS) {
          lastPreeditAt = now;
          if (!fcitx("SetPreedit", text)) preeditWorks = false;
        }
        if (now - lastOsdAt >= OSD_INTERVAL_MS) {
          lastOsdAt = now;
          osd(text ? `Scribe: ${text}` : "Scribe: listening");
        }
        break;
      }
      case "committed_transcript":
      case "committed_transcript_with_timestamps":
      case "final_transcript": {
        const text = (message.text ?? "").trim();
        if (!text) break;
        // Some servers send the same segment as committed and final. Do not
        // type it twice when the two arrive together.
        const now = performance.now();
        if (text === lastCommitText && now - lastCommitAt < 500) break;
        lastCommitText = text;
        lastCommitAt = now;
        const separator = committedSoFar && !/^[,.;:!?]/.test(text) ? " " : "";
        if (!fcitx("CommitString", separator + text)) {
          console.error("fcitx5 refused CommitString; is the /scribe addon loaded?");
          finish(1);
          break;
        }
        committedSoFar += separator + text;
        console.log(`committed ${stamp()} ${separator}${text}`);
        if (preeditWorks) fcitx("SetPreedit", "");
        break;
      }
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
    console.error("websocket error");
    finish(1);
  });

  ws.addEventListener("close", () => {
    if (!stopping && !finished) {
      console.error("websocket closed unexpectedly");
      finish(1);
    } else {
      finish(0);
    }
  });

  process.on("SIGINT", () => stop("SIGINT"));
  process.on("SIGTERM", () => stop("SIGTERM"));
}

main().catch((error) => {
  console.error(`feel_test: ${error.message}`);
  process.exit(1);
});
