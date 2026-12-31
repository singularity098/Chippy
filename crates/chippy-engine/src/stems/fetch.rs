//! The models, and (on the desktop) ONNX Runtime, which runs them:
//! downloaded when asked for, never on their own, and kept beside the
//! settings. Each file is pinned: its address names one revision, and it is
//! thrown away unless its SHA-256 is the one expected.
//!
//! Android's APK holds the runtime, so only the models are fetched there.

use super::Model;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

struct File {
    name: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

const DEMUCS6: &[File] = &[File {
    name: "htdemucs_6s.onnx",
    url: "https://huggingface.co/StemSplitio/htdemucs-6s-onnx/resolve/49df9b6989cf2150840ea65b0bef77a2e471b678/htdemucs_6s_fp16weights.onnx",
    size: 136_428_532,
    sha256: "7ce55792e2231c93fbf92de95f5fd5b3a5e6c89f7db690dfd693e8f1dce56869",
}];

const DEMUCS4: &[File] = &[File {
    name: "htdemucs.onnx",
    url: "https://huggingface.co/StemSplitio/htdemucs-onnx/resolve/d54ed9eb60e258ea82131c6ee14578628816456a/htdemucs_fp16weights.onnx",
    size: 165_612_636,
    sha256: "d05c269d0178d2a72ad484b10b11dd370193fc923201c3b27a99f848745db70a",
}];

/// (In the order of [`Model::stems`].)
const SPLEETER: &[File] = &[
    File {
        name: "spleeter_vocals.onnx",
        url: "https://huggingface.co/Best-Practice/spleeter-4stems-onnx/resolve/486643021f18a4d057d282fff1d11b89a30e9887/vocals.wide.fp16.onnx",
        size: 19_681_064,
        sha256: "13c7cd7a17d63ee8121dcb0f890ae7ff883b4e6235723a1e993fa5775924723e",
    },
    File {
        name: "spleeter_drums.onnx",
        url: "https://huggingface.co/Best-Practice/spleeter-4stems-onnx/resolve/486643021f18a4d057d282fff1d11b89a30e9887/drums.wide.fp16.onnx",
        size: 19_681_063,
        sha256: "6249b765acde30520e9a5c0124aa0ffdae5c8615fa91da59b32653a3a5674764",
    },
    File {
        name: "spleeter_bass.onnx",
        url: "https://huggingface.co/Best-Practice/spleeter-4stems-onnx/resolve/486643021f18a4d057d282fff1d11b89a30e9887/bass.wide.fp16.onnx",
        size: 19_681_062,
        sha256: "fa1c4ed68a97167c79908ee574ecf0bf97d667a9904a629a6103e5a63d8d4740",
    },
    File {
        name: "spleeter_other.onnx",
        url: "https://huggingface.co/Best-Practice/spleeter-4stems-onnx/resolve/486643021f18a4d057d282fff1d11b89a30e9887/other.wide.fp16.onnx",
        size: 19_681_063,
        sha256: "3dcf5740d23f1c3c7ea925865dc5f08bc823a107b7b6257d39bbb00b4997f6c4",
    },
];

/// ONNX Runtime 1.32.0: Microsoft's own Python packages, which are zips
/// holding the plain library (and a fraction of the size of the others).
struct Runtime {
    package: File,
    /// The library inside, and as kept (its version in its name, so a later
    /// one never writes over one in use).
    member: &'static str,
    library: &'static str,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const RUNTIME: Option<Runtime> = Some(Runtime {
    package: File {
        name: "onnxruntime.zip",
        url: "https://files.pythonhosted.org/packages/92/74/1f7c51522822e93aa91f633ebcd75688e2deebeca5901b2e6da8a8c5ad7c/onnxruntime-1.32.0-cp313-cp313-manylinux_2_28_x86_64.whl",
        size: 27_780_404,
        sha256: "02ea12a28c069ea8510093d95a7f6ff8126bfd9fc5c0d3381c03b80fb2b424ba",
    },
    member: "onnxruntime/capi/libonnxruntime.so.1.32.0",
    library: "libonnxruntime-1.32.0.so",
});

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const RUNTIME: Option<Runtime> = Some(Runtime {
    package: File {
        name: "onnxruntime.zip",
        url: "https://files.pythonhosted.org/packages/96/c7/26be6be3ebe42597a521645a7bb18701ce0716af87af0cd2c9281d2e84a5/onnxruntime-1.32.0-cp313-cp313-manylinux_2_28_aarch64.whl",
        size: 23_195_811,
        sha256: "54d02baff2df38777b4c3cc7af326406fe8b8a48f54720f4c446d2d327920a79",
    },
    member: "onnxruntime/capi/libonnxruntime.so.1.32.0",
    library: "libonnxruntime-1.32.0.so",
});

