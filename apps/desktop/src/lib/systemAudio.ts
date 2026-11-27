type DisplayMediaWithSystemAudio = DisplayMediaStreamOptions & {
  systemAudio?: "include" | "exclude";
  monitorTypeSurfaces?: "include" | "exclude";
  selfBrowserSurface?: "exclude";
  surfaceSwitching?: "include";
};

const MACOS_NATIVE_SYSTEM_AUDIO_HELP =
  "Call audio is captured with ScreenCaptureKit. macOS grants Screen & System Audio Recording to one exact app path. The installed LockedIn Copilot and a `npm run dev` build are different apps — enable the one you are running, then quit it completely and reopen it.";

const MACOS_WEBKIT_SYSTEM_AUDIO_HELP =
  "macOS desktop apps cannot capture call/system audio reliably via the browser. Use Microphone mode and point your mic at the call (or use speakers).";

function waitForAudioTrack(stream: MediaStream, timeoutMs = 4000): Promise<boolean> {
  if (stream.getAudioTracks().length > 0) {
    return Promise.resolve(true);
  }

  return new Promise((resolve) => {
    const timer = window.setTimeout(() => {
      stream.removeEventListener("addtrack", onAddTrack);
      resolve(stream.getAudioTracks().length > 0);
    }, timeoutMs);

    function onAddTrack(event: MediaStreamTrackEvent) {
      if (event.track.kind === "audio") {
        window.clearTimeout(timer);
        stream.removeEventListener("addtrack", onAddTrack);
        resolve(true);
      }
    }

    stream.addEventListener("addtrack", onAddTrack);
  });
}

function muteVideoTracks(stream: MediaStream) {
  stream.getVideoTracks().forEach((track) => {
    track.enabled = false;
  });
}

async function requestDisplayMedia(options: DisplayMediaWithSystemAudio): Promise<MediaStream> {
  return navigator.mediaDevices.getDisplayMedia(options);
}

async function tryCaptureSystemAudio(): Promise<MediaStream | null> {
  const attempts: DisplayMediaWithSystemAudio[] = [
    {
      video: {
        width: { ideal: 320 },
        height: { ideal: 240 },
        frameRate: { ideal: 1, max: 5 },
      },
      audio: true,
      systemAudio: "include",
      monitorTypeSurfaces: "include",
      selfBrowserSurface: "exclude",
    },
    {
      video: true,
      audio: true,
    },
    {
      video: {
        width: { ideal: 320 },
        height: { ideal: 240 },
        frameRate: { ideal: 1, max: 5 },
      },
      audio: {
        echoCancellation: false,
        noiseSuppression: false,
        autoGainControl: false,
      },
    },
  ];

  for (const options of attempts) {
    try {
      const stream = await requestDisplayMedia(options);
      const hasAudio = await waitForAudioTrack(stream);
      if (hasAudio) {
        muteVideoTracks(stream);
        return stream;
      }
      stream.getTracks().forEach((track) => track.stop());
    } catch {
      // try next capture shape
    }
  }

  return null;
}

export function isMacOsTauri(): boolean {
  return navigator.userAgent.includes("Macintosh") && "__TAURI_INTERNALS__" in window;
}

export function isTauriDesktop(): boolean {
  return "__TAURI_INTERNALS__" in window;
}

/** getDisplayMedia exists (may still lack audio on macOS WebKit). */
export function hasDisplayMediaApi(): boolean {
  return typeof navigator.mediaDevices?.getDisplayMedia === "function";
}

/** System/call audio is viable on this platform. */
export function isSystemAudioSupportedOnPlatform(): boolean {
  if (isMacOsTauri()) return true;
  return hasDisplayMediaApi();
}

export function defaultAudioInputMode(): "mic" | "system" {
  if (isMacOsTauri()) return "system";
  return "mic";
}

export function macOsSystemAudioHelpText(): string {
  if (isMacOsTauri()) return MACOS_NATIVE_SYSTEM_AUDIO_HELP;
  return MACOS_WEBKIT_SYSTEM_AUDIO_HELP;
}

export function normalizeAudioInput(input: "mic" | "system" | "both"): "mic" | "system" | "both" {
  if (!isSystemAudioSupportedOnPlatform() && (input === "system" || input === "both")) {
    return "mic";
  }
  return input;
}

export type SystemAudioSource =
  | { kind: "native" }
  | { kind: "display-media"; stream: MediaStream };

export async function requestSystemAudioSource(): Promise<SystemAudioSource> {
  if (isMacOsTauri()) {
    return { kind: "native" };
  }

  if (!hasDisplayMediaApi()) {
    throw new Error("System audio capture is not supported in this environment.");
  }

  const stream = await tryCaptureSystemAudio();
  if (stream) {
    return { kind: "display-media", stream };
  }

  throw new Error(
    `${MACOS_WEBKIT_SYSTEM_AUDIO_HELP} If you tried screen share, confirm LockedIn Copilot is allowed under System Settings → Privacy & Security → Screen & System Audio Recording.`,
  );
}

/** Legacy helper for code paths that still expect a MediaStream. */
export async function requestSystemAudioStream(): Promise<MediaStream> {
  const source = await requestSystemAudioSource();
  if (source.kind === "native") {
    throw new Error("Use requestSystemAudioSource() for native macOS system audio capture.");
  }
  return source.stream;
}

export function formatSystemAudioError(err: unknown): string {
  const message = err instanceof Error ? err.message : "System audio capture failed";
  if (
    message.includes("development binary") ||
    message.includes("Screen & System Audio Recording") ||
    message.includes("exact app")
  ) {
    return message;
  }
  if (message.toLowerCase().includes("user gesture")) {
    return "System audio must be started by clicking Start coaching. Try again with that button.";
  }
  if (message.toLowerCase().includes("not allowed") || message.toLowerCase().includes("permission")) {
    if (isMacOsTauri()) {
      return "Screen Recording access denied. Open System Settings → Privacy & Security → Screen Recording, allow LockedIn Copilot, then restart the app.";
    }
    return "Screen recording access denied. Open System Settings → Privacy & Security → Screen & System Audio Recording, allow LockedIn Copilot, then restart the app.";
  }
  return message;
}
