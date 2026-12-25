//! P2713: a start with no terminal and no saved update permission (Steam, a file manager). The real
//! launcher runs against a small install whose engine is a script that leaves a file behind.
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Install(PathBuf);
impl Install {
    fn new(name: &str, with_game: bool) -> Self {
        let root = std::env::temp_dir().join(format!("wos-noterm-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("ftesurf")).unwrap();
        if with_game {
            for f in ["menu.dat", "csprogs.dat", "qwprogs.dat"] {
                fs::write(root.join("ftesurf").join(f), b"x").unwrap();
            }
            fs::write(
                root.join("default.fmf"),
                b"FTEMANIFEST 1\nGAME \"FTESurf\"\nBASEGAME \"ftesurf\"\nMAINCONFIG ftesurf\n",
            )
            .unwrap();
            let exe = root.join("ftesurf64");
            fs::write(&exe, b"#!/bin/sh\necho \"$*\" > played\n").unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self(root)
    }
    fn start(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_WOS-Launcher"))
            .arg("--dir")
            .arg(&self.0)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
    fn played(&self) -> Option<String> {
        fs::read_to_string(self.0.join("played")).ok()
    }
    fn permission(&self) -> Option<String> {
        fs::read_to_string(self.0.join(".ftesurf-updater/consent")).ok()
    }
}
impl Drop for Install {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const REFUSAL: &str = "needs an interactive terminal";

#[test]
fn an_installed_game_starts_and_permission_stays_unset() {
    let i = Install::new("play", true);
    let out = i.start(&["--", "+map", "surf_beginner"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        i.played().unwrap().trim(),
        "-manifest default.fmf +map surf_beginner"
    );
    assert_eq!(i.permission(), None);
}

#[test]
fn an_update_only_run_still_refuses() {
    for flag in ["--no-launch", "--verify", "--dry-run"] {
        let i = Install::new(&flag[2..], true);
        let out = i.start(&[flag]);
        assert!(!out.status.success(), "{flag}: {out:?}");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains(REFUSAL), "{flag}: {out:?}");
        assert_eq!((i.played(), i.permission()), (None, None), "{flag}");
    }
}

#[test]
fn without_a_game_it_refuses_and_downloads_nothing() {
    let i = Install::new("empty", false);
    let out = i.start(&[]);
    assert!(!out.status.success(), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains(REFUSAL), "{out:?}");
    assert_eq!((i.played(), i.permission()), (None, None));
}

#[test]
fn a_saved_no_is_kept() {
    let i = Install::new("no", true);
    fs::create_dir_all(i.0.join(".ftesurf-updater")).unwrap();
    fs::write(i.0.join(".ftesurf-updater/consent"), b"0\n").unwrap();
    assert!(i.start(&[]).status.success());
    assert!(i.played().is_some());
    assert_eq!(i.permission().unwrap(), "0\n");
}