#[cfg(all(windows, target_arch = "x86_64"))]
const RUNTIME: Option<Runtime> = Some(Runtime {
    package: File {
        name: "onnxruntime.zip",
        url: "https://files.pythonhosted.org/packages/6f/ee/a776ccc71ba54de3739c20c7c815d9695c55db1d08e2b3c621452676c23f/onnxruntime-1.32.0-cp313-cp313-win_amd64.whl",
        size: 16_697_937,
        sha256: "c7f9aa98036ba2a47aa041a4a8c6d0a1f7bfe1bde44c131dcd15ce334f2f148d",
    },
    member: "onnxruntime/capi/onnxruntime.dll",
    library: "onnxruntime-1.32.0.dll",
});

/// Android's is in the APK; elsewhere the system's is used, if it has one.
#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64")
)))]
const RUNTIME: Option<Runtime> = None;

/// ONNX Runtime's WebGPU plugin 0.6.0, for the graphics card (Vulkan on
/// Linux, Direct3D 12 on Windows): Microsoft's Python packages again.
struct Gpu {
    package: File,
    /// The files inside, and their names as kept in [`GPU_DIR`]: the plugin
    /// itself last, so that it is there only once the others are.
    members: &'static [(&'static str, &'static str)],
}

const GPU_DIR: &str = "webgpu-0.6.0";

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const GPU: Option<Gpu> = Some(Gpu {
    package: File {
        name: "webgpu.zip",
        url: "https://files.pythonhosted.org/packages/98/57/656e7b4071d754674fc9f749bcd9dc0229efc685b084ca71932a34d7cad4/onnxruntime_ep_webgpu-0.6.0-py3-none-manylinux_2_28_x86_64.whl",
        size: 7_244_584,
        sha256: "791d991f2779ae23cdd273d4689413e798080cfa4b736012ec53da8cd14a7c79",
    },
    members: LINUX_GPU,
});

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const GPU: Option<Gpu> = Some(Gpu {
    package: File {
        name: "webgpu.zip",
        url: "https://files.pythonhosted.org/packages/0b/03/9386f307447c5805774f8a870bd1eb0e853db0848a3213d419e17f6f113c/onnxruntime_ep_webgpu-0.6.0-py3-none-manylinux_2_28_aarch64.whl",
        size: 6_404_194,
        sha256: "974d8d2cdc280bdb962ef19a306e5bd98ed17bfdfd40c8f540010fb48283740a",
    },
    members: LINUX_GPU,
});

#[cfg(target_os = "linux")]
const LINUX_GPU: &[(&str, &str)] = &[(
    "onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so",
    "libonnxruntime_providers_webgpu.so",
)];

#[cfg(all(windows, target_arch = "x86_64"))]
const GPU: Option<Gpu> = Some(Gpu {
    package: File {
        name: "webgpu.zip",
        url: "https://files.pythonhosted.org/packages/0e/12/25312b2220bdf969a6cdc937e0faad9d6456cadbd602e88bced36f1011af/onnxruntime_ep_webgpu-0.6.0-py3-none-win_amd64.whl",
        size: 18_122_790,
        sha256: "00853e242f74f4b9072e1620bce9222547c2f988265eb674b5749680c8d62fb9",
    },
    // (Not the preview of Direct3D it also brings, which only runs in
    // Windows' developer mode.)
    members: &[
        ("onnxruntime_ep_webgpu/dxcompiler.dll", "dxcompiler.dll"),
        (
            "onnxruntime_ep_webgpu/onnxruntime_providers_webgpu.dll",
            "onnxruntime_providers_webgpu.dll",
        ),
    ],
});

/// There is none for Android.
#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
    all(windows, target_arch = "x86_64")
)))]
const GPU: Option<Gpu> = None;

/// The plugin for the graphics card, once it is downloaded.
pub(super) fn gpu() -> Option<PathBuf> {
    let (_, library) = GPU?.members.last()?;
    Some(dir().join(GPU_DIR).join(library)).filter(|p| p.is_file())
}

/// The size of its download; `None` where there is none.
pub(super) fn gpu_size() -> Option<u64> {
    GPU.map(|g| g.package.size)
}

