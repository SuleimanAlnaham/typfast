use crate::engine::{Recording, Report};
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

pub type Keys = Receiver<(Instant, String)>;

/// Enumerates available Windows audio input devices (best effort).
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for d in devices {
        if let Ok(desc) = d.description() {
            let name = desc.name().to_owned();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn pick_input_device(preferred_name: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if let Some(target) = preferred_name.filter(|s| !s.trim().is_empty())
        && let Ok(devices) = host.input_devices()
    {
        for d in devices {
            if let Ok(desc) = d.description()
                && desc.name() == target
            {
                return Ok(d);
            }
        }
    }
    host.default_input_device()
        .context("Select a default microphone in Windows Settings")
}

pub fn wav(path: &Path) -> Result<Vec<f32>> {
    wav_with_limit(path, 30)
}

pub fn wav_unlimited(path: &Path) -> Result<Vec<f32>> {
    wav_with_limit(path, 0)
}

pub fn wav_with_limit(path: &Path, max_seconds: u64) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(path)?;
    let s = r.spec();
    ensure!(
        (1..=8).contains(&s.channels) && (8000..=192000).contains(&s.sample_rate),
        "Unsupported WAV channel count or sample rate"
    );
    if max_seconds > 0 {
        ensure!(
            r.duration() <= max_seconds as u32 * s.sample_rate,
            "Maximum duration is {max_seconds} seconds"
        );
    }
    let input: Vec<f32> = match (s.sample_format, s.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => r
            .samples::<i16>()
            .map(|x| x.map(|v| v as f32 / 32768.))
            .collect::<Result<Vec<_>, _>>()?,
        (hound::SampleFormat::Int, 8) => r
            .samples::<i8>()
            .map(|x| x.map(|v| v as f32 / 128.))
            .collect::<Result<Vec<_>, _>>()?,
        (hound::SampleFormat::Int, 24) => r
            .samples::<i32>()
            .map(|x| x.map(|v| v as f32 / 8_388_608.))
            .collect::<Result<Vec<_>, _>>()?,
        (hound::SampleFormat::Int, 32) => r
            .samples::<i32>()
            .map(|x| x.map(|v| v as f32 / 2_147_483_648.))
            .collect::<Result<Vec<_>, _>>()?,
        (hound::SampleFormat::Float, 32) => r.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        _ => bail!(
            "Unsupported WAV format ({:?}, {}-bit)",
            s.sample_format,
            s.bits_per_sample
        ),
    };
    let mut mono = Vec::new();
    downmix(&input, s.channels as usize, &mut mono)?;
    Ok(tinyasr::lid::resample(&mono, s.sample_rate, 16000))
}

/// Loads any supported audio/video file (WAV, MP3, AAC, M4A, FLAC, OGG, OPUS, WMA, WebM, MP4)
/// into 16 kHz mono `f32` samples with unlimited duration.
/// - WAV files are decoded directly in Rust via `hound` (PCM 8/16/24/32 & float32).
/// - All other formats (or compressed WAVs) are transcoded via Windows 10/11 built-in
///   `MediaTranscoder` to a temporary 16 kHz mono PCM16 WAV, which is immediately deleted.
pub fn load_audio_file(path: &Path, tmp_dir: &Path) -> Result<Vec<f32>> {
    ensure!(
        path.is_file(),
        "File not found: {}",
        path.display()
    );
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "wav"
        && let Ok(samples) = wav_unlimited(path)
    {
        return Ok(samples);
    }

    std::fs::create_dir_all(tmp_dir)?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_wav = tmp_dir.join(format!("import-{ts}-{}.wav", std::process::id()));
    struct RemoveOnDrop(std::path::PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _guard = RemoveOnDrop(tmp_wav.clone());

    let src_str = path.to_string_lossy().into_owned();
    let dst_str = tmp_wav.to_string_lossy().into_owned();

    // Use PowerShell + Windows.Media.Transcoding with env vars to preserve full UTF-8/Arabic paths.
    let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskOp = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetGenericArguments().Count -eq 1 -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskOp.MakeGenericMethod([Type[]]@($ResultType))
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}
$asTaskProgress = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetGenericArguments().Count -eq 1 -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncActionWithProgress`1'
})[0]
function AwaitAction($WinRtTask, $ProgressType) {
    $asTask = $asTaskProgress.MakeGenericMethod([Type[]]@($ProgressType))
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
}
[Windows.Storage.StorageFile, Windows.Storage, ContentType=WindowsRuntime] | Out-Null
[Windows.Storage.StorageFolder, Windows.Storage, ContentType=WindowsRuntime] | Out-Null
[Windows.Storage.CreationCollisionOption, Windows.Storage, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.Transcoding.MediaTranscoder, Windows.Media.Transcoding, ContentType=WindowsRuntime] | Out-Null
[Windows.Media.MediaProperties.MediaEncodingProfile, Windows.Media.MediaProperties, ContentType=WindowsRuntime] | Out-Null

$srcPath = $env:TYPEFAST_SRC_AUDIO
$dstPath = $env:TYPEFAST_DST_WAV
$dstDir = [System.IO.Path]::GetDirectoryName($dstPath)
$dstName = [System.IO.Path]::GetFileName($dstPath)

$srcFile = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($srcPath)) ([Windows.Storage.StorageFile])
$outFolder = Await ([Windows.Storage.StorageFolder]::GetFolderFromPathAsync($dstDir)) ([Windows.Storage.StorageFolder])
$dstFile = Await ($outFolder.CreateFileAsync($dstName, [Windows.Storage.CreationCollisionOption]::ReplaceExisting)) ([Windows.Storage.StorageFile])

$profile = [Windows.Media.MediaProperties.MediaEncodingProfile]::CreateWav([Windows.Media.MediaProperties.AudioEncodingQuality]::Low)
$profile.Audio.SampleRate = 16000
$profile.Audio.ChannelCount = 1
$profile.Audio.BitsPerSample = 16
$profile.Audio.Bitrate = 256000

$transcoder = New-Object Windows.Media.Transcoding.MediaTranscoder
$prep = Await ($transcoder.PrepareFileTranscodeAsync($srcFile, $dstFile, $profile)) ([Windows.Media.Transcoding.PrepareTranscodeResult])
if (-not $prep.CanTranscode) {
    throw "Windows cannot decode this audio format ($($prep.FailureReason))."
}
AwaitAction ($prep.TranscodeAsync()) ([System.Double])
"#;

    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-Command", script])
        .env("TYPEFAST_SRC_AUDIO", &src_str)
        .env("TYPEFAST_DST_WAV", &dst_str);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .context("Failed to run Windows MediaTranscoder")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            "Unsupported or corrupted audio file".to_owned()
        } else {
            stderr
        };
        bail!("Could not decode audio file ({ext}): {detail}");
    }

    ensure!(
        tmp_wav.is_file(),
        "Audio conversion produced no output file."
    );
    wav_unlimited(&tmp_wav)
}

fn downmix(data: &[f32], channels: usize, mono: &mut Vec<f32>) -> Result<()> {
    ensure!(
        data.len().is_multiple_of(channels),
        "Incomplete audio frame"
    );
    for frame in data.chunks_exact(channels) {
        let x = frame.iter().sum::<f32>() / channels as f32;
        ensure!(x.is_finite(), "Invalid microphone sample");
        mono.push(x);
    }
    Ok(())
}

// Each 10 ms boundary has an integral sample position at both rates.
// Carry one interval of filter support on each side of every emitted block.
struct Converter {
    input: Vec<f32>,
    rate: u32,
    history: bool,
}
impl Converter {
    fn drain(&mut self, last: bool) -> Vec<f32> {
        let step = self.rate as usize / 100;
        let left = usize::from(self.history);
        let blocks = self.input.len() / step;
        if !last && blocks < left + 5 {
            return Vec::new();
        }
        let end = if last {
            self.input.len()
        } else {
            (blocks - 1) * step
        };
        let converted = tinyasr::lid::resample(&self.input, self.rate, 16000);
        let output = converted[left * 160..end * 16000 / self.rate as usize].to_vec();
        if !last {
            self.input.drain(..end - step);
            self.history = true;
        }
        output
    }
}

pub fn replay(mut r: Recording<'_>, samples: &[f32]) -> Result<Report> {
    let start = Instant::now();
    let mut offset = 0;
    for block in samples.chunks(1600) {
        offset += block.len();
        let due = start + Duration::from_secs_f64(offset as f64 / 16000.);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        r.push(block)?;
    }
    r.finish(start + Duration::from_secs_f64(samples.len() as f64 / 16000.))
}

pub enum Progress<'a> {
    Started(u32, usize),
    Level(f32, Option<&'a str>),
    Time(u64),
    Stopped,
}

pub fn microphone(r: Recording<'_>, keys: &Keys) -> Result<Report> {
    capture(r, keys, true, |p| match p {
        Progress::Started(rate, channels) => {
            eprintln!("LISTENING   {rate} Hz   {channels} channel(s)   Enter to stop   30 s limit")
        }
        Progress::Time(now) => eprint!("\rLISTENING   {now:02} / 30 s   Press Enter to stop   "),
        Progress::Stopped => eprintln!("\nMicrophone off. Comparing live and batch recognition."),
        _ => (),
    })
}

pub fn capture(
    mut r: Recording<'_>,
    keys: &Keys,
    compare: bool,
    mut progress: impl FnMut(Progress<'_>),
) -> Result<Report> {
    let device = pick_input_device(None)?;
    let config = device
        .default_input_config()
        .context("Check Windows microphone access")?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    ensure!(
        (8000..=192000).contains(&rate) && rate.is_multiple_of(100) && (1..=8).contains(&channels),
        "Choose a standard 44.1 or 48 kHz microphone format"
    );
    let mut converter = Converter {
        input: Vec::new(),
        rate,
        history: false,
    };
    let (tx, rx) = mpsc::sync_channel(4096);
    let failed = Arc::new(AtomicBool::new(false));
    let overflow = failed.clone();
    let disconnected = failed.clone();
    macro_rules! open {
        ($sample:ty) => {
            device.build_input_stream(
                config.clone().into(),
                move |data: &[$sample], _| {
                    let size = 1024 / channels * channels;
                    for values in data.chunks(size) {
                        let mut packet = [0f32; 1024];
                        for (out, input) in packet.iter_mut().zip(values) {
                            *out = <f32 as cpal::FromSample<$sample>>::from_sample_(*input);
                        }
                        if tx.try_send((packet, values.len(), Instant::now())).is_err() {
                            overflow.store(true, Ordering::Release);
                            return;
                        }
                    }
                },
                move |_| disconnected.store(true, Ordering::Release),
                None,
            )?
        };
    }
    let stream = match config.sample_format() {
        SampleFormat::F32 => open!(f32),
        SampleFormat::I16 => open!(i16),
        SampleFormat::I32 => open!(i32),
        _ => bail!("Unsupported microphone format. Select PCM16 or float in Windows Settings."),
    };
    stream.play()?;
    let started = Instant::now();
    progress(Progress::Started(rate, channels));
    let mut last = started;
    let mut remaining = rate as usize * 30;
    let mut seconds = 0;
    let release = loop {
        let now = started.elapsed().as_secs();
        if now != seconds {
            progress(Progress::Time(now));
            seconds = now;
        }
        ensure!(
            !failed.load(Ordering::Acquire),
            "Capture interrupted or buffer full. Check microphone and retry."
        );
        match keys.try_recv() {
            Ok((at, key)) => {
                ensure!(key != "q", "Cancelled");
                break at;
            }
            Err(mpsc::TryRecvError::Disconnected) => bail!("Input closed"),
            _ => (),
        }
        if started.elapsed() >= Duration::from_secs(30) {
            break Instant::now();
        }
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok((data, n, _)) => {
                last = Instant::now();
                let n = n.min(remaining * channels);
                remaining -= n / channels;
                downmix(&data[..n], channels, &mut converter.input)?;
                if remaining == 0 {
                    break last;
                }
                let block = converter.drain(false);
                if !block.is_empty() {
                    r.push(&block)?;
                    progress(Progress::Level(
                        block.iter().fold(0f32, |a, x| a.max(x.abs())),
                        r.language(),
                    ));
                }
            }
            Err(RecvTimeoutError::Timeout) if last.elapsed() < Duration::from_secs(3) => (),
            _ => bail!("Microphone stopped delivering audio. Reconnect and retry."),
        }
    };
    drop(stream);
    progress(Progress::Stopped);
    ensure!(
        !failed.load(Ordering::Acquire),
        "Audio interrupted. Retry recording."
    );
    for (data, n, at) in rx.try_iter() {
        if at > release || remaining == 0 {
            break;
        }
        let n = n.min(remaining * channels);
        remaining -= n / channels;
        downmix(&data[..n], channels, &mut converter.input)?
    }
    r.push(&converter.drain(true))?;
    r.finalize(release, compare, None, false)
}

#[derive(Debug, Clone)]
pub struct LiveUpdate {
    pub elapsed_secs: f32,
    pub level: f32,
    pub language: Option<String>,
    pub partial: String,
    pub finalizing: bool,
    pub verifying: bool,
}

/// Interactive desktop capture with device selection, atomic stop/cancel flags,
/// optional unlimited duration (`max_seconds == 0`), real-time partial updates,
/// and optional post-recording double-check via temporary WAV (`verify_tmp_dir`).
#[allow(clippy::too_many_arguments)]
pub fn live_capture(
    mut r: Recording<'_>,
    device_name: Option<&str>,
    stop: &Arc<AtomicBool>,
    cancel: &Arc<AtomicBool>,
    max_seconds: u64,
    compare: bool,
    verify_tmp_dir: Option<&Path>,
    mixed_language: bool,
    mut on_update: impl FnMut(LiveUpdate),
) -> Result<Report> {
    let unlimited = max_seconds == 0;
    let limit_secs = if unlimited { 0 } else { max_seconds.clamp(5, 3600) };
    let device = pick_input_device(device_name)?;
    let config = device
        .default_input_config()
        .context("Check Windows microphone access")?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    ensure!(
        (8000..=192000).contains(&rate) && rate.is_multiple_of(100) && (1..=8).contains(&channels),
        "Choose a standard 44.1 or 48 kHz microphone format"
    );
    let mut converter = Converter {
        input: Vec::new(),
        rate,
        history: false,
    };
    let (tx, rx) = mpsc::sync_channel(16384);
    let overflow = Arc::new(AtomicBool::new(false));
    let disconnected = Arc::new(AtomicBool::new(false));
    let overflow_cb = overflow.clone();
    let disconnected_cb = disconnected.clone();
    macro_rules! open {
        ($sample:ty) => {
            device.build_input_stream(
                config.clone().into(),
                move |data: &[$sample], _| {
                    let size = 1024 / channels * channels;
                    for values in data.chunks(size) {
                        let mut packet = [0f32; 1024];
                        for (out, input) in packet.iter_mut().zip(values) {
                            *out = <f32 as cpal::FromSample<$sample>>::from_sample_(*input);
                        }
                        if tx.try_send((packet, values.len(), Instant::now())).is_err() {
                            overflow_cb.store(true, Ordering::Release);
                            return;
                        }
                    }
                },
                move |_| disconnected_cb.store(true, Ordering::Release),
                None,
            )?
        };
    }
    let stream = match config.sample_format() {
        SampleFormat::F32 => open!(f32),
        SampleFormat::I16 => open!(i16),
        SampleFormat::I32 => open!(i32),
        _ => bail!("Unsupported microphone format. Select PCM16 or float in Windows Settings."),
    };
    stream.play()?;
    let started = Instant::now();
    let mut last_audio = started;
    let mut last_emit = Instant::now() - Duration::from_millis(200);
    let mut remaining = if unlimited {
        None
    } else {
        Some(rate as usize * limit_secs as usize)
    };
    let mut peak_window = 0f32;
    let mut last_partial = String::new();
    let release = loop {
        ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
        ensure!(
            !overflow.load(Ordering::Acquire),
            "Audio buffer overflowed on this device. Close heavy apps and retry."
        );
        if disconnected.load(Ordering::Acquire) && last_audio.elapsed() > Duration::from_secs(3) {
            bail!("Microphone disconnected during recording. Check Windows sound settings and retry.");
        }
        if stop.load(Ordering::Acquire)
            || (!unlimited && started.elapsed() >= Duration::from_secs(limit_secs))
        {
            break Instant::now();
        }
        match rx.recv_timeout(Duration::from_millis(8)) {
            Ok((first_data, first_n, _)) => {
                last_audio = Instant::now();
                disconnected.store(false, Ordering::Release);
                let mut got_any = false;
                let mut done = false;
                let mut push_packet = |data: [f32; 1024], n: usize| -> Result<bool> {
                    let n = if let Some(rem) = remaining {
                        n.min(rem * channels)
                    } else {
                        n
                    };
                    if let Some(rem) = &mut remaining {
                        *rem = rem.saturating_sub(n / channels);
                    }
                    downmix(&data[..n], channels, &mut converter.input)?;
                    got_any = true;
                    Ok(remaining == Some(0))
                };
                if push_packet(first_data, first_n)? {
                    done = true;
                }
                // Drain already-queued packets in a batch so slower CPUs never fall behind
                if !done {
                    for (data, n, _) in rx.try_iter().take(256) {
                        if push_packet(data, n)? {
                            done = true;
                            break;
                        }
                    }
                }
                drop(push_packet);
                if done {
                    break last_audio;
                }
                if got_any {
                    let block = converter.drain(false);
                    if !block.is_empty() {
                        let lvl = block.iter().fold(0f32, |a, x| a.max(x.abs()));
                        peak_window = peak_window.max(lvl);
                        r.push(&block)?;
                        let partial = r.partial_text();
                        let changed = partial != last_partial;
                        if changed || last_emit.elapsed() >= Duration::from_millis(28) {
                            last_partial = partial.clone();
                            on_update(LiveUpdate {
                                elapsed_secs: started.elapsed().as_secs_f32(),
                                level: peak_window.min(1.0),
                                language: r.language().map(str::to_owned),
                                partial,
                                finalizing: false,
                                verifying: false,
                            });
                            peak_window *= 0.42;
                            last_emit = Instant::now();
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) if last_audio.elapsed() < Duration::from_secs(15) => {
                if last_emit.elapsed() >= Duration::from_millis(120) {
                    on_update(LiveUpdate {
                        elapsed_secs: started.elapsed().as_secs_f32(),
                        level: peak_window.min(1.0),
                        language: r.language().map(str::to_owned),
                        partial: last_partial.clone(),
                        finalizing: false,
                        verifying: false,
                    });
                    peak_window *= 0.55;
                    last_emit = Instant::now();
                }
            }
            _ => bail!("Microphone stopped delivering audio. Reconnect and retry."),
        }
    };
    drop(stream);
    let _ = release;
    ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
    on_update(LiveUpdate {
        elapsed_secs: started.elapsed().as_secs_f32(),
        level: 0.0,
        language: r.language().map(str::to_owned),
        partial: last_partial,
        finalizing: true,
        verifying: verify_tmp_dir.is_some(),
    });
    // Flush ALL remaining captured packets unconditionally so the last spoken words are never cut off
    for (data, n, _) in rx.try_iter() {
        if remaining == Some(0) {
            break;
        }
        let n = if let Some(rem) = remaining {
            n.min(rem * channels)
        } else {
            n
        };
        if let Some(rem) = &mut remaining {
            *rem = rem.saturating_sub(n / channels);
        }
        downmix(&data[..n], channels, &mut converter.input)?
    }
    r.push(&converter.drain(true))?;
    r.finalize(release, compare, verify_tmp_dir, mixed_language)
}

/// Lightweight real-time audio player for decoded 16 kHz mono `f32` samples.
/// Uses linear interpolation to match any Windows output sample rate cleanly.
pub struct AudioPlayer {
    _stream: cpal::Stream,
    samples: Arc<Vec<f32>>,
    cursor: Arc<std::sync::atomic::AtomicUsize>,
    end_sample: Arc<std::sync::atomic::AtomicUsize>,
    playing: Arc<AtomicBool>,
    volume_bits: Arc<std::sync::atomic::AtomicU32>,
}

impl AudioPlayer {
    pub fn new(samples: Arc<Vec<f32>>) -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("No audio output device available."))?;
        let config = device
            .default_output_config()
            .context("Could not query audio output format")?;
        let out_rate = config.sample_rate() as f64;
        let out_channels = config.channels() as usize;

        let cursor = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let end_sample = Arc::new(std::sync::atomic::AtomicUsize::new(samples.len()));
        let playing = Arc::new(AtomicBool::new(false));
        let volume_bits = Arc::new(std::sync::atomic::AtomicU32::new(1.0f32.to_bits()));

        let c_samples = samples.clone();
        let c_cursor = cursor.clone();
        let c_end = end_sample.clone();
        let c_playing = playing.clone();
        let c_vol = volume_bits.clone();
        let mut frac_pos: f64 = 0.0;
        let step = 16_000.0 / out_rate.max(8_000.0);

        macro_rules! build_out {
            ($ty:ty) => {
                device.build_output_stream(
                    config.clone().into(),
                    move |data: &mut [$ty], _| {
                        if !c_playing.load(Ordering::Acquire) {
                            frac_pos = c_cursor.load(Ordering::Acquire) as f64;
                            for s in data.iter_mut() {
                                *s = <$ty as cpal::FromSample<f32>>::from_sample_(0.0);
                            }
                            return;
                        }
                        let vol = f32::from_bits(c_vol.load(Ordering::Acquire)).clamp(0.0, 1.0);
                        let end = c_end.load(Ordering::Acquire).min(c_samples.len());
                        let shared_cur = c_cursor.load(Ordering::Acquire);
                        if (frac_pos - shared_cur as f64).abs() > 1600.0 {
                            frac_pos = shared_cur as f64;
                        }
                        for frame in data.chunks_mut(out_channels) {
                            let idx = frac_pos as usize;
                            let sample = if idx >= end || end == 0 {
                                c_playing.store(false, Ordering::Release);
                                c_cursor.store(end, Ordering::Release);
                                0.0
                            } else {
                                let t = (frac_pos - idx as f64) as f32;
                                let s0 = c_samples[idx];
                                let s1 = c_samples.get(idx + 1).copied().unwrap_or(s0);
                                frac_pos += step;
                                (s0 + (s1 - s0) * t) * vol
                            };
                            let out_v = <$ty as cpal::FromSample<f32>>::from_sample_(sample);
                            for ch in frame.iter_mut() {
                                *ch = out_v;
                            }
                        }
                        if c_playing.load(Ordering::Acquire) {
                            c_cursor.store((frac_pos as usize).min(end), Ordering::Release);
                        }
                    },
                    |_| {},
                    None,
                )?
            };
        }

        let stream = match config.sample_format() {
            SampleFormat::F32 => build_out!(f32),
            SampleFormat::I16 => build_out!(i16),
            SampleFormat::I32 => build_out!(i32),
            _ => bail!("Unsupported output audio format"),
        };
        stream.play()?;

        Ok(Self {
            _stream: stream,
            samples,
            cursor,
            end_sample,
            playing,
            volume_bits,
        })
    }

    pub fn play_range(&self, start_s: f32, end_s: f32) {
        let len = self.samples.len();
        let start = ((start_s.max(0.0) * 16_000.0).round() as usize).min(len);
        let end = ((end_s.max(0.0) * 16_000.0).round() as usize).min(len).max(start);
        self.cursor.store(start, Ordering::Release);
        self.end_sample.store(end, Ordering::Release);
        self.playing.store(end > start, Ordering::Release);
    }

    pub fn pause(&self) {
        self.playing.store(false, Ordering::Release);
    }

    pub fn seek(&self, secs: f32) {
        let pos = ((secs.max(0.0) * 16_000.0).round() as usize).min(self.samples.len());
        self.cursor.store(pos, Ordering::Release);
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Release);
    }

    pub fn position_s(&self) -> f32 {
        self.cursor.load(Ordering::Acquire) as f32 / 16_000.0
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn continuous_filter_matches_whole_file() {
        for rate in [8000, 16000, 44100, 48000, 96000] {
            let data: Vec<f32> = (0..rate + 73).map(|i| (i as f32 * 0.07).sin()).collect();
            let mut c = Converter {
                rate,
                input: vec![],
                history: false,
            };
            let mut result = vec![];
            for chunk in data.chunks(347) {
                c.input.extend_from_slice(chunk);
                result.extend(c.drain(false));
            }
            result.extend(c.drain(true));
            assert_eq!(result, tinyasr::lid::resample(&data, rate, 16000));
        }
    }
    #[test]
    fn stereo_and_bad_input() {
        let mut x = vec![];
        downmix(&[1., -1., 0., 1.], 2, &mut x).unwrap();
        assert_eq!(x, [0., 0.5]);
        assert!(downmix(&[0.], 2, &mut x).is_err());
        assert!(downmix(&[f32::NAN], 1, &mut x).is_err());
    }
}
