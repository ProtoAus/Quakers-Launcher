use super::*;

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("WOS [DLSS] {}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn client_capability_not_release_number_controls_nr() {
    let sr = b"MZ...fte-ngx-sr.dll\0vk_dlss\0";
    let both = b"MZ...fte-ngx-sr.dll\0vk_dlss\0vk_dlss_nr_status\0";
    let linux = b"\x7fELF...fte-ngx-sr.so\0vk_dlss\0vk_dlss_nr_status";
    assert!(!capability(sr, true).unwrap());
    assert!(capability(both, true).unwrap());
    assert!(!capability(linux, false).unwrap());
    assert!(capability(linux, true).is_err());
    assert!(capability(sr, false).is_err());
    assert!(capability(b"MZ...vk_dlss", true).is_err());
}

#[test]
fn install_does_not_change_the_feed_or_public_game_argument_allowlists() {
    for id in [Identity::Legacy, Identity::WorldOfSurf] {
        for name in [BRIDGE, SR.name(), NR_DLL, SR_NOTICE, RECEIPT] {
            assert!(!update::managed(&format!("dlss/{name}"), id));
        }
    }
}

#[test]
fn the_page_offers_downloads_and_says_where_dlss_is_turned_on() {
    let have = Plan {
        build: false,
        runtime: false,
        license: false,
        nr_license: false,
        neural: false,
    };
    let none = Plan {
        build: true,
        runtime: true,
        license: true,
        ..have
    };
    let labels = |page: &(&str, String, Vec<(String, bool)>)| {
        page.2.iter().map(|(label, _)| label.clone()).collect::<Vec<_>>()
    };
    let fresh = page(&none, None, Some("NVIDIA GeForce RTX 2080 SUPER"));
    let size = if cfg!(windows) { "64 MiB" } else { "61 MiB" };
    assert_eq!(labels(&fresh), [format!("Download DLSS ({size})")]);
    assert!(fresh.1.contains("only downloads") && fresh.1.contains("Your card: NVIDIA GeForce RTX 2080 SUPER"));
    assert!(page(&none, None, None).1.contains("needs an NVIDIA RTX card"));
    let done = page(&have, None, None);
    assert_eq!((done.0, done.2.len()), ("NVIDIA DLSS is installed", 0));
    assert!(done.1.contains("Settings, Graphics") && done.1.contains("Render scale"));
    // Windows with Neural Rendering: each download has its own line and flag.
    let both = page(&none, Some(&Ok(Plan::NEURAL)), None);
    assert_eq!(both.2.iter().map(|d| d.1).collect::<Vec<_>>(), [false, true]);
    assert!(both.2[1].0.contains("experimental"));
    assert_eq!(page(&have, Some(&Ok(Plan::NEURAL)), None).2.len(), 1);
    assert!(both.1.contains("Neural Rendering first"));
    // An adapter built for DLSS alone: no download that must fail.
    let alone = page(&have, Some(&Err(anyhow::anyhow!("Neural Rendering needs a new adapter: move the dlss folder"))), None);
    assert!(alone.2.is_empty() && alone.1.contains("move the dlss"));
    let other = page(&none, Some(&Err(anyhow::anyhow!("A different NR runtime is here"))), None);
    assert_eq!((other.0, other.2.len()), ("NVIDIA DLSS", 1));
    assert!(other.1.contains("different NR runtime"));
    let nr_only = page(&none, Some(&Ok(have)), None);
    assert!(nr_only.1.contains("DLSS 5 NR") && !nr_only.1.contains("NVIDIA DLSS: On"));
    // The smallest window (60 columns) shows every line whole.
    for text in [&fresh.1, &done.1, &both.1, &nr_only.1, &Plan::NEURAL.disclosure(), &none.disclosure()] {
        for line in text.lines() {
            assert!(line.chars().count() <= 52, "{line}");
        }
    }
    // No page starts the game or names a graphics mode to choose.
    for shown in [&fresh, &done, &both] {
        for word in ["Play", "Quality", "DLAA", "OpenGL"] {
            assert!(!labels(shown).concat().contains(word) && !shown.1.contains(word), "{word}");
        }
    }
}

