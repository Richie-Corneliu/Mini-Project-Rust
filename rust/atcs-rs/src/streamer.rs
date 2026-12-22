use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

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

fn probe_dimensions(ffprobe: Option<&Path>, source: &str) -> (u32, u32) {
    let Some(probe) = ffprobe else {
        return (1280, 720);
    };
    let mut cmd = Command::new(probe);
    if source.starts_with("rtsp://") {
        cmd.args(["-rtsp_transport", "tcp", "-timeout", "8000000"]);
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
            return (w, h);
        }
    }
    (1280, 720)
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

pub struct VideoStreamer {
    latest: Arc<Mutex<Option<FramePacket>>>,
    frame_notify: Arc<Notify>,
    reconnecting: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl VideoStreamer {
    pub fn start(node_id: String, source: String, backoff_sec: f64) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let frame_notify = Arc::new(Notify::new());
        let reconnecting = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let l2 = latest.clone();
        let n2 = frame_notify.clone();
        let r2 = reconnecting.clone();
        let s2 = stop.clone();

        let handle = std::thread::Builder::new()
            .name(format!("stream-{node_id}"))
            .spawn(move || {
                let backoff = Duration::from_secs_f64(backoff_sec.max(0.5));
                let Some(ffmpeg_bin) = find_ffmpeg() else {
                    tracing::error!("[{node_id}] ffmpeg.exe not found; stream disabled");
                    r2.store(true, Ordering::Relaxed);
                    return;
                };
                let ffprobe_bin = find_ffprobe();
                let mut cached_dims: Option<(u32, u32)> = None;
                let is_rtsp = source.starts_with("rtsp://");
                let is_local_file = !is_rtsp && Path::new(&source).is_file();

                while !s2.load(Ordering::Relaxed) {
                    let (w, h) = match cached_dims {
                        Some(d) => d,
                        None => {
                            let d = probe_dimensions(ffprobe_bin.as_deref(), &source);
                            cached_dims = Some(d);
                            d
                        }
                    };
                    let frame_bytes = (w as usize) * (h as usize) * 3;
                    let mut cmd = Command::new(&ffmpeg_bin);
                    // CPU decoding + default probe avoids HEVC mid-GOP `PPS id out of range` hangs seen with d3d11va/nobuffer.
                    cmd.args(["-hide_banner", "-loglevel", "error"]);
                    if is_rtsp {
                        cmd.args([
                            "-rtsp_transport",
                            "tcp",
                            "-timeout",
                            "8000000",
                            "-fflags",
                            "+discardcorrupt",
                            "-err_detect",
                            "ignore_err",
                            "-max_delay",
                            "500000",
                        ]);
                    } else if is_local_file {
                        cmd.args(["-stream_loop", "-1", "-re"]);
                    } else {
                        cmd.args(["-flags", "low_delay"]);
                    }
                    cmd.args([
                        "-i",
                        &source,
                        "-fps_mode",
                        "passthrough",
                        "-vf",
                        &format!("scale={w}:{h}"),
                        "-f",
                        "rawvideo",
                        "-pix_fmt",
                        "rgb24",
                        "pipe:1",
                    ]);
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
                            std::thread::sleep(backoff);
                            continue;
                        }
                    };

                    let Some(mut stdout) = child.stdout.take() else {
                        let _ = child.kill();
                        let _ = child.wait();
                        r2.store(true, Ordering::Relaxed);
                        std::thread::sleep(backoff);
                        continue;
                    };

                    let stderr_pipe = child.stderr.take();
                    let err_buf = Arc::new(Mutex::new(String::new()));
                    let err_buf_bg = err_buf.clone();
                    let err_thread = stderr_pipe.map(|mut se| {
                        std::thread::spawn(move || {
                            let mut s = String::new();
                            let _ = se.read_to_string(&mut s);
                            if let Ok(mut g) = err_buf_bg.lock() {
                                *g = s;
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
                    if !s2.load(Ordering::Relaxed) && got_frames == 0 {
                        let msg = err_buf
                            .lock()
                            .ok()
                            .map(|g| g.lines().last().unwrap_or("").to_string())
                            .unwrap_or_default();
                        if !msg.is_empty() {
                            tracing::warn!("[{node_id}] ffmpeg stream closed before frame: {msg}");
                        }
                    }
                    if !s2.load(Ordering::Relaxed) {
                        std::thread::sleep(backoff);
                    }
                }
            })
            .ok();

        Self {
            latest,
            frame_notify,
            reconnecting,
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
