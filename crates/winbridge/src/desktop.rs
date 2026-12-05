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
    let me = std::env::current_exe()?.to_str().and_then(crate::launch::exec_quote)
        .ok_or("winbridge's path has characters unsafe for a desktop entry")?;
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
    if crate::util::is_root() {
        return bail("desktop integration is per user; run it without sudo");
    }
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

/// Hyprland (Lua config): `winbridge.lua` next to `hyprland.lua` holds WinBridge's window rule, and
/// one `require` line loads it, in `user.lua` when the config loads that (desktop shells such as
/// DarkShadow's Shell rewrite `hyprland.lua` on update, never `user.lua`), else in `hyprland.lua`.
pub const HYPR_FILE: &str = "winbridge.lua";
const HYPR_REQUIRE: &str = "pcall(require, \"winbridge\") -- WinBridge: center small Windows program windows";
const HYPR_RULE: &str = r#"-- Written by WinBridge; `winbridge integrate --hyprland off` removes it (and its line in user.lua or hyprland.lua).
-- Windows programs run under XWayland with their file name as the window class (winemine.exe). Hyprland floats
-- their dialogs and fixed-size windows, and Wine puts those where Windows would, often the top-left corner:
-- center them instead.
hl.window_rule({
    name   = "winbridge-center-floating",
    match  = { class = "(?i)^.*\\.exe$", float = true },
    center = true,
})
"#;

pub fn hypr_dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if std::path::Path::new(&d).is_absolute() => PathBuf::from(d).join("hypr"),
        _ => home().join(".config/hypr"),
    }
}

/// The file that gets the `require` line: `user.lua` when `hyprland.lua` loads it, else `hyprland.lua`.
fn hypr_target(dir: &std::path::Path) -> Result<PathBuf> {
    let main = dir.join("hyprland.lua");
    let Ok(text) = std::fs::read_to_string(&main) else {
        return bail(format!(
            "{} not found: only Hyprland's Lua config is supported (for hyprland.conf, add a rule that centers floating windows of class .*\\.exe yourself)",
            main.display()
        ));
    };
    let loads_user = text.lines().map(str::trim_start).filter(|l| !l.starts_with("--")).any(|l| l.contains("require, \"user\")") || l.contains("require(\"user\")"));
    Ok(if loads_user { dir.join("user.lua") } else { main })
}

fn has_require(text: &str) -> bool {
    text.lines().any(|l| l.trim_end() == HYPR_REQUIRE)
}

pub fn hyprland_enable() -> Result<()> {
    if crate::util::is_root() {
        return bail("the Hyprland rule is per user; run it without sudo");
    }
    hyprland_enable_in(&hypr_dir())
}

fn hyprland_enable_in(dir: &std::path::Path) -> Result<()> {
    // A dotfile manager may link the file elsewhere: edit the real file, keep the link.
    let target = hypr_target(dir)?;
    let target = match std::fs::canonicalize(&target) {
        Ok(t) => t,
        Err(_) if target.is_symlink() => return bail(format!("{} links to a missing file; create it first", target.display())),
        Err(_) => target,
    };
    crate::util::write_text(&dir.join(HYPR_FILE), HYPR_RULE)?;
    let old = std::fs::read_to_string(&target).unwrap_or_default();
    if !has_require(&old) {
        let sep = if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
        crate::util::write_text(&target, &format!("{old}{sep}{HYPR_REQUIRE}\n"))?;
    }
    Ok(())
}

pub fn hyprland_disable() -> Result<()> {
    if crate::util::is_root() {
        return bail("the Hyprland rule is per user; run it without sudo");
    }
    hyprland_disable_in(&hypr_dir())
}

