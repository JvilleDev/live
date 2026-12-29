//! The optional models, downloaded when the user asks for them: Parakeet for Live Captions and
//! Supertonic for reading the chat aloud.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

struct Model {
    name: &'static str,
    /// A fixed commit of the model's repository, so that the files cannot change under us. The
    /// archive on GitHub is uploaded again every so often, which would leave no checksum to hold
    /// it to.
    source: &'static str,
    /// Each file of the model, with its size and SHA-256.
    files: &'static [(&'static str, u64, &'static str)],
    /// The download under way, or why the last one failed.
    progress: Mutex<Option<SpeechModel>>,
}

static PARAKEET: Model = Model {
    name: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
    source: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8",
    files: &[
    ("encoder.int8.onnx", 652_282_294, "1afbe69c1ffdabee94755f42e4daf1d93549131a3da11356bda84fcef0f2c479"),
    ("decoder.int8.onnx", 11_845_274, "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5"),
    ("joiner.int8.onnx", 6_355_277, "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98"),
    ("tokens.txt", 93_939, "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"),
    ],
    progress: Mutex::new(None),
};

static SUPERTONIC: Model = Model {
    name: "sherpa-onnx-supertonic-3-tts-int8-2026-05-11",
    source: "https://huggingface.co/csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11/resolve/cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4",
    files: &[
        ("duration_predictor.int8.onnx", 3_700_147, "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
        ("text_encoder.int8.onnx", 36_416_150, "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
        ("vector_estimator.int8.onnx", 78_400_833, "20cd86fa5c6effedfda0e7cffe5b0569ca401c440a0c3a1d72bf39286c0db3fd"),
        ("vocoder.int8.onnx", 25_991_073, "e923d60f53f95eb1ce235f1dc33ec56d9c057823c96fa6f8acf98f32b0da6152"),
        ("tts.json", 8_253, "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"),
        ("unicode_indexer.bin", 262_144, "8402ca48e5189a8950138580b0fff64db6f072f24ac07cd54ba8b2fbb9883b30"),
        ("voice.bin", 517_168, "67d5209b0ee8ce6c74105ffbe12fe6a7628aea3b4ba2fcb308a4a67938a93ce8"),
    ],
    progress: Mutex::new(None),
};

#[derive(Clone)]
pub enum SpeechModel {
    Missing,
    Downloading { done: u64, total: u64 },
    Installed,
    Failed(String),
}

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Live").join("speech"))
}

impl Model {
    /// The folder of the installed model.
    fn installed(&self) -> Option<PathBuf> {
        folder().map(|folder| folder.join(self.name)).filter(|model| self.files.iter().all(|(file, ..)| model.join(file).is_file()))
    }

    fn state(&self) -> SpeechModel {
        let progress = self.progress.lock().unwrap().clone();
        match progress {
            Some(state @ SpeechModel::Downloading { .. }) => state,
            _ if self.installed().is_some() => SpeechModel::Installed,
            failed => failed.unwrap_or(SpeechModel::Missing),
        }
    }

    fn total(&self) -> u64 {
        self.files.iter().map(|(_, size, _)| size).sum()
    }

    /// Download and install in the background. Does nothing if that is already under way.
    fn start_download(&'static self) {
        let mut progress = self.progress.lock().unwrap();
        if matches!(*progress, Some(SpeechModel::Downloading { .. })) {
            return;
        }
        let spawned = std::thread::Builder::new().name("live-model-download".into()).spawn(|| {
            let result = self.install();
            if let Err(error) = &result {
                tracing::warn!(%error, model = self.name, "a speech model could not be installed");
            }
            *self.progress.lock().unwrap() = result.err().map(SpeechModel::Failed);
        });
        *progress = Some(match spawned {
            Ok(_) => SpeechModel::Downloading { done: 0, total: self.total() },
            Err(error) => SpeechModel::Failed(error.to_string()),
        });
    }

    fn install(&self) -> Result<(), String> {
        if self.installed().is_some() {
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
            .open(folder.join(format!("{}.lock", self.name)))
            .map_err(|e| format!("Could not start the download: {e}"))?;
        let staging = folder.join(format!("{}.part", self.name));
        let result = self.download(&staging).and_then(|()| place(&staging, &folder.join(self.name)));
        let _ = fs::remove_dir_all(&staging);
        result
    }

    fn download(&self, staging: &Path) -> Result<(), String> {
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
        let total = self.total();
        let mut done = 0;
        let mut buffer = vec![0; 64 * 1024];
        for &(name, _, sha256) in self.files {
            let response = agent.get(&format!("{}/{name}", self.source)).call().map_err(|e| failed(&e))?;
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
                *self.progress.lock().unwrap() = Some(SpeechModel::Downloading { done, total });
            }
            if format!("{:x}", digest.finalize()) != sha256 {
                return Err("The download is incomplete or damaged. Try again.".into());
            }
            file.sync_all().map_err(|e| failed(&e))?;
        }
        Ok(())
    }
}

fn place(staging: &Path, model: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("Could not install the speech model: {e}");
    // What is left of an earlier, incomplete copy.
    if model.exists() {
        fs::remove_dir_all(model).map_err(failed)?;
    }
    fs::rename(staging, model).map_err(failed)
}

/// The folder of the installed captions model.
pub(crate) fn installed() -> Option<PathBuf> {
    PARAKEET.installed()
}

pub fn speech_model() -> SpeechModel {
    PARAKEET.state()
}

pub fn download_speech_model() {
    PARAKEET.start_download();
}

/// The folder of the installed voice.
pub(crate) fn voice_installed() -> Option<PathBuf> {
    SUPERTONIC.installed()
}

pub fn voice_model() -> SpeechModel {
    SUPERTONIC.state()
}

pub fn download_voice_model() {
    SUPERTONIC.start_download();
}
