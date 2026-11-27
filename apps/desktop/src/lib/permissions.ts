export type PermissionState = "unknown" | "granted" | "denied" | "unsupported";

export async function requestMicrophonePermission(): Promise<PermissionState> {
  if (!navigator.mediaDevices?.getUserMedia) {
    return "unsupported";
  }

  try {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    stream.getTracks().forEach((track) => track.stop());
    return "granted";
  } catch {
    return "denied";
  }
}

export async function verifyMicrophoneWorks(): Promise<{ ok: boolean; message: string }> {
  if (!navigator.mediaDevices?.getUserMedia) {
    return { ok: false, message: "Microphone is not available in this environment." };
  }

  let stream: MediaStream | null = null;
  let context: AudioContext | null = null;

  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    const track = stream.getAudioTracks()[0];
    if (!track || track.readyState !== "live") {
      return {
        ok: false,
        message: "Microphone track is not active. Check System Settings → Privacy & Security → Microphone.",
      };
    }

    context = new AudioContext();
    const source = context.createMediaStreamSource(stream);
    const analyser = context.createAnalyser();
    analyser.fftSize = 256;
    source.connect(analyser);
    const data = new Uint8Array(analyser.frequencyBinCount);

    let peak = 0;
    const startedAt = Date.now();
    while (Date.now() - startedAt < 1000) {
      analyser.getByteFrequencyData(data);
      const avg = data.reduce((sum, value) => sum + value, 0) / data.length;
      peak = Math.max(peak, avg);
      await new Promise((resolve) => setTimeout(resolve, 100));
    }

    if (peak < 2) {
      return {
        ok: false,
        message:
          "Microphone access granted but no audio detected. Check your input device in System Settings → Sound → Input, then try again.",
      };
    }

    return {
      ok: true,
      message: "Microphone is working. LockedIn Copilot should appear in System Settings → Privacy & Security → Microphone.",
    };
  } catch {
    return {
      ok: false,
      message:
        "Microphone access denied. Open System Settings → Privacy & Security → Microphone, allow LockedIn Copilot, then restart the app.",
    };
  } finally {
    stream?.getTracks().forEach((t) => t.stop());
    if (context) {
      void context.close().catch(() => undefined);
    }
  }
}