fn hyprland_disable_in(dir: &std::path::Path) -> Result<()> {
    for f in [dir.join("user.lua"), dir.join("hyprland.lua")] {
        let f = std::fs::canonicalize(&f).unwrap_or(f);
        if let Ok(old) = std::fs::read_to_string(&f) {
            if has_require(&old) {
                // Drop only our line, keeping the others' endings (CRLF, no final newline) as they are.
                let new: String = old.split_inclusive('\n').filter(|l| l.trim_end() != HYPR_REQUIRE).collect();
                crate::util::write_text(&f, &new)?;
            }
        }
    }
    let rule = dir.join(HYPR_FILE);
    if rule.exists() {
        std::fs::remove_file(&rule)?;
    }
    Ok(())
}

/// Whether the rule file exists and a config file loads it.
pub fn hyprland_status() -> bool {
    hyprland_status_in(&hypr_dir())
}

fn hyprland_status_in(dir: &std::path::Path) -> bool {
    dir.join(HYPR_FILE).is_file()
        && ["user.lua", "hyprland.lua"].iter().any(|f| std::fs::read_to_string(dir.join(f)).is_ok_and(|t| has_require(&t)))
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
    fn hyprland_require_goes_where_the_config_loads_it() {
        let d = std::env::temp_dir().join(format!("wb-hypr-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(hypr_target(&d).is_err(), "no hyprland.lua: refused");
        std::fs::write(d.join("hyprland.lua"), "-- pcall(require, \"user\")\nhl.bind()\n").unwrap();
        assert_eq!(hypr_target(&d).unwrap(), d.join("hyprland.lua"), "a commented-out require does not count");
        std::fs::write(d.join("hyprland.lua"), "hl.bind()\npcall(require, \"user\")\n").unwrap();
        assert_eq!(hypr_target(&d).unwrap(), d.join("user.lua"));
        std::fs::remove_dir_all(&d).unwrap();
        assert!(has_require(&format!("x\n{HYPR_REQUIRE}\n")) && !has_require("pcall(require, \"winbridge\")\n"));
        assert!(HYPR_RULE.contains("center = true") && HYPR_RULE.contains(r#"class = "(?i)^.*\\.exe$""#));
    }

    #[test]
    fn hyprland_on_off_keeps_the_users_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("wb-hypr-onoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(hyprland_disable_in(&d).is_ok() && !hyprland_status_in(&d), "off when never on: nothing to do");
        std::fs::write(d.join("hyprland.lua"), "pcall(require, \"user\")\n").unwrap();
        // CRLF and no final newline survive on/off; the mode stays private.
        let user = "hl.bind()\r\n-- end";
        std::fs::write(d.join("user.lua"), user).unwrap();
        std::fs::set_permissions(d.join("user.lua"), std::fs::Permissions::from_mode(0o600)).unwrap();
        hyprland_enable_in(&d).unwrap();
        hyprland_enable_in(&d).unwrap();
        let on = std::fs::read_to_string(d.join("user.lua")).unwrap();
        assert_eq!(on.matches(HYPR_REQUIRE).count(), 1, "on twice: one line");
        assert!(hyprland_status_in(&d));
        assert_eq!(std::fs::metadata(d.join("user.lua")).unwrap().permissions().mode() & 0o777, 0o600);
        // An editor that adds trailing spaces still counts as ours.
        std::fs::write(d.join("user.lua"), on.replace(HYPR_REQUIRE, &format!("{HYPR_REQUIRE}  "))).unwrap();
        assert!(hyprland_status_in(&d));
        hyprland_disable_in(&d).unwrap();
        hyprland_disable_in(&d).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("user.lua")).unwrap(), format!("{user}\n"));
        assert!(!d.join(HYPR_FILE).exists() && !hyprland_status_in(&d));
        // A dangling dotfile link is refused, not replaced by a plain file.
        std::fs::remove_file(d.join("user.lua")).unwrap();
        std::os::unix::fs::symlink(d.join("missing.lua"), d.join("user.lua")).unwrap();
        assert!(hyprland_enable_in(&d).is_err());
        assert!(d.join("user.lua").is_symlink());
        std::fs::remove_dir_all(&d).unwrap();
    }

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
