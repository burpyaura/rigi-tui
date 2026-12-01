use anyhow::{anyhow, Result};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Playback backend. Termux par phone ka default player (Exo/VLC/MovieBox)
/// sabse reliable hai, kyunki Termux ka `mpv` build video output ke bina banta hai.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Backend {
    /// Phone ka default video player — `am start` se.
    System,
    /// mpv-android APK (is.xyz.mpv) — fullscreen + hardware decode.
    MpvAndroid,
    /// Termux:X11 + mpv-x — X11 window mein video.
    X11,
    /// Local mpv (desktop par perfect, Termux par audio-only).
    Mpv,
}

impl Backend {
    pub fn label(&self) -> &'static str {
        match self {
            Backend::System => "system player",
            Backend::MpvAndroid => "mpv-android",
            Backend::X11 => "mpv (X11)",
            Backend::Mpv => "mpv",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "system" | "phone" | "android" => Some(Backend::System),
            "mpv-android" | "mpvandroid" | "mpv_android" => Some(Backend::MpvAndroid),
            "x11" | "mpv-x" => Some(Backend::X11),
            "mpv" => Some(Backend::Mpv),
            _ => None,
        }
    }

    /// Cycle order for the `v` key in the player screen.
    pub fn next(&self) -> Self {
        match self {
            Backend::System => Backend::MpvAndroid,
            Backend::MpvAndroid => Backend::X11,
            Backend::X11 => Backend::Mpv,
            Backend::Mpv => Backend::System,
        }
    }
}

/// Termux/Android detection.
pub fn is_android() -> bool {
    std::env::var("ANDROID_ROOT").is_ok()
        || std::env::var("ANDROID_DATA").is_ok()
        || Path::new("/system/build.prop").exists()
}

pub fn is_termux() -> bool {
    std::env::var("TERMUX_VERSION").is_ok() || Path::new("/data/data/com.termux").exists()
}

