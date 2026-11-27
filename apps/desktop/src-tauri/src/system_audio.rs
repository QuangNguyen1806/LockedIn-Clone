use std::sync::Mutex;

use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct SystemAudioState {
    running: bool,
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Duration;

    use base64::{engine::general_purpose::STANDARD, Engine};
    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{define_class, extern_methods, AnyThread};
    use objc2_core_audio_types::{AudioBuffer, AudioStreamBasicDescription};
    use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer};
    use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCWindow,
        SCStreamOutput, SCStreamOutputType,
    };
    use tauri::{AppHandle, Emitter};

    use super::SystemAudioState;

    static STREAM: AtomicPtr<SCStream> = AtomicPtr::new(ptr::null_mut());
    static APP_HANDLE: StdMutex<Option<AppHandle>> = StdMutex::new(None);
    static PENDING: StdMutex<PendingPcm> = StdMutex::new(PendingPcm::new());

    const TARGET_CHUNK_SAMPLES: usize = 16_000 * 160 / 1000;
    const LINEAR_PCM: u32 = 0x6c70_636d;
    const FLAG_FLOAT: u32 = 1;
    const FLAG_BIG_ENDIAN: u32 = 2;
    const FLAG_SIGNED_INT: u32 = 4;
    const FLAG_NON_INTERLEAVED: u32 = 1 << 5;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    #[repr(C)]
    struct AudioBufferList8 {
        m_number_buffers: u32,
        m_buffers: [AudioBuffer; 8],
    }

    struct PendingPcm {
        samples: Vec<i16>,
        sum_sq: f64,
    }

    impl PendingPcm {
        const fn new() -> Self {
            Self {
                samples: Vec::new(),
                sum_sq: 0.0,
            }
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "LockedInAudioOutput"]
        struct AudioOutput;

        unsafe impl NSObjectProtocol for AudioOutput {}

        unsafe impl SCStreamOutput for AudioOutput {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn stream_didOutputSampleBuffer_ofType(
                &self,
                _stream: &SCStream,
                sample_buffer: &CMSampleBuffer,
                r#type: SCStreamOutputType,
            ) {
                if r#type != SCStreamOutputType::Audio {
                    return;
                }
                process_audio_sample(sample_buffer);
            }
        }
    );

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "LockedInScreenOutput"]
        struct ScreenOutput;

        unsafe impl NSObjectProtocol for ScreenOutput {}

        unsafe impl SCStreamOutput for ScreenOutput {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn stream_didOutputSampleBuffer_ofType(
                &self,
                _stream: &SCStream,
                _sample_buffer: &CMSampleBuffer,
                _type: SCStreamOutputType,
            ) {
            }
        }
    );

    impl AudioOutput {
        extern_methods!(
            #[unsafe(method(new))]
            fn new() -> Retained<Self>;
        );
    }

    impl ScreenOutput {
        extern_methods!(
            #[unsafe(method(new))]
            fn new() -> Retained<Self>;
        );
    }

    pub(super) fn wrap_wav(pcm: &[i16], sample_rate: u32) -> Vec<u8> {
        let data_size = (pcm.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for sample in pcm {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    fn emit_chunk(app: &AppHandle, wav: Vec<u8>, level: f32) {
        if wav.len() <= 44 {
            return;
        }
        let payload = serde_json::json!({
            "data": STANDARD.encode(wav),
            "encoding": "wav",
            "sampleRate": 16000,
            "level": level,
        });
        let _ = app.emit("system_audio_chunk", payload);
    }

    fn running_executable() -> String {
        std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "this app".to_string())
    }

    fn screen_capture_denied_message() -> String {
        let exe = running_executable();
        if exe.contains("/target/") {
            format!(
                "macOS denied screen capture for the development binary ({exe}). The toggle for LockedIn Copilot.app does not cover `npm run dev` — System Settings grants one exact app path. Quit this process, start it again, and allow the new prompt (the entry may be named lockedin-desktop). Or use the installed app from Applications, which is the one already toggled on. Then fully quit and reopen so the grant applies."
            )
        } else {
            format!(
                "macOS denied Screen & System Audio Recording for {exe}. Turn LockedIn Copilot off and back on in System Settings → Privacy & Security → Screen & System Audio Recording, then quit the app completely (⌘Q) and reopen it. macOS does not apply this permission until the process restarts."
            )
        }
    }

    fn ensure_screen_capture_access() -> Result<(), String> {
        if unsafe { CGPreflightScreenCaptureAccess() } {
            return Ok(());
        }
        let granted = unsafe { CGRequestScreenCaptureAccess() };
        if granted {
            return Ok(());
        }
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
            .spawn();
        Err(screen_capture_denied_message())
    }

    fn read_sample(bytes: &[u8], is_float: bool, bits: u32) -> f32 {
        if is_float && bits == 32 && bytes.len() >= 4 {
            return f32::from_le_bytes(bytes[..4].try_into().unwrap()).clamp(-1.0, 1.0);
        }
        if bits == 16 && bytes.len() >= 2 {
            return (i16::from_le_bytes(bytes[..2].try_into().unwrap()) as f32 / 32768.0).clamp(-1.0, 1.0);
        }
        if bits == 32 && bytes.len() >= 4 {
            return (i32::from_le_bytes(bytes[..4].try_into().unwrap()) as f32 / 2_147_483_648.0)
                .clamp(-1.0, 1.0);
        }
        0.0
    }

    pub(super) fn planar_from_pcm_bytes(
        data: &[u8],
        channels: usize,
        is_float: bool,
        bits: u32,
        interleaved: bool,
    ) -> Vec<Vec<f32>> {
        let channels = channels.max(1);
        let bytes_per_sample = (bits / 8) as usize;
        if bytes_per_sample == 0 || data.is_empty() {
            return Vec::new();
        }
        if !interleaved {
            let frames = data.len() / bytes_per_sample;
            let mut plane = Vec::with_capacity(frames);
            for frame in 0..frames {
                let offset = frame * bytes_per_sample;
                plane.push(read_sample(&data[offset..], is_float, bits));
            }
            return vec![plane];
        }
        let frame_bytes = bytes_per_sample * channels;
        if frame_bytes == 0 {
            return Vec::new();
        }
        let frames = data.len() / frame_bytes;
        let mut planes = vec![Vec::with_capacity(frames); channels];
        for frame in 0..frames {
            for channel in 0..channels {
                let offset = frame * frame_bytes + channel * bytes_per_sample;
                planes[channel].push(read_sample(&data[offset..], is_float, bits));
            }
        }
        planes
    }

    pub(super) fn mix_planar_f32_to_mono_16k(sample_rate: f64, channels: &[Vec<f32>]) -> Vec<i16> {
        if channels.is_empty() || sample_rate < 1.0 {
            return Vec::new();
        }
        let frames = channels.iter().map(|channel| channel.len()).min().unwrap_or(0);
        if frames == 0 {
            return Vec::new();
        }
        let ratio = sample_rate / 16_000.0;
        let out_len = ((frames as f64) / ratio).floor() as usize;
        let mut out = Vec::with_capacity(out_len);
        let channel_count = channels.len() as f32;
        for index in 0..out_len {
            let src = index as f64 * ratio;
            let left = src.floor() as usize;
            let right = (left + 1).min(frames - 1);
            let frac = (src - left as f64) as f32;
            let mut mixed = 0.0f32;
            for channel in channels {
                let start = channel[left];
                let end = channel[right];
                mixed += start + (end - start) * frac;
            }
            let sample = (mixed / channel_count).clamp(-1.0, 1.0);
            out.push((sample * 32767.0) as i16);
        }
        out
    }

    fn queue_pcm(samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let app = APP_HANDLE
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        let Some(app) = app else {
            return;
        };
        let mut pending = match PENDING.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        for sample in samples {
            let normalized = *sample as f64 / 32767.0;
            pending.sum_sq += normalized * normalized;
            pending.samples.push(*sample);
        }
        if pending.samples.len() < TARGET_CHUNK_SAMPLES {
            return;
        }
        let pcm = std::mem::take(&mut pending.samples);
        let sum_sq = pending.sum_sq;
        pending.sum_sq = 0.0;
        drop(pending);
        let level = ((sum_sq / pcm.len() as f64).sqrt() * 100.0) as f32;
        emit_chunk(&app, wrap_wav(&pcm, 16_000), level);
    }

    fn flush_pending() {
        let app = APP_HANDLE
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        let Ok(mut pending) = PENDING.lock() else {
            return;
        };
        if pending.samples.is_empty() {
            return;
        }
        let pcm = std::mem::take(&mut pending.samples);
        let sum_sq = pending.sum_sq;
        pending.sum_sq = 0.0;
        drop(pending);
        let Some(app) = app else {
            return;
        };
        let level = ((sum_sq / pcm.len().max(1) as f64).sqrt() * 100.0) as f32;
        emit_chunk(&app, wrap_wav(&pcm, 16_000), level);
    }

    fn clear_pending() {
        if let Ok(mut pending) = PENDING.lock() {
            pending.samples.clear();
            pending.sum_sq = 0.0;
        }
    }

    const fn empty_audio_buffer() -> AudioBuffer {
        AudioBuffer {
            mNumberChannels: 0,
            mDataByteSize: 0,
            mData: ptr::null_mut(),
        }
    }

    fn audio_bytes(buffer: &AudioBuffer) -> Option<&[u8]> {
        if buffer.mData.is_null() || buffer.mDataByteSize == 0 {
            return None;
        }
        Some(unsafe {
            std::slice::from_raw_parts(buffer.mData as *const u8, buffer.mDataByteSize as usize)
        })
    }

    fn mono_from_sample(sample_buffer: &CMSampleBuffer) -> Vec<i16> {
        let Some(format) = (unsafe { sample_buffer.format_description() }) else {
            return Vec::new();
        };
        let asbd_ptr = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&format) };
        if asbd_ptr.is_null() {
            return Vec::new();
        }
        let asbd: AudioStreamBasicDescription = unsafe { *asbd_ptr };
        if asbd.mFormatID != LINEAR_PCM || asbd.mFormatFlags & FLAG_BIG_ENDIAN != 0 {
            return Vec::new();
        }

        let mut block_buffer = ptr::null_mut();
        let mut audio_list = AudioBufferList8 {
            m_number_buffers: 0,
            m_buffers: [empty_audio_buffer(); 8],
        };
        let status = unsafe {
            sample_buffer.audio_buffer_list_with_retained_block_buffer(
                ptr::null_mut(),
                &mut audio_list as *mut AudioBufferList8 as *mut _,
                std::mem::size_of::<AudioBufferList8>(),
                None,
                None,
                0,
                &mut block_buffer,
            )
        };
        if status != 0 || audio_list.m_number_buffers == 0 {
            return Vec::new();
        }

        let count = (audio_list.m_number_buffers as usize).min(8);
        let is_float = asbd.mFormatFlags & FLAG_FLOAT != 0;
        let signed_int = asbd.mFormatFlags & FLAG_SIGNED_INT != 0;
        if !is_float && !signed_int && asbd.mBitsPerChannel > 8 {
            return Vec::new();
        }
        let non_interleaved = asbd.mFormatFlags & FLAG_NON_INTERLEAVED != 0;
        let channels = asbd.mChannelsPerFrame.max(1) as usize;
        let mut planes = Vec::new();
        if non_interleaved {
            for buffer in audio_list.m_buffers.iter().take(count) {
                if let Some(bytes) = audio_bytes(buffer) {
                    planes.extend(planar_from_pcm_bytes(
                        bytes,
                        1,
                        is_float,
                        asbd.mBitsPerChannel,
                        false,
                    ));
                }
            }
        } else if let Some(bytes) = audio_bytes(&audio_list.m_buffers[0]) {
            planes = planar_from_pcm_bytes(bytes, channels, is_float, asbd.mBitsPerChannel, true);
        }
        mix_planar_f32_to_mono_16k(asbd.mSampleRate, &planes)
    }

    fn process_audio_sample(sample_buffer: &CMSampleBuffer) {
        let _ = unsafe { sample_buffer.make_data_ready() };
        queue_pcm(&mono_from_sample(sample_buffer));
    }

    fn start_capture() -> Result<(), String> {
        let result: Arc<StdMutex<Option<Result<(), String>>>> = Arc::new(StdMutex::new(None));
        let result_clone = Arc::clone(&result);

        let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            if !error.is_null() {
                let message = unsafe { (*error).localizedDescription().to_string() };
                *result_clone.lock().unwrap() = Some(Err(message));
                return;
            }
            if content.is_null() {
                *result_clone.lock().unwrap() = Some(Err("No shareable content for system audio.".into()));
                return;
            }

            let content = unsafe { Retained::retain(content).unwrap() };
            let displays = unsafe { content.displays() };
            if displays.count() == 0 {
                *result_clone.lock().unwrap() = Some(Err("No display found.".into()));
                return;
            }

            let display = displays.objectAtIndex(0);
            let empty_windows = NSArray::<SCWindow>::new();
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &empty_windows,
                )
            };

            let config = unsafe {
                let cfg = SCStreamConfiguration::new();
                cfg.setWidth(2);
                cfg.setHeight(2);
                cfg.setCapturesAudio(true);
                cfg.setSampleRate(48_000);
                cfg.setChannelCount(2);
                cfg.setExcludesCurrentProcessAudio(true);
                cfg
            };

            let audio_output = AudioOutput::new();
            let screen_output = ScreenOutput::new();
            let stream = unsafe {
                SCStream::initWithFilter_configuration_delegate(
                    SCStream::alloc(),
                    &filter,
                    &config,
                    None,
                )
            };

            let queue = DispatchQueue::new(
                "com.lockedin.system-audio",
                dispatch2::DispatchQueueAttr::SERIAL,
            );
            let audio_protocol: Retained<ProtocolObject<dyn SCStreamOutput>> =
                ProtocolObject::from_retained(audio_output);
            let screen_protocol: Retained<ProtocolObject<dyn SCStreamOutput>> =
                ProtocolObject::from_retained(screen_output);

            if let Err(err) = unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    &audio_protocol,
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
            } {
                *result_clone.lock().unwrap() = Some(Err(err.localizedDescription().to_string()));
                return;
            }

            if let Err(err) = unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    &screen_protocol,
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
            } {
                *result_clone.lock().unwrap() = Some(Err(err.localizedDescription().to_string()));
                return;
            }

            let raw = Retained::into_raw(stream.clone());
            STREAM.store(raw, Ordering::SeqCst);

            let result_start = Arc::clone(&result_clone);
            let start_block = RcBlock::new(move |start_error: *mut NSError| {
                if !start_error.is_null() {
                    let message = unsafe { (*start_error).localizedDescription().to_string() };
                    clear_stream();
                    *result_start.lock().unwrap() = Some(Err(message));
                    return;
                }
                *result_start.lock().unwrap() = Some(Ok(()));
            });

            unsafe {
                stream.startCaptureWithCompletionHandler(Some(&start_block));
            }
        });

        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                false,
                true,
                &block,
            );
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(done) = result.lock().unwrap().clone() {
                return done;
            }
            if std::time::Instant::now() >= deadline {
                return Err("Timed out starting system audio capture.".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn clear_stream() {
        let raw = STREAM.swap(ptr::null_mut(), Ordering::SeqCst);
        if !raw.is_null() {
            let _ = unsafe { Retained::from_raw(raw) };
        }
    }

    pub fn start(app: AppHandle) -> Result<(), String> {
        if !STREAM.load(Ordering::SeqCst).is_null() {
            return Ok(());
        }

        if let Ok(mut guard) = APP_HANDLE.lock() {
            *guard = Some(app.clone());
        }
        clear_pending();

        if let Err(err) = ensure_screen_capture_access() {
            if let Ok(mut guard) = APP_HANDLE.lock() {
                *guard = None;
            }
            return Err(err);
        }

        start_capture().map_err(|err| {
            if let Ok(mut guard) = APP_HANDLE.lock() {
                *guard = None;
            }
            let lowered = err.to_lowercase();
            if lowered.contains("declin")
                || lowered.contains("tcc")
                || lowered.contains("not authorized")
                || lowered.contains("permission")
            {
                format!("{err} {}", screen_capture_denied_message())
            } else {
                err
            }
        })?;

        Ok(())
    }

    pub fn stop() -> Result<(), String> {
        flush_pending();
        let raw = STREAM.swap(ptr::null_mut(), Ordering::SeqCst);
        if raw.is_null() {
            return Ok(());
        }

        let Some(stream) = (unsafe { Retained::from_raw(raw) }) else {
            return Ok(());
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let stop_block = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe {
            stream.stopCaptureWithCompletionHandler(Some(&stop_block));
        }
        let _ = rx.recv_timeout(Duration::from_secs(5));
        drop(stream);

        if let Ok(mut guard) = APP_HANDLE.lock() {
            *guard = None;
        }
        clear_pending();
        Ok(())
    }

    pub fn set_state_running(state: &std::sync::Mutex<SystemAudioState>, running: bool) {
        if let Ok(mut guard) = state.lock() {
            guard.running = running;
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod macos {
    use std::sync::Mutex;

    use super::SystemAudioState;
    use tauri::AppHandle;

    pub fn start(_app: AppHandle) -> Result<(), String> {
        Err("Native system audio capture is only available on macOS.".into())
    }

    pub fn stop() -> Result<(), String> {
        Ok(())
    }

    pub fn set_state_running(state: &Mutex<SystemAudioState>, running: bool) {
        if let Ok(mut guard) = state.lock() {
            guard.running = running;
        }
    }
}

#[tauri::command]
pub async fn start_system_audio_capture(
    app: AppHandle,
    state: State<'_, Mutex<SystemAudioState>>,
) -> Result<(), String> {
    let app_for_start = app.clone();
    tauri::async_runtime::spawn_blocking(move || macos::start(app_for_start))
        .await
        .map_err(|err| format!("System audio thread failed: {err}"))??;
    macos::set_state_running(state.inner(), true);
    let _ = app.emit("system_audio_started", ());
    Ok(())
}

#[tauri::command]
pub async fn stop_system_audio_capture(state: State<'_, Mutex<SystemAudioState>>) -> Result<(), String> {
    macos::stop()?;
    macos::set_state_running(state.inner(), false);
    Ok(())
}

pub fn shutdown() {
    let _ = macos::stop();
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::macos;

    #[test]
    fn wrap_wav_has_single_header_and_expected_rate() {
        let pcm: Vec<i16> = (0..3200).map(|i| ((i as f32 * 0.01).sin() * 16000.0) as i16).collect();
        let wav = macos::wrap_wav(&pcm, 16_000);
        assert!(wav.len() > 4096);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(data_size, pcm.len() * 2);
        assert_eq!(wav.len(), 44 + data_size);
    }

    #[test]
    fn merged_pcm_from_multiple_wavs_matches_concatenation() {
        let pcm_a: Vec<i16> = vec![100; 800];
        let pcm_b: Vec<i16> = vec![-200; 800];
        let wav_a = macos::wrap_wav(&pcm_a, 16_000);
        let wav_b = macos::wrap_wav(&pcm_b, 16_000);
        let mut merged_pcm = pcm_a;
        merged_pcm.extend_from_slice(&pcm_b);
        let merged_wav = macos::wrap_wav(&merged_pcm, 16_000);

        let extract = |wav: &[u8]| wav[44..].to_vec();
        let mut concat = extract(&wav_a);
        concat.extend_from_slice(&extract(&wav_b));
        assert_eq!(extract(&merged_wav), concat);
    }

    #[test]
    fn stereo_48k_float_downmixes_to_mono_16k() {
        let mut bytes = Vec::new();
        for _ in 0..480 {
            bytes.extend_from_slice(&0.5f32.to_le_bytes());
            bytes.extend_from_slice(&0.5f32.to_le_bytes());
        }
        let planes = macos::planar_from_pcm_bytes(&bytes, 2, true, 32, true);
        let mono = macos::mix_planar_f32_to_mono_16k(48_000.0, &planes);
        assert_eq!(mono.len(), 160);
        assert!(mono.iter().all(|sample| (*sample - 16383).abs() <= 2));
    }
}
