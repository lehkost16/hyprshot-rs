//! Offline streaming speech recognition powered by `tinyasr` (INT4 Zipformer2 + Silero VAD).

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const DEFAULT_ASR_BASE_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models";
pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AsrLanguage {
    Zh,
    En,
    Yue,
}

impl AsrLanguage {
    pub const ALL: [Self; 3] = [Self::Zh, Self::En, Self::Yue];

    pub fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
            Self::Yue => "yue",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Zh => "中文",
            Self::En => "EN",
            Self::Yue => "粤语",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zh => "TinyASR 中文",
            Self::En => "TinyASR English",
            Self::Yue => "TinyASR 粤语",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Zh => "普通话 / 繁体 · 约 37 MB",
            Self::En => "英语多语包 · 约 33 MB",
            Self::Yue => "粤语 · 约 40 MB",
        }
    }

    pub fn cache_index(self) -> usize {
        match self {
            Self::Zh => 0,
            Self::En => 1,
            Self::Yue => 2,
        }
    }

    pub fn model_filename(self) -> &'static str {
        match self {
            Self::Zh => "zh.tzf",
            Self::En => "en-es-it-pt.tzf",
            Self::Yue => "yue.tzf",
        }
    }

    pub fn remote_gz_filename(self) -> &'static str {
        match self {
            Self::Zh => "zh.tzf.gz",
            Self::En => "en-es-it-pt.tzf.gz",
            Self::Yue => "yue.tzf.gz",
        }
    }

    pub fn approx_download_mb(self) -> u32 {
        match self {
            Self::Zh => 37,
            Self::En => 33,
            Self::Yue => 40,
        }
    }

    pub fn from_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en" | "english" => Self::En,
            "yue" | "cantonese" | "zh-hk" => Self::Yue,
            _ => Self::Zh,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoicePreferences {
    pub language: String,
    pub auto_download: bool,
    pub default_target: String,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            language: "zh".to_string(),
            auto_download: true,
            default_target: "note".to_string(),
        }
    }
}

impl VoicePreferences {
    pub fn resolved_language(&self) -> AsrLanguage {
        AsrLanguage::from_code(&self.language)
    }

    pub fn sanitize(&mut self) {
        self.language = self.resolved_language().code().to_string();
        self.default_target = match self.default_target.trim().to_ascii_lowercase().as_str() {
            "copy" | "clipboard" => "copy".to_string(),
            "pin" => "pin".to_string(),
            _ => "note".to_string(),
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrModelPaths {
    pub asr: PathBuf,
    pub vad: PathBuf,
    pub para: Option<PathBuf>,
}

const PARA_MODEL_FILE: &str = "tinypar.tpar";
const PARA_REMOTE_GZ_FILE: &str = "tinypar.tpar.gz";
const MIN_PARA_BYTES: u64 = 100_000;
const SESSION_BEAM_WIDTH: usize = 6;
const TURN_GAP_SECS: f32 = 1.5;

pub fn default_models_dir() -> Result<PathBuf> {
    if let Some(env_dir) = std::env::var_os("SLATE_ASR_MODELS_DIR")
        && !env_dir.is_empty()
    {
        return Ok(PathBuf::from(env_dir));
    }
    Ok(slate_core::paths::data_dir()
        .context("无法定位用户本地数据目录 (~/.local/share)")?
        .join("models")
        .join("asr"))
}

pub fn discover_models(lang: AsrLanguage) -> Option<AsrModelPaths> {
    let dir = default_models_dir().ok()?;
    let asr = dir.join(lang.model_filename());
    let vad = dir.join("silero_vad.onnx");
    let para_path = dir.join(PARA_MODEL_FILE);
    if asr.is_file() && vad.is_file() {
        Some(AsrModelPaths {
            asr,
            vad,
            para: para_path.is_file().then_some(para_path),
        })
    } else {
        None
    }
}

pub fn is_language_installed(lang: AsrLanguage) -> bool {
    discover_models(lang).is_some()
}

pub fn is_available_for(prefs: &VoicePreferences) -> bool {
    is_language_installed(prefs.resolved_language())
        || (prefs.auto_download && crate::ocr::downloader_available())
}

pub fn download_language(lang: AsrLanguage) -> Result<AsrModelPaths> {
    ensure_models(lang, true, |_| {})
}

pub fn delete_language_files(lang: AsrLanguage) -> Result<()> {
    let dir = default_models_dir()?;
    let path = dir.join(lang.model_filename());
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(err).with_context(|| format!("删除语音模型失败: {}", path.display()));
        }
    }
    // Remove shared Silero VAD and tinypar only if no language model remains installed.
    let any_left = AsrLanguage::ALL
        .iter()
        .any(|l| dir.join(l.model_filename()).is_file());
    if !any_left {
        let _ = fs::remove_file(dir.join("silero_vad.onnx"));
        let _ = fs::remove_file(dir.join(PARA_MODEL_FILE));
    }
    Ok(())
}

fn download_and_gunzip(url: &str, final_path: &Path, min_bytes: u64, label: &str) -> Result<()> {
    if final_path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() >= min_bytes)
    {
        return Ok(());
    }
    let dir = final_path
        .parent()
        .context("Invalid ASR model destination path")?;
    fs::create_dir_all(dir).with_context(|| format!("创建语音模型目录失败: {}", dir.display()))?;

