//! The optional Parakeet model of Live Captions, downloaded when the user asks for it.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const NAME: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
/// A fixed commit of the model's repository, so that the files cannot change under us. The archive
/// on GitHub is uploaded again every so often, which would leave no checksum to hold it to.
const SOURCE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8";
/// Each file of the model, with its size and SHA-256.
const FILES: [(&str, u64, &str); 4] = [
    ("encoder.int8.onnx", 652_282_294, "1afbe69c1ffdabee94755f42e4daf1d93549131a3da11356bda84fcef0f2c479"),
    ("decoder.int8.onnx", 11_845_274, "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5"),
    ("joiner.int8.onnx", 6_355_277, "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98"),
    ("tokens.txt", 93_939, "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"),
];

#[derive(Clone)]
pub enum SpeechModel {
    Missing,
    Downloading { done: u64, total: u64 },
    Installed,
    Failed(String),
}

/// The download under way, or why the last one failed.
static PROGRESS: Mutex<Option<SpeechModel>> = Mutex::new(None);

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Live").join("speech"))
}

fn complete(model: &Path) -> bool {
    FILES.iter().all(|(file, ..)| model.join(file).is_file())
}

/// The folder of the installed model.
pub(crate) fn installed() -> Option<PathBuf> {
    folder().map(|folder| folder.join(NAME)).filter(|model| complete(model))
}

pub fn speech_model() -> SpeechModel {
    let progress = PROGRESS.lock().unwrap().clone();
    match progress {
        Some(state @ SpeechModel::Downloading { .. }) => state,
        _ if installed().is_some() => SpeechModel::Installed,
        failed => failed.unwrap_or(SpeechModel::Missing),
    }
}

/// Download and install the model in the background. Does nothing if that is already under way.
pub fn download_speech_model() {
    let mut progress = PROGRESS.lock().unwrap();
    if matches!(*progress, Some(SpeechModel::Downloading { .. })) {
        return;
    }
    let spawned = std::thread::Builder::new().name("live-model-download".into()).spawn(|| {
        let result = install();
        if let Err(error) = &result {
            tracing::warn!(%error, "the speech model could not be installed");
        }
        *PROGRESS.lock().unwrap() = result.err().map(SpeechModel::Failed);
    });
    *progress = Some(match spawned {
        Ok(_) => SpeechModel::Downloading { done: 0, total: total() },
        Err(error) => SpeechModel::Failed(error.to_string()),
    });
}

fn total() -> u64 {
    FILES.iter().map(|(_, size, _)| size).sum()
}

fn install() -> Result<(), String> {
    if installed().is_some() {
        return Ok(());
    }
    let folder = folder().ok_or("Could not locate the local speech files.")?;
    fs::create_dir_all(&folder).map_err(|e| format!("Could not create the speech folder: {e}"))?;
    // Shared with nobody, so a second copy of Live cannot write into the same download.
    let _lock = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(folder.join("download.lock"))
        .map_err(|e| format!("Could not start the download: {e}"))?;
    let staging = folder.join(format!("{NAME}.part"));
    let result = download(&staging).and_then(|()| place(&staging, &folder.join(NAME)));
    let _ = fs::remove_dir_all(&staging);
    result
}

fn download(staging: &Path) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("Could not download the speech model: {e}");
    // Versions before this one left a file here.
    let _ = fs::remove_file(staging);
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging).map_err(|e| failed(&e))?;
    let tls = native_tls::TlsConnector::new().map_err(|e| failed(&e))?;
    // No limit on the whole download, only on the connection going quiet.
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("Live/", env!("CARGO_PKG_VERSION")))
        .build();
    let total = total();
    let mut done = 0;
    let mut buffer = vec![0; 64 * 1024];
    for (name, _, sha256) in FILES {
        let response = agent.get(&format!("{SOURCE}/{name}")).call().map_err(|e| failed(&e))?;
        let mut reader = response.into_reader();
        let mut file = File::create(staging.join(name)).map_err(|e| failed(&e))?;
        let mut digest = Sha256::new();
        loop {
            let len = reader.read(&mut buffer).map_err(|e| failed(&e))?;
            if len == 0 {
                break;
            }
            file.write_all(&buffer[..len]).map_err(|e| failed(&e))?;
            digest.update(&buffer[..len]);
            done += len as u64;
            *PROGRESS.lock().unwrap() = Some(SpeechModel::Downloading { done, total });
        }
        if format!("{:x}", digest.finalize()) != sha256 {
            return Err("The download is incomplete or damaged. Try again.".into());
        }
        file.sync_all().map_err(|e| failed(&e))?;
    }
    Ok(())
}

fn place(staging: &Path, model: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("Could not install the speech model: {e}");
    // What is left of an earlier, incomplete copy.
    if model.exists() {
        fs::remove_dir_all(model).map_err(failed)?;
    }
    fs::rename(staging, model).map_err(failed)
}
