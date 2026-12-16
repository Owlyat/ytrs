use std::path::PathBuf;

pub fn format_time(d: u32) -> impl std::fmt::Display {
    let hours = d / 3600;
    let minutes = (d % 3600) / 60;
    let secs = d % 60;
    let hours_str = if hours > 0 {
        format!("{hours:02}:")
    } else {
        "".to_owned()
    };
    let minutes = if minutes > 0 || hours > 0 {
        format!("{minutes:02}:")
    } else {
        "".to_owned()
    };
    format!("[{}{}{secs:02}]", hours_str, minutes)
}

/// Home directory resolved at runtime.
///
/// Windows: `%USERPROFILE%`, falling back to `%HOME%`.
/// Linux/macOS: `$HOME`, then a passwd-style lookup when the variable is
/// missing or empty (covers cron, systemd, `sudo` without `-H`, containers).
///
/// Unlike `env!`, this never breaks compilation on other platforms.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let from_env = std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let from_env = std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);

    if from_env.is_some() {
        return from_env;
    }

    // Environment missing: ask the OS. `getent passwd` on Linux, `dscl` on
    // macOS. Both derive the home dir from the account database, which is
    // what `getpwuid()` would return.
    #[cfg(not(target_os = "windows"))]
    {
        let output = if cfg!(target_os = "macos") {
            run_command("dscl", &[".", "-read", &format!("/Users/{}", whoami()), "NFSHomeDirectory"])
        } else {
            run_command("getent", &["passwd", &whoami()])
        };
        if let Some(text) = output {
            let home = if cfg!(target_os = "macos") {
                text.lines()
                    .find_map(|line| line.trim().strip_prefix("NFSHomeDirectory:"))
                    .map(str::trim)
            } else {
                text.split(':').nth(5)
            };
            if let Some(path) = home.filter(|s| !s.is_empty()) {
                return Some(PathBuf::from(path));
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn whoami() -> String {
    // Windows doesn't easily expose a simple equivalent to Unix whoami() without
    // Win32 API calls (e.g., GetCurrentUserName).
    // We rely on the USERPROFILE environment variable, which is generally correct.
    std::env::var("USERPROFILE").unwrap_or_else(|_| "unknown".to_string())
}

#[cfg(not(target_os = "windows"))]
fn whoami() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "root".to_string())
}

#[cfg(target_os = "windows")]
fn run_command(_program: &str, _args: &[&str]) -> Option<String> {
    // Windows command execution often requires more complex setup or specific
    // shell invocation (like cmd.exe /C), which is outside the scope of this minimal helper.
    // For config path lookups, this function is unused on Windows.
    None
}

#[cfg(not(target_os = "windows"))]
fn run_command(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}
