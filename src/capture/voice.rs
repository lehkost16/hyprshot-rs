//! Offline voice quick-note workflow (`slate voice`) backed by `tinyasr`.

use anyhow::{Context, Result, bail};
use notify_rust::Notification;
use slate_capture::{
    VOICE_PILL_HEIGHT, VOICE_PILL_WIDTH, VoiceAction, VoicePhase, VoicePillOptions, VoicePillState,
};
use slate_ui::asr::{self, AsrLanguage, TranscriptAccumulator};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::config::Config;

static EXTERNAL_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_voice_stop_signal(_sig: libc::c_int) {
    EXTERNAL_STOP_REQUESTED.store(true, Ordering::SeqCst);
}

#[derive(Debug, Clone, Copy)]
pub struct VoiceRunOptions {
    pub lang: Option<AsrLanguage>,
    pub target: Option<VoiceAction>,
    pub print_stdout: bool,
}

fn resolve_default_action(cli_target: Option<VoiceAction>, config: &Config) -> VoiceAction {
    if let Some(action) = cli_target {
        return action;
    }
    match config
        .voice
        .default_target
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "copy" | "clipboard" => VoiceAction::CopyOnly,
        "pin" => VoiceAction::PinCard,
        _ => VoiceAction::SaveToNote,
    }
}

