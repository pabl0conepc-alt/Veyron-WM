//! Live wallpapers: a video played in a loop (`[wallpaper] video`) or an
//! animated picture drawn on the GPU (`[wallpaper] shader`), in place of
//! the still picture.
//!
//! The video is decoded by an `ffmpeg` process (on the GPU through VA-API
//! when the codec allows, else on the CPU), scaled to cover the screen and
//! written as raw B G R A frames to a pipe. A worker thread reads one frame
//! per tick of the frame rate; while it does not read, `ffmpeg` waits on the
//! full pipe, so a paused video costs nothing. The compositor copies the
//! newest frame into one texture.
//!
//! The shader is a fragment shader filling the screen, given the time and
//! three colours of the theme. Built in: `aurora`, `flow` and `waves`; any
//! other value is the path of a GLSL ES 1.00 fragment shader with the same
//! uniforms.
//!
//! Both hold still behind the lock screen, under a fullscreen or maximized
//! window, and on battery unless `pause_on_battery = false`.

use std::{
    io::Read,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                Element, Id, Kind, RenderElement, UnderlyingStorage,
            },
            gles::{
                element::PixelShaderElement, GlesError, GlesFrame, GlesPixelProgram, GlesRenderer,
                GlesTexProgram, Uniform, UniformName, UniformType,
            },
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use veyron_core::{Palette, WallpaperConfig};

use super::{SceneElement, ZoomElement};

/// How often the power supply is looked at.
const POWER_EVERY: Duration = Duration::from_secs(30);

/// One frame from the video, and how many came before it.
#[derive(Default)]
struct Frame {
    data: Vec<u8>,
    number: u64,
}

/// What the reading thread and the compositor share.
#[derive(Default)]
struct Shared {
    frame: Mutex<Frame>,
    paused: AtomicBool,
    stop: AtomicBool,
    error: Mutex<Option<String>>,
}

/// Texels per row of the texture the NV12 bytes are packed into (four
/// bytes to a texel).
const PACK_WIDTH: i32 = 1024;

/// The texture size that holds a `width` × `height` NV12 frame.
/// Frames read ahead of the one on screen: about a third of a second at
/// 24 fps, 12 MB at 1366×768.
const AHEAD: usize = 8;

fn packed_size((width, height): (i32, i32)) -> (i32, i32) {
    let bytes = width * height * 3 / 2;
    let row = PACK_WIDTH * 4;
    (PACK_WIDTH, (bytes + row - 1) / row)
}

