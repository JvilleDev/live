use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Seek, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const URL: &str = "https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip";
const SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
const SIZE: u64 = 119467219;
const TOOLS: [&str; 2] = ["ffmpeg.exe", "ffprobe.exe"];

fn usable(dir: &Path) -> bool {
    dir.is_absolute()
        && TOOLS.iter().all(|name| {
            let path = dir.join(name);
            path.is_file()
                && Command::new(path)
                    .arg("-version")
                    .creation_flags(0x08000000)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
        })
}

pub fn available(dir: &Path) -> bool {
    let local = dir.join("ffmpeg");
    if TOOLS.iter().any(|name| local.join(name).exists()) {
        return usable(&local);
    }
    if let Some(custom) = env::var_os("LIVE_FFMPEG_DIR") {
        return usable(Path::new(&custom));
    }
    env::var_os("PATH").is_some_and(|path| env::split_paths(&path).any(|p| usable(&p)))
}

pub fn ensure(dir: &Path, progress: impl FnMut(f32)) -> Result<(), String> {
    if available(dir) {
        return Ok(());
    }
    download(dir, progress).map_err(|e| {
        format!("No se pudo instalar FFmpeg. Comprueba Internet y el espacio disponible. {e}")
    })
}

fn download(dir: &Path, mut progress: impl FnMut(f32)) -> Result<(), Box<dyn std::error::Error>> {
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(native_tls::TlsConnector::new()?))
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build();
    let mut reader = agent.get(URL).call()?.into_reader().take(SIZE + 1);
    let mut archive = tempfile::tempfile_in(dir)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        archive.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        bytes += n as u64;
        progress(0.9 * bytes as f32 / SIZE as f32);
    }
    if bytes != SIZE || format!("{:x}", hash.finalize()) != SHA256 {
        return Err("La descarga no coincide con el SHA-256 esperado.".into());
    }
    archive.rewind()?;
    let mut zip = zip::ZipArchive::new(archive)?;
    let stage = tempfile::tempdir_in(dir)?;
    for name in TOOLS {
        let mut entry = zip.by_name(&format!("ffmpeg-9.1-essentials_build/bin/{name}"))?;
        std::io::copy(&mut entry, &mut fs::File::create(stage.path().join(name))?)?;
    }
    if !usable(stage.path()) {
        return Err("Los programas descargados no funcionan en este equipo.".into());
    }
    let dest = dir.join("ffmpeg");
    fs::create_dir_all(&dest)?;
    for name in TOOLS {
        fs::rename(stage.path().join(name), dest.join(name))?;
    }
    progress(1.);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads the pinned Windows package"]
    fn install_and_reuse() {
        let dir = tempfile::tempdir().unwrap();
        download(dir.path(), |_| {}).unwrap();
        assert!(usable(&dir.path().join("ffmpeg")));
        ensure(dir.path(), |_| panic!("unexpected second download")).unwrap();
    }
}
