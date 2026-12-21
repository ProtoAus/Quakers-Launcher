//! P2558: where World of Surf is installed. The launcher installs into its own folder, as it
//! always has, unless that folder holds no install yet and the player picks another one; the
//! pick is remembered per user so a launcher kept outside the install finds it again.
//! A launcher inside an install never asks: its folder is the install.
use crate::ftesurf_update::{self as u, Identity};
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The launcher's name inside an install: the engine restarts it from there after an in-game
/// update (qkupdate.c QKU_LauncherName) and refreshes it from the signed feed.
pub const LAUNCHER_NAME: &str = if cfg!(windows) {
    "WOS-Launcher.exe"
} else {
    "WOS-Launcher"
};

/// The per-user file naming the last folder the player installed to or played from.
const REMEMBERED: &str = "launcher-folder.txt";

/// What a folder holds, as far as installing goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// A World of Surf / FTESurf install, a partial one, or a source checkout: never asked about.
    Install,
    /// Missing: created on install.
    Missing,
    Empty,
    /// Other files: the game's files would go beside them.
    Other(usize),
}

/// Anything an earlier launcher, archive or checkout left that makes this folder an install.
/// Broad on purpose: a folder that looks like an install keeps today's behaviour (no question).
/// A cancelled first run leaves only .ftesurf-updater/{install.lock,consent}: still fresh. A
/// game folder (ftesurf/, worldofsurf/) counts only with game files in it: a whole install that
/// a player named "WorldofSurf" inside Downloads does not make Downloads an install.
pub fn is_install(dir: &Path) -> Result<bool> {
    if holds_install(dir)? {
        return Ok(true);
    }
    let present = |rel: &str| -> Result<bool> { Ok(u::inspect(&dir.join(rel))?.is_some()) };
    for rel in [
        ".git",
        ".ftesurf-updater/pending.json",
        ".ftesurf-updater/download",
        ".ftesurf-updater/ingame",
        ".ftesurf-updater/migrate.json",
    ] {
        if present(rel)? {
            return Ok(true);
        }
    }
    for id in [Identity::Legacy, Identity::WorldOfSurf] {
        for exe in id.exes() {
            if present(exe)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// An install that has been made, not a checkout or a half-started one: what an ancestor of
/// a chosen folder must not be (a dotfiles ~/.git is not an install).
fn holds_install(dir: &Path) -> Result<bool> {
    let present = |rel: &str| -> Result<bool> { Ok(u::inspect(&dir.join(rel))?.is_some()) };
    for rel in [
        "default.fmf",
        ".ftesurf-updater/state.json",
        ".ftesurf-updater/installed.json",
        ".ftesurf-updater/identity",
    ] {
        if present(rel)? {
            return Ok(true);
        }
    }
    for id in [Identity::Legacy, Identity::WorldOfSurf] {
        if u::gamedir_counts(dir, id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The install a folder sits inside (its game data, say), if any: installing there would put a
/// second install inside the first.
pub fn enclosing_install(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .skip(1)
        .find(|a| holds_install(a).unwrap_or(false))
        .map(Path::to_path_buf)
}

pub fn kind(dir: &Path) -> Result<Kind> {
    let Some(md) = u::inspect(dir)? else {
        return Ok(Kind::Missing);
    };
    ensure!(md.is_dir(), "{} is a file, not a folder", dir.display());
    if is_install(dir)? {
        return Ok(Kind::Install);
    }
    let mut n = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let name = entry?.file_name();
        // What an earlier, cancelled launcher run leaves behind, and the launcher itself.
        if name != ".ftesurf-updater" && !is_launcher_name(&name.to_string_lossy()) {
            n += 1;
        }
    }
    Ok(if n == 0 { Kind::Empty } else { Kind::Other(n) })
}

fn is_launcher_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("wos-launcher") || lower.starts_with("ftesurf-launcher")
}

/// A typed or pasted folder: surrounding spaces and quotes (Explorer's "Copy as path") are
/// dropped, `~/` is the home folder off Windows, and the result must be absolute.
pub fn parse(text: &str, home: Option<&Path>) -> Result<PathBuf> {
    let mut t = text.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t = t[1..t.len() - 1].trim();
    }
    ensure!(!t.is_empty(), "type the folder to install into");
    ensure!(
        !t.chars().any(char::is_control),
        "the folder name has a control character"
    );
    let path = if cfg!(windows) {
        PathBuf::from(t)
    } else if t == "~" || t.starts_with("~/") {
        home.context("no home folder to expand ~ against")?
            .join(t.trim_start_matches('~').trim_start_matches('/'))
    } else {
        PathBuf::from(t)
    };
    ensure!(
        path.is_absolute(),
        "use a full folder path, like {}",
        if cfg!(windows) {
            r"C:\Games\World of Surf"
        } else {
            "/home/you/Games/World of Surf"
        }
    );
    Ok(path)
}

/// Creates the folder and proves the launcher can write in it, before anything is downloaded.
pub fn prepare(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let probe = dir.join(format!(".wos-launcher-probe-{}", std::process::id()));
    fs::write(&probe, b"ok\n")
        .with_context(|| format!("cannot write in {}; choose a folder you own", dir.display()))?;
    fs::remove_file(&probe).ok();
    Ok(())
}

/// Puts a copy of this launcher in an install that has none, so the game's in-game restart and
/// the player find one there: also in the launcher's own folder when it was saved under another
/// name (WOS-Launcher-0.1.9.exe). An existing launcher (or a link) is left alone: the game
/// refreshes it from the signed feed. Returns whether a copy was made.
pub fn place_launcher(root: &Path, exe: &Path) -> Result<bool> {
    let dest = root.join(LAUNCHER_NAME);
    if u::inspect(&dest)?.is_some() {
        return Ok(false);
    }
    let tmp = root.join(format!(".{LAUNCHER_NAME}.{}.tmp", std::process::id()));
    if let Err(e) = fs::copy(exe, &tmp) {
        fs::remove_file(&tmp).ok();
        return Err(e).with_context(|| format!("cannot copy the launcher to {}", root.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
    }
    if u::inspect(&dest)?.is_some() {
        fs::remove_file(&tmp).ok();
        return Ok(false);
    }
    if let Err(e) = fs::rename(&tmp, &dest) {
        fs::remove_file(&tmp).ok();
        return Err(e).with_context(|| format!("cannot place {}", dest.display()));
    }
    Ok(true)
}

/// %LOCALAPPDATA%\WorldofSurf on Windows; $XDG_CONFIG_HOME/worldofsurf (or ~/.config/...)
/// elsewhere. None when the environment names no such folder.
pub fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        env("LOCALAPPDATA").map(|p| p.join("WorldofSurf"))
    } else {
        env("XDG_CONFIG_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".config")))
            .map(|p| p.join("worldofsurf"))
    }
    .filter(|p| p.is_absolute())
}

pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// The remembered folder, only while it still holds an install.
pub fn remembered(config: Option<&Path>) -> Option<PathBuf> {
    let text = fs::read_to_string(config?.join(REMEMBERED)).ok()?;
    let path = PathBuf::from(text.trim_end_matches(['\r', '\n']));
    (path.is_absolute() && is_install(&path).unwrap_or(false)).then_some(path)
}

/// Best effort: a launcher that cannot remember still installs and plays.
pub fn remember(config: Option<&Path>, dir: &Path) -> Result<()> {
    let Some(config) = config else {
        bail!("no per-user settings folder");
    };
    let text = dir
        .to_str()
        .context("the folder name is not valid Unicode")?;
    fs::create_dir_all(config)?;
    let tmp = config.join(format!("{REMEMBERED}.tmp"));
    fs::write(&tmp, format!("{text}\n"))?;
    fs::rename(&tmp, config.join(REMEMBERED))?;
    Ok(())
}

/// The path as players read it: no `\\?\` prefix from canonicalize.
pub fn show(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| s.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("wos-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }

    #[test]
    fn a_cancelled_first_run_is_still_a_fresh_folder() {
        let t = tmp("fresh");
        assert_eq!(kind(&t.0).unwrap(), Kind::Empty);
        fs::create_dir_all(t.0.join(".ftesurf-updater")).unwrap();
        fs::write(t.0.join(".ftesurf-updater/install.lock"), b"").unwrap();
        fs::write(t.0.join(".ftesurf-updater/consent"), b"0\n").unwrap();
        fs::write(t.0.join(LAUNCHER_NAME), b"exe").unwrap();
        fs::write(t.0.join("WOS-Launcher-0.2.2.exe"), b"exe").unwrap();
        assert_eq!(kind(&t.0).unwrap(), Kind::Empty);
        fs::write(t.0.join("notes.txt"), b"x").unwrap();
        assert_eq!(kind(&t.0).unwrap(), Kind::Other(1));
        assert_eq!(kind(&t.0.join("nothing")).unwrap(), Kind::Missing);
        assert!(kind(&t.0.join("notes.txt")).is_err());
    }

    #[test]
    fn every_install_shape_counts_as_an_install() {
        for rel in [
            "default.fmf",
            "ftesurf64.exe",
            "ftesurf64",
            "WorldofSurf.exe",
            "worldofsurf64",
            ".git",
            ".ftesurf-updater/state.json",
            ".ftesurf-updater/pending.json",
            ".ftesurf-updater/download",
            ".ftesurf-updater/migrate.json",
        ] {
            let t = tmp("shape");
            let p = t.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            if rel.contains('.') && !rel.ends_with("download") && rel != ".git" {
                fs::write(&p, b"x").unwrap();
            } else {
                fs::create_dir_all(&p).unwrap();
            }
            assert!(is_install(&t.0).unwrap(), "{rel}");
            assert_eq!(kind(&t.0).unwrap(), Kind::Install, "{rel}");
        }
    }

    #[test]
    fn a_game_folder_counts_only_with_game_files() {
        let t = tmp("gamedir");
        // A whole install named after the game folder, inside Downloads.
        let inner = t.0.join("WorldofSurf");
        fs::create_dir_all(inner.join("worldofsurf")).unwrap();
        fs::write(inner.join("default.fmf"), b"x").unwrap();
        for leaf in ["menu.dat", "csprogs.dat"] {
            fs::write(inner.join("worldofsurf").join(leaf), b"x").unwrap();
        }
        assert!(is_install(&inner).unwrap());
        assert!(!is_install(&t.0).unwrap(), "the parent of an install is not one");
        assert_eq!(kind(&t.0).unwrap(), Kind::Other(1));
        fs::create_dir_all(t.0.join("ftesurf")).unwrap();
        assert!(!is_install(&t.0).unwrap(), "an empty ftesurf/ is not an install");
        for leaf in ["menu.dat", "qwprogs.dat"] {
            fs::write(t.0.join("ftesurf").join(leaf), b"x").unwrap();
        }
        assert!(is_install(&t.0).unwrap(), "an unpacked archive's ftesurf/ is");
    }

    #[test]
    fn a_folder_inside_an_install_names_that_install() {
        let t = tmp("enclosing");
        let game = t.0.join("WoS");
        fs::create_dir_all(game.join("worldofsurf/maps")).unwrap();
        assert_eq!(enclosing_install(&game.join("worldofsurf")), None);
        fs::create_dir_all(game.join(".ftesurf-updater")).unwrap();
        fs::write(game.join(".ftesurf-updater/state.json"), b"{}").unwrap();
        assert_eq!(enclosing_install(&game.join("worldofsurf")), Some(game.clone()));
        assert_eq!(enclosing_install(&game.join("worldofsurf/maps/new")), Some(game.clone()));
        assert_eq!(enclosing_install(&game), None, "the install itself");
        // a checkout above (a dotfiles ~/.git) is not an install
        let home = tmp("dotfiles");
        fs::create_dir_all(home.0.join(".git")).unwrap();
        assert_eq!(enclosing_install(&home.0.join("Games/WoS")), None);
    }

    #[test]
    fn typed_folders_are_trimmed_unquoted_and_absolute() {
        let home = std::env::temp_dir();
        let abs = home.join("World of Surf");
        let s = abs.to_str().unwrap();
        assert_eq!(parse(&format!("  \"{s}\"  "), None).unwrap(), abs);
        assert_eq!(parse(&format!("'{s}'"), None).unwrap(), abs);
        assert_eq!(parse(s, None).unwrap(), abs);
        assert!(parse("", None).is_err());
        assert!(parse("  \"\" ", None).is_err());
        assert!(parse("Games/World of Surf", None).is_err());
        assert!(parse(&format!("{s}\u{7}"), None).is_err());
        if !cfg!(windows) {
            assert_eq!(parse("~/Games/WoS", Some(&home)).unwrap(), home.join("Games/WoS"));
            assert_eq!(parse("~", Some(&home)).unwrap(), home);
            assert!(parse("~/x", None).is_err());
        } else {
            assert_eq!(
                parse(r"D:\Games\WoS", None).unwrap(),
                PathBuf::from(r"D:\Games\WoS")
            );
            assert!(parse(r"Games\WoS", None).is_err());
        }
    }

    #[test]
    fn remembered_only_while_it_holds_an_install() {
        let cfg = tmp("cfg");
        let game = tmp("game");
        assert_eq!(remembered(Some(&cfg.0)), None);
        remember(Some(&cfg.0), &game.0).unwrap();
        assert_eq!(remembered(Some(&cfg.0)), None, "empty folder is not an install");
        fs::write(game.0.join("default.fmf"), b"x").unwrap();
        assert_eq!(remembered(Some(&cfg.0)), Some(game.0.clone()));
        assert_eq!(remembered(None), None);
        assert!(remember(None, &game.0).is_err());
    }

    #[test]
    fn the_launcher_copy_never_replaces_one_and_is_executable() {
        let src = tmp("src");
        let dst = tmp("dst");
        let exe = src.0.join("WOS-Launcher-new");
        fs::write(&exe, b"new launcher").unwrap();
        assert!(place_launcher(&dst.0, &exe).unwrap());
        assert_eq!(fs::read(dst.0.join(LAUNCHER_NAME)).unwrap(), b"new launcher");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dst.0.join(LAUNCHER_NAME)).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }
        fs::write(&exe, b"newer").unwrap();
        assert!(!place_launcher(&dst.0, &exe).unwrap(), "an existing launcher stays");
        assert_eq!(fs::read(dst.0.join(LAUNCHER_NAME)).unwrap(), b"new launcher");
        assert!(place_launcher(&src.0, &exe).unwrap(), "its own folder, other name");
        assert!(!place_launcher(&src.0, &exe).unwrap());
        let leftovers: Vec<_> = fs::read_dir(&dst.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "{leftovers:?}");
    }

    #[test]
    fn prepare_creates_and_probes() {
        let t = tmp("prep");
        let deep = t.0.join("a").join("World of Surf");
        prepare(&deep).unwrap();
        assert!(deep.is_dir());
        assert_eq!(fs::read_dir(&deep).unwrap().count(), 0, "probe removed");
        fs::write(t.0.join("file"), b"x").unwrap();
        assert!(prepare(&t.0.join("file")).is_err());
    }

    #[test]
    fn shown_paths_drop_the_verbatim_prefix() {
        assert_eq!(show(Path::new(r"\\?\C:\Games\WoS")), r"C:\Games\WoS");
        assert_eq!(show(Path::new(r"\\?\UNC\server\share\WoS")), r"\\server\share\WoS");
        assert_eq!(show(Path::new("/home/a/WoS")), "/home/a/WoS");
    }
}
