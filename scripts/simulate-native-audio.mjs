#!/usr/bin/env node
/**
 * Simulates native macOS system-audio capture → VAD → STT payload shaping.
 * Run: node scripts/simulate-native-audio.mjs
 */

const SAMPLE_RATE = 16000;

function wrapPcmAsWav(pcm) {
  const dataSize = pcm.length;
  const wav = Buffer.alloc(44 + dataSize);
  wav.write("RIFF", 0);
  wav.writeUInt32LE(36 + dataSize, 4);
  wav.write("WAVE", 8);
  wav.write("fmt ", 12);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(SAMPLE_RATE, 24);
  wav.writeUInt32LE(SAMPLE_RATE * 2, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write("data", 36);
  wav.writeUInt32LE(dataSize, 40);
  pcm.copy(wav, 44);
  return wav;
}

function extractPcm(wav) {
  return wav.subarray(44);
}

function synthSpeechChunk(durationMs, amplitude = 0.2) {
  const samples = Math.floor((SAMPLE_RATE * durationMs) / 1000);
  const pcm = Buffer.alloc(samples * 2);
  for (let i = 0; i < samples; i += 1) {
    const t = i / SAMPLE_RATE;
    const sample = Math.sin(2 * Math.PI * 220 * t) * amplitude;
    pcm.writeInt16LE(Math.round(sample * 32767), i * 2);
  }
  return wrapPcmAsWav(pcm);
}

function synthSilenceChunk(durationMs) {
  const samples = Math.floor((SAMPLE_RATE * durationMs) / 1000);
  const pcm = Buffer.alloc(samples * 2);
  return wrapPcmAsWav(pcm);
}

function rmsLevel(pcmBytes) {
  const count = pcmBytes.length / 2;
  if (count === 0) return 0;
  let sumSq = 0;
  for (let i = 0; i < count; i += 1) {
    const sample = pcmBytes.readInt16LE(i * 2) / 32767;
    sumSq += sample * sample;
  }
  return Math.sqrt(sumSq / count) * 100;
}

function countRiffHeaders(buffer) {
  let count = 0;
  for (let i = 0; i <= buffer.length - 4; i += 1) {
    if (buffer.toString("ascii", i, i + 4) === "RIFF") count += 1;
  }
  return count;
}

function simulateVad(chunks, threshold = 4) {
  const SILENCE_MS = 1800;
  const SPEECH_ONSET_MS = 450;
  let speechActive = false;
  let onsetMs = 0;
  let lastSpeechAt = 0;
  let now = 0;
  const pcmParts = [];

  for (const chunk of chunks) {
    const pcm = extractPcm(chunk);
    const level = rmsLevel(pcm);
    now += 150;
    if (level > threshold) {
      onsetMs += 150;
      lastSpeechAt = now;
      if (!speechActive && onsetMs >= SPEECH_ONSET_MS) {
        pcmParts.length = 0;
        speechActive = true;
      }
      if (speechActive) pcmParts.push(pcm);
    } else {
      onsetMs = 0;
      if (speechActive && now - lastSpeechAt >= SILENCE_MS) {
        speechActive = false;
        break;
      }
    }
  }

  const mergedPcm = Buffer.concat(pcmParts);
  return wrapPcmAsWav(mergedPcm);
}

function assert(condition, message) {
  if (!condition) {
    console.error(`FAIL: ${message}`);
    process.exit(1);
  }
}

console.log("Simulating native audio pipeline...\n");

const speechChunks = [
  synthSpeechChunk(180, 0.25),
  synthSpeechChunk(180, 0.25),
  synthSpeechChunk(180, 0.25),
  synthSpeechChunk(180, 0.25),
];
const silence = synthSilenceChunk(2200);

assert(speechChunks[0].length >= 4096, "capture chunk meets minimum emit size");
assert(rmsLevel(extractPcm(speechChunks[0])) > 4, "speech chunk exceeds VAD threshold");
assert(rmsLevel(extractPcm(silence)) <= 4, "silence chunk stays below VAD threshold");

const brokenConcat = Buffer.concat(speechChunks.slice(0, 2));
const fixedMerge = simulateVad([...speechChunks, silence]);

assert(countRiffHeaders(brokenConcat) === 2, "naive concat produces multiple RIFF headers (broken STT input)");
assert(countRiffHeaders(fixedMerge) === 1, "merged utterance has a single valid WAV header");
assert(fixedMerge.length >= 4096, "merged utterance meets minimum STT payload size");

const mergedPcm = extractPcm(fixedMerge);
assert(mergedPcm.length > extractPcm(speechChunks[0]).length, "utterance accumulates multiple speech chunks");

console.log("PASS chunk sizing and VAD levels");
console.log("PASS broken concat detection (2 RIFF headers)");
console.log("PASS fixed merge produces valid WAV (1 RIFF header)");
console.log(`PASS merged utterance size: ${fixedMerge.length} bytes (~${(mergedPcm.length / 2 / SAMPLE_RATE).toFixed(2)}s)`);
console.log("\nAll native audio pipeline simulations passed.");
