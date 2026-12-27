//! Recording orchestration for MP4 and GIF.
//!
//! Ties together three independent pieces: a [`kova_capture::CaptureSession`]
//! producing paced frames, an encoder consuming them, and the native recorder
//! overlay driving the timer and the Stop button.
//!
//! # Back-pressure without unbounded queues
//!
//! This app has to sit in the tray for days, so no queue between capture and
//! encoder may grow when the encoder falls behind.
//!
//! - MP4 frames go straight to the Media Foundation sink writer, which encodes
//!   on its own threads.
//! - GIF quantisation is the slow step, so it runs on a [`GifWorker`] behind a
//!   two-frame queue. A frame that arrives while the queue is full is dropped;
//!   GIF delays come from timestamps, so playback speed is unaffected and
//!   memory stays at a few frames regardless of how long the recording runs.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kova_capture::session::{CaptureSession, FrameSink, SessionOptions, SessionTarget};
use kova_encode::gif::{GifOptions, GifRecorder, GifWorker};
use kova_encode::mp4::{Mp4Options, Mp4Recorder};
use kova_history::CaptureKind;
use kova_platform::overlay::RecorderOverlay;
use kova_screen_core::settings::Settings;
use kova_screen_core::{Bitmap, Error, Rect, Result};

/// Which container a recording produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingFormat {
    Mp4,
    Gif,
}

impl RecordingFormat {
    pub fn extension(self) -> &'static str {
        match self {
            RecordingFormat::Mp4 => "mp4",
            RecordingFormat::Gif => "gif",
        }
    }

    pub fn capture_kind(self) -> CaptureKind {
        match self {
            RecordingFormat::Mp4 => CaptureKind::Video,
            RecordingFormat::Gif => CaptureKind::Gif,
        }
    }
}

/// A running recording.
pub struct RecorderHandle {
    session: CaptureSession,
    overlay: RecorderOverlay,
    encoder: Arc<parking_lot::Mutex<Option<Encoder>>>,
    path: PathBuf,
    format: RecordingFormat,
    clock: Arc<parking_lot::Mutex<RecordingClock>>,
    paused: Arc<AtomicBool>,
    /// Set once `stop` has consumed the encoder.
    finished: bool,
    width: u32,
    height: u32,
    source_width: u32,
    clipped: bool,
}

/// How a recording ended.
#[derive(Debug, Clone)]
pub struct RecordingSummary {
    pub path: PathBuf,
    pub format: RecordingFormat,
    pub frames: u64,
    pub duration: Duration,
    pub size_bytes: u64,
    /// True when a size limit cut the recording short.
    pub truncated: bool,
    pub width: u32,
    pub height: u32,
    /// The selection crossed onto another display and was trimmed to one.
    pub clipped: bool,
    /// A GIF was scaled down to the configured width.
    pub scaled_down: bool,
    /// False on Windows builds that cannot hide the recorder overlay.
    pub overlay_excluded: bool,
}

/// Shared timeline for the overlay, output timestamps and duration limit.
struct RecordingClock {
    started: std::time::Instant,
    paused_at: Option<std::time::Instant>,
    paused_for: Duration,
    max_duration: Option<Duration>,
}

impl RecordingClock {
    fn new() -> Self {
        Self {
            started: std::time::Instant::now(),
            paused_at: None,
            paused_for: Duration::ZERO,
            max_duration: None,
        }
    }

    fn elapsed(&self) -> Duration {
        self.elapsed_at(std::time::Instant::now())
    }

    fn elapsed_at(&self, now: std::time::Instant) -> Duration {
        self.paused_at
            .unwrap_or(now)
            .saturating_duration_since(self.started)
            .saturating_sub(self.paused_for)
            .min(self.max_duration.unwrap_or(Duration::MAX))
    }

