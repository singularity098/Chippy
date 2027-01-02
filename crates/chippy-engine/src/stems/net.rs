//! The networks: a stretch of sound in, the same stretch of each stem out.
//!
//! Demucs takes and gives the sound itself. Spleeter's four networks take
//! the loudness of each frequency over time and guess each stem's; the
//! sound is then shared out between them in that proportion.

use super::{fetch, probe, Model, RATE};
use anyhow::{anyhow, bail, Context, Result};
use ort::environment::{Environment, ThreadManager};
use ort::session::Session;
use ort::value::TensorRef;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What a network runs on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum On {
    /// The graphics card.
    Gpu,
    /// The processor, every core of it.
    Cpu,
    /// This many of the processor's threads, only where nothing else wants
    /// them: the rest is left to whatever else plays sound.
    Beside(usize),
}

pub struct Net {
    model: Model,
    on: On,
    sessions: Vec<Session>,
    spectral: Option<Spectral>,
}

/// Loaded once, and shared by playback and exports: each takes hundreds of
/// megabytes, and the graphics card or every core while it works.
static NET: Mutex<Option<Net>> = Mutex::new(None);
static USERS: AtomicU32 = AtomicU32::new(0);
/// Those of them for playback.
static PLAYING: AtomicU32 = AtomicU32::new(0);

/// Keeps the network loaded while something uses it, and a little after (the
/// next track may want it).
pub struct User {
    playing: bool,
}

impl User {
    /// For an export.
    pub fn new() -> User {
        USERS.fetch_add(1, Ordering::AcqRel);
        User { playing: false }
    }

    /// For playback: it need only keep ahead, and leaves the processor to
    /// other music software.
    pub fn playing() -> User {
        PLAYING.fetch_add(1, Ordering::AcqRel);
        let mut user = User::new();
        user.playing = true;
        user
    }
}

impl Drop for User {
    fn drop(&mut self) {
        if self.playing {
            PLAYING.fetch_sub(1, Ordering::AcqRel);
        }
        if USERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _ = std::thread::Builder::new().name("unload".into()).spawn(|| {
                std::thread::sleep(Duration::from_secs(20));
                if USERS.load(Ordering::Acquire) == 0 {
                    release();
                }
            });
        }
    }
}

