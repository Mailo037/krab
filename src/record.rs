//! Screen recording of a region.
//!
//! Frames are grabbed on a worker thread and streamed straight into an
//! encoder, so memory use stays flat no matter how long the recording runs.
//! Recordings can be saved as H.264 MP4 (with optional sound, using `ffmpeg`
//! when available or Windows Media Foundation natively on Windows) or as an
//! animated GIF.

use crate::annotate::{Annotation, Source};
use crate::audio;
use crate::capture::RegionGrabber;
use crate::geom::{Pt, RectI};
use crate::gfx::{theme, Canvas, Color};
use crate::output::unique_path;
use crate::platform;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Shared between the recording thread and the UI: stop, pause and the
/// recording clock (which stands still while paused).
pub struct Control {
    stop: AtomicBool,
    paused: AtomicBool,
    start: Instant,
    /// When it was stopped, as an offset from `start`; the clock ends there.
    stopped: OnceLock<Duration>,
    /// Pauses as offsets from `start`; the last one is open while paused.
    pauses: Mutex<Vec<(Duration, Option<Duration>)>>,
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Control {
    pub fn new() -> Control {
        Self::started_at(Instant::now())
    }

    /// A clock that started at `start` (for previews of a running recording).
    pub fn started_at(start: Instant) -> Control {
        Control {
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            start,
            stopped: OnceLock::new(),
            pauses: Mutex::new(Vec::new()),
        }
    }

    /// Wall time since the start, until it was stopped.
    fn wall(&self) -> Duration {
        self.stopped
            .get()
            .copied()
            .unwrap_or_else(|| self.start.elapsed())
    }

    pub fn stop(&self) {
        self.stopped.get_or_init(|| self.start.elapsed());
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn is_stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn set_paused(&self, on: bool) {
        let mut pauses = self.pauses.lock().unwrap();
        let now = self.wall();
        if on && !self.is_paused() {
            pauses.push((now, None));
        } else if !on && self.is_paused() {
            if let Some(last) = pauses.last_mut() {
                last.1 = Some(now);
            }
        }
        self.paused.store(on, Ordering::SeqCst);
    }

    /// Pause or resume; returns whether it is paused now.
    pub fn toggle_pause(&self) -> bool {
        let on = !self.is_paused();
        self.set_paused(on);
        on
    }

    /// Recorded time: wall time minus pauses.
    pub fn elapsed(&self) -> Duration {
        let pauses = self.pauses.lock().unwrap();
        let mut now = self.wall();
        let mut paused = Duration::ZERO;
        for (from, to) in pauses.iter() {
            match to {
                Some(to) => paused += *to - *from,
                None => now = now.min(*from),
            }
        }
        now.saturating_sub(paused)
    }

    /// Finished pauses in seconds since the start (wall time).
    pub fn pauses(&self) -> Vec<(f64, f64)> {
        let now = self.wall();
        self.pauses
            .lock()
            .unwrap()
            .iter()
            .map(|(a, b)| (a.as_secs_f64(), b.unwrap_or(now).as_secs_f64()))
            .collect()
    }
}

/// Markup drawn over a running recording. The window the user draws in is
/// kept out of the capture, so every frame gets the markup painted in here:
/// crisp, and without the toolbars around it.
#[derive(Debug, Default)]
pub struct LiveMarkup {
    list: Mutex<Vec<Annotation>>,
    /// UI scale of the monitor (text and step markers are sized by it).
    scale: f32,
}

impl LiveMarkup {
    pub fn new(scale: f32) -> LiveMarkup {
        LiveMarkup {
            list: Mutex::new(Vec::new()),
            scale,
        }
    }

    /// Replace the markup (pixels of the recorded monitor).
    pub fn set(&self, list: Vec<Annotation>) {
        *self.list.lock().unwrap() = list;
    }

    pub fn get(&self) -> Vec<Annotation> {
        self.list.lock().unwrap().clone()
    }

    /// Paint the markup onto a `w` x `h` frame whose top-left corner is at
    /// `origin` on the monitor.
    pub(crate) fn draw(&self, frame: &mut [u32], w: u32, h: u32, origin: (i32, i32)) {
        let list = self.list.lock().unwrap();
        if list.is_empty() || frame.len() != (w * h) as usize {
            return;
        }
        // Live markup never uses tools that read the picture underneath.
        let src = Source {
            px: &[],
            w: 0,
            h: 0,
        };
        let mut c = Canvas::new(frame, w, h).with_offset(-origin.0 as f32, -origin.1 as f32);
        for a in list.iter() {
            a.draw(&mut c, &src, self.scale);
        }
    }
}

/// Container format for screen recordings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mp4,
    Gif,
}

impl Format {
    pub fn parse(s: &str) -> Format {
        if s.trim().eq_ignore_ascii_case("gif") {
            Format::Gif
        } else {
            Format::Mp4
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Gif => "gif",
        }
    }
}

/// How to record.
#[derive(Clone, Debug)]
pub struct Settings {
    pub format: Format,
    pub fps: u32,
    pub dir: PathBuf,
    /// Show the mouse pointer in the video.
    pub cursor: bool,
    /// Highlight the pointer and its clicks.
    pub clicks: bool,
    pub audio: audio::Source,
    /// "auto" uses a hardware encoder when one works, "software" never does.
    pub encoder: String,
    /// Drawn into every frame.
    pub markup: Option<Arc<LiveMarkup>>,
}

pub struct Recorder {
    pub control: Arc<Control>,
}

impl Recorder {
    /// Start recording `local` (pixels, relative to monitor `monitor`).
    /// `on_done` runs on the worker thread once the file is finalized.
    pub fn start(
        monitor: usize,
        monitor_native: RectI,
        local: RectI,
        settings: Settings,
        on_done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) -> Recorder {
        let control = Arc::new(Control::new());
        let ctl = control.clone();
        std::thread::spawn(move || {
            platform::prefer_this_thread();
            on_done(run(monitor, monitor_native, even(local), &settings, &ctl));
        });
        Recorder { control }
    }

    pub fn stop(&self) {
        self.control.stop();
    }

    pub fn is_stopping(&self) -> bool {
        self.control.is_stopping()
    }
}

/// H.264 with 4:2:0 chroma needs even dimensions.
fn even(r: RectI) -> RectI {
    RectI::new(r.x, r.y, (r.w & !1).max(2), (r.h & !1).max(2))
}

/// The H.264 encoders Krab knows how to drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    Software,
    /// NVIDIA
    Nvenc,
    /// Intel Quick Sync
    Qsv,
    /// AMD
    Amf,
    /// Apple
    VideoToolbox,
}