/// `ffmpeg`'s arguments: decoded and scaled on the GPU (VA-API), or all on
/// the CPU when that fails. Both write NV12 frames that cover the screen.
/// The rate frames are taken at: the video's own when it is at most `cap`
/// (a 30 fps video at 24 drops one frame in five, a visible jolt six times
/// a second), else `cap`. `ffprobe` gives the video's rate as a fraction.
fn playback_rate(path: &std::path::Path, cap: u32) -> (String, Duration) {
    let own = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args(["stream=avg_frame_rate", "-of", "csv=p=0"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| parse_rate(text.trim()).map(|fps| (text.trim().to_string(), fps)));
    match own {
        Some((text, fps)) if fps <= f64::from(cap) + 0.5 => {
            (text, Duration::from_secs_f64(1.0 / fps))
        }
        _ => (
            cap.to_string(),
            Duration::from_secs_f64(1.0 / f64::from(cap.max(1))),
        ),
    }
}

/// `30`, `30000/1001` or `25/1` as frames a second (above 1).
fn parse_rate(text: &str) -> Option<f64> {
    let (top, bottom) = text.split_once('/').unwrap_or((text, "1"));
    let fps = top.parse::<f64>().ok()? / bottom.parse::<f64>().ok()?;
    (fps.is_finite() && fps >= 1.0).then_some(fps)
}

fn ffmpeg_args(
    path: &std::path::Path,
    (width, height): (i32, i32),
    fps: &str,
    gpu: bool,
) -> Vec<String> {
    let mut args: Vec<String> = ["-nostdin", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    let filter = if gpu {
        args.extend(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi"].map(String::from));
        format!(
            "fps={fps},scale_vaapi=w={width}:h={height}:force_original_aspect_ratio=increase:force_divisible_by=2:mode=fast:format=nv12:out_color_matrix=bt709:out_range=tv,hwdownload,format=nv12,crop={width}:{height}"
        )
    } else {
        format!(
            "fps={fps},scale={width}:{height}:force_original_aspect_ratio=increase:flags=fast_bilinear:out_color_matrix=bt709:out_range=tv,crop={width}:{height},format=nv12"
        )
    };
    args.extend(["-stream_loop", "-1", "-i"].map(String::from));
    args.push(path.to_string_lossy().into_owned());
    args.extend(["-an", "-sn", "-vf"].map(String::from));
    args.push(filter);
    args.extend(["-pix_fmt", "nv12", "-f", "rawvideo", "pipe:1"].map(String::from));
    args
}

/// A running `ffmpeg` and the thread reading its frames.
struct Video {
    shared: Arc<Shared>,
    child: Arc<Mutex<Option<Child>>>,
    /// The frame's size (even, at most the screen's).
    size: (i32, i32),
    buffer: Option<MemoryRenderBuffer>,
    shown: u64,
}

impl Video {
    fn start(path: &std::path::Path, size: (i32, i32), fps: u32) -> Result<Self, String> {
        let size = (size.0 & !1, size.1 & !1);
        let shared = Arc::new(Shared::default());
        let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let thread_shared = shared.clone();
        let thread_child = child.clone();
        let path = path.to_path_buf();
        let frame_bytes = (size.0 * size.1 * 3 / 2) as usize;
        let (pack_w, pack_h) = packed_size(size);
        let texture_bytes = (pack_w * pack_h * 4) as usize;
        std::thread::Builder::new()
            .name("veyron-video".into())
            .spawn(move || {
                let mut number = 0u64;
                let (rate, every) = playback_rate(&path, fps);
                for gpu in [true, false] {
                    let spawned = Command::new("ffmpeg")
                        .args(ffmpeg_args(&path, size, &rate, gpu))
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .spawn();
                    let mut process = match spawned {
                        Ok(process) => process,
                        Err(error) => {
                            *thread_shared.error.lock().expect("error") =
                                Some(format!("could not start ffmpeg: {error}"));
                            return;
                        }
                    };
                    let (Some(mut stdout), mut stderr) = (process.stdout.take(), process.stderr.take())
                    else {
                        return;
                    };
                    // A second thread reads a few frames ahead, so a stall
                    // in ffmpeg (it reopens the file each time the video
                    // loops, about 0.2 s on an HD 3000) does not freeze the
                    // picture. Used buffers come back to be filled again.
                    let (full_tx, full_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(AHEAD);
                    let (free_tx, free_rx) = std::sync::mpsc::channel::<Vec<u8>>();
                    let reader = std::thread::Builder::new()
                        .name("veyron-video-read".into())
                        .spawn(move || loop {
                            let mut buffer = free_rx
                                .try_recv()
                                .ok()
                                .filter(|buffer| buffer.len() == texture_bytes)
                                .unwrap_or_else(|| vec![0u8; texture_bytes]);
                            if stdout.read_exact(&mut buffer[..frame_bytes]).is_err()
                                || full_tx.send(buffer).is_err()
                            {
                                return;
                            }
                        });
                    if reader.is_err() {
                        return;
                    }
                    *thread_child.lock().expect("child") = Some(process);
                    if thread_shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut next = Instant::now();
                    let started_at = number;
                    let failure = loop {
                        if thread_shared.stop.load(Ordering::Relaxed) {
                            return;
                        }
                        // Not reading leaves ffmpeg waiting on the full pipe.
                        if thread_shared.paused.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(100));
                            next = Instant::now();
                            continue;
                        }
                        let Ok(read) = full_rx.recv() else {
                            let mut message = String::new();
                            if let Some(stderr) = stderr.as_mut() {
                                let _ = stderr.read_to_string(&mut message);
                            }
                            break message;
                        };
                        let mut data = read;
                        number += 1;
                        {
                            let mut frame = thread_shared.frame.lock().expect("frame");
                            std::mem::swap(&mut frame.data, &mut data);
                            frame.number = number;
                        }
                        let _ = free_tx.send(data);
                        next += every;
                        let now = Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            // Fell behind (a busy machine): no rush to catch up.
                            next = now;
                        }
                    };
                    if let Some(mut process) = thread_child.lock().expect("child").take() {
                        let _ = process.kill();
                        let _ = process.wait();
                    }
                    if thread_shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    // The GPU path failed before its first frame (no VA-API,
                    // or a codec it cannot decode): the CPU tries.
                    if gpu && number == started_at {
                        tracing::info!(error = %failure.trim(), "video wallpaper: no GPU decoding, using the processor");
                        continue;
                    }
                    let message = failure
                        .lines()
                        .rev()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("the video ended")
                        .trim()
                        .to_string();
                    *thread_shared.error.lock().expect("error") = Some(message);
                    return;
                }
            })
            .map_err(|error| format!("video thread: {error}"))?;
        Ok(Self {
            shared,
            child,
            size,
            buffer: None,
            shown: 0,
        })
    }

    /// Copy a new frame into the texture. Returns whether there was one and
    /// whether it is the first.
    fn take_frame(&mut self) -> (bool, bool) {
        let frame = self.shared.frame.lock().expect("frame");
        if frame.number == self.shown || frame.data.is_empty() {
            return (false, false);
        }
        let first = self.shown == 0;
        self.shown = frame.number;
        let packed = packed_size(self.size);
        match &mut self.buffer {
            None => {
                self.buffer = Some(MemoryRenderBuffer::from_slice(
                    &frame.data,
                    Fourcc::Abgr8888,
                    packed,
                    1,
                    Transform::Normal,
                    None,
                ));
            }
            Some(buffer) => {
                let mut context = buffer.render();
                let _ = context.draw(|memory| {
                    let n = memory.len().min(frame.data.len());
                    memory[..n].copy_from_slice(&frame.data[..n]);
                    Ok::<_, ()>(vec![Rectangle::from_size(packed.into())])
                });
            }
        }
        (true, first)
    }

    /// The current frame as B G R A, for the frosted copy.
    #[cfg(feature = "orb-shell")]
    fn frame_bgra(&self) -> Option<Vec<u8>> {
        let frame = self.shared.frame.lock().expect("frame");
        (!frame.data.is_empty()).then(|| nv12_to_bgra(&frame.data, self.size))
    }
}

/// NV12 to B G R A (BT.709, limited range), as the shader does.
#[cfg(any(feature = "orb-shell", test))]
fn nv12_to_bgra(data: &[u8], (width, height): (i32, i32)) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let luma = f32::from(data[y * w + x]) / 255.0;
            let uv = w * h + (y / 2) * w + (x / 2) * 2;
            let (u, v) = (
                (f32::from(data[uv]) - 128.0) / 255.0,
                (f32::from(data[uv + 1]) - 128.0) / 255.0,
            );
            let luma = (luma - 16.0 / 255.0) * 1.164;
            let rgb = [
                luma + 1.793 * v,
                luma - 0.213 * u - 0.533 * v,
                luma + 2.112 * u,
            ];
            let at = (y * w + x) * 4;
            out[at] = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[at + 1] = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[at + 2] = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

/// Unpacks the NV12 bytes and turns them into colour, one screen pixel at
/// a time (found from `gl_FragCoord`, which stays exact on Intel GPUs where
/// interpolated coordinates do not).
const NV12_SHADER: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

// The frame's width and height, then the packed texture's.
uniform vec4 frame;
uniform vec2 frag_map;

float byte_at(float offset) {
    float texel = floor(offset / 4.0);
    float lane = offset - texel * 4.0;
    float row = floor(texel / frame.z);
    float column = texel - row * frame.z;
    vec4 v = texture2D(tex, (vec2(column, row) + 0.5) / frame.zw);
    return lane < 0.5 ? v.r : (lane < 1.5 ? v.g : (lane < 2.5 ? v.b : v.a));
}

void main() {
    vec2 p = floor(vec2(gl_FragCoord.x, frag_map.x + frag_map.y * gl_FragCoord.y));
    p = clamp(p, vec2(0.0), frame.xy - 1.0);
    float luma = byte_at(p.y * frame.x + p.x);
    float uv = frame.x * frame.y + floor(p.y / 2.0) * frame.x + floor(p.x / 2.0) * 2.0;
    float u = byte_at(uv) - 128.0 / 255.0;
    float v = byte_at(uv + 1.0) - 128.0 / 255.0;
    float y = (luma - 16.0 / 255.0) * 1.164;
    vec3 rgb = vec3(y + 1.793 * v, y - 0.213 * u - 0.533 * v, y + 2.112 * u);
    gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        gl_FragColor = vec4(0.0, 0.2, 0.0, 0.2) + gl_FragColor * 0.8;
#endif
}
"#;

/// The packed video frame drawn through [`NV12_SHADER`]: opaque, so
/// nothing under it is drawn.
#[derive(Debug)]
pub struct VideoElement {
    inner: MemoryRenderBufferRenderElement<GlesRenderer>,
    program: GlesTexProgram,
    uniforms: Vec<Uniform<'static>>,
}

impl Element for VideoElement {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }

    fn src(&self) -> Rectangle<f64, smithay::utils::Buffer> {
        self.inner.src()
    }

    fn transform(&self) -> Transform {
        self.inner.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }

    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.geometry(scale).size)])
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for VideoElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, smithay::utils::Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.program.clone(), self.uniforms.clone());
        let result = RenderElement::<GlesRenderer>::draw(
            &self.inner,
            frame,
            src,
            dst,
            damage,
            opaque_regions,
        );
        frame.clear_tex_program_override();
        result
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.inner.underlying_storage(renderer)
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.paused.store(false, Ordering::Relaxed);
        if let Some(mut child) = self.child.lock().expect("child").take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The shader wallpaper: its source until the renderer compiles it.
