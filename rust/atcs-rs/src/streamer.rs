use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

#[derive(Debug, Clone)]
pub struct StreamOptions {
    pub backoff_sec: f64,
    pub rtsp_timeout_sec: f64,
    pub rtsp_probesize: u64,
    pub rtsp_analyzeduration_us: u64,
}

impl Default for StreamOptions {
    fn default() -> Self {
        Self {
            backoff_sec: 2.0,
            rtsp_timeout_sec: 15.0,
            rtsp_probesize: 1_000_000,
            rtsp_analyzeduration_us: 2_000_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FramePacket {
    pub rgb: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub captured_at: Instant,
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    find_binary("ffmpeg.exe")
}

pub fn find_ffprobe() -> Option<PathBuf> {
    find_binary("ffprobe.exe")
}

fn find_binary(name: &str) -> Option<PathBuf> {
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let winget_link = PathBuf::from(&local)
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
            .join(name);
        if winget_link.is_file() {
            return Some(winget_link);
        }
        let pkg_dir = PathBuf::from(&local)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if let Ok(entries) = std::fs::read_dir(pkg_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("Gyan.FFmpeg"))
                    && let Some(found) = walk_find(&p, name, 4)
                {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn walk_find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir()
                && let Some(found) = walk_find(&p, name, depth - 1)
            {
                return Some(found);
            }
        }
    }
    None
}

fn probe_dimensions(
    ffprobe: Option<&Path>,
    source: &str,
    rtsp_timeout_us: u64,
) -> Option<(u32, u32)> {
    let probe = ffprobe?;
    let mut cmd = Command::new(probe);
    let timeout_str = rtsp_timeout_us.to_string();
    if source.starts_with("rtsp://") {
        cmd.args([
            "-rtsp_transport",
            "tcp",
            "-allowed_media_types",
            "video",
            "-timeout",
            &timeout_str,
        ]);
    }
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-of",
        "csv=p=0:s=x",
        source,
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    if let Ok(out) = cmd.output()
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        if let Some((w_s, h_s)) = txt.trim().split_once('x')
            && let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>())
            && w > 0
            && h > 0
        {
            return Some((w, h));
        }
    }
    None
}

fn sample_frame_hash(buf: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let step = (buf.len() / 512).max(1);
    for &b in buf.iter().step_by(step) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn ffmpeg_input_args(is_rtsp: bool, is_local_file: bool, opts: &StreamOptions) -> Vec<String> {
    if is_rtsp {
        let timeout_us = (opts.rtsp_timeout_sec.clamp(3.0, 60.0) * 1_000_000.0).round() as u64;
        let probesize = opts.rtsp_probesize.clamp(256_000, 10_000_000);
        let analyzeduration = opts.rtsp_analyzeduration_us.clamp(500_000, 10_000_000);
        vec![
            "-rtsp_transport".to_string(),
            "tcp".to_string(),
            "-allowed_media_types".to_string(),
            "video".to_string(),
            "-timeout".to_string(),
            timeout_us.to_string(),
            "-probesize".to_string(),
            probesize.to_string(),
            "-analyzeduration".to_string(),
            analyzeduration.to_string(),
            "-flags".to_string(),
            "low_delay".to_string(),
            "-err_detect".to_string(),
            "ignore_err".to_string(),
        ]
    } else if is_local_file {
        vec!["-stream_loop".to_string(), "-1".to_string(), "-re".to_string()]
    } else {
        vec!["-flags".to_string(), "low_delay".to_string()]
    }
}

fn ffmpeg_output_args(w: u32, h: u32) -> Vec<String> {
    vec![
        "-an".to_string(),
        "-sn".to_string(),
        "-dn".to_string(),
        "-fps_mode".to_string(),
        "vfr".to_string(),
        "-vf".to_string(),
        format!("scale={w}:{h}"),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgb24".to_string(),
        "pipe:1".to_string(),
    ]
}

fn stderr_line_priority(line: &str) -> u8 {
    let low = line.to_ascii_lowercase();
    if [
        "failed reading rtsp",
        "error during demuxing",
        "error number",
        "connection refused",
        "connection reset",
        "server returned",
        "end of file",
        "timed out",
        "invalid argument",
        "non monotonically increasing",
        "could not open",
        "401 unauthorized",
        "404 not found",
        "503 service",
    ]
    .iter()
    .any(|needle| low.contains(needle))
    {
        return 2;
    }
    if [
        "corrupt decoded frame",
        "concealing ",
        "deprecated pixel format",
        "increasing reorder buffer",
        "vps 0 does not exist",
        "last message repeated",
        "skipping nalu",
        "out of range intra chroma",
        "mb_type ",
        "error while decoding mb",
        "corrupted macroblock",
        "sps_id ",
        "pps_id ",
        "nal size exceeds length",
    ]
    .iter()
    .any(|needle| low.contains(needle))
    {
        return 0;
    }
    1
}

fn truncate_512(s: &str) -> String {
    s.chars().take(512).collect()
}

fn pick_diagnostic_stderr(lines: impl IntoIterator<Item = String>) -> String {
    let mut best_p2 = String::new();
    let mut best_p1 = String::new();
    let mut best_p0 = String::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match stderr_line_priority(trimmed) {
            2 => best_p2 = truncate_512(trimmed),
            1 => best_p1 = truncate_512(trimmed),
            _ => best_p0 = truncate_512(trimmed),
        }
    }
    if !best_p2.is_empty() {
        best_p2
    } else if !best_p1.is_empty() {
        best_p1
    } else {
        best_p0
    }
}

