# LockedIn Copilot

A local interview and meeting copilot. It listens to a call, transcribes the interviewer, and shows a suggested answer in a floating overlay you can click through.

This is a self-hosted clone of that workflow, not the LockedIn AI product. Compared with [Natively](https://github.com/natively-ai-assistant/natively-cluely-ai-assistant) (the source-available Cluely-style assistant), the useful parts of the same loop are here: system audio for the other person, a separate microphone path for you, a click-through overlay, and coaching grounded in your resume and job description. Natively does on-device speech-to-text and a Core Audio tap. This app uses ScreenCaptureKit on macOS and Gemini or Deepgram for speech-to-text.

## What it does

1. You start a coaching session from the desktop app.
2. On macOS, ScreenCaptureKit records system audio (the interviewer) without a virtual audio driver.
3. Speech is grouped into one utterance, sent to the API, and transcribed.
4. If the line looks like a question, the API streams a first-person answer into the overlay.
5. Your microphone can be added as a second channel so your own voice is not treated as the interviewer.
6. Ending a session queues a summary. Optional profile setting deletes the transcript after that summary runs.

## Layout

| Path | Role |
| --- | --- |
| `apps/desktop` | Tauri + React app: login, sessions, live coach, overlay |
| `apps/web` | Optional Next.js dashboard. The desktop app is the UI to use |
| `services/api` | FastAPI REST API and the coaching WebSocket |
| `services/worker` | Summaries and document parsing |
| `packages/shared` | Shared TypeScript schemas and prompt templates |

## Requirements

- macOS 13 or newer for system-audio capture. Microphone-only mode works without it.
- Node.js 20+
- Python 3.12
- A Gemini key, a Deepgram key, or mock mode

```bash
cp .env.example .env
```

Set one of:

- `GEMINI_API_KEY` for coaching and speech-to-text
- `DEEPGRAM_API_KEY` if you want Deepgram speech-to-text instead
- `USE_MOCK_AI=true` to run with no keys (the mock transcriber returns sample questions)

## Run it

```bash
npm install
npm run dev
```

That starts the API, the worker, and the desktop app.

Install a double-clickable macOS app:

```bash
npm run install:mac
```

The installed app starts the API and worker when it opens and stops them on quit. If you already run the API yourself, set `LOCKEDIN_BACKEND_AUTOSTART=0`.

## macOS permissions

Call audio needs **Screen & System Audio Recording**. Your voice needs **Microphone**. They are separate.

The error `The user declined TCCs for application, window, display capture` is a local permission denial for the process that is running. It is not an API or model failure.

macOS binds that grant to one exact app path:

- The app in Applications (`LockedIn Copilot`) and `npm run dev` (a binary under `src-tauri/target`) are different apps.
- Turning the switch on for LockedIn Copilot does nothing for the dev binary, and the reverse is also true.
- After you allow the app you are actually running, quit it completely (⌘Q, not just close the window) and open it again. macOS does not apply Screen Recording until that process restarts.

If the switch is already on and capture still fails, turn it off, turn it back on, then quit and reopen.

Use earphones. System audio is whatever the Mac is playing. Laptop speakers let the interviewer hear the room, and they also fold your own playback back into the interviewer transcript.

## Audio behavior

ScreenCaptureKit delivers very short float buffers, often well under 4 KB. Those used to be discarded, so a session could look connected and still hear nothing. Capture now:

- reads the real sample format instead of assuming stereo float at 48 kHz
- mixes to mono 16 kHz
- batches about 160 ms before sending a chunk to the UI
- merges those chunks into one WAV when the speaker pauses, then sends that single file to speech-to-text

The frontend speech threshold for call audio is lower than the microphone threshold, because system audio is already isolated and usually quieter.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| ⌘⇧L | Toggle overlay click-through (Locked / Interactive) |
| ⌘⇧I | Force Interactive |
| ⌘⇧W | Hide the main window and overlay |
| ⌘⇧M | Treat the last heard line as a question |
| ⌘⇧D | Toggle debug metrics on Live Coach |
| ⌘Q | Quit |
| Escape on the overlay | Hide the overlay. The session keeps running |

Closing the window hides to the tray. The tray icon shows or hides the app.

## Coaching

- **Presets → Start coaching**, or **New Session → Create & start coaching**, opens the overlay directly.
- **Call audio (system)** is the right source for a live interview on the Mac app.
- **Call audio + microphone** keeps the interviewer on system audio and your voice on the mic.
- **Microphone** is the fallback when you cannot grant Screen Recording. Speak the question into the mic.
- Locked mode passes clicks through to the call. Interactive mode lets you drag the overlay; releasing it snaps to the nearest corner.

## Tests

```bash
node scripts/simulate-native-audio.mjs
cd apps/desktop/src-tauri && cargo test --lib
cd apps/desktop && npm run build
```

`scripts/simulate-native-audio.mjs` checks that speech and silence levels separate, and that an utterance is one WAV rather than several WAV headers glued together.

Manual checks for the overlay, reconnect, and practice flow are in [docs/desktop-qa.md](docs/desktop-qa.md).

## Limits

- System audio capture is implemented for macOS. Other platforms fall back to screen-share audio or the microphone.
- Speech-to-text is request/response on each finished utterance, not a streaming socket, so the first token waits on that round trip.
- Stealth features from commercial copilots (blank process name, hidden from the app switcher, remote control) are not implemented.
- A release build needs several gigabytes free. `No space left on device` during `npm run install:mac` is a disk problem. Remove `apps/desktop/src-tauri/target` and retry.