/// Unloads it; one in use is loaded again when next needed.
pub fn release() {
    *NET.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Frames a model takes at a time.
pub fn segment(model: Model) -> usize {
    match model {
        Model::Demucs6 | Model::Demucs4 => 343_980,
        Model::Spleeter => SPLITS * HOP - PAD,
    }
}

/// Splits one segment (interleaved stereo at 44.1 kHz, [`segment`] frames)
/// into the model's stems, in its order, each as long.
pub fn separate(model: Model, sound: &[f32]) -> Result<Vec<Vec<f32>>> {
    #[cfg(test)]
    if let Some(stems) = fake::separate(model, sound) {
        return stems;
    }
    debug_assert_eq!(sound.len(), segment(model) * 2);
    // Silence is silence (and saves the work).
    if sound.iter().all(|s| s.abs() < 1e-5) {
        return Ok(vec![vec![0.0; sound.len()]; model.stems().len()]);
    }
    let mut net = NET.lock().unwrap_or_else(|e| e.into_inner());
    let n = loaded(&mut net, model)?;
    let mut stems = match n.run(sound) {
        // (The card's driver restarted, or it ran out of memory.)
        Err(e) if n.on == On::Gpu => {
            gpu_failed(model, &e);
            loaded(&mut net, model)?.run(sound)?
        }
        stems => stems?,
    };
    for s in stems.iter_mut().flatten() {
        if !s.is_finite() {
            *s = 0.0;
        }
    }
    Ok(stems)
}

/// Has a model's network ready, for [`separate`] to take only as long as the
/// separating.
pub fn load(model: Model) -> Result<()> {
    if cfg!(test) && std::env::var_os("CHIPPY_REAL_STEMS").is_none() {
        return Ok(());
    }
    let mut net = NET.lock().unwrap_or_else(|e| e.into_inner());
    loaded(&mut net, model).map(|_| ())
}

fn loaded(net: &mut Option<Net>, model: Model) -> Result<&mut Net> {
    loop {
        let on = wanted(model);
        if net.as_ref().is_some_and(|n| n.model == model && n.on == on) {
            break;
        }
        *net = None;
        RUNS_ON.lock().unwrap()[model as usize] = None;
        let fresh = Net::load(model, on);
        *net = Some(if on == On::Gpu {
            match fresh.and_then(checked) {
                Ok(n) => n,
                Err(e) => {
                    gpu_failed(model, &e);
                    continue;
                }
            }
        } else {
            fresh?
        });
        RUNS_ON.lock().unwrap()[model as usize] = Some(on);
    }
    Ok(net.as_mut().expect("loaded above"))
}

/// What each model was last loaded on: where it does run, whatever was asked
/// for. `None` until then.
static RUNS_ON: Mutex<[Option<On>; 3]> = Mutex::new([None; 3]);

/// Whether a model runs on the graphics card, once that is known.
pub fn runs_on_gpu(model: Model) -> Option<bool> {
    RUNS_ON.lock().unwrap()[model as usize].map(|on| on == On::Gpu)
}

fn wanted(model: Model) -> On {
    let gpu = GPU.lock().unwrap();
    if gpu.on && gpu.trouble[model as usize].is_none() && fetch::gpu().is_some() {
        On::Gpu
    } else if PLAYING.load(Ordering::Acquire) > 0 {
        On::Beside(few_threads(
            cores(),
            HURRY[model as usize].load(Ordering::Relaxed),
        ))
    } else {
        On::Cpu
    }
}

/// The graphics card: whether it is to be used, and what came of it.
struct Gpu {
    on: bool,
    /// Why a model doesn't run on it, and those found to run right.
    trouble: [Option<String>; 3],
    right: [bool; 3],
}

static GPU: Mutex<Gpu> = Mutex::new(Gpu {
    on: false,
    trouble: [const { None }; 3],
    right: [false; 3],
});

/// Separates on the graphics card from here on, where that works, or on the
/// processor.
pub fn set_gpu(on: bool) {
    let mut gpu = GPU.lock().unwrap();
    if gpu.on != on {
        gpu.on = on;
        // (Turned off and on again, it is tried again.)
        gpu.trouble = Default::default();
        drop(gpu);
        super::stage::forget_rates();
    }
}

/// Why a model isn't run on it, though it should be.
pub fn gpu_trouble(model: Model) -> Option<String> {
    GPU.lock().unwrap().trouble[model as usize].clone()
}

fn gpu_failed(model: Model, e: &anyhow::Error) {
    log::warn!("{} on the graphics card: {e:#}", model.name());
    GPU.lock().unwrap().trouble[model as usize] = Some(format!("{e:#}"));
    super::stage::forget_rates();
}

/// How much faster than it plays the graphics card has to separate.
const GPU_LEAST: f64 = 1.5;

/// Makes sure of a network on the graphics card before anything of it is
/// heard: some drivers get some of the arithmetic wrong, which comes out as
/// loud noise. (It also has the card's programs compiled.)
fn checked(mut net: Net) -> Result<Net> {
    let model = net.model;
    if GPU.lock().unwrap().right[model as usize] {
        return Ok(net);
    }
    let sound = probe::sound(segment(model));
    let off = probe::off(model, &net.run(&sound)?);
    // (NaN is wrong too.)
    if !off.is_some_and(|off| off < 0.01) {
        log::warn!("the probe was off by {off:?}");
        bail!("it gets the separation wrong");
    }
    let began = Instant::now();
    net.run(&sound)?;
    let rate = segment(model) as f64 / RATE as f64 / began.elapsed().as_secs_f64();
    log::info!("the graphics card separates {rate:.1} times as fast as it plays");
    if rate < GPU_LEAST {
        bail!("it is too slow");
    }
    GPU.lock().unwrap().right[model as usize] = true;
    Ok(net)
}

/// The models that didn't keep ahead of what plays on the fewest threads.
static HURRY: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

/// Told how many times as fast as it plays a model separates: one that
/// hardly keeps ahead has more threads from then on.
pub fn pace(model: Model, times: f64) {
    if times < 1.2 && matches!(RUNS_ON.lock().unwrap()[model as usize], Some(On::Beside(_))) {
        HURRY[model as usize].store(true, Ordering::Relaxed);
    }
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// The processor's threads beside playback, of its `n`. It has only to keep
/// ahead, and cores left alone are there at once for other music software,
/// with their caches as they were.
fn few_threads(n: usize, hurry: bool) -> usize {
    if cfg!(target_os = "android") {
        // A phone's slow cores only hold its fast ones up.
        (n / 2).clamp(2, 4)
    } else if !hurry {
        (n / 2).clamp(1, 2)
    } else if n >= 8 {
        (n / 4).max(3)
    } else {
        // (With fewer cores, all are needed.)
        n
    }
}

/// Starts a network's threads, as unobtrusive as what they work for: on
/// Windows they wouldn't be by themselves.
struct Threads {
    idle: bool,
}

impl ThreadManager for Threads {
    type Thread = JoinHandle<()>;

    fn create(&self, work: impl FnOnce() + Send + 'static) -> ort::Result<JoinHandle<()>> {
        let idle = self.idle;
        std::thread::Builder::new()
            .name("separate-net".into())
            .spawn(move || {
                if idle {
                    crate::idle_thread();
                } else {
                    crate::background_thread();
                }
                work();
            })
            .map_err(|e| ort::Error::new(e.to_string()))
    }

    fn join(thread: JoinHandle<()>) -> ort::Result<()> {
        let _ = thread.join();
        Ok(())
    }
}

/// The name its plugin goes by.
const WEBGPU: &str = "WebGpuExecutionProvider";

/// Has ONNX Runtime know of the graphics card.
fn register_gpu(env: &Environment) -> Result<()> {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if !*done {
        let path = fetch::gpu().context("its library isn't there")?;
        env.register_ep_library("webgpu", path).map_err(|e| {
            log::warn!("the WebGPU plugin: {e}");
            anyhow!("its library didn't load: {e}")
        })?;
        *done = true;
    }
    if !env.devices().any(|d| d.ep().is_ok_and(|n| n == WEBGPU)) {
        bail!("none was found that has Vulkan or Direct3D 12");
    }
    Ok(())
}

/// ONNX Runtime, loaded the first time, and kept.
fn runtime() -> Result<Environment> {
    static LOADED: Mutex<Option<Environment>> = Mutex::new(None);
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if loaded.is_none() {
        let path = fetch::runtime();
        let env = ort::init_from(&path).map_err(|e| {
            log::warn!("ONNX Runtime: {e}");
            if cfg!(windows) && path.is_file() {
                anyhow!(
                    "ONNX Runtime didn't load. It needs Microsoft's Visual C++ \
                     Redistributable (x64): get it at https://aka.ms/vs/17/release/vc_redist.x64.exe"
                )
            } else {
                anyhow!("ONNX Runtime didn't load: {e}")
            }
        })?;
        // (Without telemetry, which only Windows builds have at all.)
        let env = env
            .with_name("chippy")
            .with_telemetry(false)
            .build()
            .map_err(|e| anyhow!("ONNX Runtime didn't start: {e}"))?;
        *loaded = Some(env);
    }
    Ok(loaded.clone().expect("loaded above"))
}

impl Net {
    fn load(model: Model, on: On) -> Result<Net> {
        let env = runtime()?;
        if on == On::Gpu {
            register_gpu(&env)?;
        }
        let began = Instant::now();
        let sessions = fetch::paths(model)
            .iter()
            .map(|p| {
                session(&env, p, model, on).with_context(|| format!("loading {}", model.name()))
            })
            .collect::<Result<Vec<_>>>()?;
        log::info!(
            "{} loaded on {on:?} in {:.1?}",
            model.name(),
            began.elapsed()
        );
        Ok(Net {
            model,
            on,
            sessions,
            spectral: (model == Model::Spleeter).then(Spectral::new),
        })
    }

    fn run(&mut self, sound: &[f32]) -> Result<Vec<Vec<f32>>> {
        match &self.spectral {
            Some(s) => s.run(&mut self.sessions, sound),
            None => demucs(&mut self.sessions[0], self.model.stems().len(), sound),
        }
    }
}

fn session(env: &Environment, path: &std::path::Path, model: Model, on: On) -> Result<Session> {
    use ort::session::builder::GraphOptimizationLevel as Level;
    // Working out how to run Demucs faster takes longer (5 s) than it saves
    // over a whole track. (A graphics card can't do without: most of the
    // network as it comes is the sizes of things.)
    let level = match model {
        Model::Demucs6 | Model::Demucs4 if on != On::Gpu => Level::Disable,
        _ => Level::All,
    };
    let threads = match on {
        On::Gpu => Some(1),
        On::Beside(n) => Some(n),
        On::Cpu if cfg!(target_os = "android") => Some(few_threads(cores(), false)),
        On::Cpu => None,
    };
    let options = || -> ort::Result<ort::session::builder::SessionBuilder> {
        // Its threads sleep between the stretches of work, not spin.
        let b = Session::builder(env)?
            .with_config_entry("session.intra_op.allow_spinning", "0")?
            .with_optimization_level(level)?
            .with_thread_manager(Threads {
                idle: matches!(on, On::Beside(_)),
            })?;
        let b = match threads {
            Some(n) => b.with_intra_threads(n)?,
            None => b,
        };
        if on != On::Gpu {
            return Ok(b);
        }
        // (A processor's own graphics are often there beside a real card.)
        let fast = [(
            format!("{WEBGPU}.powerPreference"),
            "high-performance".to_string(),
        )];
        let card = env.devices().find(|d| d.ep().is_ok_and(|n| n == WEBGPU));
        Ok(b.with_devices(card, Some(&fast))?)
    };
    let mut b = options().map_err(|e| anyhow!("{e}"))?;
    b.commit_from_file(path).map_err(|e| anyhow!("{e}"))
}

/// One network's answer to one input.
fn infer(s: &mut Session, shape: &[i64], input: &[f32], want: usize) -> Result<Vec<f32>> {
    let x = TensorRef::from_array_view((shape, input)).map_err(|e| anyhow!("{e}"))?;
    let out = s.run(ort::inputs![x]).map_err(|e| anyhow!("{e}"))?;
    let (_, y) = out[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| anyhow!("{e}"))?;
    if y.len() != want {
        bail!("the model gave {} samples, not {want}", y.len());
    }
    Ok(y.to_vec())
}

fn demucs(s: &mut Session, stems: usize, sound: &[f32]) -> Result<Vec<Vec<f32>>> {
    let n = sound.len() / 2;
    let mut x = vec![0f32; n * 2];
    for (i, f) in sound.as_chunks::<2>().0.iter().enumerate() {
        x[i] = f[0];
        x[n + i] = f[1];
    }
    let y = infer(s, &[1, 2, n as i64], &x, stems * 2 * n)?;
    Ok(y.chunks_exact(2 * n)
        .map(|c| {
            let (l, r) = c.split_at(n);
            l.iter().zip(r).flat_map(|(l, r)| [*l, *r]).collect()
        })
        .collect())
}

/// Spleeter's spectra: Hann windows of 4096, 1024 apart, 512 at a time.
const FFT: usize = 4096;
const HOP: usize = 1024;
const SPLITS: usize = 512;
/// Silence put before the sound, so that every sample of it is under as
/// many windows (and what follows it is long enough for the end).
const PAD: usize = FFT - HOP;
/// The frequencies the networks see: up to 16.5 kHz.
const BINS: usize = 1536;
/// What the squared windows over any sample add up to.
const OVERLAP: f32 = 1.5;

struct Spectral {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
}

impl Spectral {
    fn new() -> Spectral {
        let mut p = FftPlanner::new();
        Spectral {
            forward: p.plan_fft_forward(FFT),
            inverse: p.plan_fft_inverse(FFT),
            window: (0..FFT)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos())
                .collect(),
        }
    }

    /// Each window's spectrum, the left channel as the real part and the
    /// right as the imaginary one: [`split`] tells them apart.
    fn spectra(&self, sound: &[f32]) -> Vec<Vec<Complex<f32>>> {
        let frames = sound.as_chunks::<2>().0;
        (0..SPLITS)
            .map(|t| {
                let mut z: Vec<Complex<f32>> = (0..FFT)
                    .map(|i| {
                        (t * HOP + i)
                            .checked_sub(PAD)
                            .and_then(|at| frames.get(at))
                            .map_or(Complex::default(), |f| {
                                Complex::new(f[0], f[1]) * self.window[i]
                            })
                    })
                    .collect();
                self.forward.process(&mut z);
                z
            })
            .collect()
    }

    /// The sound of spectra like those, `frames` long.
    fn sound(
        &self,
        frames: usize,
        mut spectrum: impl FnMut(usize, &mut [Complex<f32>]),
    ) -> Vec<f32> {
        let mut out = vec![0f32; frames * 2];
        let mut z = vec![Complex::default(); FFT];
        let scale = 1.0 / (FFT as f32 * OVERLAP);
        for t in 0..SPLITS {
            spectrum(t, &mut z);
            self.inverse.process(&mut z);
            for (i, z) in z.iter().enumerate() {
                let Some(at) = (t * HOP + i).checked_sub(PAD).filter(|a| *a < frames) else {
                    continue;
                };
                out[at * 2] += z.re * self.window[i] * scale;
                out[at * 2 + 1] += z.im * self.window[i] * scale;
            }
        }
        out
    }

    fn run(&self, nets: &mut [Session], sound: &[f32]) -> Result<Vec<Vec<f32>>> {
        let spectra = self.spectra(sound);
        let size = SPLITS * BINS;
        let mut loud = vec![0f32; size * 2];
        for (t, z) in spectra.iter().enumerate() {
            for k in 0..BINS {
                let (l, r) = split(z, k);
                loud[t * BINS + k] = l.norm();
                loud[size + t * BINS + k] = r.norm();
            }
        }
        let shape = [2, 1, SPLITS as i64, BINS as i64];
        // Each stem's share: its power among all of theirs.
        let mut shares = nets
            .iter_mut()
            .map(|n| infer(n, &shape, &loud, size * 2))
            .collect::<Result<Vec<_>>>()?;
        let even = 1e-10 / shares.len() as f32;
        for i in 0..size * 2 {
            let all: f32 = shares.iter().map(|s| s[i] * s[i]).sum::<f32>() + 1e-10;
            for s in &mut shares {
                s[i] = (s[i] * s[i] + even) / all;
            }
        }
        Ok(shares
            .iter()
            .map(|share| {
                self.sound(sound.len() / 2, |t, out| {
                    let z = &spectra[t];
                    let row = |c: usize| &share[c * size + t * BINS..][..BINS];
                    let (left, right) = (row(0), row(1));
                    // What is above goes by the average below.
                    let above = |r: &[f32]| r.iter().sum::<f32>() / BINS as f32;
                    let (l_above, r_above) = (above(left), above(right));
                    for k in 0..=FFT / 2 {
                        let (l, r) = split(z, k);
                        let l = l * left.get(k).copied().unwrap_or(l_above);
                        let r = r * right.get(k).copied().unwrap_or(r_above);
                        let i = Complex::new(0.0, 1.0);
                        out[k] = l + i * r;
                        if k > 0 && k < FFT / 2 {
                            out[FFT - k] = l.conj() + i * r.conj();
                        }
                    }
                })
            })
            .collect())
    }
}

/// The left and right channels at frequency `k` of a spectrum of both.
fn split(z: &[Complex<f32>], k: usize) -> (Complex<f32>, Complex<f32>) {
    let (a, b) = (z[k], z[(FFT - k) % FFT].conj());
    let d = (a - b) * 0.5;
    ((a + b) * 0.5, Complex::new(d.im, -d.re))
}

/// Stands in for the networks in tests, which don't have them: what is
/// above 0 is the first stem, what is below the second.
#[cfg(test)]
pub mod fake {
    use super::*;

    /// How long each segment takes, in milliseconds.
    pub static TAKES: AtomicU32 = AtomicU32::new(0);
    /// How many were separated.
    pub static MADE: AtomicU32 = AtomicU32::new(0);
    pub static FAILS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn separate(model: Model, sound: &[f32]) -> Option<Result<Vec<Vec<f32>>>> {
        if std::env::var_os("CHIPPY_REAL_STEMS").is_some() {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(
            TAKES.load(Ordering::Relaxed) as u64,
        ));
        MADE.fetch_add(1, Ordering::Relaxed);
        if FAILS.load(Ordering::Relaxed) {
            return Some(Err(anyhow!("no such luck")));
        }
        let mut stems = vec![vec![0.0; sound.len()]; model.stems().len()];
        stems[0] = sound.iter().map(|x| x.max(0.0)).collect();
        stems[1] = sound.iter().map(|x| x.min(0.0)).collect();
        Some(Ok(stems))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_few_threads_unless_it_falls_behind() {
        let of = |hurry| [1, 2, 4, 8, 16, 32].map(|n| few_threads(n, hurry));
        assert_eq!(of(false), [1, 1, 2, 2, 2, 2]);
        assert_eq!(of(true), [1, 2, 4, 3, 4, 8]);
    }

    #[test]
    fn counts_who_uses_it() {
        let _one = super::super::stage::tests::alone(0);
        let now = || {
            let of = |n: &AtomicU32| n.load(Ordering::Acquire) as i64;
            (of(&USERS), of(&PLAYING))
        };
        // (Threads of the tests before may still be letting go of theirs.)
        std::thread::sleep(Duration::from_millis(300));
        let (users, playing) = now();
        let (a, b) = (User::playing(), User::new());
        assert_eq!(now(), (users + 2, playing + 1));
        drop(a);
        assert_eq!(now(), (users + 1, playing));
        drop(b);
        assert_eq!(now(), (users, playing));
    }

    #[test]
    fn spectra_and_back() {
        let s = Spectral::new();
        let n = segment(Model::Spleeter);
        let sound: Vec<f32> = (0..n * 2)
            .map(|i| ((i * i % 7919) as f32 / 7919.0 - 0.5) * if i % 2 == 0 { 0.8 } else { 0.3 })
            .collect();
        let spectra = s.spectra(&sound);
        let back = s.sound(n, |t, out| {
            for k in 0..=FFT / 2 {
                let (l, r) = split(&spectra[t], k);
                let i = Complex::new(0.0, 1.0);
                out[k] = l + i * r;
                if k > 0 && k < FFT / 2 {
                    out[FFT - k] = l.conj() + i * r.conj();
                }
            }
        });
        let worst = sound
            .iter()
            .zip(&back)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-4, "{worst}");
    }
}