/// Signals an already-running `slate voice` instance to finalize and save, returning `true` if one was active.
fn try_toggle_running_voice() -> bool {
    let Some(pid) = crate::capture::session::singleton_pid("voice.json") else {
        return false;
    };
    #[cfg(unix)]
    {
        if let Ok(pid_i32) = i32::try_from(pid) {
            let rc = unsafe { libc::kill(pid_i32, libc::SIGUSR1) };
            return rc == 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        crate::capture::session::try_stop_singleton("voice.json").unwrap_or(false)
    }
}

pub fn run_voice_quick_note(opts: VoiceRunOptions, debug: bool, config: &Config) -> Result<()> {
    if try_toggle_running_voice() {
        return Ok(());
    }

    let _guard = crate::capture::session::register_current_singleton("voice.json").ok();
    EXTERNAL_STOP_REQUESTED.store(false, Ordering::SeqCst);

    #[cfg(unix)]
    unsafe {
        libc::signal(
            libc::SIGUSR1,
            handle_voice_stop_signal as *const () as libc::sighandler_t,
        );
    }

    let lang = opts
        .lang
        .unwrap_or_else(|| config.voice.resolved_language());
    let default_action = resolve_default_action(opts.target, config);
    let auto_download = config.voice.auto_download;

    let state = Arc::new(Mutex::new(VoicePillState::new(lang.short_label())));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let worker_state = state.clone();
    let worker_stop = stop_flag.clone();
    let worker_cancel = cancel_flag.clone();

    let worker = std::thread::Builder::new()
        .name("slate-voice-asr".into())
        .spawn(move || {
            run_voice_worker(
                lang,
                auto_download,
                debug,
                worker_state,
                worker_stop,
                worker_cancel,
            );
        })
        .context("无法启动语音识别线程")?;

    let (monitor_name, target_pos) = match crate::platform::compositor::focused_monitor() {
        Ok(mon) => {
            let x = ((mon.width as f32 - VOICE_PILL_WIDTH) * 0.5)
                .round()
                .max(12.0) as i32;
            let y = (mon.height as f32 - VOICE_PILL_HEIGHT - 56.0)
                .round()
                .max(24.0) as i32;
            (Some(mon.name), Some((x, y)))
        }
        Err(_) => (None, Some((24, 24))),
    };

    let poll_external_stop: Arc<dyn Fn() -> bool + Send + Sync> =
        Arc::new(|| EXTERNAL_STOP_REQUESTED.swap(false, Ordering::SeqCst));

    slate_capture::run_voice_pill(VoicePillOptions {
        monitor: monitor_name,
        target_pos,
        default_action,
        state: state.clone(),
        stop_flag: stop_flag.clone(),
        cancel_flag: cancel_flag.clone(),
        poll_external_stop: Some(poll_external_stop),
    })?;

    // Ensure background worker exits cleanly if the window was closed externally.
    if state.lock().ok().and_then(|g| g.selected_action).is_none() {
        cancel_flag.store(true, Ordering::SeqCst);
    }
    stop_flag.store(true, Ordering::SeqCst);
    let _ = worker.join();

    let (action, final_text) = state
        .lock()
        .map(|g| {
            let action = g.selected_action.unwrap_or(VoiceAction::Cancel);
            let text = g.final_text.clone().unwrap_or_else(|| {
                let c = g.committed.trim();
                let p = g.partial.trim();
                if c.is_empty() {
                    p.to_string()
                } else if p.is_empty() {
                    c.to_string()
                } else {
                    format!("{c}{p}")
                }
            });
            (action, text)
        })
        .unwrap_or((VoiceAction::Cancel, String::new()));

    if action == VoiceAction::Cancel {
        return Ok(());
    }

    let cleaned = final_text.trim();
    if cleaned.is_empty() {
        if config.capture.notification && !opts.print_stdout {
            let _ = Notification::new()
                .summary("未识别到语音内容")
                .body("本次速记没有检测到有效语音")
                .timeout(config.capture.notification_timeout as i32)
                .appname("Slate")
                .show();
        }
        return Ok(());
    }

    if opts.print_stdout {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{cleaned}");
        let _ = out.flush();
    }

    if let Err(err) = slate_ui::clipboard::copy_text_to_clipboard(cleaned)
        && debug
    {
        eprintln!("Warning: failed to copy voice transcript: {err}");
    }

    let preview = slate_ui::ocr::truncate_preview(cleaned, 90);
    let notify = |summary: &str| {
        if config.capture.notification && !opts.print_stdout {
            let _ = Notification::new()
                .summary(summary)
                .body(&preview)
                .timeout(config.capture.notification_timeout as i32)
                .appname("Slate")
                .show();
        }
    };

    match action {
        VoiceAction::SaveToNote => {
            if !slate_core::send_note_ipc(&slate_core::NoteIpcCommand::Append {
                text: cleaned.to_string(),
            }) {
                slate_core::append_sticky_workspace(cleaned);
                let _ = crate::capture::spawn_sticky_note_daemon_public(debug);
            }
            notify("语音速记已存入便贴");
        }
        VoiceAction::PinCard => {
            let _ = crate::capture::spawn_detached_self_public(&["pin", "--text", cleaned], debug);
            notify("语音速记已贴出浮卡");
        }
        VoiceAction::CopyOnly => {
            notify("语音速记已复制");
        }
        VoiceAction::Cancel => {}
    }

    Ok(())
}

fn set_phase(state: &Arc<Mutex<VoicePillState>>, phase: VoicePhase) {
    if let Ok(mut guard) = state.lock() {
        guard.phase = phase;
    }
}

fn set_error(state: &Arc<Mutex<VoicePillState>>, msg: String) {
    if let Ok(mut guard) = state.lock() {
        guard.phase = VoicePhase::Error(msg);
    }
}

fn run_voice_worker(
    lang: AsrLanguage,
    auto_download: bool,
    debug: bool,
    state: Arc<Mutex<VoicePillState>>,
    stop_flag: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
) {
    let paths = match asr::ensure_models(lang, auto_download, |msg| {
        set_phase(&state, VoicePhase::Preparing(msg.to_string()));
    }) {
        Ok(p) => p,
        Err(err) => {
            set_error(&state, format!("{err}"));
            return;
        }
    };

    if cancel_flag.load(Ordering::Relaxed) {
        return;
    }

    set_phase(&state, VoicePhase::Preparing("加载语音模型…".to_string()));
    let models = match asr::load_models(&paths) {
        Ok(m) => m,
        Err(err) => {
            set_error(&state, format!("{err}"));
            return;
        }
    };

    if cancel_flag.load(Ordering::Relaxed) {
        return;
    }

    let mut session = asr::create_session(&models, lang);
    let mut acc = TranscriptAccumulator::default();

    #[cfg(target_os = "linux")]
    let capture_res = capture_linux_microphone(
        debug,
        stop_flag.clone(),
        |chunk, rms| {
            let events = session.push(chunk);
            let changed = acc.apply(events);
            if let Ok(mut guard) = state.lock() {
                guard.audio_level = guard.audio_level * 0.45 + (rms * 6.5).clamp(0.0, 1.0) * 0.55;
                if changed {
                    let snap = acc.snapshot();
                    guard.committed = snap.committed;
                    guard.partial = snap.partial;
                }
            }
        },
        || {
            set_phase(&state, VoicePhase::Listening);
        },
    );

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let capture_res = capture_cpal_microphone(
        debug,
        stop_flag.clone(),
        |chunk, rms| {
            let events = session.push(chunk);
            let changed = acc.apply(events);
            if let Ok(mut guard) = state.lock() {
                guard.audio_level = guard.audio_level * 0.45 + (rms * 6.5).clamp(0.0, 1.0) * 0.55;
                if changed {
                    let snap = acc.snapshot();
                    guard.committed = snap.committed;
                    guard.partial = snap.partial;
                }
            }
        },
        || {
            set_phase(&state, VoicePhase::Listening);
        },
    );

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let capture_res: Result<()> = {
        let _ = (&debug, &stop_flag);
        bail!("当前平台暂未接入麦克风采集")
    };

    if let Err(err) = capture_res {
        if !cancel_flag.load(Ordering::Relaxed) {
            set_error(&state, format!("{err}"));
        }
        return;
    }

    if cancel_flag.load(Ordering::Relaxed) {
        return;
    }

    set_phase(&state, VoicePhase::Finalizing);
    let tail_events = session.finish();
    acc.apply(tail_events);
    let text = acc.finalize_text();

    if let Ok(mut guard) = state.lock() {
        guard.final_text = Some(text);
        guard.finished = true;
    }
}

#[cfg(target_os = "linux")]
fn default_microphone_source() -> String {
    std::process::Command::new("pactl")
        .arg("get-default-source")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty() && !s.ends_with(".monitor"))
        .unwrap_or_else(|| "default".to_string())
}