    let fname = final_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    use std::sync::atomic::{AtomicU64, Ordering};
    static DL_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = DL_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let gz_part = dir.join(format!(".{fname}.gz.part.{pid}.{seq}"));
    let hdr_part = dir.join(format!(".{fname}.hdr.{pid}.{seq}"));
    let raw_part = dir.join(format!(".{fname}.part.{pid}.{seq}"));

    let mut cmd = Command::new("curl");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .args([
            "-fsSL",
            "--retry",
            "2",
            "--connect-timeout",
            "20",
            "--max-time",
            "300",
            "-D",
        ])
        .arg(&hdr_part)
        .arg("-o")
        .arg(&gz_part)
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("无法启动 curl 下载语音模型")?;

    let expected_gz_len = fs::read_to_string(&hdr_part).ok().and_then(|raw| {
        raw.lines()
            .filter_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<u64>().ok())
                    .flatten()
            })
            .next_back()
    });
    let _ = fs::remove_file(&hdr_part);

    if !output.status.success() {
        let _ = fs::remove_file(&gz_part);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!("下载 {label} 失败: {stderr}");
    }

    let gz_size = fs::metadata(&gz_part)
        .with_context(|| format!("无法校验已下载压缩包: {}", gz_part.display()))?
        .len();
    if gz_size == 0 || expected_gz_len.is_some_and(|exp| exp > 0 && gz_size != exp) {
        let _ = fs::remove_file(&gz_part);
        bail!(
            "下载 {label} 压缩包不完整 ({gz_size} B, 预期 {:?} B)",
            expected_gz_len
        );
    }

    let decompress_res = (|| -> Result<u64> {
        let src = File::open(&gz_part)
            .with_context(|| format!("无法读取已下载的压缩包: {}", gz_part.display()))?;
        let mut decoder = GzDecoder::new(BufReader::new(src));
        let mut dst = File::create(&raw_part)
            .with_context(|| format!("无法写入解压模型文件: {}", raw_part.display()))?;
        let written =
            io::copy(&mut decoder, &mut dst).with_context(|| format!("解压 {label} 失败"))?;
        dst.sync_all()
            .with_context(|| format!("落盘 {label} 失败"))?;
        Ok(written)
    })();
    let _ = fs::remove_file(&gz_part);

    let written = match decompress_res {
        Ok(n) => n,
        Err(err) => {
            let _ = fs::remove_file(&raw_part);
            return Err(err);
        }
    };
    if written < min_bytes {
        let _ = fs::remove_file(&raw_part);
        bail!("解压后的 {label} 文件异常偏小 ({written} B)");
    }

    fs::rename(&raw_part, final_path).with_context(|| {
        let _ = fs::remove_file(&raw_part);
        format!("保存模型文件失败: {}", final_path.display())
    })?;
    Ok(())
}