struct Shader {
    source: String,
    program: Option<GlesPixelProgram>,
    /// Compiling failed: drawn no more.
    failed: bool,
    element: Option<PixelShaderElement>,
    /// Seconds of animation shown so far (frozen while paused).
    time: f64,
    last: Option<Instant>,
    drawn_at: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq)]
enum Want {
    None,
    Video(PathBuf),
    Shader(String),
}

pub struct LiveWall {
    output: (i32, i32),
    want: Want,
    fps: u32,
    pause_on_battery: bool,
    video: Option<Video>,
    /// The video being replaced, still on screen until the new one has
    /// its first frame (no flash of the still picture in between).
    previous: Option<Video>,
    /// The NV12 shader, compiled once.
    video_program: Option<GlesTexProgram>,
    shader: Option<Shader>,
    /// The theme colours the shader paints with: deep, base, accent.
    colors: [[f32; 3]; 3],
    paused: bool,
    covered: bool,
    on_battery: bool,
    power_at: Option<Instant>,
    errors: Vec<String>,
    /// The frosted first frame of the video, for the glass panels.
    #[cfg(feature = "orb-shell")]
    backdrop: Option<super::wallpaper::Backdrop>,
    #[cfg(feature = "orb-shell")]
    backdrop_generation: u64,
}