pub(super) fn delete_gpu() -> Result<()> {
    super::net::release();
    let dir = dir().join(GPU_DIR);
    if dir.exists() {
        // (Windows keeps it while Chippy runs, once it was used.)
        std::fs::remove_dir_all(&dir).with_context(|| format!("deleting {}", dir.display()))?;
    }
    Ok(())
}

fn fetch_gpu(cancel: &AtomicBool) -> Result<()> {
    let g = GPU.context("there is none for this system")?;
    let kept = dir().join(GPU_DIR);
    std::fs::create_dir_all(&kept).with_context(|| format!("creating {}", kept.display()))?;
    let package = dir().join(g.package.name);
    let mut done = 0;
    fetch(&g.package, &package, cancel, &mut |n| {
        done += n;
        going(What::Gpu, done as f32 / g.package.size as f32);
    })?;
    let result = g
        .members
        .iter()
        .try_for_each(|(member, name)| unpack(&package, member, &kept.join(name)));
    let _ = std::fs::remove_file(&package);
    result
}

fn files(model: Model) -> &'static [File] {
    match model {
        Model::Demucs6 => DEMUCS6,
        Model::Demucs4 => DEMUCS4,
        Model::Spleeter => SPLEETER,
    }
}

/// Where they are kept.
fn dir() -> PathBuf {
    chippy_core::settings::config_dir().join("separation")
}

/// A model's files, to load.
pub(super) fn paths(model: Model) -> Vec<PathBuf> {
    files(model).iter().map(|f| dir().join(f.name)).collect()
}

/// The ONNX Runtime library to load.
pub(super) fn runtime() -> PathBuf {
    match RUNTIME {
        Some(r) => dir().join(r.library),
        // (Found among the app's own libraries.)
        None => PathBuf::from(format!(
            "{}onnxruntime{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        )),
    }
}

fn have(f: &File) -> bool {
    std::fs::metadata(dir().join(f.name)).is_ok_and(|m| m.len() == f.size)
}

fn have_runtime() -> bool {
    RUNTIME.is_none_or(|r| dir().join(r.library).is_file())
}

pub(super) fn installed(model: Model) -> bool {
    files(model).iter().all(have) && have_runtime()
}

/// The bytes a download of it would fetch (all of them, once it is there).
pub(super) fn to_download(model: Model) -> u64 {
    let runtime = match RUNTIME {
        Some(r) if !have_runtime() => r.package.size,
        _ => 0,
    };
    files(model).iter().map(|f| f.size).sum::<u64>() + runtime
}

/// A download going on, or how it failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Download {
    /// 0..1.
    Going(f32),
    Failed(String),
}

struct Going {
    state: Download,
    cancel: Arc<AtomicBool>,
}

/// What there is to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum What {
    Model(Model),
    Gpu,
}

static DOWNLOADS: Mutex<Option<HashMap<What, Going>>> = Mutex::new(None);
/// One at a time: two models share the runtime.
static ONE: Mutex<()> = Mutex::new(());

/// Says how far one that goes on is (0..1).
fn going(what: What, at: f32) {
    let mut d = DOWNLOADS.lock().unwrap();
    if let Some(g) = d.as_mut().and_then(|d| d.get_mut(&what)) {
        g.state = Download::Going(at);
    }
}

pub(super) fn state(what: What) -> Option<Download> {
    let d = DOWNLOADS.lock().unwrap();
    d.as_ref()?.get(&what).map(|g| g.state.clone())
}

/// Fetches a model, and the runtime if it isn't there, on a thread of its
/// own: [`Model::download`] says how it goes.
pub fn download(model: Model) {
    start(What::Model(model));
}

pub(super) fn start(what: What) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut d = DOWNLOADS.lock().unwrap();
        let d = d.get_or_insert_with(HashMap::new);
        if matches!(d.get(&what), Some(g) if matches!(g.state, Download::Going(_))) {
            return;
        }
        d.insert(
            what,
            Going {
                state: Download::Going(0.0),
                cancel: cancel.clone(),
            },
        );
    }
    let spawned = std::thread::Builder::new()
        .name("download".into())
        .spawn(move || {
            crate::background_thread();
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let result = match what {
                What::Model(m) => fetch_all(m, &cancel),
                What::Gpu => fetch_gpu(&cancel),
            };
            let mut d = DOWNLOADS.lock().unwrap();
            let d = d.get_or_insert_with(HashMap::new);
            // (A cancelled one may have been started again since.)
            let ours = |g: &Going| Arc::ptr_eq(&g.cancel, &cancel);
            if d.get(&what).is_some_and(ours) {
                match result {
                    Err(e) if !cancel.load(Ordering::Relaxed) => {
                        log::warn!("download of {what:?} failed: {e:#}");
                        d.get_mut(&what).unwrap().state = Download::Failed(format!("{e:#}"));
                    }
                    _ => {
                        d.remove(&what);
                    }
                }
            }
            super::changed();
        });
    if spawned.is_err() {
        self::cancel(what);
    }
}