/// Ensures both Silero VAD and the requested language `.tzf` model exist locally,
/// downloading and unpacking them from Hugging Face (or `SLATE_ASR_BASE_URL`) if allowed.
pub fn ensure_models(
    lang: AsrLanguage,
    auto_download: bool,
    mut on_status: impl FnMut(&str),
) -> Result<AsrModelPaths> {
    if let Some(found) = discover_models(lang) {
        return Ok(found);
    }
    if !auto_download {
        bail!(
            "未找到离线语音模型 ({})，请开启自动下载或手动放置到 {}",
            lang.model_filename(),
            default_models_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "~/.local/share/slate/models/asr".to_string())
        );
    }

    let dir = default_models_dir()?;
    let base_url = std::env::var("SLATE_ASR_BASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ASR_BASE_URL.to_string());
    let base = base_url.trim_end_matches('/');

    let vad_path = dir.join("silero_vad.onnx");
    if !vad_path.is_file() {
        on_status("下载静音检测模型 (2 MB)…");
        download_and_gunzip(
            &format!("{base}/silero_vad.onnx.gz"),
            &vad_path,
            100_000,
            "silero_vad.onnx",
        )?;
    }

    let asr_path = dir.join(lang.model_filename());
    if !asr_path.is_file() {
        let msg = format!(
            "首次下载{}语音模型 (~{} MB)…",
            lang.short_label(),
            lang.approx_download_mb()
        );
        on_status(&msg);
        download_and_gunzip(
            &format!("{base}/{}", lang.remote_gz_filename()),
            &asr_path,
            1_000_000,
            lang.model_filename(),
        )?;
    }

    let para_path = dir.join(PARA_MODEL_FILE);
    if !para_path.is_file() {
        on_status("下载分段排版模型 (~0.7 MB)…");
        // Optional enhancement: keep voice notes working even if paragraph model fails to fetch.
        let _ = download_and_gunzip(
            &format!("{base}/{PARA_REMOTE_GZ_FILE}"),
            &para_path,
            MIN_PARA_BYTES,
            PARA_MODEL_FILE,
        );
    }

    Ok(AsrModelPaths {
        asr: asr_path,
        vad: vad_path,
        para: para_path.is_file().then_some(para_path),
    })
}