impl Encoder {
    fn args(self) -> &'static [&'static str] {
        match self {
            Encoder::Software => &[
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
            ],
            Encoder::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "21",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ],
            Encoder::Qsv => &[
                "-c:v",
                "h264_qsv",
                "-preset",
                "faster",
                "-global_quality",
                "22",
                "-pix_fmt",
                "nv12",
            ],
            Encoder::Amf => &[
                "-c:v", "h264_amf", "-quality", "speed", "-rc", "cqp", "-qp_i", "20", "-qp_p",
                "22", "-pix_fmt", "yuv420p",
            ],
            Encoder::VideoToolbox => &[
                "-c:v",
                "h264_videotoolbox",
                "-b:v",
                "12M",
                "-pix_fmt",
                "yuv420p",
            ],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Encoder::Software => "x264 (CPU)",
            Encoder::Nvenc => "NVIDIA NVENC",
            Encoder::Qsv => "Intel Quick Sync",
            Encoder::Amf => "AMD AMF",
            Encoder::VideoToolbox => "Apple VideoToolbox",
        }
    }

    /// Hardware encoders worth trying on this platform, best first.
    fn candidates() -> &'static [Encoder] {
        if cfg!(windows) {
            &[Encoder::Nvenc, Encoder::Qsv, Encoder::Amf]
        } else if cfg!(target_os = "macos") {
            &[Encoder::VideoToolbox]
        } else {
            &[Encoder::Nvenc]
        }
    }
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    platform::prefer(&mut cmd);
    cmd
}

/// Run `cmd`, giving up after `limit`.
fn succeeds_within(mut cmd: Command, limit: Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Whether `ffmpeg` can be run (checked once).
pub fn ffmpeg_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut cmd = ffmpeg();
        cmd.arg("-version");
        succeeds_within(cmd, Duration::from_secs(5))
    })
}

/// The best encoder that actually works here, or `None` without ffmpeg.
/// Hardware encoders are listed by ffmpeg builds whether or not the
/// hardware is present, so each one is tried on a few blank frames. The
/// result is cached; [`warm_up`] gets it ready before it is needed.
pub fn best_encoder() -> Option<Encoder> {
    static BEST: OnceLock<Option<Encoder>> = OnceLock::new();
    *BEST.get_or_init(|| {
        if !ffmpeg_available() {
            return None;
        }
        let hw = Encoder::candidates().iter().copied().find(|enc| {
            let mut cmd = ffmpeg();
            cmd.args(["-hide_banner", "-loglevel", "error"])
                .args(["-f", "lavfi", "-i", "color=c=black:s=320x240:r=30"])
                .args(["-frames:v", "5"])
                .args(enc.args())
                .args(["-f", "null", "-"]);
            succeeds_within(cmd, Duration::from_secs(8))
        });
        Some(hw.unwrap_or(Encoder::Software))
    })
}

/// Find the encoder in the background (a recording is about to start).
pub fn warm_up() {
    std::thread::spawn(|| {
        best_encoder();
    });
}

fn choose_encoder(pref: &str, w: u32, h: u32) -> Option<Encoder> {
    let best = best_encoder()?;
    // Hardware encoders refuse very small frames.
    if pref.eq_ignore_ascii_case("software") || w < 160 || h < 128 {
        return Some(Encoder::Software);
    }
    Some(best)
}