    fn set_paused(&mut self, paused: bool, now: std::time::Instant) {
        if paused == self.paused_at.is_some() {
            return;
        }
        if paused {
            self.paused_at.get_or_insert(now);
        } else if let Some(start) = self.paused_at.take() {
            self.paused_for += now.saturating_duration_since(start);
        }
    }
}

impl RecorderHandle {
    /// Starts recording `target` into `path`.
    pub fn start(
        settings: &Settings,
        format: RecordingFormat,
        target: RecordingTarget,
        path: PathBuf,
    ) -> Result<Self> {
        let (session_target, extent) = target.resolve()?;
        let clipped = match target {
            RecordingTarget::Region(rect) => {
                (extent.width as u64) * (extent.height as u64)
                    < (rect.width as u64) * (rect.height as u64)
            }
            RecordingTarget::Monitor(_) | RecordingTarget::Window(_) => false,
        };

        let fps = match format {
            RecordingFormat::Mp4 => settings.recording.mp4_fps,
            RecordingFormat::Gif => settings.recording.gif_fps,
        };

        let encoder = match format {
            RecordingFormat::Mp4 => {
                // H.264 needs even dimensions; round down so the frame never
                // grows past the region the user selected.
                let aligned = extent.align_down(2);
                if aligned.is_empty() {
                    return Err(Error::Encode(
                        "that area is too small to record; select a larger region".into(),
                    ));
                }
                Encoder::Mp4(Box::new(Mp4Recorder::create(
                    &path,
                    Mp4Options {
                        width: aligned.width,
                        height: aligned.height,
                        fps,
                        bitrate: settings.recording.quality.bitrate_for(
                            aligned.width,
                            aligned.height,
                            fps,
                        ),
                        hardware: settings.recording.hardware_encoding,
                    },
                )?))
            }
            RecordingFormat::Gif => {
                let recorder = GifRecorder::create(
                    &path,
                    GifOptions {
                        fps,
                        max_width: (settings.recording.gif_max_width > 0)
                            .then_some(settings.recording.gif_max_width),
                        max_bytes: settings.recording.gif_max_size_mb as u64 * 1024 * 1024,
                        quality: 10,
                    },
                )?;
                match GifWorker::spawn(recorder) {
                    Ok(worker) => Encoder::Gif(Box::new(worker)),
                    Err(err) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(err);
                    }
                }
            }
        };

        let encoder = Arc::new(parking_lot::Mutex::new(Some(encoder)));
        let paused = Arc::new(AtomicBool::new(true));
        let mut clock = RecordingClock::new();
        let max_duration = (settings.recording.max_duration_secs > 0)
            .then(|| Duration::from_secs(settings.recording.max_duration_secs as u64));
        clock.max_duration = max_duration;
        // The timeline starts when the overlay is visible, not while the capture
        // session is still warming up.
        clock.set_paused(true, clock.started);
        let clock = Arc::new(parking_lot::Mutex::new(clock));

        let sink = RecordingSink {
            encoder: Arc::clone(&encoder),
            paused: Arc::clone(&paused),
            clock: Arc::clone(&clock),
            budget_reached: false,
        };

        let mut session = CaptureSession::start(
            SessionOptions {
                target: session_target,
                fps,
                include_cursor: settings.recording.include_cursor,
                max_duration,
            },
            Box::new(sink),
        )
        .inspect_err(|_| {
            // The encoder already created the output file; remove the stub so a
            // failed start leaves nothing behind.
            drop(encoder.lock().take());
            let _ = std::fs::remove_file(&path);
        })?;

        let visible_extent = if format == RecordingFormat::Mp4 {
            extent.align_down(2)
        } else {
            extent
        };
        let region = match session_target {
            SessionTarget::Monitor(id, _) => kova_capture::monitor::find(id).map(|m| {
                Rect::new(
                    m.bounds.x + visible_extent.x,
                    m.bounds.y + visible_extent.y,
                    visible_extent.width,
                    visible_extent.height,
                )
            }),
            // WGC follows a moving window; a static desktop outline would lie.
            SessionTarget::Window(_) => None,
        };
        let overlay = RecorderOverlay::show_for_region(region).inspect_err(|_| {
            let _ = session.stop();
            drop(encoder.lock().take());
            let _ = std::fs::remove_file(&path);
        })?;
        clock.lock().set_paused(false, std::time::Instant::now());
        paused.store(false, Ordering::Relaxed);

