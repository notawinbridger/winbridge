//! Desktop integration (per user, no root): double-clicking `.exe`/`.msi`
//! files opens them with `winbridge open`.
//!
//! Changes made: `~/.local/share/applications/winbridge-open.desktop` and the
//! `[Default Applications]` lines for the MIME types below in
//! `~/.config/mimeapps.list`. The original mimeapps.list is copied to
//! `mimeapps.list.winbridge-backup` the first time. `disable` removes exactly
//! the lines WinBridge added.

use crate::launch::desktop_dir;
use crate::paths::home;
use crate::util::{bail, Ctx, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;

pub const OPEN_DESKTOP: &str = "winbridge-open.desktop";
pub const MIME_TYPES: [&str; 4] = [
    "application/vnd.microsoft.portable-executable",
    "application/x-ms-dos-executable",
    "application/x-msdownload",
    "application/x-msi",
];

pub fn mimeapps_file() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if std::path::Path::new(&d).is_absolute() => PathBuf::from(d).join("mimeapps.list"),
        _ => home().join(".config/mimeapps.list"),
    }
}

/// Set (or with `value = None`, remove WinBridge's) defaults for `types` in a mimeapps.list text.
pub fn edit_defaults(text: &str, types: &[&str], value: Option<&str>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_defaults = false;
    let mut seen_section = false;
    let mut inserted = false;
    let ours = |line: &str| {
        line.split_once('=').is_some_and(|(k, v)| {
            types.contains(&k.trim()) && (value.is_some() || v.trim().trim_end_matches(';') == OPEN_DESKTOP)
        })
    };
    let push_values = |out: &mut Vec<String>| {
        if let Some(v) = value {
            out.extend(types.iter().map(|t| format!("{t}={v}")));
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_defaults && !inserted {
                // Insert before the blank lines that end the section.
                let mut trailing = Vec::new();
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    trailing.push(out.pop().unwrap());
                }
                push_values(&mut out);
                out.extend(trailing);
                inserted = true;
            }
            in_defaults = t == "[Default Applications]";
            seen_section |= in_defaults;
        } else if in_defaults && ours(t) {
            continue;
        }
        out.push(line.to_string());
    }
    if in_defaults && !inserted {
        push_values(&mut out);
    } else if !seen_section && value.is_some() {
        let mut head = vec!["[Default Applications]".to_string()];
        push_values(&mut head);
        head.push(String::new());
        head.extend(out);
        out = head;
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

fn refresh_db() {
    let _ = Command::new("update-desktop-database").arg(desktop_dir()).status();
}

pub fn enable() -> Result<()> {
    if crate::util::is_root() {
        return bail("desktop integration is per user; run it without sudo");
    }
    let me = std::env::current_exe()?.display().to_string();
    if me.contains(['"', '`', '$', '\\', '\n', ' ']) {
        return bail("winbridge's path has characters unsafe for a desktop entry");
    }
    let body = format!(
        "[Desktop Entry]\nType=Application\nName=WinBridge\nComment=Run Windows programs\nExec={me} open %f\nIcon=application-x-ms-dos-executable\nMimeType={};\nNoDisplay=true\nTerminal=false\n",
        MIME_TYPES.join(";")
    );
    std::fs::create_dir_all(desktop_dir())?;
    let df = desktop_dir().join(OPEN_DESKTOP);
    std::fs::write(&df, body).ctx(|| format!("writing {}", df.display()))?;
    let mf = mimeapps_file();
    let old = std::fs::read_to_string(&mf).unwrap_or_default();
    let backup = mf.with_extension("list.winbridge-backup");
    if mf.exists() && !backup.exists() {
        std::fs::copy(&mf, &backup).ctx(|| format!("backing up {}", mf.display()))?;
    }
    crate::util::write_text(&mf, &edit_defaults(&old, &MIME_TYPES, Some(OPEN_DESKTOP)))?;
    refresh_db();
    Ok(())
}

pub fn disable() -> Result<()> {
    let mf = mimeapps_file();
    if let Ok(old) = std::fs::read_to_string(&mf) {
        crate::util::write_text(&mf, &edit_defaults(&old, &MIME_TYPES, None))?;
    }
    let df = desktop_dir().join(OPEN_DESKTOP);
    if df.exists() {
        std::fs::remove_file(&df)?;
    }
    refresh_db();
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub desktop_file: bool,
    /// MIME type -> current default handler (from `xdg-mime query default`).
    pub defaults: Vec<(String, String)>,
}

pub fn status() -> Status {
    let defaults = MIME_TYPES
        .iter()
        .map(|t| {
            let d = Command::new("xdg-mime")
                .args(["query", "default", t])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            (t.to_string(), d)
        })
        .collect();
    Status { desktop_file: desktop_dir().join(OPEN_DESKTOP).exists(), defaults }
}

/// Desktop notification for programs started without a terminal (double-click).
pub fn notify(title: &str, body: &str, error: bool) {
    let _ = Command::new("notify-send")
        .args(["--app-name=WinBridge", "-i", if error { "dialog-error" } else { "application-x-ms-dos-executable" }, "--", title, body])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: [&str; 2] = ["application/x-a", "application/x-b"];

    #[test]
    fn adds_and_removes_only_our_lines() {
        let orig = "[Default Applications]\ntext/html=helium.desktop\napplication/x-a=wine.desktop\n\n[Added Associations]\napplication/zip=thunar.desktop;\n";
        let on = edit_defaults(orig, &T, Some(OPEN_DESKTOP));
        assert!(on.contains("application/x-a=winbridge-open.desktop\napplication/x-b=winbridge-open.desktop\n\n[Added Associations]"));
        assert!(!on.contains("wine.desktop"));
        assert!(on.contains("text/html=helium.desktop"));
        assert!(on.contains("application/zip=thunar.desktop;"));
        let off = edit_defaults(&on, &T, None);
        assert!(!off.contains("winbridge"));
        assert!(off.contains("text/html=helium.desktop") && off.contains("[Added Associations]"));
        // Removing never deletes someone else's default.
        assert_eq!(edit_defaults(orig, &T, None), orig);
    }

    #[test]
    fn creates_section_when_missing() {
        let on = edit_defaults("", &T, Some(OPEN_DESKTOP));
        assert!(on.starts_with("[Default Applications]\napplication/x-a=winbridge-open.desktop\n"));
        let on = edit_defaults("[Added Associations]\nx/y=z;\n", &T, Some(OPEN_DESKTOP));
        assert!(on.starts_with("[Default Applications]\n") && on.contains("[Added Associations]\nx/y=z;"));
    }
}