fn run(
    monitor: usize,
    native: RectI,
    local: RectI,
    s: &Settings,
    control: &Arc<Control>,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&s.dir).map_err(|e| e.to_string())?;
    let mut grabber = RegionGrabber::new(monitor, native, local, s.cursor)?;
    let (w, h) = (grabber.w, grabber.h);
    let origin = (native.x + local.x, native.y + local.y);
    let mut pointer = PointerMarks::new(s.clicks, origin);
    let markup = s.markup.clone();
    let mut grab = |frame: &mut Vec<u32>| {
        grabber.grab(frame)?;
        if let Some(m) = &markup {
            m.draw(frame, w, h, (local.x, local.y));
        }
        pointer.draw(frame, w, h);
        Ok(())
    };
    let fps = s.fps.max(1);
    if s.format == Format::Gif {
        let path = unique_path(&s.dir, "Krab", "gif");
        return encode_gif(&mut grab, w, h, fps.min(12), &path, control);
    }

    let path = unique_path(&s.dir, "Krab", "mp4");
    let enc = choose_encoder(&s.encoder, w, h);
    #[cfg(not(windows))]
    if enc.is_none() {
        return Err(
            "MP4 recording needs ffmpeg (install ffmpeg or switch to GIF in Settings)".into(),
        );
    }
    // Sound on Windows is lined up with the recording clock; elsewhere it
    // begins when its capture does, and the picture has to begin with it.
    let t0 = if cfg!(windows) || s.audio == audio::Source::Off {
        Duration::ZERO
    } else {
        control.elapsed()
    };
    let audio = (s.audio != audio::Source::Off)
        .then(|| audio::Capture::start(s.audio, &s.dir, control.clone()));
    let video = match &audio {
        Some(_) => s
            .dir
            .join(format!(".krab-video-{}.mp4", std::process::id())),
        None => path.clone(),
    };
    let use_ffmpeg = enc.is_some();
    let result: Result<PathBuf, String> = match enc {
        Some(enc) => {
            let mut r = encode_mp4(&mut grab, w, h, fps, &video, control, t0, enc);
            if let Err(e) = &r {
                // A hardware encoder that fails right away: carry on in software.
                if enc != Encoder::Software && e.frames < 2 * fps as u64 && !control.is_stopping() {
                    eprintln!("krab: {} failed ({}), using x264", enc.label(), e.msg);
                    r = encode_mp4(&mut grab, w, h, fps, &video, control, t0, Encoder::Software);
                }
            }
            r.map_err(|e| e.msg)
        }
        None => {
            #[cfg(windows)]
            {
                mf::encode_mp4(&mut grab, w, h, fps, &video, control, t0)
            }
            #[cfg(not(windows))]
            {
                unreachable!()
            }
        }
    };
    let tracks = audio.map(|a| a.finish()).unwrap_or_default();
    let cleanup = |tracks: &[audio::Track]| {
        for t in tracks {
            let _ = std::fs::remove_file(&t.path);
        }
    };
    if let Err(msg) = result {
        cleanup(&tracks);
        let _ = std::fs::remove_file(&video);
        return Err(msg);
    }
    if video == path {
        return Ok(path);
    }
    if !tracks.is_empty() {
        let muxed = if use_ffmpeg {
            audio::mux(&video, &tracks, &path)
        } else {
            #[cfg(windows)]
            {
                mf::mux(&video, &tracks, &path)
            }
            #[cfg(not(windows))]
            {
                Err("ffmpeg unavailable".into())
            }
        };
        match muxed {
            Ok(()) => {
                cleanup(&tracks);
                let _ = std::fs::remove_file(&video);
                return Ok(path);
            }
            Err(e) => eprintln!("krab: could not add the sound: {e}"),
        }
    }
    cleanup(&tracks);
    std::fs::rename(&video, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Where frames come from: fills the buffer with `w * h` `0xFFRRGGBB` pixels.
pub type FrameSource<'a> = &'a mut dyn FnMut(&mut Vec<u32>) -> Result<(), String>;

pub struct EncodeError {
    pub msg: String,
    /// Frames handed to the encoder before it failed.
    pub frames: u64,
}

/// Frames waiting for the encoder; beyond that, new ones are skipped.
const QUEUE: usize = 3;

enum Msg {
    /// Pixels and the slot (in frames since the start) they were grabbed in.
    Frame(Vec<u32>, u64),
    /// The recording ends in this slot.
    End(u64),
}

/// The encoder's end of [`pump`].
struct Frames {
    rx: mpsc::Receiver<Msg>,
    /// Used buffers go back to the grabbing side.
    spare: mpsc::Sender<Vec<u32>>,
    last: Option<(Vec<u32>, u64)>,
    taken: Arc<AtomicU64>,
}

impl Frames {
    /// The next frame and its slot; slots only ever go up, but may skip some.
    /// `None` once the recording is over.
    fn next(&mut self) -> Option<(&[u32], u64)> {
        match self.rx.recv().ok()? {
            Msg::Frame(px, slot) => {
                if let Some((old, _)) = self.last.replace((px, slot)) {
                    let _ = self.spare.send(old);
                }
            }
            // Show the last picture right up to the end.
            Msg::End(slot) => match &mut self.last {
                Some((_, at)) if *at < slot => *at = slot,
                _ => return None,
            },
        }
        self.taken.fetch_add(1, Ordering::Relaxed);
        self.last.as_ref().map(|(px, slot)| (px.as_slice(), *slot))
    }
}

/// Grab frames at `fps` until `control` says stop and hand them to `encode`,
/// which runs on a thread of its own.
///
/// Every frame carries the time it was grabbed at, counted from `t0` on the
/// recording clock. An encoder that cannot keep up therefore costs some
/// frames, but never makes the video shorter than the recording.
fn pump(
    grab: FrameSource,
    fps: u32,
    control: &Control,
    t0: Duration,
    encode: impl FnOnce(&mut Frames) -> Result<(), String> + Send,
) -> Result<(), EncodeError> {
    let taken = Arc::new(AtomicU64::new(0));
    let (tx, rx) = mpsc::sync_channel(QUEUE);
    let (spare_tx, spare_rx) = mpsc::channel();
    let mut frames = Frames {
        rx,
        spare: spare_tx,
        last: None,
        taken: taken.clone(),
    };
    let clock = || control.elapsed().saturating_sub(t0);
    let slot_now = || (clock().as_secs_f64() * fps as f64) as u64;

    let result = std::thread::scope(|scope| {
        // Owns `frames`, so sending fails as soon as the encoder gives up.
        let encoder = scope.spawn(move || {
            platform::prefer_this_thread();
            encode(&mut frames)
        });
        let mut grabbed = Ok(());
        let mut last: Option<u64> = None;
        // A frame the encoder had no room for.
        let mut skipped: Option<Vec<u32>> = None;
        while last.is_none() || !control.is_stopping() {
            if last.is_some() && control.is_paused() {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            }
            // The first frame opens the video, however long the start took.
            let slot = last.map_or(0, |l| slot_now().max(l + 1));
            let mut frame = skipped
                .take()
                .or_else(|| spare_rx.try_recv().ok())
                .unwrap_or_default();
            if let Err(e) = grab(&mut frame) {
                grabbed = Err(e);
                break;
            }
            last = Some(slot);
            match tx.try_send(Msg::Frame(frame, slot)) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(Msg::Frame(frame, _))) => skipped = Some(frame),
                Err(_) => break,
            }
            let next = Duration::from_secs_f64((slot + 1) as f64 / fps as f64);
            if let Some(wait) = next.checked_sub(clock()) {
                std::thread::sleep(wait);
            }
        }
        if grabbed.is_ok() {
            let end = slot_now().max(last.unwrap_or(0));
            // These wait for room; they only fail when the encoder is gone,
            // and then its own error says why.
            let _ = match skipped {
                Some(frame) => tx.send(Msg::Frame(frame, end)),
                None => tx.send(Msg::End(end)),
            };
        }
        drop(tx);
        let encoded = encoder
            .join()
            .unwrap_or_else(|_| Err("the video encoder crashed".into()));
        grabbed.and(encoded)
    });
    result.map_err(|msg| EncodeError {
        msg,
        frames: taken.load(Ordering::Relaxed),
    })
}

/// Just enough Matroska to stream raw frames with timestamps into ffmpeg
/// (its plain raw video input knows only a fixed frame rate).
mod mkv {
    fn element(out: &mut Vec<u8>, id: &[u8], body: &[u8]) {
        out.extend_from_slice(id);
        size(out, body.len() as u64);
        out.extend_from_slice(body);
    }

    /// An element size, always in the 8 byte form.
    fn size(out: &mut Vec<u8>, n: u64) {
        out.extend_from_slice(&(n | 1 << 56).to_be_bytes());
    }

    fn uint(out: &mut Vec<u8>, id: &[u8], v: u64) {
        element(out, id, &v.to_be_bytes());
    }

