//! Command-line behaviour of the `winbridge` binary. Every run uses a throwaway home and only
//! commands that change nothing outside it (no --apply, no root).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wb-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn wb(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_winbridge"))
        .args(args)
        .env("WINBRIDGE_HOME", home)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("xdg-config"))
        .env("XDG_DATA_HOME", home.join("xdg-data"))
        .output()
        .unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn broken_config_does_not_block_system_commands() {
    let h = home("cfg");
    std::fs::create_dir_all(h.join("config")).unwrap();
    std::fs::write(h.join("config/config.json"), "{ not json").unwrap();
    let o = wb(&h, &["recovery", "--path"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let o = wb(&h, &["doctor", "--json"]);
    let checks: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(checks.as_array().unwrap().iter().any(|c| c["name"] == "config" && c["level"] == "fail"));
    assert_eq!(o.status.code(), Some(1));
    // Commands that use the settings still refuse to guess.
    let o = wb(&h, &["runtimes"]);
    assert!(!o.status.success() && stderr(&o).contains("config.json"), "{}", stderr(&o));
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn integrate_rejects_bad_desktop_value_before_enabling() {
    let h = home("integrate");
    // Not "needs root": refused before --enable does anything (root-only and per-user changes never mix).
    let o = wb(&h, &["integrate", "--enable", "--desktop", "on"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    assert!(stderr(&o).contains("cannot be used with"), "{}", stderr(&o));
    let o = wb(&h, &["integrate", "--desktop", "maybe"]);
    assert!(!o.status.success() && stderr(&o).contains("expected on or off"), "{}", stderr(&o));
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn configure_rejects_options_of_the_other_mode() {
    let h = home("configure");
    let o = wb(&h, &["configure", "--global", "--dll", "d3d9=n"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    let o = wb(&h, &["configure", "someapp", "--wine-debug", "+all"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    assert!(!h.join("config/config.json").exists());
    let o = wb(&h, &["configure", "--global", "--wine-debug", "-all"]);
    assert!(o.status.success(), "{}", stderr(&o));
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn backup_json_needs_list() {
    let h = home("backup");
    // Used to fall through to creating a backup.
    let o = wb(&h, &["backup", "--json"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn restore_with_nothing_to_copy_is_an_error() {
    let h = home("restore");
    let b = h.join("backup");
    for sub in ["boot", "modules", "efi"] {
        std::fs::create_dir_all(b.join(sub)).unwrap();
    }
    std::fs::write(b.join("SHA256SUMS"), "").unwrap();
    let o = wb(&h, &["restore", b.to_str().unwrap(), "--scope", "kernel"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("nothing to restore"), "{}", stderr(&o));
    let o = wb(&h, &["restore", h.join("nope").to_str().unwrap()]);
    assert!(stderr(&o).contains("not a winbridge backup"), "{}", stderr(&o));
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn remove_never_deletes_a_prefix_another_app_uses() {
    let h = home("remove-shared");
    let prefix = h.join("data/prefixes/a-00000000");
    std::fs::create_dir_all(prefix.join("pfx/drive_c")).unwrap();
    let app = |id: &str| {
        serde_json::json!({"id": id, "name": id, "exe": h.join(format!("{id}.exe")), "prefix": prefix,
            "kind": "application", "arch": "x86_64", "settings": {}, "created": 0})
    };
    let db = serde_json::json!({"apps": [app("a-00000000"), app("b-00000000")]});
    std::fs::write(h.join("data/apps.json"), db.to_string()).unwrap();
    let o = wb(&h, &["remove", "a-00000000", "--yes"]);
    assert!(o.status.success(), "{}", stderr(&o));
    // b (which may be running) still has its prefix; only a is unregistered.
    assert!(prefix.join("pfx/drive_c").is_dir());
    let left: serde_json::Value = serde_json::from_slice(&std::fs::read(h.join("data/apps.json")).unwrap()).unwrap();
    assert_eq!(left["apps"].as_array().unwrap().len(), 1);
    assert_eq!(left["apps"][0]["id"], "b-00000000");
    std::fs::remove_dir_all(h).unwrap();
}

#[test]
fn ps_lists_nothing_when_nothing_runs() {
    let h = home("ps");
    let o = wb(&h, &["ps"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "no application is running");
    let o = wb(&h, &["ps", "--json"]);
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap(), serde_json::json!([]));
    std::fs::remove_dir_all(h).unwrap();
}