fn next_reconnect_backoff(got_frames: u64, consecutive_failures: u32, base_sec: f64) -> Duration {
    let max_sec = (base_sec.max(0.5) * 4.0).clamp(4.0, 16.0);
    if got_frames >= 5 {
        Duration::from_millis(500)
    } else {
        let exp = consecutive_failures.saturating_sub(1).min(5) as i32;
        let secs = (0.5 * 2.0_f64.powi(exp)).min(max_sec);
        Duration::from_secs_f64(secs)
    }
}

fn sleep_interruptible(stop: &AtomicBool, delay: Duration) {
    let mut remaining = delay;
    let step = Duration::from_millis(100);
    while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
        let chunk = remaining.min(step);
        std::thread::sleep(chunk);
        remaining = remaining.saturating_sub(chunk);
    }
}

pub struct VideoStreamer {
    latest: Arc<Mutex<Option<FramePacket>>>,
    frame_notify: Arc<Notify>,
    reconnecting: Arc<AtomicBool>,
    reconnect_count: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl VideoStreamer {
    pub fn start(node_id: String, source: String, backoff_sec: f64) -> Self {
        Self::start_with_options(
            node_id,
            source,
            StreamOptions {
                backoff_sec,
                ..Default::default()
            },
        )
    }

    pub fn start_with_options(node_id: String, source: String, opts: StreamOptions) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let frame_notify = Arc::new(Notify::new());
        let reconnecting = Arc::new(AtomicBool::new(false));
        let reconnect_count = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let l2 = latest.clone();
        let n2 = frame_notify.clone();
        let r2 = reconnecting.clone();
        let rc2 = reconnect_count.clone();
        let s2 = stop.clone();

        let handle = std::thread::Builder::new()
            .name(format!("stream-{node_id}"))
            .spawn(move || {
                let Some(ffmpeg_bin) = find_ffmpeg() else {
                    tracing::error!("[{node_id}] ffmpeg.exe not found; stream disabled");
                    r2.store(true, Ordering::Relaxed);
                    return;
                };
                let ffprobe_bin = find_ffprobe();
                let mut cached_dims: Option<(u32, u32)> = None;
                let mut consecutive_failures: u32 = 0;
                let is_rtsp = source.starts_with("rtsp://");
                let is_local_file = !is_rtsp && Path::new(&source).is_file();
                let rtsp_timeout_us =
                    (opts.rtsp_timeout_sec.clamp(3.0, 60.0) * 1_000_000.0).round() as u64;

                while !s2.load(Ordering::Relaxed) {
                    let (w, h) = match cached_dims {
                        Some(d) => d,
                        None => match probe_dimensions(
                            ffprobe_bin.as_deref(),
                            &source,
                            rtsp_timeout_us,
                        ) {
                            Some(d) => {
                                cached_dims = Some(d);
                                d
                            }
                            None => (1280, 720),
                        },
                    };
                    let frame_bytes = (w as usize) * (h as usize) * 3;
                    let mut cmd = Command::new(&ffmpeg_bin);
                    // CPU decoding + bounded probe avoids HEVC mid-GOP `PPS id out of range` hangs seen with d3d11va/nobuffer,
                    // while avoiding `+discardcorrupt` prevents H.264 WAN frame drops and `warning` surfaces RTSP EOF causes.
                    cmd.args(["-hide_banner", "-loglevel", "warning"]);
                    cmd.args(ffmpeg_input_args(is_rtsp, is_local_file, &opts));
                    cmd.args(["-i", &source]);
                    cmd.args(ffmpeg_output_args(w, h));
                    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x08000000);
                    }

                    let mut child: Child = match cmd.spawn() {
                        Ok(c) => c,
                        Err(e) => {
                            tracing::warn!("[{node_id}] ffmpeg spawn failed: {e}");
                            r2.store(true, Ordering::Relaxed);
                            consecutive_failures = consecutive_failures.saturating_add(1);
                            let delay =
                                next_reconnect_backoff(0, consecutive_failures, opts.backoff_sec);
                            sleep_interruptible(&s2, delay);
                            continue;
                        }
                    };

                    let Some(mut stdout) = child.stdout.take() else {
                        let _ = child.kill();
                        let _ = child.wait();
                        r2.store(true, Ordering::Relaxed);
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        let delay =
                            next_reconnect_backoff(0, consecutive_failures, opts.backoff_sec);
                        sleep_interruptible(&s2, delay);
                        continue;
                    };

                    let stderr_pipe = child.stderr.take();
                    let err_buf = Arc::new(Mutex::new(String::new()));
                    let err_buf_bg = err_buf.clone();
                    let err_thread = stderr_pipe.map(|se| {
                        std::thread::spawn(move || {
                            let reader = BufReader::new(se);
                            let diag = pick_diagnostic_stderr(reader.lines().map_while(Result::ok));
                            if !diag.is_empty()
                                && let Ok(mut g) = err_buf_bg.lock()
                            {
                                *g = diag;
                            }
                        })
                    });

                    let mut buf = vec![0u8; frame_bytes];
                    let mut got_frames = 0u64;
                    let mut last_hash = 0u64;
                    let mut same_since: Option<Instant> = None;
                    while !s2.load(Ordering::Relaxed) {
                        match stdout.read_exact(&mut buf) {
                            Ok(()) => {
                                got_frames += 1;
                                let h_now = sample_frame_hash(&buf);
                                if is_rtsp && got_frames > 1 && h_now == last_hash {
                                    if same_since.get_or_insert_with(Instant::now).elapsed()
                                        >= Duration::from_secs(15)
                                    {
                                        tracing::warn!(
                                            "[{node_id}] RTSP frame frozen for 15s; restarting ffmpeg"
                                        );
                                        r2.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                } else {
                                    last_hash = h_now;
                                    same_since = None;
                                }
                                r2.store(false, Ordering::Relaxed);
                                let pkt = FramePacket {
                                    rgb: Arc::new(buf.clone()),
                                    width: w,
                                    height: h,
                                    captured_at: Instant::now(),
                                };
                                if let Ok(mut g) = l2.lock() {
                                    *g = Some(pkt);
                                }
                                n2.notify_one();
                            }
                            Err(_) => {
                                r2.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(t) = err_thread {
                        let _ = t.join();
                    }
                    if !s2.load(Ordering::Relaxed) {
                        if got_frames > 0 {
                            rc2.fetch_add(1, Ordering::Relaxed);
                        }
                        if got_frames >= 5 {
                            consecutive_failures = 0;
                        } else {
                            consecutive_failures = consecutive_failures.saturating_add(1);
                        }
                        let msg = err_buf
                            .lock()
                            .ok()
                            .map(|g| g.clone())
                            .unwrap_or_default();
                        if got_frames == 0 {
                            if !msg.is_empty() {
                                tracing::warn!("[{node_id}] ffmpeg stream closed before frame: {msg}");
                            }
                        } else if msg.is_empty() {
                            tracing::warn!("[{node_id}] ffmpeg stream exited after {got_frames} frames");
                        } else {
                            tracing::warn!(
                                "[{node_id}] ffmpeg stream exited after {got_frames} frames: {msg}"
                            );
                        }
                        let delay = next_reconnect_backoff(
                            got_frames,
                            consecutive_failures,
                            opts.backoff_sec,
                        );
                        sleep_interruptible(&s2, delay);
                    }
                }
            })
            .ok();

        Self {
            latest,
            frame_notify,
            reconnecting,
            reconnect_count,
            stop,
            handle,
        }
    }

    pub fn take_latest(&self) -> Option<FramePacket> {
        self.latest.lock().ok().and_then(|mut g| g.take())
    }

    pub async fn wait_for_frame(&self) {
        self.frame_notify.notified().await;
    }

    pub fn is_reconnecting(&self) -> bool {
        self.reconnecting.load(Ordering::Relaxed)
    }

    pub fn reconnect_count(&self) -> u64 {
        self.reconnect_count.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.frame_notify.notify_waiters();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for VideoStreamer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtsp_args_keep_low_delay_and_avoid_discardcorrupt() {
        let opts = StreamOptions::default();
        let args = ffmpeg_input_args(true, false, &opts);
        assert!(args.windows(2).any(|w| w == ["-rtsp_transport", "tcp"]));
        assert!(args.windows(2).any(|w| w == ["-allowed_media_types", "video"]));
        assert!(args.windows(2).any(|w| w == ["-timeout", "15000000"]));
        assert!(args.windows(2).any(|w| w == ["-probesize", "1000000"]));
        assert!(args.windows(2).any(|w| w == ["-analyzeduration", "2000000"]));
        assert!(args.windows(2).any(|w| w == ["-flags", "low_delay"]));
        assert!(args.windows(2).any(|w| w == ["-err_detect", "ignore_err"]));
        assert!(!args.iter().any(|a| a == "+discardcorrupt"));
        assert!(!args.iter().any(|a| a == "nobuffer"));
        assert!(!args.iter().any(|a| a == "-max_delay"));
    }

    #[test]
    fn output_args_strip_audio_and_enforce_monotonic_vfr() {
        let args = ffmpeg_output_args(1280, 720);
        assert!(args.iter().any(|a| a == "-an"));
        assert!(args.iter().any(|a| a == "-sn"));
        assert!(args.iter().any(|a| a == "-dn"));
        assert!(args.windows(2).any(|w| w == ["-fps_mode", "vfr"]));
        assert!(args.windows(2).any(|w| w == ["-vf", "scale=1280:720"]));
        assert!(!args.iter().any(|a| a.contains("settb=")));
        assert!(!args.iter().any(|a| a == "drop"));
        assert!(!args.iter().any(|a| a == "passthrough"));
    }

    #[test]
    fn local_file_and_device_args() {
        let opts = StreamOptions::default();
        let file_args = ffmpeg_input_args(false, true, &opts);
        assert!(file_args.windows(2).any(|w| w == ["-stream_loop", "-1"]));
        assert!(file_args.iter().any(|a| a == "-re"));

        let dev_args = ffmpeg_input_args(false, false, &opts);
        assert_eq!(dev_args, vec!["-flags".to_string(), "low_delay".to_string()]);
    }

    #[test]
    fn reconnect_backoff_fast_after_frames_and_exponential_on_failures() {
        assert_eq!(next_reconnect_backoff(5, 3, 2.0), Duration::from_millis(500));
        assert_eq!(next_reconnect_backoff(120, 0, 2.0), Duration::from_millis(500));
        assert_eq!(next_reconnect_backoff(0, 1, 2.0), Duration::from_millis(500));
        assert_eq!(next_reconnect_backoff(0, 2, 2.0), Duration::from_secs(1));
        assert_eq!(next_reconnect_backoff(0, 3, 2.0), Duration::from_secs(2));
        assert_eq!(next_reconnect_backoff(0, 4, 2.0), Duration::from_secs(4));
        assert_eq!(next_reconnect_backoff(0, 5, 2.0), Duration::from_secs(8));
        assert_eq!(next_reconnect_backoff(0, 9, 2.0), Duration::from_secs(8));
    }

    #[test]
    fn diagnostic_stderr_prefers_transport_errors_over_decode_spam() {
        let lines = vec![
            "[in#0/rtsp @ 0x1] Failed reading RTSP data: End of file".to_string(),
            "[h264 @ 0x2] error while decoding MB 15 5".to_string(),
            "[vist#0:0/h264 @ 0x3] [dec:h264 @ 0x4] corrupt decoded frame".to_string(),
        ];
        assert_eq!(
            pick_diagnostic_stderr(lines),
            "[in#0/rtsp @ 0x1] Failed reading RTSP data: End of file"
        );
    }
}