pub fn load_models(paths: &AsrModelPaths) -> Result<tinyasr::Models> {
    let asr_bytes = fs::read(&paths.asr)
        .with_context(|| format!("读取语音识别模型失败: {}", paths.asr.display()))?;
    let vad_bytes = fs::read(&paths.vad)
        .with_context(|| format!("读取静音检测模型失败: {}", paths.vad.display()))?;
    let mut models = tinyasr::Models::load(tinyasr::Files {
        asr: &asr_bytes,
        vad: &vad_bytes,
    })
    .map_err(|err| anyhow::anyhow!("加载 TinyASR 模型失败: {err}"))?;
    if let Some(para_path) = &paths.para
        && let Ok(para_bytes) = fs::read(para_path)
        && let Err(err) = models.set_para(Some(&para_bytes))
    {
        eprintln!(
            "Warning: ignoring invalid tinypar model {}: {err}",
            para_path.display()
        );
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(2);
    models.set_threads(threads);
    Ok(models)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptSnapshot {
    pub committed: String,
    pub partial: String,
}

impl TranscriptSnapshot {
    pub fn combined(&self) -> String {
        join_committed_and_partial(&self.committed, &self.partial)
    }

    pub fn is_empty(&self) -> bool {
        self.committed.trim().is_empty() && self.partial.trim().is_empty()
    }
}

/// Accumulates streaming `tinyasr::Event` updates into cleanly formatted committed + partial text.
#[derive(Debug, Default)]
pub struct TranscriptAccumulator {
    committed: Vec<tinyasr::Word>,
    partial: Vec<tinyasr::Word>,
}

impl TranscriptAccumulator {
    pub fn apply(&mut self, events: Vec<tinyasr::Event>) -> bool {
        let mut changed = false;
        for ev in events {
            match ev {
                tinyasr::Event::Commit(words) => {
                    if !words.is_empty() {
                        self.committed.extend(words);
                        self.partial.clear();
                        changed = true;
                    }
                }
                tinyasr::Event::Replace(words) => {
                    self.committed = words;
                    self.partial.clear();
                    changed = true;
                }
                tinyasr::Event::Partial { open, tail } => {
                    self.partial.clear();
                    self.partial.extend(open);
                    self.partial.extend(tail);
                    changed = true;
                }
                tinyasr::Event::Language(_) | tinyasr::Event::Eou { .. } => {}
            }
        }
        changed
    }

    pub fn snapshot(&self) -> TranscriptSnapshot {
        TranscriptSnapshot {
            committed: format_words(&self.committed),
            partial: format_words(&self.partial),
        }
    }

    pub fn finalize_text(&mut self) -> String {
        if !self.partial.is_empty() {
            self.committed.append(&mut self.partial);
        }
        format_transcript_with_turns(&self.committed)
            .trim()
            .to_string()
    }
}

fn format_mmss(secs: f32) -> String {
    let total = secs.max(0.0).floor() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Preserves `tinypar` paragraph breaks verbatim; otherwise groups words into `[MM:SS]` turns on pauses.
pub fn format_transcript_with_turns(words: &[tinyasr::Word]) -> String {
    if words.iter().any(|w| w.text == "\n" || w.text == "\n\n") {
        return format_words(words);
    }
    let mut segments: Vec<(f32, Vec<&tinyasr::Word>)> = Vec::new();
    let mut last_end: Option<f32> = None;
    for word in words {
        if word.text.is_empty() {
            continue;
        }
        let split = last_end.is_some_and(|prev| word.start - prev >= TURN_GAP_SECS);
        if segments.is_empty() || split {
            segments.push((word.start, vec![word]));
        } else if let Some((_, seg)) = segments.last_mut() {
            seg.push(word);
        }
        if word.end > 0.0 || last_end.is_none() {
            last_end = Some(word.end.max(word.start));
        }
    }
    if segments.len() <= 1 {
        return format_words(words);
    }
    let mut lines = Vec::with_capacity(segments.len());
    for (start, seg) in segments {
        let mut line = String::new();
        for word in seg {
            if !word.join
                && !line.is_empty()
                && !line.ends_with(|c: char| c.is_whitespace())
                && !word.text.starts_with(|c: char| c.is_whitespace())
            {
                line.push(' ');
            }
            line.push_str(&word.text);
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            lines.push(format!("[{}] {trimmed}", format_mmss(start)));
        }
    }
    lines.join("\n")
}

pub fn format_words(words: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for word in words {
        if word.text.is_empty() {
            continue;
        }
        if !word.join
            && !out.is_empty()
            && !out.ends_with(|c: char| c.is_whitespace())
            && !word.text.starts_with(|c: char| c.is_whitespace())
        {
            out.push(' ');
        }
        out.push_str(&word.text);
    }
    out
}

fn join_committed_and_partial(committed: &str, partial: &str) -> String {
    let c = committed.trim();
    let p = partial.trim();
    if c.is_empty() {
        return p.to_string();
    }
    if p.is_empty() {
        return c.to_string();
    }
    let needs_space = c
        .chars()
        .last()
        .is_some_and(|ch| ch.is_ascii_alphanumeric())
        && p.chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if needs_space {
        format!("{c} {p}")
    } else {
        format!("{c}{p}")
    }
}

pub fn resolve_model_lang<'a>(model_langs: &[&'a str], requested: AsrLanguage) -> &'a str {
    let want = requested.code();
    if let Some(&exact) = model_langs
        .iter()
        .find(|&&code| code.eq_ignore_ascii_case(want))
    {
        return exact;
    }
    let want_prefix = format!("{want}-");
    let want_prefix_u = format!("{want}_");
    if let Some(&pref) = model_langs.iter().find(|&&code| {
        let lower = code.to_ascii_lowercase();
        lower.starts_with(&want_prefix) || lower.starts_with(&want_prefix_u)
    }) {
        return pref;
    }
    model_langs.first().copied().unwrap_or(want)
}