pub fn cancel_download(model: Model) {
    cancel(What::Model(model));
}

pub(super) fn cancel(what: What) {
    if let Some(g) = DOWNLOADS
        .lock()
        .unwrap()
        .as_mut()
        .and_then(|d| d.remove(&what))
    {
        g.cancel.store(true, Ordering::Relaxed);
    }
}

/// Deletes a downloaded model, and the runtime with the last of them.
pub fn delete(model: Model) -> Result<()> {
    super::net::release();
    for f in files(model) {
        let path = dir().join(f.name);
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
        }
    }
    if let Some(r) = RUNTIME {
        if !Model::ALL.iter().any(|m| files(*m).iter().all(have)) {
            // (Windows keeps one in use: it is there for the next model.)
            let _ = std::fs::remove_file(dir().join(r.library));
        }
    }
    super::changed();
    Ok(())
}

fn fetch_all(model: Model, cancel: &AtomicBool) -> Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let runtime = RUNTIME.filter(|_| !have_runtime());
    let wanted: Vec<&File> = files(model).iter().filter(|f| !have(f)).collect();
    let total =
        wanted.iter().map(|f| f.size).sum::<u64>() + runtime.as_ref().map_or(0, |r| r.package.size);
    let mut done = 0;
    let mut progress = |n: u64| {
        done += n;
        going(What::Model(model), done as f32 / total.max(1) as f32);
    };
    if let Some(r) = runtime {
        let package = dir.join(r.package.name);
        fetch(&r.package, &package, cancel, &mut progress)?;
        let result = unpack(&package, r.member, &dir.join(r.library));
        let _ = std::fs::remove_file(&package);
        result?;
    }
    for f in wanted {
        fetch(f, &dir.join(f.name), cancel, &mut progress)?;
    }
    Ok(())
}

/// Downloads one file, checked, to `to`: nothing is there until it is whole.
fn fetch(f: &File, to: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<()> {
    crate::download::fetch(f.url, f.size, f.sha256, to, cancel, &mut |n, _| progress(n))
}

/// Takes one file out of a zip.
fn unpack(package: &Path, member: &str, to: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(package)?)?;
    let mut from = zip.by_name(member).context("ONNX Runtime isn't inside")?;
    let part = to.with_extension("part");
    let mut out = std::fs::File::create(&part)?;
    std::io::copy(&mut from, &mut out)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(&part, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serves `body` once, as a web server would.
    fn serve(body: &'static [u8]) -> &'static str {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 2048];
            let _ = s.read(&mut b);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(body);
        });
        Box::leak(url.into_boxed_str())
    }

    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    fn file(url: &'static str) -> File {
        File {
            name: "f",
            url,
            size: 5,
            sha256: HELLO,
        }
    }

    #[test]
    fn keeps_a_download_only_if_it_is_right() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("f.onnx");
        let never = AtomicBool::new(false);
        let mut seen = 0;
        fetch(&file(serve(b"hello")), &to, &never, &mut |n| seen += n).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"hello");
        assert_eq!(seen, 5);
        std::fs::remove_file(&to).unwrap();
        for bad in [&b"jello"[..], b"hell", b"hello, and far too much more"] {
            assert!(fetch(&file(serve(bad)), &to, &never, &mut |_| {}).is_err());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
        let cancelled = AtomicBool::new(true);
        assert!(fetch(&file(serve(b"hello")), &to, &cancelled, &mut |_| {}).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn every_file_is_pinned() {
        let all = Model::ALL.iter().flat_map(|m| files(*m));
        let runtime = RUNTIME.as_ref().map(|r| &r.package);
        let gpu = GPU.as_ref().map(|g| &g.package);
        for f in all.chain(runtime).chain(gpu) {
            assert!(f.url.starts_with("https://"));
            assert_eq!(f.sha256.len(), 64);
        }
        for m in Model::ALL {
            let n = files(m).len();
            assert!(n == 1 || n == m.stems().len());
        }
    }
}
