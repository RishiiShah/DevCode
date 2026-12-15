//! Reads/writes text and images from the system clipboard. OSC 52 reaches the user's terminal
//! (also over SSH) where the terminal allows it; platform tools cover terminals that do not.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const CLIPBOARD_CMD_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardImage {
    pub media_type: String,
    pub bytes: Vec<u8>,
}

pub fn detect_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn parse_clipboard_image(bytes: Vec<u8>) -> Result<Option<ClipboardImage>, String> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(format!(
            "clipboard image exceeds {} MiB limit",
            MAX_CLIPBOARD_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let Some(media_type) = detect_image_media_type(&bytes) else {
        return Ok(None);
    };
    Ok(Some(ClipboardImage {
        media_type: media_type.to_owned(),
        bytes,
    }))
}

fn short_media_label(media_type: &str) -> &str {
    match media_type {
        "image/png" => "PNG",
        "image/jpeg" => "JPEG",
        "image/gif" => "GIF",
        "image/webp" => "WebP",
        other => other,
    }
}

fn human_bytes(len: usize) -> String {
    if len >= 1024 * 1024 {
        format!("{:.1} MB", len as f64 / (1024.0 * 1024.0))
    } else if len >= 1024 {
        format!("{} KB", len.div_ceil(1024))
    } else {
        format!("{len} B")
    }
}

pub fn to_attachment(img: &ClipboardImage, index: usize) -> crate::agent::ImageAttachment {
    let label = format!(
        "Image #{index} ({} · {})",
        short_media_label(&img.media_type),
        human_bytes(img.bytes.len())
    );
    crate::agent::ImageAttachment {
        media_type: img.media_type.clone(),
        data: base64(&img.bytes),
        label: Some(label),
    }
}

/// Reads an image from the system clipboard if one is present.
pub fn read_image() -> Result<Option<ClipboardImage>, String> {
    if cfg!(target_os = "macos") {
        read_macos_clipboard_image()
    } else {
        read_linux_clipboard_image()
    }
}

fn read_macos_clipboard_image() -> Result<Option<ClipboardImage>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    static NEXT_CLIP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    struct TempFile(std::path::PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = NEXT_CLIP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "devcode-clip-{}-{nonce}-{seq}.img",
        std::process::id()
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("clipboard temp file: {e}"))?;
    let _cleanup = TempFile(path.clone());
    let script = r#"on run argv
set outPath to POSIX file (item 1 of argv)
set f to open for access outPath with write permission
try
set d to (the clipboard as «class PNGf»)
write d to f
close access f
return "ok"
on error
try
set d to (the clipboard as «class JPEG»)
write d to f
close access f
return "ok"
on error
close access f
return "empty"
end try
end try
end run"#;
    let mut cmd = Command::new("osascript");
    cmd.arg("-e").arg(script).arg(&path);
    let (status, stdout) = run_command_with_timeout(cmd, CLIPBOARD_CMD_TIMEOUT, 64)?;
    if !status.success() {
        return Ok(None);
    }
    let marker = String::from_utf8_lossy(&stdout);
    if marker.trim() != "ok" {
        return Ok(None);
    }
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(_) => return Ok(None),
    };
    if meta.len() > MAX_CLIPBOARD_IMAGE_BYTES as u64 {
        return Err(format!(
            "clipboard image exceeds {} MiB limit",
            MAX_CLIPBOARD_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("clipboard image read failed: {e}"))?;
    parse_clipboard_image(bytes)
}

fn run_command_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    max_stdout: usize,
) -> Result<(std::process::ExitStatus, Vec<u8>), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("clipboard command failed: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "clipboard command missing stdout".to_owned())?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take((max_stdout + 1) as u64).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err("clipboard command timed out".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("clipboard command wait failed: {e}"));
            }
        }
    };
    let bytes = reader.join().unwrap_or_default();
    Ok((status, bytes))
}

fn read_command_bounded(program: &str, args: &[&str]) -> Result<Option<Vec<u8>>, String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    let (status, bytes) =
        match run_command_with_timeout(cmd, CLIPBOARD_CMD_TIMEOUT, MAX_CLIPBOARD_IMAGE_BYTES) {
            Ok(res) => res,
            Err(err) if err.contains("timed out") => return Err(err),
            Err(_) => return Ok(None),
        };
    if status.success() {
        Ok(Some(bytes))
    } else {
        Ok(None)
    }
}

fn read_linux_clipboard_image() -> Result<Option<ClipboardImage>, String> {
    const MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];
    if let Some(types) = read_command_bounded("wl-paste", &["--list-types"])? {
        let listed = String::from_utf8_lossy(&types);
        if let Some(mime) = MIMES
            .iter()
            .find(|m| listed.lines().any(|l| l.trim() == **m))
        {
            if let Some(bytes) =
                read_command_bounded("wl-paste", &["--no-newline", "--type", mime])?
            {
                return parse_clipboard_image(bytes);
            }
        }
    }
    if let Some(types) =
        read_command_bounded("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"])?
    {
        let listed = String::from_utf8_lossy(&types);
        if let Some(mime) = MIMES
            .iter()
            .find(|m| listed.lines().any(|l| l.trim() == **m))
        {
            if let Some(bytes) =
                read_command_bounded("xclip", &["-selection", "clipboard", "-t", mime, "-o"])?
            {
                return parse_clipboard_image(bytes);
            }
        }
    }
    Ok(None)
}

/// Copies `text`. Returns true when a platform clipboard tool accepted it; OSC 52 is sent
/// either way but gives no confirmation.
pub fn copy(text: &str) -> bool {
    let mut out = std::io::stdout();
    let osc = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.write_all(osc.as_bytes()).and_then(|()| out.flush());
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };
    tools
        .iter()
        .any(|(program, args)| pipe_to(program, args, text))
}

fn pipe_to(program: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|status| status.success()) && wrote
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(chunk[0]) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn detect_image_media_type_recognizes_formats_and_rejects_noise() {
        assert_eq!(
            detect_image_media_type(b"\x89PNG\r\n\x1a\nrest"),
            Some("image/png")
        );
        assert_eq!(
            detect_image_media_type(b"\xFF\xD8\xFF\xE0rest"),
            Some("image/jpeg")
        );
        assert_eq!(detect_image_media_type(b"GIF89arest"), Some("image/gif"));
        assert_eq!(
            detect_image_media_type(b"RIFF\x00\x00\x00\x00WEBPdata"),
            Some("image/webp")
        );
        assert_eq!(detect_image_media_type(b"plain text"), None);
    }

    #[test]
    fn validate_clipboard_image_rejects_oversized_and_invalid_payloads() {
        let valid_png = b"\x89PNG\r\n\x1a\n1234";
        let img = parse_clipboard_image(valid_png.to_vec()).unwrap().unwrap();
        assert_eq!(img.media_type, "image/png");
        let att = to_attachment(&img, 1);
        assert_eq!(att.media_type, "image/png");
        assert!(att.label.as_deref().unwrap().contains("Image #1"));

        let too_big = vec![0u8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
        assert!(parse_clipboard_image(too_big).is_err());
        assert!(parse_clipboard_image(b"not an image".to_vec())
            .unwrap()
            .is_none());
    }

    #[test]
    fn run_command_with_timeout_kills_stalled_subprocess() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 5");
        let start = std::time::Instant::now();
        let err = run_command_with_timeout(
            cmd,
            std::time::Duration::from_millis(60),
            MAX_CLIPBOARD_IMAGE_BYTES,
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
}
