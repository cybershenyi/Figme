//! Desktop-only CorelDRAW import. Only the local converter sees the source copy.
use std::{
    fs,
    io::{Cursor, Read, Seek, SeekFrom},
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

fn riff(b: &[u8]) -> bool {
    b.len() >= 12 && b.starts_with(b"RIFF") && b[8..11].eq_ignore_ascii_case(b"CDR")
}

fn supported(bytes: &[u8]) -> bool {
    if riff(bytes) {
        return true;
    }
    if !bytes.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else { return false };
    for i in 0..archive.len() {
        let Ok(mut part) = archive.by_index(i) else { continue };
        if ["content/root.dat", "content/riffData.cdr"].iter().any(|name| part.name_raw().eq_ignore_ascii_case(name.as_bytes())) {
            let mut header = [0; 12];
            if part.read_exact(&mut header).is_ok() && riff(&header) {
                return true;
            }
        }
    }
    false
}

fn inkscape() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let paths = [Some(PathBuf::from("/Applications")), std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"))];
    #[cfg(windows)]
    let paths = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].map(|key| std::env::var_os(key).map(PathBuf::from));
    #[cfg(target_os = "macos")]
    let binary = "Inkscape.app/Contents/MacOS/inkscape";
    #[cfg(windows)]
    let binary = "Inkscape/bin/inkscape.com";
    paths.into_iter().flatten().map(|root| root.join(binary)).find(|p| p.is_absolute() && p.is_file())
}

pub(super) fn convert(bytes: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    if crate::automation::file_access::automated() || crate::automation::file_access::current().is_some() {
        return Err("请在桌面端手动导入 CDR / CDR requires desktop access".into());
    }
    if !supported(bytes) {
        return Err("无法识别 CorelDRAW 文件，请检查版本和文件完整性".into());
    }
    let bin = inkscape().ok_or("请先将 Inkscape 1.4 或更高版本安装到默认位置，再重新导入 / Install Inkscape 1.4+ first (inkscape.org)")?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    fs::write(dir.join("source.cdr"), bytes)?;
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .current_dir(dir)
        .env("INKSCAPE_PROFILE_DIR", dir.join("profile"))
        .args(["--pages=all", "--export-filename=source.pdf", "--export-page=all", "source.cdr"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let failed = "Inkscape 未能转换此 CDR，请检查文件版本或文件是否损坏";
    // On macOS the application can stay alive for window restoration after
    // writing the PDF. Give it a grace period, then reap only our own child.
    let output = dir.join("source.pdf");
    let start = std::time::Instant::now();
    let mut complete = false;
    loop {
        match child.wait_timeout(Duration::from_millis(500)) {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(failed.into()),
            Ok(None) if start.elapsed() < Duration::from_secs(90) => {
                if !cfg!(target_os = "macos") || !finished(&output).unwrap_or(false) {
                    complete = false;
                    continue;
                }
                if !complete {
                    complete = true;
                    continue;
                }
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                return Err("CDR 转换超时".into());
            }
        }
    }
    const LIMIT: u64 = 128 * 1024 * 1024;
    let mut pdf = Vec::new();
    fs::File::open(output).map_err(|_| failed)?.take(LIMIT + 1).read_to_end(&mut pdf)?;
    if pdf.len() as u64 > LIMIT {
        return Err("转换后的文件超过 128 MB".into());
    }
    if !pdf.starts_with(b"%PDF-") {
        return Err(failed.into());
    }
    Ok(pdf)
}

fn finished(path: &std::path::Path) -> std::io::Result<bool> {
    let mut f = fs::File::open(path)?;
    let mut tail = [0; 32];
    f.seek(SeekFrom::End(-32))?;
    f.read_exact(&mut tail)?;
    Ok(tail.trim_ascii_end().ends_with(b"%%EOF"))
}

#[test]
fn accepts_cdr_containers_only() {
    use std::io::Write;
    let header = b"RIFFxxxxCDRD";
    assert!(supported(header));
    assert!(!supported(b"RIFFxxxxWEBP"));
    assert!(!supported(b"PK\x03\x04"));
    for (name, expected) in [("content/root.dat", true), ("content/riffData.cdr", true), ("other.dat", false)] {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(header).unwrap();
        assert_eq!(supported(&zip.finish().unwrap().into_inner()), expected);
    }
}