        Ok(Self {
            session,
            overlay,
            encoder,
            path,
            format,
            clock,
            paused,
            finished: false,
            width: visible_extent.width,
            height: visible_extent.height,
            source_width: visible_extent.width,
            clipped,
        })
    }

    /// Whether the capture session is still producing frames.
    pub fn is_running(&self) -> bool {
        !self.finished && self.session.is_running()
    }

    pub fn format(&self) -> RecordingFormat {
        self.format
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn elapsed(&self) -> Duration {
        self.clock.lock().elapsed()
    }

    fn set_paused(&self, paused: bool) {
        self.clock
            .lock()
            .set_paused(paused, std::time::Instant::now());
        self.paused.store(paused, Ordering::Relaxed);
        self.overlay.state().set_paused(paused);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Pushes the current timer into the overlay and reads back any button the
    /// user pressed. Called from a low-frequency timer on the main thread.
    ///
    /// Returns `true` when the user asked to stop.
    pub fn poll_overlay(&self) -> bool {
        let state = self.overlay.state();
        state.set_elapsed(self.elapsed());

        if state.take_pause_request() {
            let now = !self.paused.load(Ordering::Relaxed);
            self.set_paused(now);
        }

        state.take_stop_request() || !self.is_running()
    }

    /// Stops the recording and finalises the file.
    pub fn stop(mut self) -> Result<RecordingSummary> {
        self.finished = true;
        self.set_paused(true);

        // Read this before the overlay thread exits and drops the flag.
        let overlay_excluded = self.overlay.state().is_excluded_from_capture();

        // Stop capture first so no frame can arrive while the file is closing.
        let session_result = self.session.stop();
        self.overlay.close();

        let encoder = self
            .encoder
            .lock()
            .take()
            .ok_or_else(|| Error::Encode("the recording was already finalised".into()))?;

        let duration = self.elapsed();
        let mut width = self.width;
        let mut height = self.height;
        let mut scaled_down = false;
        let (frames, truncated) = match encoder {
            Encoder::Mp4(recorder) => {
                let summary = recorder.finish()?;
                (summary.frames, false)
            }
            Encoder::Gif(recorder) => {
                let summary = recorder.finish()?;
                if summary.width > 0 {
                    scaled_down = summary.width < self.source_width;
                    width = summary.width;
                    height = summary.height;
                }
                (summary.frames, summary.truncated)
            }
        };

        // A capture-side error is reported only after the file is closed, so a
        // mid-recording glitch still leaves a playable partial file.
        if let Err(err) = session_result {
            tracing::warn!(%err, "the capture session ended with an error");
        }

        let size_bytes = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);

        Ok(RecordingSummary {
            path: self.path.clone(),
            format: self.format,
            frames,
            duration,
            size_bytes,
            truncated,
            width,
            height,
            clipped: self.clipped,
            scaled_down,
            overlay_excluded,
        })
    }
}

impl std::fmt::Debug for RecorderHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecorderHandle")
            .field("format", &self.format)
            .field("running", &self.is_running())
            .field("elapsed", &self.elapsed())
            .finish()
    }
}

impl Drop for RecorderHandle {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        // A dropped recording must still close its file, or the mp4 has no moov
        // atom and will not play.
        self.set_paused(true);
        let _ = self.session.stop();
        self.overlay.close();
        if let Some(encoder) = self.encoder.lock().take() {
            match encoder {
                Encoder::Mp4(recorder) => {
                    let _ = recorder.finish();
                }
                Encoder::Gif(recorder) => {
                    let _ = recorder.finish();
                }
            }
        }
    }
}