impl Default for LiveWall {
    fn default() -> Self {
        Self {
            output: (0, 0),
            want: Want::None,
            fps: 30,
            pause_on_battery: true,
            video: None,
            previous: None,
            video_program: None,
            shader: None,
            colors: [[0.07, 0.06, 0.12], [0.25, 0.18, 0.45], [0.62, 0.52, 1.0]],
            paused: false,
            covered: false,
            on_battery: false,
            power_at: None,
            errors: Vec::new(),
            #[cfg(feature = "orb-shell")]
            backdrop: None,
            #[cfg(feature = "orb-shell")]
            backdrop_generation: 1 << 40,
        }
    }
}

impl LiveWall {
    /// Apply `[wallpaper]`: start, change or stop the video or the shader.
    pub fn configure(&mut self, config: &WallpaperConfig) {
        let want = if let Some(video) = config.video_path() {
            Want::Video(video)
        } else if let Some(shader) = config.shader_source() {
            Want::Shader(shader)
        } else {
            Want::None
        };
        let fps_changed = config.fps != self.fps;
        self.fps = config.fps.clamp(1, 60);
        self.pause_on_battery = config.pause_on_battery;
        if want != self.want || (fps_changed && matches!(want, Want::Video(_))) {
            self.want = want;
            self.restart();
        }
    }

    /// Play `path` for this session (`wallpaper <video>`).
    pub fn play(&mut self, path: PathBuf) {
        let want = Want::Video(path);
        if self.want != want {
            self.want = want;
            self.restart();
        }
    }

    /// Back to the still picture: a picture was picked by hand.
    pub fn stop(&mut self) {
        if self.want != Want::None {
            self.want = Want::None;
            self.restart();
        }
    }

