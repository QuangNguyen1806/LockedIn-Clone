import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { isMacOsTauri } from "./systemAudio";

export type NativeSystemAudioChunk = {
  data: string;
  encoding: "wav";
  sampleRate: number;
  level: number;
};

let chunkUnlisten: UnlistenFn | null = null;
let startedUnlisten: UnlistenFn | null = null;
let chunkHandler: ((chunk: NativeSystemAudioChunk) => void) | null = null;

export function isNativeSystemAudioAvailable(): boolean {
  return isMacOsTauri();
}

export function setNativeSystemAudioHandler(handler: ((chunk: NativeSystemAudioChunk) => void) | null) {
  chunkHandler = handler;
}

async function ensureListeners() {
  if (!chunkUnlisten) {
    chunkUnlisten = await listen<NativeSystemAudioChunk>("system_audio_chunk", (event) => {
      chunkHandler?.(event.payload);
    });
  }
  if (!startedUnlisten) {
    startedUnlisten = await listen("system_audio_started", () => undefined);
  }
}

export async function startNativeSystemAudioCapture(): Promise<void> {
  if (!isNativeSystemAudioAvailable()) {
    throw new Error("Native system audio capture is only available in the macOS desktop app.");
  }
  await ensureListeners();
  await invoke("start_system_audio_capture");
}

export async function stopNativeSystemAudioCapture(): Promise<void> {
  if (!isNativeSystemAudioAvailable()) {
    return;
  }
  try {
    await invoke("stop_system_audio_capture");
  } catch {
    // ignore stop races
  }
}

export async function teardownNativeSystemAudioListeners() {
  chunkHandler = null;
  if (chunkUnlisten) {
    await chunkUnlisten();
    chunkUnlisten = null;
  }
  if (startedUnlisten) {
    await startedUnlisten();
    startedUnlisten = null;
  }
}