pub fn create_session<'m>(models: &'m tinyasr::Models, lang: AsrLanguage) -> tinyasr::Session<'m> {
    let available = models.langs();
    let resolved = resolve_model_lang(&available, lang);
    let started = std::time::Instant::now();
    let opts = tinyasr::Options {
        start_lang: resolved.to_string(),
        // Real monotonic clock lets TinyASR pace full-context re-decodes to actual CPU speed.
        clock: Some(Box::new(move || started.elapsed().as_secs_f64())),
        beam: SESSION_BEAM_WIDTH,
        ..Default::default()
    };
    tinyasr::Session::new(models, &[resolved], opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, join: bool) -> tinyasr::Word {
        tinyasr::Word {
            text: text.to_string(),
            start: 0.0,
            end: 0.1,
            join,
        }
    }

    #[test]
    fn format_words_respects_join_for_cjk_and_english() {
        let zh = vec![w("今", true), w("天", true), w("开", true), w("会。", true)];
        assert_eq!(format_words(&zh), "今天开会。");

        let en = vec![w("Hello", false), w("world!", false)];
        assert_eq!(format_words(&en), "Hello world!");

        let mixed = vec![w("明天", true), w("Rust", false), w("评审", true)];
        assert_eq!(format_words(&mixed), "明天 Rust评审");
    }

    #[test]
    fn resolve_model_lang_matches_zh_hans_prefix() {
        assert_eq!(
            resolve_model_lang(&["zh-Hans", "zh-Hant"], AsrLanguage::Zh),
            "zh-Hans"
        );
        assert_eq!(
            resolve_model_lang(&["en", "es", "it", "pt"], AsrLanguage::En),
            "en"
        );
    }

    #[test]
    fn accumulator_tracks_partial_commit_and_replace() {
        let mut acc = TranscriptAccumulator::default();
        acc.apply(vec![tinyasr::Event::Partial {
            open: vec![w("测试", true)],
            tail: vec![w("中", true)],
        }]);
        assert_eq!(acc.snapshot().committed, "");
        assert_eq!(acc.snapshot().partial, "测试中");
        assert_eq!(acc.snapshot().combined(), "测试中");

        acc.apply(vec![tinyasr::Event::Commit(vec![w("测试完成。", true)])]);
        assert_eq!(acc.snapshot().committed, "测试完成。");
        assert_eq!(acc.snapshot().partial, "");

        acc.apply(vec![tinyasr::Event::Replace(vec![w("最终文本。", true)])]);
        assert_eq!(acc.finalize_text(), "最终文本。");
    }

    #[test]
    fn preserves_tinypar_breaks_and_segments_paused_turns() {
        let wt = |text: &str, start: f32, end: f32, join: bool| tinyasr::Word {
            text: text.to_string(),
            start,
            end,
            join,
        };

        let para_zh = vec![
            wt("第一段。", 0.0, 1.0, true),
            wt("\n\n", 1.0, 1.0, true),
            wt("第二段。", 1.5, 2.5, true),
        ];
        assert_eq!(
            format_transcript_with_turns(&para_zh),
            "第一段。\n\n第二段。"
        );

        let para_en = vec![
            wt("Hello.", 0.0, 1.0, false),
            wt("\n\n", 1.0, 1.0, false),
            wt("World.", 1.5, 2.5, false),
        ];
        assert_eq!(format_transcript_with_turns(&para_en), "Hello.\n\nWorld.");

        let turns = vec![
            wt("先看需求。", 0.2, 1.4, true),
            wt("再确认排期。", 4.0, 5.2, true),
        ];
        assert_eq!(
            format_transcript_with_turns(&turns),
            "[00:00] 先看需求。\n[00:04] 再确认排期。"
        );

        let single = vec![wt("单句速记。", 0.2, 1.0, true)];
        assert_eq!(format_transcript_with_turns(&single), "单句速记。");
    }
}