/// What to record.
#[derive(Debug, Clone, Copy)]
pub enum RecordingTarget {
    /// A rectangle on the virtual desktop.
    Region(Rect),
    /// A whole monitor.
    Monitor(kova_capture::monitor::MonitorId),
    /// A window, followed as it moves.
    Window(kova_capture::window::WindowId),
}

impl RecordingTarget {
    /// Resolves to a capture-session target plus the frame extent.
    ///
    /// A region is recorded by capturing its monitor and cropping on the GPU,
    /// so only the wanted pixels ever cross the bus. That means translating the
    /// selection from virtual-desktop into monitor-local coordinates, which is
    /// where an off-by-one shows up as a recording of the wrong area.
    fn resolve(self) -> Result<(SessionTarget, Rect)> {
        match self {
            RecordingTarget::Region(rect) => {
                let rect = kova_capture::monitor::clamp_to_desktop(rect)?;
                let monitors = kova_capture::monitor::list();
                let bounds: Vec<Rect> = monitors.iter().map(|monitor| monitor.bounds).collect();
                // Clip to the monitor with the largest overlap: a selection can
                // span displays, or its centre can land in the gap between
                // mismatched monitors, and only one display can be recorded.
                let (index, on_monitor) = pick_monitor_index(rect, &bounds)
                    .ok_or_else(|| Error::Capture("that area is not on any display".into()))?;
                let monitor = &monitors[index];
                let local = on_monitor.to_local(kova_screen_core::Point::new(
                    monitor.bounds.x,
                    monitor.bounds.y,
                ));

                Ok((SessionTarget::Monitor(monitor.id, Some(local)), local))
            }
            RecordingTarget::Monitor(id) => {
                let monitor = kova_capture::monitor::find(id)
                    .ok_or_else(|| Error::Capture("that display is no longer connected".into()))?;
                let extent = Rect::new(0, 0, monitor.bounds.width, monitor.bounds.height);
                Ok((SessionTarget::Monitor(id, None), extent))
            }
            RecordingTarget::Window(id) => {
                let bounds = kova_capture::window::bounds(id)?;
                let extent = Rect::new(0, 0, bounds.width, bounds.height);
                Ok((SessionTarget::Window(id), extent))
            }
        }
    }
}

/// The monitor with the largest overlap with `rect`, plus that overlap.
///
/// Ties prefer the later monitor in enumeration order.
fn pick_monitor_index(rect: Rect, bounds: &[Rect]) -> Option<(usize, Rect)> {
    bounds
        .iter()
        .enumerate()
        .filter_map(|(index, bounds)| {
            let overlap = rect.intersect(bounds)?;
            let area = u64::from(overlap.width) * u64::from(overlap.height);
            Some((area, index, overlap))
        })
        .max_by_key(|(area, _, _)| *area)
        .map(|(_, index, overlap)| (index, overlap))
}

/// The encoder behind a recording.
enum Encoder {
    Mp4(Box<Mp4Recorder>),
    Gif(Box<GifWorker>),
}

/// Feeds captured frames into the encoder.
struct RecordingSink {
    encoder: Arc<parking_lot::Mutex<Option<Encoder>>>,
    paused: Arc<AtomicBool>,
    clock: Arc<parking_lot::Mutex<RecordingClock>>,
    budget_reached: bool,
}

