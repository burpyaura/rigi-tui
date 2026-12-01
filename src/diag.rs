//! Crash reporting + terminal restore.
//!
//! Termux par agar TUI panic ho jaye to terminal broken reh jaata hai
//! (raw mode, alternate screen). Isliye:
//!  - panic hook terminal restore karta hai
//!  - panic details `~/.config/rigi-tui/error.log` mein likhta hai
//!  - user ko log file ka path message mein milta hai

use std::io::Write;
use std::path::PathBuf;

fn log_path() -> Option<PathBuf> {
    let dir = dirs::config_dir()?.join("rigi-tui");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("error.log"))
}

fn append_log(text: &str) {
    let Some(path) = log_path() else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(text.as_bytes());
        let _ = f.flush();
    }
}

/// Terminal ko normal state mein wapas laata hai (panic ke baad bhi).
pub fn restore_terminal() {
    use crossterm::execute;
    let mut out = std::io::stdout();
    let _ = execute!(out, crossterm::terminal::LeaveAlternateScreen);
    let _ = execute!(out, crossterm::cursor::Show);
    let _ = crossterm::terminal::disable_raw_mode();
}

/// Panic hook install karta hai — terminal restore + error log.
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();

        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        let header = format!("\n=== rigi-tui panic ===\n{location}\n{payload}\n");
        append_log(&header);

        let path = log_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(log likh nahi paya)".to_string());
        eprintln!("\nrigi-tui crash ho gaya. Details: {path}");
        eprintln!("Please ye log bhejein: {path}");

        default_hook(info);
    }));
}

/// Non-fatal error log entry.
pub fn log_error(context: &str, err: &str) {
    append_log(&format!("\n=== rigi-tui error ===\n{context}\n{err}\n"));
}