#[test]
fn fresh_plan_is_read_only_and_sr_does_not_fetch_nr() {
    let folder = Folder::new();
    let dest = folder.0.join("dlss");
    let plan = Plan::inspect(&dest, false).unwrap();
    assert!(plan.build && plan.runtime && plan.license && !plan.archive());
    assert!(!dest.exists());
    let nr = Plan::NEURAL;
    assert!(
        nr.archive()
            && nr
                .disclosure()
                .contains(if cfg!(windows) { "358 MiB" } else { "355 MiB" })
    );
    assert!(nr.disclosure().contains("IP"));
    if !cfg!(windows) {
        assert!(Plan::inspect(&dest, true).is_err());
    }
}

#[test]
fn never_executes_or_replaces_manual_or_changed_files() {
    let folder = Folder::new();
    let bridge = folder.0.join(BRIDGE);
    fs::write(&bridge, b"not a library").unwrap();
    assert!(Plan::inspect(&folder.0, false).is_err());
    fs::write(folder.0.join(RECEIPT), digest(&bridge).unwrap()).unwrap();
    let plan = Plan::inspect(&folder.0, false).unwrap();
    assert!(!plan.build && plan.runtime);
    fs::write(&bridge, b"modified").unwrap();
    assert!(Plan::inspect(&folder.0, false).is_err());
    fs::remove_file(&bridge).unwrap();
    fs::remove_file(folder.0.join(RECEIPT)).unwrap();
    let runtime = folder.0.join(SR.name());
    fs::write(&runtime, b"different version").unwrap();
    assert!(Plan::inspect(&folder.0, false).is_err());
    assert_eq!(fs::read(runtime).unwrap(), b"different version");
}

#[test]
fn lock_staging_commit_and_collision_rollback() {
    let root = Folder::new();
    let dest = root.0.join("dlss");
    let lock = InstallLock::try_acquire(&root.0, Identity::Legacy).unwrap();
    assert!(InstallLock::try_acquire(&root.0, Identity::Legacy).is_err());
    let work = Work::new(&lock, Identity::Legacy).unwrap();
    let stage = work.0.clone();
    fs::write(stage.join(BRIDGE), b"new").unwrap();
    fs::write(stage.join(SR_NOTICE), b"notice").unwrap();
    publish(&stage, &dest, &[BRIDGE]).unwrap();
    fs::write(dest.join("keep"), b"mine").unwrap();
    assert!(publish(&stage, &dest, &[SR_NOTICE, BRIDGE]).is_err());
    assert!(!dest.join(SR_NOTICE).exists());
    assert_eq!(fs::read(dest.join("keep")).unwrap(), b"mine");
    drop(work);
    assert!(!stage.exists());
    assert_eq!(fs::read(dest.join(BRIDGE)).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn reject_linked_install_or_file_before_any_writes() {
    use std::os::unix::fs::symlink;
    let root = Folder::new();
    let other = Folder::new();
    let dest = root.0.join("dlss");
    symlink(&other.0, &dest).unwrap();
    assert!(Plan::inspect(&dest, false).is_err());
    fs::remove_file(&dest).unwrap();
    fs::create_dir(&dest).unwrap();
    symlink(other.0.join("dangling"), dest.join(SR.name())).unwrap();
    assert!(Plan::inspect(&dest, false).is_err());
    assert_eq!(fs::read_dir(other.0.as_path()).unwrap().count(), 0);
}

#[tokio::test]
async fn cancelled_before_first_request_leaves_no_setup_files() {
    let root = Folder::new();
    let lock = InstallLock::try_acquire(&root.0, Identity::Legacy).unwrap();
    let dest = root.0.join("dlss");
    let transfer = Transfer::new().unwrap();
    transfer.cancel.store(true, Ordering::Relaxed);
    let result = install(
        &lock,
        Identity::Legacy,
        &Plan::inspect(&dest, false).unwrap(),
        &transfer,
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert!(!dest.exists());
    assert_eq!(fs::read_dir(root.0.join(update::META)).unwrap().count(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn a_running_client_is_not_an_install_target() {
    let exe = std::env::current_exe().unwrap();
    assert!(platform::require_closed(&exe).is_err());
}

#[test]
fn fixed_inputs_have_https_and_sha256_pins() {
    for asset in BUILD.iter().chain([&SR, &NR, &LICENSE, &VULKAN]) {
        assert!(asset.0.starts_with("https://"));
        assert!(!asset.1.starts_with('/') && !asset.1.contains(".."));
        assert_eq!(hex::decode(asset.2).unwrap().len(), 32);
    }
}