pub fn find_mpv() -> Option<PathBuf> {
    find_in_path("mpv")
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    for dir in path.split(':') {
        if dir.is_empty() {
            continue;
        }
        let p = PathBuf::from(dir).join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Android se app launch karne ka tareeka.
///
/// `am` (Termux ka `termux-am` package) sabse powerful hai — package/MIME
/// specify kar sakta hai. `termux-open` fallback hai, par uske args alag hain.
#[derive(Clone, Debug)]
pub enum Launcher {
    Am(PathBuf),
    TermuxOpen(PathBuf),
}

/// Android launcher dhoondta hai — pehle `am`, phir `termux-open`.
pub fn find_launcher() -> Option<Launcher> {
    if let Some(am) = find_in_path("am") {
        return Some(Launcher::Am(am));
    }
    find_in_path("termux-open").map(Launcher::TermuxOpen)
}

/// Sirf `am` available hai? (UI hint ke liye)
pub fn find_am() -> Option<PathBuf> {
    find_in_path("am")
}

/// Default backend: phone par system player (best video support),
/// desktop par local mpv.
pub fn default_backend() -> Backend {
    if is_android() && find_launcher().is_some() {
        Backend::System
    } else if find_mpv().is_some() {
        Backend::Mpv
    } else {
        Backend::System
    }
}

pub struct PlayerHandle {
    /// Sirf local mpv ke liye child process (external players ke liye `None`).
    child: Option<Child>,
    workdir: Option<PathBuf>,
    /// External player (system / mpv-android) launch ho chuka hai — in-process
    /// exit signal nahi milta, user TUI par wapas aakar `q` dabata hai.
    external: bool,
}

impl PlayerHandle {
    pub fn is_external(&self) -> bool {
        self.external
    }

    fn work_dir() -> Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("rigi-tui-{}", std::process::id()));
        if std::fs::create_dir_all(&dir).is_ok() {
            return Ok(dir);
        }
        let alt = dirs::cache_dir()
            .ok_or_else(|| anyhow!("temp aur cache dir dono nahi ban saki"))?
            .join(format!("rigi-tui-{}", std::process::id()));
        std::fs::create_dir_all(&alt)?;
        Ok(alt)
    }

    /// Backend ke hisaab se player launch karta hai.
    ///
    /// External backends (system player / mpv-android) custom headers nahi
    /// samajhte — isliye unke liye caller proxy URL deta hai (`uri` already
    /// proxy-wrapped hota hai) aur `cookie` ignore hota hai.
    pub fn spawn(
        backend: Backend,
        uri: &str,
        cookie: Option<&str>,
        title: &str,
    ) -> Result<Self> {
        match backend {
            Backend::System | Backend::MpvAndroid => Self::spawn_external(backend, uri, title),
            Backend::X11 | Backend::Mpv => Self::spawn_mpv(backend, uri, cookie, title),
        }
    }

    fn spawn_external(backend: Backend, uri: &str, title: &str) -> Result<Self> {
        let launcher = find_launcher().ok_or_else(|| {
            anyhow!("Android launcher nahi mila — `pkg install termux-am` chalao")
        })?;
        let is_mpv_android = backend == Backend::MpvAndroid;

        let mut last_err = String::new();
        for (bin, args) in launcher_attempts(launcher.clone(), backend, uri, title) {
            match run_with_timeout(&bin, &args, Duration::from_secs(10)) {
                Ok((true, _)) => {
                    // `am` launch ke baad turant exit karta hai — isliye child
                    // process ko track nahi karte, TUI block nahi hota.
                    return Ok(Self {
                        child: None,
                        workdir: None,
                        external: true,
                    });
                }
                Ok((_, stderr)) => {
                    last_err = stderr.trim().to_string();
                    if last_err.is_empty() {
                        last_err = format!("{} ne error return kiya", bin.display());
                    }
                }
                Err(e) => last_err = e.to_string(),
            }
        }

        let hint = if is_mpv_android {
            "mpv-android install nahi hai ya launch fail — F-Droid se `is.xyz.mpv` APK install karo"
        } else {
            "Koi app video URL handle nahi kar paya — VLC/Exo/MovieBox install karo ya `v` se mpv try karo"
        };
        Err(anyhow!("{} ({})", hint, last_err))
    }

    fn spawn_mpv(backend: Backend, uri: &str, cookie: Option<&str>, title: &str) -> Result<Self> {
        let mpv = find_mpv().ok_or_else(|| {
            anyhow!("mpv nahi mila PATH mein — Termux mein `pkg install mpv` chalao")
        })?;
        let workdir = Self::work_dir()?;
        let mut perms = std::fs::metadata(&workdir)?.permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&workdir, perms)?;

        let sock = workdir.join("mpv.sock");
        let mut cmd = Command::new(&mpv);
        cmd.arg("--no-terminal")
            .arg("--really-quiet")
            .arg("--idle=once")
            .arg(format!("--input-ipc-server={}", sock.display()))
            .arg(format!("--force-media-title={}", title));
        if backend == Backend::X11 {
            // Termux:X11 session mein video draw hota hai
            cmd.arg("--vo=x11").arg("--force-window=immediate");
        }
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| anyhow!("mpv start fail: {}", e))?;

        let mut stream = None;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match UnixStream::connect(&sock) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(_) => {
                    if child.try_wait()?.is_some() {
                        let _ = std::fs::remove_dir_all(&workdir);
                        return Err(anyhow!("mpv turant hi band ho gaya"));
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
        }
        let sock_stream = stream.ok_or_else(|| anyhow!("mpv IPC socket nahi mila"))?;
        sock_stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut reader = BufReader::new(sock_stream.try_clone()?);
        let mut writer = sock_stream;

        if let Some(c) = cookie.filter(|c| !c.is_empty()) {
            let hdr = json!({"command": ["set_property", "http-header-fields", json!([format!("Cookie: {}", c)])]});
            writeln!(writer, "{}", hdr)?;
            writer.flush()?;
            let _ = read_ack(&mut reader, Duration::from_secs(5));
        }
        let cmd = json!({"command": ["loadfile", uri, "replace"]});
        writeln!(writer, "{}", cmd)?;
        writer.flush()?;
        let ok = read_ack(&mut reader, Duration::from_secs(5)).unwrap_or(false);

        if !ok {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&workdir);
            return Err(anyhow!("mpv loadfile fail hua (URL ya header reject hua)"));
        }

        Ok(Self {
            child: Some(child),
            workdir: Some(workdir),
            external: false,
        })
    }

    pub fn is_running(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            // External player (system / mpv-android) ka in-process exit signal
            // nahi milta — user TUI par wapas aakar `q` dabata hai.
            None => true,
        }
    }

    pub fn stop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.child = None;
        if let Some(d) = self.workdir.take() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Drop for PlayerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `am` ke liye launch attempts (pehle full form, phir fallback).