    /// Everything before the first frame. One tick is one frame at `fps`.
    pub fn header(w: u32, h: u32, fps: u32) -> Vec<u8> {
        let tick = 1_000_000_000 / fps as u64;
        let mut ebml = Vec::new();
        element(&mut ebml, &[0x42, 0x82], b"matroska"); // DocType
        uint(&mut ebml, &[0x42, 0x87], 4); // DocTypeVersion
        uint(&mut ebml, &[0x42, 0x85], 2); // DocTypeReadVersion

        let mut info = Vec::new();
        uint(&mut info, &[0x2A, 0xD7, 0xB1], tick); // TimestampScale

        let mut video = Vec::new();
        uint(&mut video, &[0xB0], w as u64); // PixelWidth
        uint(&mut video, &[0xBA], h as u64); // PixelHeight
        element(&mut video, &[0x2E, 0xB5, 0x24], b"BGRA"); // ColourSpace

        let mut track = Vec::new();
        uint(&mut track, &[0xD7], 1); // TrackNumber
        uint(&mut track, &[0x73, 0xC5], 1); // TrackUID
        uint(&mut track, &[0x83], 1); // TrackType: video
        element(&mut track, &[0x86], b"V_UNCOMPRESSED"); // CodecID
        uint(&mut track, &[0x23, 0xE3, 0x83], tick); // DefaultDuration
        element(&mut track, &[0xE0], &video);
        let mut tracks = Vec::new();
        element(&mut tracks, &[0xAE], &track);

        let mut out = Vec::new();
        element(&mut out, &[0x1A, 0x45, 0xDF, 0xA3], &ebml);
        // The segment's size is unknown: it ends with the stream.
        out.extend_from_slice(&[0x18, 0x53, 0x80, 0x67]);
        out.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        element(&mut out, &[0x15, 0x49, 0xA9, 0x66], &info);
        element(&mut out, &[0x16, 0x54, 0xAE, 0x6B], &tracks);
        out
    }

    /// What goes in front of a frame of `len` bytes: a cluster of its own.
    pub fn frame_header(slot: u64, len: usize) -> Vec<u8> {
        let mut time = Vec::new();
        uint(&mut time, &[0xE7], slot);
        // Track 1, no offset from the cluster's time, a keyframe.
        let block = [0x81, 0, 0, 0x80];
        let block_len = (block.len() + len) as u64;
        let mut out = vec![0x1F, 0x43, 0xB6, 0x75];
        size(&mut out, time.len() as u64 + 1 + 8 + block_len);
        out.extend_from_slice(&time);
        out.push(0xA3); // SimpleBlock
        size(&mut out, block_len);
        out.extend_from_slice(&block);
        out
    }
}