struct DcBlocker {
    prev_x: f32,
    prev_y: f32,
}

impl DcBlocker {
    fn new() -> Self {
        Self {
            prev_x: 0.0,
            prev_y: 0.0,
        }
    }

    fn process_in_place(&mut self, samples: &mut [f32]) {
        // 1-pole high-pass (~12 Hz at 16 kHz) removes analog mic DC offset before Silero VAD.
        const R: f32 = 0.995;
        for s in samples.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            let y = x - self.prev_x + R * self.prev_y;
            self.prev_x = x;
            self.prev_y = y;
            *s = y.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn downmix_interleaved<T: Copy>(data: &[T], channels: usize, to_f32: fn(T) -> f32) -> Vec<f32> {
    let ch = channels.max(1);
    let frames = data.len() / ch;
    let mut out = Vec::with_capacity(frames);
    let inv = 1.0 / ch as f32;
    for frame in data.chunks_exact(ch) {
        let mut sum = 0.0f32;
        for &s in frame {
            sum += to_f32(s);
        }
        out.push(sum * inv);
    }
    out
}

/// Streaming anti-aliased mono resampler (fractional boxcar integration for downsampling).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
struct MonoResampler {
    src_rate: u32,
    dst_rate: u32,
    step: f64,
    pos: f64,
    pending: Vec<f32>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl MonoResampler {
    fn new(src_rate: u32, dst_rate: u32) -> Self {
        let src = src_rate.max(1);
        let dst = dst_rate.max(1);
        Self {
            src_rate: src,
            dst_rate: dst,
            step: src as f64 / dst as f64,
            pos: 0.0,
            pending: Vec::new(),
        }
    }

    fn push_mono(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.src_rate == self.dst_rate {
            out.extend_from_slice(input);
            return;
        }
        self.pending.extend_from_slice(input);
        if self.step > 1.0 {
            while self.pos + self.step < self.pending.len() as f64 {
                let next = self.pos + self.step;
                let i0 = self.pos.floor() as usize;
                let f0 = (self.pos - i0 as f64) as f32;
                let i1 = next.floor() as usize;
                let f1 = (next - i1 as f64) as f32;
                let mut acc = -f0 * self.pending[i0];
                for &s in &self.pending[i0..i1] {
                    acc += s;
                }
                acc += f1 * self.pending[i1];
                out.push(acc / self.step as f32);
                self.pos = next;
            }
        } else {
            while self.pos + 1.0 < self.pending.len() as f64 {
                let i0 = self.pos.floor() as usize;
                let frac = (self.pos - i0 as f64) as f32;
                let s0 = self.pending[i0];
                let s1 = self.pending[i0 + 1];
                out.push(s0 + (s1 - s0) * frac);
                self.pos += self.step;
            }
        }
        let drop_n = self.pos.floor() as usize;
        if drop_n > 0 {
            let drain_n = drop_n.min(self.pending.len());
            self.pending.drain(..drain_n);
            self.pos -= drain_n as f64;
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn format_cpal_error(err: &cpal::Error) -> String {
    match err.kind() {
        cpal::ErrorKind::PermissionDenied => "没有麦克风权限，请在系统设置中授权 Slate".to_string(),
        cpal::ErrorKind::DeviceNotAvailable => "麦克风设备已断开或不可用".to_string(),
        _ => format!("麦克风采集异常: {err}"),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn build_typed_cpal_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    tx: std::sync::mpsc::SyncSender<Vec<f32>>,
    err_fn: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait as _;

    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mono =
                    downmix_interleaved(data, channels, <f32 as cpal::Sample>::from_sample::<T>);
                if !mono.is_empty() {
                    // Non-blocking try_send keeps CoreAudio/WASAPI callbacks glitch-free.
                    let _ = tx.try_send(mono);
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| anyhow::anyhow!(format_cpal_error(&e)))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn capture_cpal_microphone(
    debug: bool,
    stop: Arc<AtomicBool>,
    mut on_chunk: impl FnMut(&[f32], f32),
    on_ready: impl FnOnce(),
) -> Result<()> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{ErrorKind, SampleFormat};
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use std::time::Duration;

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .context("未检测到可用麦克风输入设备")?;
    let supported = device
        .default_input_config()
        .map_err(|e| anyhow::anyhow!(format_cpal_error(&e)))?;
    let src_rate = supported.sample_rate();
    let channels = usize::from(supported.channels()).max(1);
    let sample_format = supported.sample_format();
    let stream_cfg = supported.into();

    let (tx, rx) = sync_channel::<Vec<f32>>(64);
    let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let stream_failed = Arc::new(AtomicBool::new(false));

    let err_slot_cb = err_slot.clone();
    let failed_cb = stream_failed.clone();
    let err_fn = move |err: cpal::Error| match err.kind() {
        ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {
            if debug {
                eprintln!("cpal input warning: {err}");
            }
        }
        _ => {
            if let Ok(mut guard) = err_slot_cb.lock()
                && guard.is_none()
            {
                *guard = Some(format_cpal_error(&err));
            }
            failed_cb.store(true, Ordering::Relaxed);
        }
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            build_typed_cpal_stream::<f32>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::F64 => {
            build_typed_cpal_stream::<f64>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::I16 => {
            build_typed_cpal_stream::<i16>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::I32 => {
            build_typed_cpal_stream::<i32>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::U16 => {
            build_typed_cpal_stream::<u16>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::I8 => {
            build_typed_cpal_stream::<i8>(&device, stream_cfg, channels, tx, err_fn)?
        }
        SampleFormat::U8 => {
            build_typed_cpal_stream::<u8>(&device, stream_cfg, channels, tx, err_fn)?
        }
        other => bail!("不支持的麦克风采样格式: {other}"),
    };

    stream
        .play()
        .map_err(|e| anyhow::anyhow!(format_cpal_error(&e)))?;
    on_ready();

    const CHUNK_SAMPLES: usize = 2_560;
    let mut resampler = MonoResampler::new(src_rate, asr::SAMPLE_RATE);
    let mut resampled_buf: Vec<f32> = Vec::with_capacity(CHUNK_SAMPLES * 2);
    let mut dc = DcBlocker::new();

    while !stop.load(Ordering::Relaxed) && !stream_failed.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(mono) => {
                resampler.push_mono(&mono, &mut resampled_buf);
                while resampled_buf.len() >= CHUNK_SAMPLES {
                    let mut chunk: Vec<f32> = resampled_buf.drain(..CHUNK_SAMPLES).collect();
                    dc.process_in_place(&mut chunk);
                    let energy: f32 = chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32;
                    on_chunk(&chunk, energy.sqrt());
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    drop(stream);
    if !stop.load(Ordering::Relaxed)
        && let Ok(mut guard) = err_slot.lock()
        && let Some(msg) = guard.take()
    {
        bail!("{msg}");
    }

    if !resampled_buf.is_empty() {
        dc.process_in_place(&mut resampled_buf);
        let energy: f32 =
            resampled_buf.iter().map(|s| s * s).sum::<f32>() / resampled_buf.len() as f32;
        on_chunk(&resampled_buf, energy.sqrt());
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn capture_linux_microphone(
    debug: bool,
    stop: Arc<AtomicBool>,
    mut on_chunk: impl FnMut(&[f32], f32),
    mut on_ready: impl FnMut(),
) -> Result<()> {
    let source = default_microphone_source();
    // Prefer `parec` (native PipeWire-Pulse / PulseAudio client) because ffmpeg's libavdevice
    // pulse demuxer can produce clipped/garbled samples on PipeWire s32le sources.
    match capture_linux_microphone_parec(&source, debug, stop.clone(), &mut on_chunk, &mut on_ready)
    {
        Ok(()) => return Ok(()),
        Err(err) if err.downcast_ref::<ParecMissing>().is_some() => {
            if debug {
                eprintln!("parec not found, falling back to libav pulse input");
            }
        }
        Err(err) => return Err(err),
    }

    capture_linux_microphone_libav(&source, debug, stop, on_chunk, on_ready)
}

#[cfg(target_os = "linux")]
#[derive(Debug)]
struct ParecMissing;

#[cfg(target_os = "linux")]
impl std::fmt::Display for ParecMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("parec unavailable")
    }
}

#[cfg(target_os = "linux")]
impl std::error::Error for ParecMissing {}

#[cfg(target_os = "linux")]
fn capture_linux_microphone_parec(
    source: &str,
    debug: bool,
    stop: Arc<AtomicBool>,
    on_chunk: &mut impl FnMut(&[f32], f32),
    on_ready: &mut impl FnMut(),
) -> Result<()> {
    use std::io::Read as _;
    use std::os::fd::AsRawFd as _;
    use std::process::{Command, Stdio};

    let mut child = match Command::new("parec")
        .args([
            "--raw",
            "--format=float32le",
            "--rate=16000",
            // Capture stereo and downmix ourselves; some internal laptop mics spike DC in 1ch mode.
            "--channels=2",
            "--latency-msec=40",
            "-d",
            source,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()
    {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(anyhow::Error::new(ParecMissing));
        }
        Err(err) => bail!("无法启动麦克风采集 ({err})"),
    };

    let mut stdout = child.stdout.take().context("无法读取麦克风音频流")?;
    let fd = stdout.as_raw_fd();
    on_ready();

    // Feed 160 ms chunks (2,560 mono samples at 16 kHz).
    const CHUNK_SAMPLES: usize = 2_560;
    let mut raw_buf = [0u8; 8192];
    let mut carry: Vec<u8> = Vec::with_capacity(8);
    let mut pcm_buf: Vec<f32> = Vec::with_capacity(CHUNK_SAMPLES * 2);
    let mut dc = DcBlocker::new();

    while !stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if rc == 0 {
            continue;
        }
        if (pfd.revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
            break;
        }
        match stdout.read(&mut raw_buf) {
            Ok(0) => break,
            Ok(n) => {
                carry.extend_from_slice(&raw_buf[..n]);
                let usable = carry.len() - (carry.len() % 8);
                for frame in carry[..usable].as_chunks::<8>().0 {
                    let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
                    let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
                    pcm_buf.push((l + r) * 0.5);
                }
                carry.drain(..usable);

                while pcm_buf.len() >= CHUNK_SAMPLES {
                    let mut chunk: Vec<f32> = pcm_buf.drain(..CHUNK_SAMPLES).collect();
                    dc.process_in_place(&mut chunk);
                    let energy: f32 = chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32;
                    on_chunk(&chunk, energy.sqrt());
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    let _ = child.kill();
    let _ = child.wait();

    if !pcm_buf.is_empty() {
        dc.process_in_place(&mut pcm_buf);
        let energy: f32 = pcm_buf.iter().map(|s| s * s).sum::<f32>() / pcm_buf.len() as f32;
        on_chunk(&pcm_buf, energy.sqrt());
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn capture_linux_microphone_libav(
    source: &str,
    debug: bool,
    stop: Arc<AtomicBool>,
    mut on_chunk: impl FnMut(&[f32], f32),
    on_ready: impl FnOnce(),
) -> Result<()> {
    use ffmpeg_next::codec;
    use ffmpeg_next::ffi;
    use ffmpeg_next::format::{self, Sample};
    use ffmpeg_next::media::Type as MediaType;
    use ffmpeg_next::software;
    use ffmpeg_next::{ChannelLayout, frame};
    use std::ffi::CString;
    use std::ptr;
    use std::sync::OnceLock;

    static FFMPEG_MIC_INIT: OnceLock<Result<(), String>> = OnceLock::new();
    FFMPEG_MIC_INIT
        .get_or_init(|| {
            ffmpeg_next::init().map_err(|e| e.to_string())?;
            ffmpeg_next::device::register_all();
            Ok(())
        })
        .clone()
        .map_err(|e| anyhow::anyhow!("音频子系统初始化失败: {e}"))?;
    ffmpeg_next::log::set_level(if debug {
        ffmpeg_next::log::Level::Warning
    } else {
        ffmpeg_next::log::Level::Error
    });

    struct InterruptGuard {
        ictx: format::context::Input,
        stop_cb_ptr: *const AtomicBool,
    }

    impl Drop for InterruptGuard {
        fn drop(&mut self) {
            if !self.stop_cb_ptr.is_null() {
                unsafe {
                    (*self.ictx.as_mut_ptr()).interrupt_callback.callback = None;
                    (*self.ictx.as_mut_ptr()).interrupt_callback.opaque = ptr::null_mut();
                    drop(Arc::from_raw(self.stop_cb_ptr));
                }
                self.stop_cb_ptr = ptr::null();
            }
        }
    }

    unsafe extern "C" fn mic_interrupt_cb(opaque: *mut libc::c_void) -> libc::c_int {
        if opaque.is_null() {
            return 0;
        }
        let flag = unsafe { &*(opaque as *const AtomicBool) };
        i32::from(flag.load(Ordering::Relaxed))
    }

    let in_fmt = unsafe { ffi::av_find_input_format(c"pulse".as_ptr()) };
    anyhow::ensure!(!in_fmt.is_null(), "PulseAudio/PipeWire 输入不可用");

    let stop_cb_ptr = Arc::into_raw(stop.clone());
    let mut fmt_ctx = unsafe { ffi::avformat_alloc_context() };
    if fmt_ctx.is_null() {
        unsafe { drop(Arc::from_raw(stop_cb_ptr)) };
        bail!("无法创建音频采集上下文");
    }
    unsafe {
        (*fmt_ctx).interrupt_callback = ffi::AVIOInterruptCB {
            callback: Some(mic_interrupt_cb),
            opaque: stop_cb_ptr.cast_mut().cast(),
        };
    }

    let source_cstr = CString::new(source)?;
    let rc = unsafe {
        ffi::avformat_open_input(&mut fmt_ctx, source_cstr.as_ptr(), in_fmt, ptr::null_mut())
    };
    if rc < 0 {
        unsafe { drop(Arc::from_raw(stop_cb_ptr)) };
        bail!("无法打开麦克风 ({source})");
    }

    let mut guard = InterruptGuard {
        ictx: unsafe { format::context::Input::wrap(fmt_ctx) },
        stop_cb_ptr,
    };

    let (stream_index, mut decoder) = {
        let stream = guard
            .ictx
            .streams()
            .best(MediaType::Audio)
            .context("未找到可用麦克风音频流")?;
        let idx = stream.index();
        let dec = codec::context::Context::from_parameters(stream.parameters())?
            .decoder()
            .audio()?;
        (idx, dec)
    };

    let src_layout = if decoder.channel_layout().bits() == 0 {
        ChannelLayout::default(decoder.channels() as i32)
    } else {
        decoder.channel_layout()
    };
    let mut resampler = software::resampling::Context::get(
        decoder.format(),
        src_layout,
        decoder.rate(),
        Sample::F32(format::sample::Type::Planar),
        ChannelLayout::MONO,
        asr::SAMPLE_RATE,
    )
    .context("无法初始化 16kHz 音频重采样器")?;

    on_ready();

    const CHUNK_SAMPLES: usize = 2_560;
    let mut pcm_buf: Vec<f32> = Vec::with_capacity(CHUNK_SAMPLES * 2);
    let mut decoded = frame::Audio::empty();
    let mut dc = DcBlocker::new();

    for (stream, packet) in guard.ictx.packets() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if stream.index() != stream_index {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            continue;
        }
        while decoder.receive_frame(&mut decoded).is_ok() {
            if decoded.channel_layout().bits() == 0 {
                decoded.set_channel_layout(src_layout);
            }
            let mut resampled = frame::Audio::empty();
            if resampler.run(&decoded, &mut resampled).is_err() {
                continue;
            }
            let n = resampled.samples();
            if n == 0 {
                continue;
            }
            pcm_buf.extend_from_slice(&resampled.plane::<f32>(0)[..n]);
            while pcm_buf.len() >= CHUNK_SAMPLES {
                let mut chunk: Vec<f32> = pcm_buf.drain(..CHUNK_SAMPLES).collect();
                dc.process_in_place(&mut chunk);
                let energy: f32 = chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32;
                on_chunk(&chunk, energy.sqrt());
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
        }
    }

    if !pcm_buf.is_empty() {
        dc.process_in_place(&mut pcm_buf);
        let energy: f32 = pcm_buf.iter().map(|s| s * s).sum::<f32>() / pcm_buf.len() as f32;
        on_chunk(&pcm_buf, energy.sqrt());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_and_resampler_preserve_dc_and_length_across_chunked_streams() {
        let stereo = [0.2f32, 0.6, 0.4, 0.8, 0.5, 0.5];
        let mono = downmix_interleaved(&stereo, 2, |s| s);
        assert_eq!(mono.len(), 3);
        assert!((mono[0] - 0.4).abs() < 1e-6);
        assert!((mono[1] - 0.6).abs() < 1e-6);
        assert!((mono[2] - 0.5).abs() < 1e-6);

        let mut r48 = MonoResampler::new(48_000, 16_000);
        let mut out = Vec::new();
        for _ in 0..10 {
            r48.push_mono(&vec![0.25f32; 480], &mut out);
        }
        assert!(out.len().abs_diff(1600) <= 2);
        assert!(out.iter().all(|&s| (s - 0.25).abs() < 1e-5));

        let mut r441 = MonoResampler::new(44_100, 16_000);
        let mut out441 = Vec::new();
        for _ in 0..10 {
            r441.push_mono(&vec![0.5f32; 441], &mut out441);
        }
        assert!(out441.len().abs_diff(1600) <= 2);
        assert!(out441.iter().all(|&s| (s - 0.5).abs() < 1e-5));

        let mut dc = DcBlocker::new();
        let mut sig = vec![0.8f32; 4_000];
        dc.process_in_place(&mut sig);
        assert!(sig.last().copied().unwrap().abs() < 0.05);
    }
}