///
/// Har backend ke liye do variants try hote hain:
///  1. sabse specific (MIME type / package / title extra ke saath)
///  2. minimal (kuch players strict hote hain)
pub fn external_attempts(backend: Backend, target: &str, title: &str) -> Vec<Vec<String>> {
    let mut attempts: Vec<Vec<String>> = Vec::new();
    if backend == Backend::MpvAndroid {
        attempts.push(vec![
            "start".into(),
            "-a".into(),
            "android.intent.action.VIEW".into(),
            "-p".into(),
            "is.xyz.mpv".into(),
            "-t".into(),
            "video/any".into(),
            "-d".into(),
            target.into(),
            "--es".into(),
            "title".into(),
            title.into(),
        ]);
        attempts.push(vec![
            "start".into(),
            "-a".into(),
            "android.intent.action.VIEW".into(),
            "-p".into(),
            "is.xyz.mpv".into(),
            "-d".into(),
            target.into(),
        ]);
    } else {
        attempts.push(vec![
            "start".into(),
            "-a".into(),
            "android.intent.action.VIEW".into(),
            "-t".into(),
            "video/*".into(),
            "-d".into(),
            target.into(),
        ]);
        attempts.push(vec![
            "start".into(),
            "-a".into(),
            "android.intent.action.VIEW".into(),
            "-d".into(),
            target.into(),
        ]);
    }
    attempts
}

/// Launcher ke hisaab se (binary, args) pairs.
///
/// `am` ke liye [`external_attempts`] ke variants try hote hain.
/// `termux-open` ke liye sirf `--view` (default MIME guess karta hai).
pub fn launcher_attempts(
    launcher: Launcher,
    backend: Backend,
    target: &str,
    title: &str,
) -> Vec<(PathBuf, Vec<String>)> {
    match launcher {
        Launcher::Am(am) => external_attempts(backend, target, title)
            .into_iter()
            .map(|args| (am.clone(), args))
            .collect(),
        Launcher::TermuxOpen(to) => {
            vec![(to, vec!["--view".into(), target.into()])]
        }
    }
}

/// Command ko timeout ke saath chalaata hai.
///
/// `am start` normally turant exit ho jaata hai, par kabhi-kabhi hang ho
/// jaata hai — TUI freeze na ho, isliye timeout rakhte hain.
///
/// Returns `(success, stderr)`.
fn run_with_timeout(
    cmd: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(bool, String)> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("player launch fail: {}", e))?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait()? {
            Some(status) => {
                let mut stderr = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut stderr);
                }
                let success = status.success() && !stderr.contains("Error:");
                return Ok((success, stderr));
            }
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(anyhow!("player launch timeout ({:?})", timeout));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn read_ack<R: BufRead>(r: &mut R, timeout: Duration) -> Option<bool> {
    let deadline = Instant::now() + timeout;
    let mut line = String::new();
    loop {
        if Instant::now() > deadline {
            return None;
        }
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
                    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                        return Some(err == "success");
                    }
                }
            }
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_backend_names() {
        assert_eq!(Backend::from_str("system"), Some(Backend::System));
        assert_eq!(Backend::from_str("MPV-Android"), Some(Backend::MpvAndroid));
        assert_eq!(Backend::from_str("x11"), Some(Backend::X11));
        assert_eq!(Backend::from_str("mpv"), Some(Backend::Mpv));
        assert_eq!(Backend::from_str("nope"), None);
    }

    #[test]
    fn cycles_backends() {
        let b = Backend::System;
        assert_eq!(b.next(), Backend::MpvAndroid);
        assert_eq!(Backend::MpvAndroid.next(), Backend::X11);
        assert_eq!(Backend::X11.next(), Backend::Mpv);
        assert_eq!(Backend::Mpv.next(), Backend::System);
    }

    #[test]
    fn system_attempts_use_view_intent() {
        let a = external_attempts(Backend::System, "http://127.0.0.1:1/f/x.m3u8", "T");
        assert_eq!(a.len(), 2);
        assert!(a[0].contains(&"android.intent.action.VIEW".to_string()));
        assert!(a[0].contains(&"video/*".to_string()));
        assert!(a[0].contains(&"http://127.0.0.1:1/f/x.m3u8".to_string()));
        // fallback MIME type ke bina
        assert!(!a[1].contains(&"video/*".to_string()));
    }

    #[test]
    fn mpv_android_attempts_target_package() {
        let a = external_attempts(Backend::MpvAndroid, "http://127.0.0.1:1/f/x.m3u8", "Title");
        assert_eq!(a.len(), 2);
        assert!(a[0].contains(&"is.xyz.mpv".to_string()));
        assert!(a[0].contains(&"title".to_string()));
        assert!(a[0].contains(&"Title".to_string()));
        assert!(a[1].contains(&"is.xyz.mpv".to_string()));
        // fallback mein title extra nahi
        assert!(!a[1].contains(&"title".to_string()));
    }

    #[test]
    fn attempts_never_leak_cookie() {
        let a = external_attempts(Backend::System, "http://127.0.0.1:1/f/x.m3u8", "T");
        for args in a {
            for arg in args {
                assert!(!arg.to_lowercase().contains("cookie"));
            }
        }
    }
}