/// Stream frames into ffmpeg until `control` says stop. The video begins at
/// `t0` on the recording clock.
#[allow(clippy::too_many_arguments)]
pub fn encode_mp4(
    grab: FrameSource,
    w: u32,
    h: u32,
    fps: u32,
    path: &Path,
    control: &Control,
    t0: Duration,
    enc: Encoder,
) -> Result<PathBuf, EncodeError> {
    let fail = |msg: String, frames: u64| EncodeError { msg, frames };
    let path = path.to_path_buf();
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error"])
        // The header says it all: start without looking at the frames first.
        .args(["-probesize", "32", "-analyzeduration", "0"])
        .args(["-f", "matroska", "-i", "-"])
        // Keep the timestamps instead of filling gaps with copies.
        .args(["-fps_mode", "vfr"])
        .args(enc.args())
        .args(["-movflags", "+faststart"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    platform::prefer(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| fail(format!("could not start ffmpeg: {e}"), 0))?;
    let mut pipe = child
        .stdin
        .take()
        .ok_or_else(|| fail("ffmpeg stdin unavailable".into(), 0))?;

    let result = pump(grab, fps, control, t0, move |frames| {
        let gone = |_| format!("ffmpeg stopped unexpectedly ({})", enc.label());
        pipe.write_all(&mkv::header(w, h, fps)).map_err(gone)?;
        while let Some((px, slot)) = frames.next() {
            let bytes: &[u8] = bytemuck::cast_slice(px);
            pipe.write_all(&mkv::frame_header(slot, bytes.len()))
                .and_then(|()| pipe.write_all(bytes))
                .map_err(gone)?;
        }
        Ok(())
    });
    let status = child.wait().map_err(|e| fail(e.to_string(), 0))?;
    result?;
    if status.success() && path.exists() {
        Ok(path)
    } else {
        Err(fail("ffmpeg could not encode the recording".into(), 0))
    }
}

/// Encode frames as an animated GIF until `control` says stop.
///
/// Colour quantization is slow, so it runs on its own thread: the grabbing
/// loop keeps its pace and, when the encoder falls behind, frames are
/// skipped (the previous one simply stays up longer) instead of piling up.
pub fn encode_gif(
    grab: FrameSource,
    w: u32,
    h: u32,
    fps: u32,
    path: &Path,
    control: &Control,
) -> Result<PathBuf, String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};

    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let frame_time = Duration::from_secs_f64(1.0 / fps as f64);
    let (tx, rx) = mpsc::sync_channel::<(Vec<u32>, Duration)>(3);
    let encoder = std::thread::spawn(move || -> Result<(), String> {
        let mut enc = GifEncoder::new_with_speed(std::io::BufWriter::new(file), 30);
        enc.set_repeat(Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        let mut put = |px: &[u32], delay: Duration| -> Result<(), String> {
            let img =
                RgbaImage::from_raw(w, h, crate::gfx::argb_to_rgba(px)).ok_or("bad frame size")?;
            let delay = Delay::from_saturating_duration(delay.max(Duration::from_millis(20)));
            enc.encode_frame(Frame::from_parts(img, 0, 0, delay))
                .map_err(|e| e.to_string())
        };
        // A frame's delay is only known once the next one arrives.
        let mut pending: Option<(Vec<u32>, Duration)> = None;
        for (px, t) in rx {
            if let Some((prev, pt)) = pending.take() {
                put(&prev, t.saturating_sub(pt))?;
            }
            pending = Some((px, t));
        }
        if let Some((prev, _)) = pending {
            put(&prev, frame_time)?;
        }
        Ok(())
    });

    let t0 = control.elapsed();
    let mut grabbed = 0u32;
    let mut result = Ok(());
    while !control.is_stopping() {
        if control.is_paused() {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        let tick = control.elapsed().saturating_sub(t0);
        let mut frame = Vec::with_capacity((w * h) as usize);
        if let Err(e) = grab(&mut frame) {
            result = Err(e);
            break;
        }
        grabbed += 1;
        match tx.try_send((frame, tick)) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => break,
        }
        let next = frame_time * grabbed;
        if let Some(wait) = next.checked_sub(control.elapsed().saturating_sub(t0)) {
            std::thread::sleep(wait);
        }
    }
    drop(tx);
    let encoded = encoder
        .join()
        .unwrap_or_else(|_| Err("the GIF encoder crashed".into()));
    result?;
    encoded?;
    Ok(path.to_path_buf())
}

/// How long a click stays visible in a recording.
const CLICK_SHOWN: Duration = Duration::from_millis(450);

/// Draws a halo around the pointer and a burst for every click, so viewers
/// can follow the mouse in tutorials.
///
/// A quick click is over long before the next frame is grabbed, so the
/// buttons are watched by a thread of their own every few milliseconds and
/// every press is remembered until it has been shown.
struct PointerMarks {
    on: bool,
    /// Top-left of the recorded area in desktop coordinates.
    origin: (i32, i32),
    /// Recent presses: when, and where on the desktop.
    presses: Arc<Mutex<Vec<(Instant, (i32, i32))>>>,
    held: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl PointerMarks {
    fn new(on: bool, origin: (i32, i32)) -> Self {
        let marks = Self {
            on,
            origin,
            presses: Arc::default(),
            held: Arc::default(),
            stop: Arc::default(),
        };
        if on && platform::cursor_pos().is_some() {
            let (presses, held, stop) = (
                marks.presses.clone(),
                marks.held.clone(),
                marks.stop.clone(),
            );
            std::thread::spawn(move || {
                let mut was = false;
                while !stop.load(Ordering::Relaxed) {
                    let down = platform::mouse_down();
                    if down && !was {
                        if let Some(p) = platform::cursor_pos() {
                            let mut list = presses.lock().unwrap();
                            list.retain(|(t, _)| t.elapsed() < CLICK_SHOWN);
                            list.push((Instant::now(), p));
                        }
                    }
                    held.store(down, Ordering::Relaxed);
                    was = down;
                    std::thread::sleep(Duration::from_millis(4));
                }
            });
        }
        marks
    }

    fn draw(&mut self, frame: &mut [u32], w: u32, h: u32) {
        if !self.on || frame.len() != (w * h) as usize {
            return;
        }
        let Some((x, y)) = platform::cursor_pos() else {
            return;
        };
        let local =
            |(x, y): (i32, i32)| Pt::new((x - self.origin.0) as f32, (y - self.origin.1) as f32);
        let mut c = Canvas::new(frame, w, h);
        let at = local((x, y));
        c.fill_circle(at, 20.0, Color::rgba(255, 214, 10, 70));
        if self.held.load(Ordering::Relaxed) {
            c.fill_circle(at, 14.0, theme::ACCENT.alpha(0.55));
            c.stroke_circle(at, 20.0, 2.5, theme::ACCENT);
        }
        // Every recent press: a dot, then a ring that widens and fades.
        for (t, p) in self.presses.lock().unwrap().iter() {
            let k = t.elapsed().as_secs_f32() / CLICK_SHOWN.as_secs_f32();
            if k < 1.0 {
                let p = local(*p);
                if k < 0.35 {
                    c.fill_circle(p, 12.0, theme::ACCENT.alpha(0.7));
                }
                c.stroke_circle(p, 16.0 + 22.0 * k, 3.0, theme::ACCENT.alpha(1.0 - k));
            }
        }
    }
}

impl Drop for PointerMarks {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// `m:ss` for the recording HUD.
pub fn format_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(windows)]
mod mf {
    //! Native Windows Media Foundation H.264 MP4 + AAC encoder/muxer, used
    //! when `ffmpeg` is not installed so MP4 recordings and sound work out of
    //! the box on Windows.

    use super::{Control, FrameSource, Frames};
    use crate::audio;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use windows::core::HSTRING;
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFMediaType, IMFSinkWriter, IMFSourceReader, MFAudioFormat_AAC,
        MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer,
        MFCreateSample, MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL, MFMediaType_Audio,
        MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32,
        MFVideoInterlace_Progressive, MFSTARTUP_NOSOCKET, MF_MT_AAC_PAYLOAD_TYPE,
        MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
        MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE,
        MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
        MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
        MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READERF_ENDOFSTREAM,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    struct Session {
        com: bool,
        mf: bool,
    }

    impl Session {
        unsafe fn start() -> Result<Session, String> {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| {
                if com {
                    CoUninitialize();
                }
                e.message()
            })?;
            Ok(Session { com, mf: true })
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                if self.mf {
                    let _ = MFShutdown();
                }
                if self.com {
                    CoUninitialize();
                }
            }
        }
    }

    fn pack_u64(hi: u32, lo: u32) -> u64 {
        ((hi as u64) << 32) | (lo as u64)
    }

    unsafe fn make_writer(
        path: &Path,
        w: u32,
        h: u32,
        fps: u32,
        hw: bool,
    ) -> Result<(IMFSinkWriter, u32), String> {
        let e = |err: windows::core::Error| err.message();
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1).map_err(e)?;
        let attrs = attrs.ok_or("MFCreateAttributes returned null")?;
        attrs
            .SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(hw))
            .map_err(e)?;
        let url = HSTRING::from(path.as_os_str());
        let writer = MFCreateSinkWriterFromURL(&url, None, Some(&attrs)).map_err(e)?;

        let bitrate = ((w as u64 * h as u64 * fps as u64) / 10).clamp(1_000_000, 20_000_000) as u32;
        let out_type: IMFMediaType = MFCreateMediaType().map_err(e)?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(e)?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(e)?;
        out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate).map_err(e)?;
        out_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(e)?;
        out_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(w, h))
            .map_err(e)?;
        out_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(e)?;
        out_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(e)?;
        let stream = writer.AddStream(&out_type).map_err(e)?;

        let in_type: IMFMediaType = MFCreateMediaType().map_err(e)?;
        in_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(e)?;
        in_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(e)?;
        in_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(e)?;
        in_type
            .SetUINT64(&MF_MT_FRAME_SIZE, pack_u64(w, h))
            .map_err(e)?;
        in_type
            .SetUINT64(&MF_MT_FRAME_RATE, pack_u64(fps, 1))
            .map_err(e)?;
        in_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u64(1, 1))
            .map_err(e)?;
        in_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4).map_err(e)?;
        writer
            .SetInputMediaType(stream, &in_type, None)
            .map_err(e)?;
        writer.BeginWriting().map_err(e)?;
        Ok((writer, stream))
    }

    /// Encode raw `0xFFRRGGBB` frames into an H.264 MP4 via Media Foundation.
    pub fn encode_mp4(
        grab: FrameSource,
        w: u32,
        h: u32,
        fps: u32,
        path: &Path,
        control: &Control,
        t0: Duration,
    ) -> Result<PathBuf, String> {
        super::pump(grab, fps, control, t0, |frames| unsafe {
            write_frames(frames, w, h, fps, path)
        })
        .map_err(|e| e.msg)?;
        Ok(path.to_path_buf())
    }

    unsafe fn write_frames(
        frames: &mut Frames,
        w: u32,
        h: u32,
        fps: u32,
        path: &Path,
    ) -> Result<(), String> {
        let _session = Session::start()?;
        let e = |err: windows::core::Error| err.message();
        let (writer, stream) = match make_writer(path, w, h, fps, true) {
            Ok(ok) => ok,
            Err(_) => make_writer(path, w, h, fps, false)?,
        };
        let frame_bytes = (w * h * 4) as usize;
        let mut any = false;
        while let Some((px, slot)) = frames.next() {
            let src: &[u8] = bytemuck::cast_slice(px);
            if src.len() != frame_bytes {
                return Err("unexpected frame buffer size".into());
            }
            let buf = MFCreateMemoryBuffer(frame_bytes as u32).map_err(e)?;
            let mut dst = std::ptr::null_mut();
            buf.Lock(&mut dst, None, None).map_err(e)?;
            std::ptr::copy_nonoverlapping(src.as_ptr(), dst, frame_bytes);
            buf.Unlock().map_err(e)?;
            buf.SetCurrentLength(frame_bytes as u32).map_err(e)?;

            let sample = MFCreateSample().map_err(e)?;
            sample.AddBuffer(&buf).map_err(e)?;
            sample
                .SetSampleTime((slot * 10_000_000 / fps as u64) as i64)
                .map_err(e)?;
            sample
                .SetSampleDuration((10_000_000 / fps as u64) as i64)
                .map_err(e)?;
            writer.WriteSample(stream, &sample).map_err(e)?;
            any = true;
        }
        if !any {
            return Err("no frames were recorded".into());
        }
        writer.Finalize().map_err(e)
    }

    /// Copy the H.264 stream from `video` and encode mixed `tracks` as AAC into `out`.
    pub fn mux(video: &Path, tracks: &[audio::Track], out: &Path) -> Result<(), String> {
        let pcm = audio::mix_wav_tracks_to_pcm16_48k(tracks)?;
        if pcm.is_empty() {
            return Err("empty audio".into());
        }
        unsafe {
            let _session = Session::start()?;
            let e = |err: windows::core::Error| err.message();
            let src_url = HSTRING::from(video.as_os_str());
            let reader: IMFSourceReader = MFCreateSourceReaderFromURL(&src_url, None).map_err(e)?;
            let vid_stream_id = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let vid_type = reader.GetNativeMediaType(vid_stream_id, 0).map_err(e)?;

            let out_url = HSTRING::from(out.as_os_str());
            let writer = MFCreateSinkWriterFromURL(&out_url, None, None).map_err(e)?;
            let out_vid = writer.AddStream(&vid_type).map_err(e)?;
            writer
                .SetInputMediaType(out_vid, &vid_type, None)
                .map_err(e)?;

            let aac_type: IMFMediaType = MFCreateMediaType().map_err(e)?;
            aac_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(e)?;
            aac_type
                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                .map_err(e)?;
            aac_type
                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                .map_err(e)?;
            aac_type
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::MIX_RATE)
                .map_err(e)?;
            aac_type
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)
                .map_err(e)?;
            aac_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)
                .map_err(e)?;
            aac_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(e)?;
            let out_aud = writer.AddStream(&aac_type).map_err(e)?;

            let pcm_type: IMFMediaType = MFCreateMediaType().map_err(e)?;
            pcm_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(e)?;
            pcm_type
                .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                .map_err(e)?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                .map_err(e)?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::MIX_RATE)
                .map_err(e)?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)
                .map_err(e)?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)
                .map_err(e)?;
            pcm_type
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio::MIX_RATE * 4)
                .map_err(e)?;
            writer
                .SetInputMediaType(out_aud, &pcm_type, None)
                .map_err(e)?;
            writer.BeginWriting().map_err(e)?;

            let mut max_vid_end: i64 = 0;
            loop {
                let mut flags = 0u32;
                let mut sample = None;
                reader
                    .ReadSample(
                        vid_stream_id,
                        0,
                        None,
                        Some(&mut flags),
                        None,
                        Some(&mut sample),
                    )
                    .map_err(e)?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                if let Some(sample) = sample {
                    if let (Ok(ts), Ok(dur)) = (sample.GetSampleTime(), sample.GetSampleDuration())
                    {
                        max_vid_end = max_vid_end.max(ts + dur);
                    }
                    writer.WriteSample(out_vid, &sample).map_err(e)?;
                }
            }

            let total_frames = pcm.len() / 2;
            let mut written_frames = 0usize;
            const CHUNK_FRAMES: usize = 1024;
            while written_frames < total_frames {
                let pts = (written_frames as i64 * 10_000_000) / audio::MIX_RATE as i64;
                if max_vid_end > 0 && pts >= max_vid_end {
                    break;
                }
                let n = (total_frames - written_frames).min(CHUNK_FRAMES);
                let dur = (n as i64 * 10_000_000) / audio::MIX_RATE as i64;
                let slice = &pcm[written_frames * 2..(written_frames + n) * 2];
                let bytes: &[u8] = bytemuck::cast_slice(slice);

                let buf = MFCreateMemoryBuffer(bytes.len() as u32).map_err(e)?;
                let mut dst = std::ptr::null_mut();
                buf.Lock(&mut dst, None, None).map_err(e)?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
                buf.Unlock().map_err(e)?;
                buf.SetCurrentLength(bytes.len() as u32).map_err(e)?;

                let sample = MFCreateSample().map_err(e)?;
                sample.AddBuffer(&buf).map_err(e)?;
                sample.SetSampleTime(pts).map_err(e)?;
                sample.SetSampleDuration(dur.max(1)).map_err(e)?;
                writer.WriteSample(out_aud, &sample).map_err(e)?;
                written_frames += n;
            }
            writer.Finalize().map_err(e)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_made_even() {
        assert_eq!(even(RectI::new(3, 5, 101, 77)), RectI::new(3, 5, 100, 76));
        assert_eq!(even(RectI::new(0, 0, 1, 1)), RectI::new(0, 0, 2, 2));
    }

    /// A moving bar, so consecutive frames differ.
    fn synthetic(w: u32, h: u32) -> impl FnMut(&mut Vec<u32>) -> Result<(), String> {
        let mut n = 0u32;
        move |frame: &mut Vec<u32>| {
            frame.clear();
            frame.extend((0..w * h).map(|i| {
                if (i % w + n * 7) % w < 20 {
                    0xFFF4_6623
                } else {
                    0xFF20_2228
                }
            }));
            n += 1;
            Ok(())
        }
    }

    fn stop_after(ms: u64) -> Arc<Control> {
        let control = Arc::new(Control::new());
        let c = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            c.stop();
        });
        control
    }

    #[test]
    fn paused_time_does_not_count() {
        let start = Instant::now();
        let c = Control::started_at(start);
        std::thread::sleep(Duration::from_millis(30));
        c.set_paused(true);
        let at_pause = c.elapsed();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(c.elapsed(), at_pause, "the clock stands still while paused");
        c.set_paused(false);
        std::thread::sleep(Duration::from_millis(20));
        let e = c.elapsed();
        let wall = start.elapsed();
        let pauses = c.pauses();
        assert_eq!(pauses.len(), 1);
        let paused = Duration::from_secs_f64(pauses[0].1 - pauses[0].0);
        assert!(paused >= Duration::from_millis(55), "{paused:?}");
        assert!(e >= Duration::from_millis(45), "{e:?}");
        // Measured against the wall clock, not fixed bounds: sleeps on a busy
        // CI machine can overshoot by a lot.
        assert!(e + paused <= wall, "{e:?} + {paused:?} > {wall:?}");
        assert!(
            e + paused + Duration::from_millis(50) >= wall,
            "{e:?} + {paused:?} << {wall:?}"
        );
    }

    #[test]
    fn gif_recording_has_several_decodable_frames() {
        use image::AnimationDecoder;
        let path = std::env::temp_dir().join(format!("krab-rec-test-{}.gif", std::process::id()));
        let mut src = synthetic(64, 48);
        let out = encode_gif(&mut src, 64, 48, 12, &path, &stop_after(500)).unwrap();
        let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
        let frames = image::codecs::gif::GifDecoder::new(file)
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        std::fs::remove_file(&out).unwrap();
        assert!(frames.len() >= 3, "only {} frames", frames.len());
        assert_eq!(frames[0].buffer().dimensions(), (64, 48));
        assert_ne!(frames[0].buffer().as_raw(), frames[1].buffer().as_raw());
    }

    #[test]
    fn a_slow_encoder_costs_frames_but_no_time() {
        let mut src = synthetic(16, 16);
        let control = stop_after(1000);
        let mut slots = Vec::new();
        pump(&mut src, 30, &control, Duration::ZERO, |frames| {
            while let Some((_, slot)) = frames.next() {
                slots.push(slot);
                std::thread::sleep(Duration::from_millis(150));
            }
            Ok(())
        })
        .map_err(|e| e.msg)
        .unwrap();
        assert_eq!(slots[0], 0);
        assert!(slots.windows(2).all(|s| s[0] < s[1]), "{slots:?}");
        assert!(slots.len() < 15, "no copies to catch up: {slots:?}");
        // Stopped after a second: the video reaches that far.
        assert!(*slots.last().unwrap() >= 29, "{slots:?}");
    }

    #[test]
    fn the_clock_ends_when_the_recording_is_stopped() {
        let control = Control::new();
        std::thread::sleep(Duration::from_millis(20));
        control.stop();
        let at_stop = control.elapsed();
        std::thread::sleep(Duration::from_millis(30));
        control.stop();
        assert_eq!(control.elapsed(), at_stop);
    }

    #[test]
    fn a_failing_encoder_ends_the_recording() {
        let mut src = synthetic(16, 16);
        let control = Control::new();
        let e = pump(&mut src, 30, &control, Duration::ZERO, |frames| {
            frames.next();
            Err("broken".into())
        })
        .unwrap_err();
        assert_eq!((e.msg.as_str(), e.frames), ("broken", 1));
    }

    #[test]
    fn skipped_frames_keep_their_time_in_the_mp4() {
        if !ffmpeg_available() {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        }
        let path = std::env::temp_dir().join(format!("krab-rec-slow-{}.mp4", std::process::id()));
        let mut inner = synthetic(128, 96);
        // Far slower than the frame rate.
        let mut src = |frame: &mut Vec<u32>| {
            std::thread::sleep(Duration::from_millis(400));
            inner(frame)
        };
        encode_mp4(
            &mut src,
            128,
            96,
            30,
            &path,
            &stop_after(2000),
            Duration::ZERO,
            Encoder::Software,
        )
        .map_err(|e| e.msg)
        .unwrap();
        let info = Command::new("ffmpeg")
            .args(["-hide_banner", "-i"])
            .arg(&path)
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let info = String::from_utf8_lossy(&info.stderr);
        let at = info.find("Duration: 00:00:").expect("a duration") + 16;
        let secs: f32 = info[at..at + 5].parse().unwrap();
        assert!(secs >= 1.9, "only {secs} s of 2 s");
    }

    #[test]
    fn mp4_recording_produces_a_playable_file() {
        if !ffmpeg_available() {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        }
        let path = std::env::temp_dir().join(format!("krab-rec-test-{}.mp4", std::process::id()));
        let mut src = synthetic(128, 96);
        let out = encode_mp4(
            &mut src,
            128,
            96,
            30,
            &path,
            &stop_after(700),
            Duration::ZERO,
            Encoder::Software,
        )
        .map_err(|e| e.msg)
        .unwrap();
        let bytes = std::fs::read(&out).unwrap();
        std::fs::remove_file(&out).unwrap();
        assert!(
            bytes.len() > 500,
            "suspiciously small: {} bytes",
            bytes.len()
        );
        assert_eq!(&bytes[4..8], b"ftyp", "not an MP4 container");
        // +faststart moves the index to the front; its presence means ffmpeg
        // finalized the file instead of being cut off.
        assert!(bytes.windows(4).any(|w| w == b"moov"));
    }

    #[test]
    fn pointer_marks_stay_inside_the_frame() {
        let (w, h) = (40u32, 30u32);
        let mut frame = vec![0xFF00_0000u32; (w * h) as usize];
        // Far away from the pointer: nothing may be drawn, nothing may panic.
        let mut marks = PointerMarks::new(true, (-100_000, -100_000));
        marks.draw(&mut frame, w, h);
        assert!(frame.iter().all(|p| *p == 0xFF00_0000));
    }

    #[test]
    fn live_markup_is_drawn_where_it_lies_on_the_monitor() {
        use crate::annotate::Shape;
        use crate::geom::RectF;
        let (w, h) = (40u32, 30u32);
        let m = LiveMarkup::new(1.0);
        let mut frame = vec![0xFF00_0000u32; (w * h) as usize];
        m.draw(&mut frame, w, h, (100, 50));
        assert!(
            frame.iter().all(|p| *p == 0xFF00_0000),
            "nothing to draw yet"
        );
        // A filled box at (110, 60) on the monitor: (10, 10) in the frame.
        m.set(vec![Annotation {
            shape: Shape::Fill(RectF::new(110.0, 60.0, 5.0, 5.0)),
            color: Color::rgb(255, 0, 0),
            width: 2.0,
        }]);
        m.draw(&mut frame, w, h, (100, 50));
        assert_eq!(frame[(12 * w + 12) as usize], 0xFFFF_0000);
        assert_eq!(frame[(2 * w + 2) as usize], 0xFF00_0000);
        assert!(frame.iter().all(|p| p >> 24 == 0xFF), "frames stay opaque");
    }

    #[test]
    fn format_names_roundtrip() {
        for f in [Format::Mp4, Format::Gif] {
            assert_eq!(Format::parse(f.as_str()), f);
        }
        assert_eq!(Format::parse("GIF"), Format::Gif);
        assert_eq!(Format::parse("mp4"), Format::Mp4);
        assert_eq!(Format::parse("unknown"), Format::Mp4);
    }

    #[test]
    fn ffmpeg_mp4_muxes_audio_track() {
        if !ffmpeg_available() {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        }
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let vid = dir.join(format!("krab-mux-vid-{pid}.mp4"));
        let wav = dir.join(format!("krab-mux-aud-{pid}.wav"));
        let out = dir.join(format!("krab-mux-out-{pid}.mp4"));
        let mut src = synthetic(128, 96);
        encode_mp4(
            &mut src,
            128,
            96,
            30,
            &vid,
            &stop_after(500),
            Duration::ZERO,
            Encoder::Software,
        )
        .map_err(|e| e.msg)
        .unwrap();
        let mut w = audio::WavWriter::create(&wav, 3, 2, 48_000, 32).unwrap();
        for i in 0..24_000u32 {
            let s = (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.25;
            w.write(&s.to_le_bytes()).unwrap();
            w.write(&s.to_le_bytes()).unwrap();
        }
        w.finish().unwrap();
        let track = audio::Track {
            path: wav.clone(),
            cuts: Vec::new(),
        };
        audio::mux(&vid, &[track], &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&vid);
        let _ = std::fs::remove_file(&wav);
        let _ = std::fs::remove_file(&out);
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"moov"));
        assert!(bytes.windows(4).any(|w| w == b"mp4a"), "missing AAC track");
    }

    #[cfg(windows)]
    #[test]
    fn mf_mp4_recording_produces_a_playable_file_with_audio() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let vid = dir.join(format!("krab-mf-vid-{pid}.mp4"));
        let wav = dir.join(format!("krab-mf-aud-{pid}.wav"));
        let out = dir.join(format!("krab-mf-out-{pid}.mp4"));
        let (w, h) = (128u32, 96u32);
        let mut src = |frame: &mut Vec<u32>| -> Result<(), String> {
            frame.clear();
            // Top half red, bottom half blue to verify orientation.
            for y in 0..h {
                let px = if y < h / 2 { 0xFFFF_0000 } else { 0xFF00_00FF };
                frame.extend(std::iter::repeat_n(px, w as usize));
            }
            Ok(())
        };
        if let Err(e) = mf::encode_mp4(&mut src, w, h, 30, &vid, &stop_after(500), Duration::ZERO) {
            eprintln!("skipped: Media Foundation unavailable here ({e})");
            let _ = std::fs::remove_file(&vid);
            return;
        }
        let mut writer = audio::WavWriter::create(&wav, 3, 2, 48_000, 32).unwrap();
        for i in 0..24_000u32 {
            let s = (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.25;
            writer.write(&s.to_le_bytes()).unwrap();
            writer.write(&s.to_le_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let track = audio::Track {
            path: wav.clone(),
            cuts: Vec::new(),
        };
        mf::mux(&vid, &[track], &out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp", "not an MP4 container");
        assert!(bytes.windows(4).any(|w| w == b"moov"));
        assert!(
            bytes.windows(4).any(|w| w == b"avc1"),
            "missing H.264 track"
        );
        assert!(bytes.windows(4).any(|w| w == b"mp4a"), "missing AAC track");

        // When ffmpeg is available, verify frame 0 is right-side-up (top red, bottom blue).
        if ffmpeg_available() {
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(&out)
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]);
            platform::hide_console(&mut cmd);
            let decoded = cmd.output().unwrap();
            assert!(decoded.status.success());
            let rgb = &decoded.stdout;
            assert_eq!(rgb.len(), (w * h * 3) as usize);
            let top = &rgb[((10 * w + w / 2) * 3) as usize..];
            let bot = &rgb[(((h - 10) * w + w / 2) * 3) as usize..];
            assert!(
                top[0] > 180 && top[2] < 80,
                "top pixel should be red: {:?}",
                &top[..3]
            );
            assert!(
                bot[2] > 180 && bot[0] < 80,
                "bottom pixel should be blue: {:?}",
                &bot[..3]
            );
        }

        let _ = std::fs::remove_file(&vid);
        let _ = std::fs::remove_file(&wav);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn elapsed_formatting() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "0:00");
        assert_eq!(format_elapsed(Duration::from_secs(75)), "1:15");
        assert_eq!(format_elapsed(Duration::from_secs(600)), "10:00");
    }
}