impl FrameSink for RecordingSink {
    fn is_finished(&self) -> bool {
        self.budget_reached
    }
    fn elapsed(&self, _wall_time: Duration) -> Duration {
        self.clock.lock().elapsed()
    }
    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }
    fn on_frame(&mut self, frame: &Bitmap, timestamp: Duration) -> Result<()> {
        // A pause that begins during GPU readback must not emit another frame.
        if self.paused.load(Ordering::Relaxed) || self.budget_reached {
            return Ok(());
        }

        let mut guard = self.encoder.lock();
        let Some(encoder) = guard.as_mut() else {
            // The recording was stopped between ticks; not an error.
            return Ok(());
        };

        match encoder {
            Encoder::Mp4(recorder) => recorder.push_frame(frame, timestamp),
            Encoder::Gif(recorder) => {
                // The capture loop observes this before the next GPU readback
                // and ends normally, allowing the watcher to finalise the GIF.
                if !recorder.push_frame(frame, timestamp)? {
                    self.budget_reached = true;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_spanning_monitors_picks_the_one_with_the_largest_overlap() {
        let left = Rect::new(0, 0, 1000, 600);
        let right = Rect::new(1400, 0, 1000, 600);
        let bounds = [left, right];
        // The centre lies in the gap, but most of the region is on the right.
        let rect = Rect::new(800, 0, 900, 600);
        let (index, overlap) = pick_monitor_index(rect, &bounds).unwrap();
        assert_eq!(index, 1);
        assert_eq!(overlap, Rect::new(1400, 0, 300, 600));

        assert!(pick_monitor_index(Rect::new(1000, 0, 400, 600), &bounds).is_none());
    }

    #[test]
    fn recording_clock_excludes_repeated_and_unfinished_pauses() {
        let mut clock = RecordingClock::new();
        let start = clock.started;
        clock.set_paused(true, start + Duration::from_secs(2));
        clock.set_paused(true, start + Duration::from_secs(3));
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(8)),
            Duration::from_secs(2)
        );
        clock.set_paused(false, start + Duration::from_secs(8));
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(10)),
            Duration::from_secs(4)
        );
        clock.set_paused(true, start + Duration::from_secs(11));
        assert_eq!(
            clock.elapsed_at(start + Duration::from_secs(20)),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn gif_budget_ends_capture_without_a_manual_stop() {
        kova_capture::require_interactive_desktop!();
        let mut settings = Settings::default();
        // Force the first written frame over budget without generating a huge GIF.
        settings.recording.gif_max_size_mb = 0;
        let path = temp_path("budget-stop.gif");
        let handle = RecorderHandle::start(
            &settings,
            RecordingFormat::Gif,
            RecordingTarget::Region(primary_region(160, 120)),
            path.clone(),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while handle.is_running() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !handle.is_running(),
            "GIF kept capturing after its size limit"
        );
        assert!(handle.poll_overlay());
        let summary = handle.stop().unwrap();
        assert!(summary.truncated);
        assert_eq!(summary.frames, 1);
        assert!(std::fs::read(&path).unwrap().ends_with(&[0x3b]));
        std::fs::remove_file(path).unwrap();
    }

    /// Opt-in measurement of the real capture/encoder/overlay path. No upload.
    #[test]
    #[ignore = "interactive CPU/RAM/handle profile; records local clips"]
    fn profile_recording_resources() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::ProcessStatus::*;
        use windows::Win32::System::Threading::*;

        fn snapshot(stage: &str) -> (u32, u32, f64) {
            // SAFETY: queries on the current-process pseudo handle into live,
            // correctly sized locals.
            unsafe {
                let process = GetCurrentProcess();
                let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
                memory.cb = size_of_val(&memory) as u32;
                GetProcessMemoryInfo(process, std::ptr::from_mut(&mut memory).cast(), memory.cb)
                    .unwrap();
                let mut handles = 0;
                GetProcessHandleCount(process, &mut handles).unwrap();
                let gdi = GetGuiResources(process, GR_GDIOBJECTS);
                let user = GetGuiResources(process, GR_USEROBJECTS);
                let (mut created, mut exited, mut kernel, mut user_time) = (
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                    FILETIME::default(),
                );
                GetProcessTimes(
                    process,
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user_time,
                )
                .unwrap();
                let ticks =
                    |v: FILETIME| ((v.dwHighDateTime as u64) << 32) | v.dwLowDateTime as u64;
                let cpu = (ticks(kernel) + ticks(user_time)) as f64 / 10_000_000.0;
                eprintln!(
                    "KOVA_PERF,{stage},{:.2},{:.2},{handles},{gdi},{user},{cpu:.4}",
                    memory.WorkingSetSize as f64 / 1048576.0,
                    memory.PrivateUsage as f64 / 1048576.0
                );
                (gdi, user, cpu)
            }
        }

        assert!(
            kova_capture::testenv::interactive_desktop(),
            "an unlocked desktop is required"
        );
        eprintln!("KOVA_PERF,stage,working_set_mib,private_mib,handles,gdi,user,cpu_seconds");
        snapshot("initial");
        let mode = std::env::var("KOVA_PROFILE_MODE").unwrap_or_default();
        if mode == "encode" {
            let frame =
                Bitmap::new_zeroed(1280, 720, kova_screen_core::PixelFormat::Bgra8).unwrap();
            let cycles = std::env::var("KOVA_PROFILE_CYCLES")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(10);
            for cycle in 0..cycles {
                let path = temp_path("encoder-resource-probe.mp4");
                let mut encoder = Mp4Recorder::create(
                    &path,
                    Mp4Options {
                        width: 1280,
                        height: 720,
                        fps: 30,
                        bitrate: 4_000_000,
                        hardware: std::env::var_os("KOVA_PROFILE_SOFTWARE").is_none(),
                    },
                )
                .unwrap();
                for i in 0..30 {
                    encoder
                        .push_frame(&frame, Duration::from_millis(i * 33))
                        .unwrap();
                }
                encoder.finish().unwrap();
                std::fs::remove_file(path).unwrap();
                std::thread::sleep(Duration::from_millis(500));
                snapshot(&format!("encoder-{cycle}-stopped"));
            }
            let settle = std::env::var("KOVA_PROFILE_SETTLE_SECONDS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            for step in 0..settle / 10 {
                std::thread::sleep(Duration::from_secs(10));
                snapshot(&format!("encoder-idle-{}s", (step + 1) * 10));
            }
            kova_encode::mp4::shutdown_runtime();
            std::thread::sleep(Duration::from_secs(3));
            snapshot("encoder-runtime-shutdown");
            return;
        }
        if mode == "capture" {
            struct Sink;
            impl FrameSink for Sink {
                fn on_frame(&mut self, _: &Bitmap, _: Duration) -> Result<()> {
                    Ok(())
                }
            }
            let (target, _) = RecordingTarget::Region(primary_region(1280, 720))
                .resolve()
                .unwrap();
            for cycle in 0..10 {
                let mut session = CaptureSession::start(
                    SessionOptions {
                        target,
                        fps: 30,
                        include_cursor: false,
                        max_duration: None,
                    },
                    Box::new(Sink),
                )
                .unwrap();
                std::thread::sleep(Duration::from_millis(500));
                session.stop().unwrap();
                drop(session);
                std::thread::sleep(Duration::from_millis(500));
                snapshot(&format!("capture-{cycle}-stopped"));
            }
            return;
        }
        if mode == "overlay" {
            for cycle in 0..20 {
                let mut overlay =
                    RecorderOverlay::show_for_region(Some(primary_region(1280, 720))).unwrap();
                std::thread::sleep(Duration::from_millis(100));
                overlay.close();
                drop(overlay);
                snapshot(&format!("overlay-{cycle}-stopped"));
            }
            return;
        }
        for format in [RecordingFormat::Mp4, RecordingFormat::Gif] {
            let mut baseline = None;
            for cycle in 0..8 {
                let path = temp_path(&format!("resource-probe-{cycle}.{}", format.extension()));
                let handle = RecorderHandle::start(
                    &Settings::default(),
                    format,
                    RecordingTarget::Region(primary_region(1280, 720)),
                    path.clone(),
                )
                .unwrap();
                let started = std::time::Instant::now();
                let (_, _, cpu_before) = snapshot(&format!("{format:?}-{cycle}-start"));
                while started.elapsed() < Duration::from_secs(2) {
                    handle.poll_overlay();
                    std::thread::sleep(Duration::from_millis(100));
                }
                let (_, _, cpu_after) = snapshot(&format!("{format:?}-{cycle}-recording"));
                eprintln!(
                    "KOVA_CPU,{format:?},{cycle},{:.2},one_core_percent",
                    (cpu_after - cpu_before) / started.elapsed().as_secs_f64() * 100.0
                );
                let summary = handle.stop().unwrap();
                assert!(summary.frames > 0);
                std::fs::remove_file(path).unwrap();
                std::thread::sleep(Duration::from_millis(500));
                let (gdi, user, _) = snapshot(&format!("{format:?}-{cycle}-stopped"));
                if cycle == 1 {
                    baseline = Some((gdi, user));
                }
                if let Some((base_gdi, base_user)) = baseline {
                    assert!(
                        gdi <= base_gdi + 2,
                        "GDI objects grow after recording teardown"
                    );
                    assert!(
                        user <= base_user + 2,
                        "USER objects grow after recording teardown"
                    );
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3));
        snapshot("settled");
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("kova-recorder-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        path
    }

    fn primary_region(width: u32, height: u32) -> Rect {
        let m = kova_capture::monitor::primary().expect("a primary monitor");
        Rect::new(m.bounds.x + 40, m.bounds.y + 40, width, height)
    }

    #[test]
    fn extensions_and_history_kinds_match_the_format() {
        assert_eq!(RecordingFormat::Mp4.extension(), "mp4");
        assert_eq!(RecordingFormat::Gif.extension(), "gif");
        assert_eq!(RecordingFormat::Mp4.capture_kind(), CaptureKind::Video);
        assert_eq!(RecordingFormat::Gif.capture_kind(), CaptureKind::Gif);
    }

    #[test]
    fn a_region_resolves_to_monitor_local_coordinates() {
        let monitor = kova_capture::monitor::primary().unwrap();
        // 100px in from the monitor origin, expressed on the virtual desktop.
        let rect = Rect::new(monitor.bounds.x + 100, monitor.bounds.y + 50, 200, 150);

        let (target, extent) = RecordingTarget::Region(rect).resolve().unwrap();
        match target {
            SessionTarget::Monitor(id, Some(local)) => {
                assert_eq!(id, monitor.id);
                // The crop must be relative to the monitor, not the desktop.
                assert_eq!(local, Rect::new(100, 50, 200, 150));
                assert_eq!(extent, local);
            }
            other => panic!("a region should record from a monitor, got {other:?}"),
        }
    }

    #[test]
    fn a_monitor_target_records_at_its_full_extent() {
        let monitor = kova_capture::monitor::primary().unwrap();
        let (target, extent) = RecordingTarget::Monitor(monitor.id).resolve().unwrap();
        assert!(matches!(target, SessionTarget::Monitor(_, None)));
        assert_eq!(extent.width, monitor.bounds.width);
        assert_eq!(extent.height, monitor.bounds.height);
        // The extent is an origin-relative frame size, not a desktop rectangle.
        assert_eq!((extent.x, extent.y), (0, 0));
    }

    #[test]
    fn an_off_screen_region_is_refused_with_a_clear_message() {
        let desktop = kova_capture::monitor::virtual_desktop_bounds().unwrap();
        let far = Rect::new(desktop.right() + 5000, desktop.bottom() + 5000, 100, 100);
        assert!(RecordingTarget::Region(far).resolve().is_err());
    }

    #[test]
    fn a_dead_window_target_is_refused() {
        let dead = kova_capture::window::WindowId(1);
        assert!(RecordingTarget::Window(dead).resolve().is_err());
    }

    #[test]
    fn an_mp4_recording_produces_a_playable_file() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("session.mp4");
        let settings = Settings::default();

        let handle = RecorderHandle::start(
            &settings,
            RecordingFormat::Mp4,
            RecordingTarget::Region(primary_region(320, 240)),
            path.clone(),
        )
        .expect("the recording starts");

        std::thread::sleep(Duration::from_millis(700));
        let summary = handle.stop().expect("the recording finalises");

        assert_eq!(summary.format, RecordingFormat::Mp4);
        assert!(summary.frames > 0, "no frames were encoded");
        assert!(summary.size_bytes > 0);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp", "not an mp4 container");
        assert!(
            bytes.windows(4).any(|w| w == b"moov"),
            "the recording was never finalised and will not play"
        );
    }

    #[test]
    fn a_gif_recording_produces_a_playable_file() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("session.gif");
        let mut settings = Settings::default();
        settings.recording.gif_fps = 10;

        let handle = RecorderHandle::start(
            &settings,
            RecordingFormat::Gif,
            RecordingTarget::Region(primary_region(240, 180)),
            path.clone(),
        )
        .expect("the recording starts");

        std::thread::sleep(Duration::from_millis(700));
        let summary = handle.stop().expect("the recording finalises");

        assert!(summary.frames > 0, "no frames were encoded");
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"));
    }

    #[test]
    fn a_paused_recording_stops_adding_frames_and_resumes() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("paused.mp4");
        let mut settings = Settings::default();
        settings.recording.max_duration_secs = 1;
        let handle = RecorderHandle::start(
            &settings,
            RecordingFormat::Mp4,
            RecordingTarget::Region(primary_region(160, 120)),
            path,
        )
        .unwrap();

        std::thread::sleep(Duration::from_millis(300));
        handle.set_paused(true);
        assert!(handle.is_paused());
        let frozen = handle.elapsed();

        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(handle.elapsed(), frozen, "timer advanced during pause");
        assert!(
            handle.is_running(),
            "pause consumed the recording duration limit"
        );
        handle.set_paused(false);
        assert!(!handle.is_paused());

        std::thread::sleep(Duration::from_millis(300));
        let summary = handle.stop().unwrap();
        assert!(
            summary.duration < Duration::from_secs(1),
            "pause remained in output duration"
        );
        // Frames from before and after the pause, but not during it.
        assert!(summary.frames > 0);
    }

    #[test]
    fn a_recording_area_too_small_to_encode_is_refused() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("tiny.mp4");
        let err = RecorderHandle::start(
            &Settings::default(),
            RecordingFormat::Mp4,
            RecordingTarget::Region(primary_region(1, 1)),
            path.clone(),
        )
        .expect_err("a 1x1 recording must be refused");
        assert!(matches!(err, Error::Encode(_)));
        assert!(!path.exists(), "a stub file was left behind");
    }

    #[test]
    fn dropping_a_running_recording_still_finalises_the_file() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("dropped.mp4");
        {
            let _handle = RecorderHandle::start(
                &Settings::default(),
                RecordingFormat::Mp4,
                RecordingTarget::Region(primary_region(192, 108)),
                path.clone(),
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(400));
        }
        let bytes = std::fs::read(&path).expect("the recording exists");
        assert!(
            bytes.windows(4).any(|w| w == b"moov"),
            "a dropped recording left an unplayable file"
        );
    }

    #[test]
    fn the_overlay_timer_advances_while_recording() {
        kova_capture::require_interactive_desktop!();
        let path = temp_path("timer.mp4");
        let handle = RecorderHandle::start(
            &Settings::default(),
            RecordingFormat::Mp4,
            RecordingTarget::Region(primary_region(160, 120)),
            path,
        )
        .unwrap();

        std::thread::sleep(Duration::from_millis(250));
        assert!(
            !handle.poll_overlay(),
            "nothing asked the recording to stop"
        );
        assert!(handle.overlay.state().elapsed() >= Duration::from_millis(200));
        let _ = handle.stop();
    }
}
