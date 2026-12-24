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
    for choice in [Preset::Quality, Preset::Dlaa, Preset::Neural] {
        let args: Vec<String> = choice.args().into_iter().map(String::from).collect();
        assert!(update::checked_game_args(&args).is_err());
        assert_eq!(
            &args[..6],
            ["+set", "vid_renderer", "vk", "+set", "vid_multisample", "0"]
        );
    }
    assert_eq!(
        Preset::OpenGl(None).args(),
        [
            "+set",
            "vid_renderer",
            "gl",
            "+set",
            "vk_dlss",
            "0",
            "+set",
            "vk_dlss_nr",
            "0"
        ]
    );
    assert_eq!(&Preset::Dlaa.args()[7..], ["vk_dlss", "2"]);
    assert_eq!(&Preset::Neural.args()[7..], ["vk_dlss_nr", "1"]);
}

#[test]
fn opengl_puts_back_the_msaa_that_dlss_turned_off() {
    let root = Folder::new();
    let id = Identity::Legacy;
    let game = root.0.join("ftesurf");
    fs::create_dir_all(game.join("cfg")).unwrap();
    let save = |renderer: &str, msaa: &str| {
        let text = format!("bind x \"vid_multisample 2\"\nseta vid_renderer \"{renderer}\"\t//a\nseta vid_multisample \"{msaa}\"\t\t//The number\n");
        fs::write(game.join("ftesurf.cfg"), text).unwrap();
    };
    // No settings, no note: nothing to put back and nothing written.
    remember_msaa(&root.0, id);
    assert_eq!(forgotten_msaa(&root.0, id), None);
    assert!(!root.0.join(update::META).exists());
    // A new install has only the shipped defaults when DLSS is chosen.
    fs::write(
        game.join("cfg/defaultuser.cfg"),
        "seta vid_multisample 4\r\n",
    )
    .unwrap();
    remember_msaa(&root.0, id);
    save("vk", "0");
    assert_eq!(forgotten_msaa(&root.0, id), Some("4"));
    // Choosing DLSS again keeps the note; a changed level replaces it.
    remember_msaa(&root.0, id);
    assert_eq!(forgotten_msaa(&root.0, id), Some("4"));
    save("opengl", "8");
    remember_msaa(&root.0, id);
    assert_eq!(forgotten_msaa(&root.0, id), None, "MSAA is on already");
    save("wlvk", "0");
    assert_eq!(forgotten_msaa(&root.0, id), Some("8"));
    assert_eq!(
        &Preset::OpenGl(Some("8")).args()[9..],
        ["+set", "vid_multisample", "8"]
    );
    // Turned off by hand in OpenGL afterwards: theirs.
    save("gl", "0");
    assert_eq!(forgotten_msaa(&root.0, id), None);
    // The note is never passed on as it is.
    save("vk", "0");
    update::write_meta(&root.0, MSAA_MEMORY, b"4;quit", id).unwrap();
    assert_eq!(forgotten_msaa(&root.0, id), None);
}

#[test]
fn fresh_plan_is_read_only_and_sr_does_not_fetch_nr() {
    let folder = Folder::new();
    let dest = folder.0.join("dlss");
    let plan = Plan::inspect(&dest, false).unwrap();
    assert!(plan.build && plan.runtime && plan.license && !plan.archive());
    assert!(!dest.exists());
    let nr = Plan {
        neural: true,
        nr_license: true,
        ..plan
    };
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