    /// Whether `path` looks like a video file.
    pub fn is_video(path: &std::path::Path) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "mp4" | "webm" | "mkv" | "mov" | "m4v" | "avi" | "gif"
                )
            })
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        let output = (width.max(1), height.max(1));
        if output != self.output {
            self.output = output;
            if matches!(self.want, Want::Video(_)) {
                self.restart();
            }
            if let Some(shader) = &mut self.shader {
                shader.element = None;
            }
        }
    }

    /// The shader's colours come from the theme's accents but stay dark in
    /// either mode, as a wallpaper does: a near-black sky tinted with the
    /// primary hue, the tertiary hue for the middle tones, the primary one
    /// lit for the light.
    pub fn restyle(&mut self, palette: &Palette) {
        let rgb = |name: &str, fallback: [f32; 3]| {
            palette
                .rgba(name)
                .map_or(fallback, |[r, g, b, _]| [r, g, b])
        };
        let lit = |color: [f32; 3]| {
            let light = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
            let lift = if light < 0.55 { 0.55 - light } else { 0.0 };
            color.map(|c| (c + lift * 1.2).min(1.0))
        };
        let primary = lit(rgb("primary", [0.62, 0.52, 1.0]));
        let tertiary = lit(rgb("tertiary", [0.95, 0.60, 0.75]));
        self.colors = [
            primary.map(|c| 0.015 + c * 0.07),
            tertiary.map(|c| c * 0.42),
            primary,
        ];
        if let Some(shader) = &mut self.shader {
            shader.drawn_at = None;
        }
    }

    fn restart(&mut self) {
        // Video to video: the old one stays up, frozen, until the new one
        // shows its first frame.
        let keep = matches!(self.want, Want::Video(_))
            && self
                .video
                .as_ref()
                .is_some_and(|video| video.buffer.is_some());
        let old = self.video.take();
        self.previous = if keep {
            old.inspect(|video| video.shared.paused.store(true, Ordering::Relaxed))
        } else {
            None
        };
        self.shader = None;
        #[cfg(feature = "orb-shell")]
        if self.previous.is_none() {
            self.backdrop = None;
            self.backdrop_generation += 1;
        }
        if self.output.0 <= 1 {
            return;
        }
        match self.want.clone() {
            Want::None => {}
            Want::Video(path) => {
                if !path.is_file() {
                    self.errors
                        .push(format!("{}: no such video", path.display()));
                    return;
                }
                match Video::start(&path, self.output, self.fps) {
                    Ok(video) => {
                        video.shared.paused.store(self.paused, Ordering::Relaxed);
                        self.video = Some(video);
                    }
                    Err(error) => self.errors.push(error),
                }
            }
            Want::Shader(name) => {
                let body = match builtin(&name) {
                    Some(body) => body.to_string(),
                    None => match std::fs::read_to_string(&name) {
                        Ok(text) => text,
                        Err(error) => {
                            self.errors.push(format!("{name}: {error}"));
                            return;
                        }
                    },
                };
                self.shader = Some(Shader {
                    source: body,
                    program: None,
                    failed: false,
                    element: None,
                    time: 0.0,
                    last: None,
                    drawn_at: None,
                });
            }
        }
    }

    /// Whether a video or a shader is on screen (the picture is hidden).
    #[cfg(test)]
    pub fn active(&self) -> bool {
        self.video
            .as_ref()
            .is_some_and(|video| video.buffer.is_some())
            || self.shader.as_ref().is_some_and(|shader| !shader.failed)
    }

    /// A window over the whole screen (fullscreen or maximized), or the
    /// lock screen: nothing of the wallpaper shows, so it holds still.
    pub fn set_covered(&mut self, covered: bool) {
        self.covered = covered;
    }

    pub fn take_error(&mut self) -> Option<String> {
        if let Some(video) = &self.video {
            if let Some(error) = video.shared.error.lock().expect("error").take() {
                self.errors.push(format!("ffmpeg: {error}"));
            }
        }
        self.errors.pop()
    }

    /// Bring the video's newest frame in and move the shader's clock.
    /// Returns whether the wallpaper changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.video.is_none() && self.shader.is_none() {
            return false;
        }
        if self.pause_on_battery
            && self
                .power_at
                .is_none_or(|at| now.duration_since(at) >= POWER_EVERY)
        {
            self.power_at = Some(now);
            self.on_battery = on_battery();
        }
        let paused = self.covered || (self.pause_on_battery && self.on_battery);
        if paused != self.paused {
            self.paused = paused;
            if let Some(video) = &self.video {
                video.shared.paused.store(paused, Ordering::Relaxed);
            }
        }
        let mut changed = false;
        if let Some(video) = &mut self.video {
            let (new, first) = video.take_frame();
            changed |= new;
            if first {
                self.previous = None;
            }
            #[cfg(feature = "orb-shell")]
            if first {
                if let Some(data) = video.frame_bgra() {
                    let (w, h) = video.size;
                    self.backdrop = Some(super::wallpaper::frost_bgra(w, h, &data));
                    self.backdrop_generation += 1;
                }
            }
            #[cfg(not(feature = "orb-shell"))]
            let _ = first;
        }
        if let Some(shader) = &mut self.shader {
            let dt = shader
                .last
                .map_or(0.0, |at| now.duration_since(at).as_secs_f64().min(0.25));
            shader.last = Some(now);
            if !self.paused {
                shader.time += dt;
            }
            let every = Duration::from_secs_f64(1.0 / f64::from(self.fps));
            let due = shader
                .drawn_at
                .is_none_or(|at| now.duration_since(at) >= every);
            if due && (!self.paused || shader.drawn_at.is_none()) && !shader.failed {
                shader.drawn_at = Some(now);
                changed = true;
            }
        }
        changed
    }

    /// When the next frame is due.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        let every = Duration::from_secs_f64(1.0 / f64::from(self.fps));
        if let Some(video) = &self.video {
            if video.buffer.is_none() {
                return Some(Duration::from_millis(40));
            }
            // The reading thread keeps the beat. Looking only once per
            // frame drifts against it (a frame shown twice, the next one
            // skipped), so look four times as often: a frame shows within
            // a few milliseconds of arriving.
            return (!self.paused).then_some(every / 4);
        }
        let shader = self.shader.as_ref()?;
        if shader.failed {
            return None;
        }
        if shader.drawn_at.is_none() {
            return Some(Duration::ZERO);
        }
        if self.paused {
            return Some(POWER_EVERY);
        }
        Some(shader.drawn_at.map_or(Duration::ZERO, |at| {
            every.saturating_sub(now.duration_since(at))
        }))
    }

    /// The frosted copy of the video's first frame, and a number that
    /// changes with it.
    #[cfg(feature = "orb-shell")]
    pub fn backdrop(&self) -> Option<(u64, Option<&super::wallpaper::Backdrop>)> {
        self.video
            .as_ref()
            .map(|_| (self.backdrop_generation, self.backdrop.as_ref()))
    }

    /// The video's frame or the shader, filling the screen.
    pub fn elements(
        &mut self,
        renderer: &mut GlesRenderer,
        frag_map: [f32; 2],
    ) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        if self.video.is_some() {
            let shown = self
                .video
                .as_ref()
                .filter(|video| video.buffer.is_some())
                .or(self.previous.as_ref());
            let Some((video, Some(buffer))) = shown.map(|video| (video, &video.buffer)) else {
                return elements;
            };
            if self.video_program.is_none() {
                match renderer.compile_custom_texture_shader(
                    NV12_SHADER,
                    &[
                        UniformName::new("frame", UniformType::_4f),
                        UniformName::new("frag_map", UniformType::_2f),
                    ],
                ) {
                    Ok(program) => self.video_program = Some(program),
                    Err(error) => {
                        self.errors.push(format!("video shader: {error}"));
                        self.video = None;
                        self.previous = None;
                        return elements;
                    }
                }
            }
            let (width, height) = video.size;
            let (pack_w, pack_h) = packed_size(video.size);
            if let Ok(inner) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from((0.0, 0.0)),
                buffer,
                None,
                None,
                Some(Size::<i32, Logical>::from((width, height))),
                Kind::Unspecified,
            ) {
                elements.push(ZoomElement::from(SceneElement::from(VideoElement {
                    inner,
                    program: self.video_program.clone().expect("compiled"),
                    uniforms: vec![
                        Uniform::new(
                            "frame",
                            [width as f32, height as f32, pack_w as f32, pack_h as f32],
                        ),
                        Uniform::new("frag_map", frag_map),
                    ],
                })));
            }
            return elements;
        }
        let Some(shader) = &mut self.shader else {
            return elements;
        };
        if shader.failed {
            return elements;
        }
        if shader.program.is_none() {
            match renderer.compile_custom_pixel_shader(
                format!("{PRELUDE}\n{}", shader.source),
                &[
                    UniformName::new("time", UniformType::_1f),
                    UniformName::new("resolution", UniformType::_2f),
                    UniformName::new("frag_map", UniformType::_2f),
                    UniformName::new("deep", UniformType::_3f),
                    UniformName::new("base", UniformType::_3f),
                    UniformName::new("accent", UniformType::_3f),
                ],
            ) {
                Ok(program) => shader.program = Some(program),
                Err(error) => {
                    shader.failed = true;
                    self.errors.push(format!("shader: {error}"));
                    return elements;
                }
            }
        }
        let (width, height) = self.output;
        let uniforms = vec![
            Uniform::new("time", shader.time as f32),
            Uniform::new("resolution", [width as f32, height as f32]),
            Uniform::new("frag_map", frag_map),
            Uniform::new("deep", self.colors[0]),
            Uniform::new("base", self.colors[1]),
            Uniform::new("accent", self.colors[2]),
        ];
        let area = Rectangle::from_size((width, height).into());
        let element = match &mut shader.element {
            Some(element) => {
                element.update_uniforms(uniforms);
                element
            }
            None => shader.element.insert(PixelShaderElement::new(
                shader.program.clone().expect("compiled"),
                area,
                Some(vec![area]),
                1.0,
                uniforms,
                Kind::Unspecified,
            )),
        };
        elements.push(ZoomElement::from(SceneElement::from(element.clone())));
        elements
    }
}

/// Running on battery: a battery is discharging and no mains supply is
/// online. Desktops (no battery) never are.
fn on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut discharging = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let read = |name: &str| {
            std::fs::read_to_string(path.join(name))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        match read("type").as_str() {
            "Mains" if read("online") == "1" => return false,
            "Battery" if read("status") == "Discharging" => discharging = true,
            _ => {}
        }
    }
    discharging
}

/// Declarations every wallpaper shader gets: `uv` comes from `pixel()`,
/// with (0, 0) the top-left corner of the screen.
const PRELUDE: &str = r#"
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform float alpha;
uniform float time;
uniform vec2 resolution;
uniform vec2 frag_map;
uniform vec3 deep;
uniform vec3 base;
uniform vec3 accent;

vec2 pixel() {
    return vec2(gl_FragCoord.x, frag_map.x + frag_map.y * gl_FragCoord.y);
}
"#;

fn builtin(name: &str) -> Option<&'static str> {
    match name {
        "aurora" => Some(AURORA),
        "flow" => Some(FLOW),
        "waves" => Some(WAVES),
        _ => None,
    }
}

/// Curtains of light drifting across a night sky with a few stars: each
/// curtain has a sharp lower hem and fades upwards, streaked with rays.
const AURORA: &str = r#"
float hash(vec2 p) {
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

void main() {
    vec2 px = pixel();
    vec2 uv = px / resolution;
    float t = time * 0.05;
    vec3 color = mix(deep * 1.8, deep * 0.5, uv.y);
    // Stars, twinkling slowly, above the curtains.
    vec2 cell = floor(px / 3.0);
    float star = step(0.9975, hash(cell));
    float twinkle = 0.5 + 0.5 * sin(time * 0.8 + hash(cell + 7.0) * 30.0);
    color += vec3(star * twinkle * (1.0 - uv.y) * 0.8);
    for (int i = 0; i < 3; i++) {
        float k = float(i);
        float hem = 0.42 + k * 0.10
            + sin(uv.x * (2.0 + k * 0.7) + t * (1.0 + k * 0.3) + k * 1.9) * 0.08
            + sin(uv.x * (4.7 + k * 1.3) - t * 1.4 + k) * 0.03;
        float d = uv.y - hem;
        // Below the hem the light stops fast; above it fades slowly.
        float curtain = d > 0.0 ? exp(-d * 40.0) : exp(d * (3.2 + k));
        float rays = 0.65 + 0.35 * sin(uv.x * 38.0 + sin(uv.x * 9.0 + t * 3.0) * 2.5 + k * 4.0);
        vec3 tint = mix(accent, base * 2.2, k * 0.5);
        color += tint * curtain * rays * (0.95 - k * 0.22);
    }
    float luma = dot(color, vec3(0.2126, 0.7152, 0.0722));
    color = mix(vec3(luma), color, 1.35);
    gl_FragColor = vec4(clamp(color, 0.0, 1.0), 1.0) * alpha;
}
"#;

/// Three soft blobs of the theme's colours, slowly flowing into each other.
const FLOW: &str = r#"
void main() {
    vec2 uv = pixel() / resolution;
    float aspect = resolution.x / resolution.y;
    vec2 p = vec2(uv.x * aspect, uv.y);
    float t = time * 0.08;
    vec2 a = vec2(aspect * (0.25 + 0.15 * sin(t * 1.1)), 0.30 + 0.20 * cos(t * 0.9));
    vec2 b = vec2(aspect * (0.75 + 0.15 * cos(t * 0.7)), 0.65 + 0.20 * sin(t * 1.3));
    vec2 c = vec2(aspect * (0.50 + 0.30 * sin(t * 0.5 + 2.0)), 0.50 + 0.30 * cos(t * 0.6 + 1.0));
    float wa = 1.0 / (0.02 + pow(dot(p - a, p - a) * 4.0, 1.5));
    float wb = 1.0 / (0.02 + pow(dot(p - b, p - b) * 4.0, 1.5));
    float wc = 1.0 / (0.02 + pow(dot(p - c, p - c) * 4.0, 1.5));
    vec3 color = (deep * 2.0 * wa + base * 1.3 * wb + accent * 0.75 * wc) / (wa + wb + wc);
    // A little grain keeps the gradient from banding.
    float grain = fract(sin(dot(pixel(), vec2(12.9898, 78.233))) * 43758.5453);
    color += (grain - 0.5) / 255.0;
    gl_FragColor = vec4(color, 1.0) * alpha;
}
"#;

/// Layered hills of colour rolling along the bottom of the screen.
const WAVES: &str = r#"
void main() {
    vec2 uv = pixel() / resolution;
    float t = time * 0.12;
    vec3 color = mix(deep * 1.4, deep * 0.7, uv.y);
    for (int i = 0; i < 4; i++) {
        float k = float(i);
        float height = 0.52 + k * 0.11
            + sin(uv.x * (3.0 + k * 1.3) + t * (1.0 + k * 0.35) + k * 2.1) * 0.045
            + sin(uv.x * (7.0 + k) - t * 0.8) * 0.015;
        float edge = smoothstep(height - 0.004, height + 0.004, uv.y);
        vec3 tint = mix(base, accent, k / 3.0) * (0.50 + k * 0.10);
        float glow = exp(-abs(uv.y - height) * 90.0) * 0.25;
        color = mix(color, tint, edge) + accent * glow * (1.0 - edge * 0.5);
    }
    gl_FragColor = vec4(clamp(color, 0.0, 1.0), 1.0) * alpha;
}
"#;

#[cfg(test)]
mod tests {
    #[test]
    fn a_video_keeps_its_own_rate_up_to_the_cap() {
        assert_eq!(parse_rate("30/1"), Some(30.0));
        assert!((parse_rate("30000/1001").expect("ntsc") - 29.97).abs() < 0.01);
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("25"), Some(25.0));
        let (rate, every) = playback_rate(std::path::Path::new("/no/such.mp4"), 24);
        assert_eq!(rate, "24");
        assert!((every.as_secs_f64() - 1.0 / 24.0).abs() < 1e-9);
    }

    use super::*;

    #[test]
    fn nv12_frames_fit_the_packed_texture() {
        let (w, h) = packed_size((1366, 768));
        assert_eq!(w, PACK_WIDTH);
        assert!(w * h * 4 >= 1366 * 768 * 3 / 2);
        assert!((w * (h - 1) * 4) < 1366 * 768 * 3 / 2);
        // Video white and black, limited range.
        let (width, height) = (2, 2);
        let mut frame = vec![235u8, 16, 235, 16, 128, 128];
        frame.resize(6, 128);
        let bgra = nv12_to_bgra(&frame, (width, height));
        assert_eq!(&bgra[0..4], &[255, 255, 255, 255]);
        assert_eq!(&bgra[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn the_gpu_path_scales_on_the_gpu_and_the_cpu_path_does_not() {
        let gpu = ffmpeg_args(std::path::Path::new("/v.mp4"), (1366, 768), "24", true).join(" ");
        assert!(gpu.contains("-hwaccel vaapi") && gpu.contains("scale_vaapi=w=1366:h=768"));
        assert!(gpu.contains("crop=1366:768") && gpu.ends_with("-pix_fmt nv12 -f rawvideo pipe:1"));
        let cpu = ffmpeg_args(std::path::Path::new("/v.mp4"), (1366, 768), "24", false).join(" ");
        assert!(!cpu.contains("vaapi") && cpu.contains("format=nv12"));
    }

    #[test]
    fn video_files_are_told_apart_from_pictures() {
        assert!(LiveWall::is_video(std::path::Path::new("/a/mar.MP4")));
        assert!(LiveWall::is_video(std::path::Path::new("chuva.webm")));
        assert!(!LiveWall::is_video(std::path::Path::new("mar.jpg")));
        assert!(!LiveWall::is_video(std::path::Path::new("sem-extensao")));
    }

    #[test]
    fn the_video_wins_over_the_shader_and_a_missing_file_is_said() {
        let mut live = LiveWall::default();
        live.set_output(320, 200);
        live.configure(&WallpaperConfig {
            video: "/nonexistent/mar.mp4".into(),
            shader: "aurora".into(),
            ..WallpaperConfig::default()
        });
        assert!(live.shader.is_none());
        assert!(live
            .take_error()
            .is_some_and(|error| error.contains("no such video")));
        live.configure(&WallpaperConfig {
            shader: "aurora".into(),
            ..WallpaperConfig::default()
        });
        assert!(live.shader.is_some());
        assert_eq!(live.next_wake(Instant::now()), Some(Duration::ZERO));
    }

    #[test]
    fn a_paused_shader_keeps_its_time() {
        let mut live = LiveWall::default();
        live.set_output(320, 200);
        live.pause_on_battery = false;
        live.configure(&WallpaperConfig {
            shader: "flow".into(),
            pause_on_battery: false,
            ..WallpaperConfig::default()
        });
        let start = Instant::now();
        assert!(live.tick(start));
        live.tick(start + Duration::from_millis(100));
        let time = live.shader.as_ref().expect("shader").time;
        assert!(time > 0.05);
        live.set_covered(true);
        live.tick(start + Duration::from_millis(200));
        let held = live.shader.as_ref().expect("shader").time;
        assert!(!live.tick(start + Duration::from_millis(400)));
        assert_eq!(live.shader.as_ref().expect("shader").time, held);
        assert!(live
            .next_wake(start)
            .is_some_and(|wait| wait >= POWER_EVERY));
    }

    #[test]
    fn nothing_set_is_nothing_running() {
        let mut live = LiveWall::default();
        live.set_output(320, 200);
        live.configure(&WallpaperConfig::default());
        assert!(!live.active());
        assert_eq!(live.next_wake(Instant::now()), None);
        assert!(!live.tick(Instant::now()));
    }

    /// Draws each built-in shader on the GPU (an EGL device with no screen)
    /// into `$VEYRON_PREVIEW/livewall-<name>.png`, dark and light, and a
    /// video frame when `$VEYRON_PREVIEW_VIDEO` names a file.
    #[test]
    #[ignore = "needs a GPU; run with VEYRON_PREVIEW=<dir>"]
    #[cfg(feature = "screencopy")]
    #[allow(unsafe_code)]
    fn preview() {
        use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
        let Some(dir) = std::env::var_os("VEYRON_PREVIEW") else {
            return;
        };
        let device = EGLDevice::enumerate()
            .expect("EGL devices")
            .find(|device| device.try_get_render_node().ok().flatten().is_some())
            .expect("a GPU");
        // SAFETY: the display, context and renderer live and die on this
        // test's thread.
        let mut renderer = unsafe {
            let display = EGLDisplay::new(device).expect("EGL display");
            let context = EGLContext::new(&display).expect("EGL context");
            GlesRenderer::new(context).expect("renderer")
        };
        let (width, height) = (960, 540);
        let save = |name: &str, pixels: &[u8], h: i32| {
            image::save_buffer(
                std::path::PathBuf::from(&dir).join(format!("livewall-{name}.png")),
                pixels,
                width as u32,
                h as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        };
        let size = smithay::utils::Size::<i32, Physical>::from((width, height));
        for name in veyron_core::WALLPAPER_SHADERS {
            let mut sheet = Vec::new();
            for mode in [veyron_core::ThemeMode::Dark, veyron_core::ThemeMode::Light] {
                let theme = veyron_core::ThemeConfig {
                    seed: "#7c5cff".into(),
                    mode,
                    ..veyron_core::ThemeConfig::default()
                };
                let mut live = LiveWall::default();
                live.set_output(width, height);
                live.restyle(&theme.palette());
                live.configure(&WallpaperConfig {
                    shader: name.into(),
                    pause_on_battery: false,
                    ..WallpaperConfig::default()
                });
                live.shader.as_mut().expect("shader").time = 40.0;
                let elements = live.elements(&mut renderer, [0.0, 1.0]);
                assert!(live.take_error().is_none(), "{name} compiles");
                let pixels =
                    super::super::screencopy::capture(&mut renderer, size, &elements, [0.0; 4])
                        .expect("capture");
                sheet.extend(pixels);
            }
            save(name, &sheet, height * 2);
        }
        // A card picture for every built-in rice, in its own colours
        // (crates/veyron-core/assets/rices/).
        #[cfg(feature = "rice")]
        for (slug, text) in veyron_core::rice::BUILTIN {
            let (merged, _) = veyron_core::rice::overlay("", text, None).expect("rice");
            let config = veyron_core::Config::from_toml_str(&merged).expect("config");
            let (width, height) = (320, 180);
            let mut live = LiveWall::default();
            live.set_output(width, height);
            live.restyle(&config.theme.palette());
            live.configure(&WallpaperConfig {
                pause_on_battery: false,
                ..config.wallpaper.clone()
            });
            live.shader.as_mut().expect("a rice with a shader").time = 40.0;
            let elements = live.elements(&mut renderer, [0.0, 1.0]);
            let size = smithay::utils::Size::<i32, Physical>::from((width, height));
            let pixels =
                super::super::screencopy::capture(&mut renderer, size, &elements, [0.0; 4])
                    .expect("capture");
            image::save_buffer(
                std::path::PathBuf::from(&dir).join(format!("rice-{slug}.png")),
                &pixels,
                width as u32,
                height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        }
        if let Some(video) = std::env::var_os("VEYRON_PREVIEW_VIDEO") {
            let mut live = LiveWall::default();
            live.set_output(width, height);
            live.configure(&WallpaperConfig {
                video: video.to_string_lossy().into_owned(),
                pause_on_battery: false,
                ..WallpaperConfig::default()
            });
            let start = Instant::now();
            while !live
                .video
                .as_ref()
                .is_some_and(|video| video.buffer.is_some())
            {
                live.tick(Instant::now());
                assert!(live.take_error().is_none());
                assert!(start.elapsed() < Duration::from_secs(10), "a frame in time");
                std::thread::sleep(Duration::from_millis(20));
            }
            let elements = live.elements(&mut renderer, [0.0, 1.0]);
            let pixels =
                super::super::screencopy::capture(&mut renderer, size, &elements, [0.0; 4])
                    .expect("capture");
            save("video", &pixels, height);
        }
    }
}
