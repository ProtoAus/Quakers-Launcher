//! Personal DLSS setup, deliberately separate from the signed game feed. The player must
//! ask for it on the Play screen. No server-supplied install paths, commands or code URLs.
mod catalog;
mod platform;
#[cfg(test)]
mod tests;

use crate::{
    ftesurf_ui as ui,
    ftesurf_update::{self as update, Identity, InstallLock},
};
use anyhow::{bail, ensure, Context, Result};
use catalog::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

const MIB: u64 = 1024 * 1024;
const BRIDGE: &str = if cfg!(windows) {
    "fte-ngx-sr.dll"
} else {
    "fte-ngx-sr.so"
};
const RECEIPT: &str = if cfg!(windows) {
    "fte-ngx-sr.dll.sha256"
} else {
    "fte-ngx-sr.so.sha256"
};
const NR_DLL: &str = "nvngx_dlssnr.dll";
const SR_NOTICE: &str = "LICENSE-DLSS.txt";
const NR_NOTICE: &str = "LICENSE-NR.txt";
/// The anti-aliasing level the player had before DLSS turned it off.
const MSAA_MEMORY: &str = "dlss-msaa";

struct Asset(&'static str, &'static str, &'static str);
impl Asset {
    fn name(&self) -> &'static str {
        self.1.rsplit('/').next().unwrap()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Preset {
    Quality,
    Dlaa,
    Neural,
    /// The anti-aliasing level to put back, when DLSS had turned it off.
    OpenGl(Option<&'static str>),
}
impl Preset {
    // Fixed launcher-owned arguments, never forwarded from CLI text or an install file.
    pub fn args(self) -> Vec<&'static str> {
        let (key, value) = match self {
            Self::Quality => ("vk_dlss", "1"),
            Self::Dlaa => ("vk_dlss", "2"),
            Self::Neural => ("vk_dlss_nr", "1"),
            Self::OpenGl(msaa) => {
                let mut args = vec![
                    "+set",
                    "vid_renderer",
                    "gl",
                    "+set",
                    "vk_dlss",
                    "0",
                    "+set",
                    "vk_dlss_nr",
                    "0",
                ];
                if let Some(level) = msaa {
                    args.extend(["+set", "vid_multisample", level]);
                }
                return args;
            }
        };
        vec![
            "+set",
            "vid_renderer",
            "vk",
            "+set",
            "vid_multisample",
            "0",
            "+set",
            key,
            value,
        ]
    }
}

/// The value a settings file gives `name`: `[set|seta] name "value"`, the last one winning.
fn setting<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().rev().find_map(|line| {
        let mut words = line.split_whitespace();
        let mut word = words.next()?;
        if matches!(word, "set" | "seta") {
            word = words.next()?;
        }
        (word == name).then(|| words.next().map(|value| value.trim_matches('"')))?
    })
}

/// Only levels the game offers, as our own text: nothing read from a file reaches the command line.
fn msaa_level(value: &str) -> Option<&'static str> {
    ["2", "4", "8", "16"]
        .into_iter()
        .find(|level| *level == value.trim())
}

/// The game's saved settings, or the defaults it starts from before it has saved any.
fn settings(root: &Path, id: Identity) -> Option<String> {
    let game = id.game();
    [
        format!("{game}/{game}.cfg"),
        format!("{game}/cfg/defaultuser.cfg"),
    ]
    .iter()
    .find_map(|rel| {
        let path = root.join(rel);
        let small = inspect(&path).ok()??.len() <= 4 * MIB;
        let bytes = small.then(|| fs::read(&path).ok())??;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    })
}

/// DLSS needs MSAA off and the game saves that, so note the level first. Off already (DLSS in
/// use, or the player's choice) leaves an earlier note alone.
fn remember_msaa(root: &Path, id: Identity) {
    let level = settings(root, id).and_then(|text| msaa_level(setting(&text, "vid_multisample")?));
    if let Some(level) = level {
        // A convenience only: without the note, OpenGL just starts without MSAA.
        let _ = update::write_meta(root, MSAA_MEMORY, level.as_bytes(), id);
    }
}

/// The level to put back. Only while the saved settings are still the Vulkan ones with MSAA off:
/// a player who later turned it off in OpenGL keeps that.
fn forgotten_msaa(root: &Path, id: Identity) -> Option<&'static str> {
    let text = settings(root, id)?;
    let off = matches!(setting(&text, "vid_multisample"), Some("0" | "1"));
    let vulkan = setting(&text, "vid_renderer").is_some_and(|name| name.contains("vk"));
    let path = root.join(update::META).join(MSAA_MEMORY);
    let note = (inspect(&path).ok()??.len() <= 8).then(|| fs::read_to_string(&path).ok())??;
    (off && vulkan).then(|| msaa_level(&note))?
}

fn has(bytes: &[u8], marker: &str) -> bool {
    bytes
        .windows(marker.len())
        .any(|part| part == marker.as_bytes())
}

fn capability(image: &[u8], windows: bool) -> Result<bool> {
    let (magic, adapter): (&[u8], _) = if windows {
        (b"MZ", "fte-ngx-sr.dll")
    } else {
        (b"\x7fELF", "fte-ngx-sr.so")
    };
    ensure!(
        image.starts_with(magic) && has(image, adapter) && has(image, "vk_dlss"),
        "This game does not have the DLSS option. Update World of Surf first."
    );
    Ok(windows && has(image, "vk_dlss_nr_status"))
}

fn inspect(path: &Path) -> Result<Option<fs::Metadata>> {
    update::checked_download_path(path)
        .context("Use a regular local folder without links or junctions.")?;
    update::inspect(path)
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

fn matched(path: &Path, expected: &str) -> Result<bool> {
    let Some(metadata) = inspect(path)? else {
        return Ok(false);
    };
    ensure!(
        metadata.len() <= 512 * MIB && digest(path)? == expected,
        "Different file in dlss: {}. Keep it or back it up outside dlss first.",
        path.file_name().unwrap().to_string_lossy()
    );
    Ok(true)
}

#[derive(Debug, PartialEq)]
struct Plan {
    build: bool,
    runtime: bool,
    license: bool,
    nr_license: bool,
    neural: bool,
}
impl Plan {
    fn inspect(dest: &Path, neural: bool) -> Result<Self> {
        ensure!(
            !neural || cfg!(windows),
            "Neural Rendering needs a Windows game."
        );
        // Check the whole path before enumerating this optional, non-feed directory.
        let bridge = dest.join(BRIDGE);
        let present = inspect(&bridge)?.is_some();
        if !cfg!(windows) && dest.try_exists()? {
            for entry in fs::read_dir(dest)? {
                let name = entry?.file_name();
                ensure!(
                    !name.to_string_lossy().starts_with("libnvidia-ngx-dlss.so")
                        || name == SR.name(),
                    "Another DLSS runtime is present. Back up your dlss folder before using setup."
                );
            }
        }
        let receipt = dest.join(RECEIPT);
        match (present, inspect(&receipt)?) {
            (false, None) => (),
            (true, Some(m)) if m.len() <= 128 => {
                // A local receipt detects accidental changes only; never load this library here.
                let hash = fs::read_to_string(receipt)?;
                ensure!(matched(&bridge, hash.trim())?, "Your DLSS adapter changed. Retry setup.");
                if neural {
                    ensure!(has(&fs::read(&bridge)?, "NR create"),
                        "Your adapter is for Super Resolution only. Back up dlss outside the game, then choose Neural Rendering first.");
                }
            }
            _ => bail!("Found a manual or incomplete DLSS setup. Normal play keeps it. To start fresh, move dlss outside the game first."),
        }
        let (name, hash) = if neural {
            (NR_DLL, NR_HASH)
        } else {
            (SR.name(), SR.2)
        };
        let runtime = !matched(&dest.join(name), hash)?;
        if !runtime {
            platform::verify_runtime(dest, name)?;
        }
        Ok(Self {
            build: !present,
            runtime,
            license: !matched(&dest.join(SR_NOTICE), LICENSE.2)?,
            nr_license: neural && !matched(&dest.join(NR_NOTICE), NR_LICENSE)?,
            neural,
        })
    }

    fn done(&self) -> bool {
        !self.build && !self.runtime && !self.license && !self.nr_license
    }
    fn archive(&self) -> bool {
        self.neural && (self.build || self.runtime || self.nr_license)
    }
    fn disclosure(&self) -> String {
        let size = if self.archive() {
            351
        } else if self.runtime {
            57
        } else {
            0
        } + if !self.build {
            0
        } else if cfg!(windows) {
            7
        } else {
            4
        };
        let work = if self.build {
            "Build adapter here. No system install."
        } else {
            "Keep your existing adapter."
        };
        let notice = if self.neural {
            "DLSS and experimental NR licences in dlss."
        } else {
            "NVIDIA licence: dlss/LICENSE-DLSS.txt"
        };
        format!("{}\n{work}\nNVIDIA / GitHub see your IP. No files uploaded.\n{notice}\nPersonal use only. Close the game first.",
            if size == 0 { "Licence only (under 1 MiB)".into() } else { format!("About {size} MiB from official sources") })
    }
}

struct Work(PathBuf);
impl Work {
    fn new(lock: &InstallLock, id: Identity) -> Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let path =
            update::checked_path(lock.root(), &format!("{}/dlss-{nonce}", update::META), id)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        // Only our fresh staging tree. Never remove a player's dlss folder.
        if update::checked_download_path(&self.0.join(BRIDGE)).is_ok() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

struct Transfer {
    client: reqwest::Client,
    cancel: Arc<AtomicBool>,
}
impl Transfer {
    fn new() -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(35))
                .timeout(Duration::from_secs(900))
                .build()?,
            cancel: Arc::new(AtomicBool::new(false)),
        })
    }
    fn status(&self, detail: &str) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Setup cancelled");
        ui::optional_progress("Preparing NVIDIA graphics", detail, &self.cancel)
    }
    async fn get(&self, asset: &Asset, path: &Path, limit: u64) -> Result<()> {
        self.status(&format!("Downloading {}", asset.name()))?;
        let url = format!("{}{}", asset.0, asset.1);
        let mut response = self
            .client
            .get(url)
            .send()
            .await
            .context("Could not reach the download service. Check your connection and retry.")?
            .error_for_status()?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Unexpected download response"
        );
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = fs::File::create_new(path)?;
        let mut hash = Sha256::new();
        let mut received = 0u64;
        while let Some(chunk) = response.chunk().await? {
            let prev = received;
            received += chunk.len() as u64;
            ensure!(received <= limit, "Download larger than expected");
            if received / MIB != prev / MIB {
                self.status(&format!(
                    "{}\n{} downloaded",
                    asset.name(),
                    ui::human(received)
                ))?;
            }
            file.write_all(&chunk)?;
            hash.update(&chunk);
        }
        file.sync_all()?;
        ensure!(
            hex::encode(hash.finalize()) == asset.2,
            "Download verification failed for {}. Retry later.",
            asset.name()
        );
        Ok(())
    }
}

// Hard links never replace a file. Commit the loadable adapter last. On failure undo only
// files published by this invocation which still match their staged bytes.
fn publish(stage: &Path, dest: &Path, names: &[&str]) -> Result<()> {
    let created = !dest.try_exists()?;
    if created {
        fs::create_dir(dest)?;
    }
    let mut added = Vec::new();
    let result = (|| -> Result<()> {
        for name in names {
            let target = dest.join(name);
            ensure!(
                inspect(&target)?.is_none(),
                "Your dlss files changed during setup. Please retry."
            );
            let source = stage.join(name);
            let hash = digest(&source)?;
            fs::hard_link(source, &target).context(
                "Could not add files. Use a writable local drive that supports hard links.",
            )?;
            added.push((target, hash));
        }
        Ok(())
    })();
    if result.is_err() {
        for (file, hash) in added.into_iter().rev() {
            if matched(&file, &hash).unwrap_or(false) {
                let _ = fs::remove_file(file);
            }
        }
        if created {
            let _ = fs::remove_dir(dest);
        }
    }
    result
}

async fn install(lock: &InstallLock, id: Identity, plan: &Plan, transfer: &Transfer) -> Result<()> {
    let work = Work::new(lock, id)?;
    let dir = &work.0;
    let dest = lock.root().join("dlss");
    let mut files = Vec::new();
    if plan.license {
        transfer.get(&LICENSE, &dir.join(SR_NOTICE), MIB).await?;
        files.push(SR_NOTICE);
    }
    if plan.archive() {
        transfer.get(&NR, &dir.join("nr.7z"), 352 * MIB).await?;
        transfer.status("Checking the Neural Rendering package")?;
        platform::extract_nr(dir)?;
        ensure!(
            matched(&dir.join(NR_NOTICE), NR_LICENSE)? && matched(&dir.join(NR_DLL), NR_HASH)?,
            "Incomplete NR package"
        );
        if plan.nr_license {
            files.push(NR_NOTICE);
        }
    }
    if plan.build {
        transfer
            .get(&VULKAN, &dir.join("headers.tar.gz"), 4 * MIB)
            .await?;
        for asset in BUILD {
            transfer.get(asset, &dir.join(asset.1), 10 * MIB).await?;
        }
        transfer.status("Building and checking your game adapter")?;
        platform::build(dir, plan.neural)?;
        let bridge = dir.join(BRIDGE);
        ensure!(
            inspect(&bridge)?.is_some(),
            "The game adapter was not built"
        );
        fs::File::create_new(dir.join(RECEIPT))?
            .write_all(format!("{}\n", digest(&bridge)?).as_bytes())?;
    }
    if plan.runtime {
        let name = if plan.neural {
            NR_DLL
        } else {
            transfer.get(&SR, &dir.join(SR.name()), 70 * MIB).await?;
            SR.name()
        };
        platform::verify_runtime(dir, name)?;
        files.push(name);
    }
    if plan.build {
        files.extend([RECEIPT, BRIDGE]);
    }
    transfer.status("Checking files before installation")?;
    platform::require_closed(&update::checked_path(lock.root(), id.exec(), id)?)?;
    ensure!(
        Plan::inspect(&dest, plan.neural)? == *plan,
        "Your dlss folder changed. Please retry."
    );
    ensure!(!transfer.cancel.load(Ordering::Relaxed), "Setup cancelled");
    publish(dir, &dest, &files)
}

/// Only called from the interactive Play menu, while the game's install lock is held.
pub async fn setup(lock: &InstallLock, id: Identity) -> Result<Option<Preset>> {
    ensure!(
        cfg!(all(
            target_arch = "x86_64",
            any(windows, target_os = "linux")
        )),
        "Setup needs Windows or Linux x64."
    );
    ensure!(!platform::proton(), "Proton is unverified. Use the native Linux launcher for Quality and DLAA. No files changed.");
    let exe = update::checked_path(lock.root(), id.exec(), id)?;
    ensure!(
        inspect(&exe)?.is_some_and(|m| m.len() <= 128 * MIB),
        "Cannot identify this game build."
    );
    let image = fs::read(&exe)?;
    let nr = capability(&image, cfg!(windows))?;
    let mut choices = vec!["Quality - more speed", "DLAA - smoother edges"];
    if nr {
        choices.push("Neural Rendering - experimental");
    }
    let fallback = choices.len();
    choices.extend(["Play without DLSS (OpenGL)", "Back"]);
    let note = if nr {
        "NR needs a supported RTX card and driver."
    } else if cfg!(windows) {
        "No Neural Rendering in this game build."
    } else {
        "Neural Rendering requires Windows."
    };
    let Some(index) = ui::menu(
        "NVIDIA graphics",
        "",
        &format!("{}\n{note}", platform::gpu_hint()),
        &choices,
        0,
    )?
    else {
        return Ok(None);
    };
    let preset = match index {
        0 => Preset::Quality,
        1 => Preset::Dlaa,
        2 if nr => Preset::Neural,
        n if n == fallback => {
            let msaa = forgotten_msaa(lock.root(), id);
            let back = msaa.map_or(String::new(), |n| {
                format!("Turns {n}x anti-aliasing back on.\n")
            });
            let answer = ui::menu(
                "Switch to OpenGL?",
                "",
                &format!("Turns off DLSS. Keeps your downloaded files.\n{back}The game may save these settings."),
                &["Play without DLSS", "Back"],
                0,
            )?;
            return Ok((answer == Some(0)).then_some(Preset::OpenGl(msaa)));
        }
        _ => return Ok(None),
    };
    let neural = preset == Preset::Neural;
    let dest = lock.root().join("dlss");
    let plan = Plan::inspect(&dest, neural)?;
    if !plan.done() {
        platform::preflight(plan.build, plan.archive())?;
        platform::require_closed(&exe)?;
        if !ui::optional_consent(
            if neural {
                "Install experimental Neural Rendering?"
            } else {
                "Install Quality and DLAA?"
            },
            &plan.disclosure(),
        )? {
            return Ok(None);
        }
        let transfer = Transfer::new()?;
        let cancelled = async {
            while !transfer.cancel.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            result = install(lock, id, &plan, &transfer) => result?,
            _ = cancelled => return Ok(None),
        }
        ensure!(
            Plan::inspect(&dest, neural)?.done(),
            "Setup incomplete. Run it again to check your files."
        );
    }
    let check = if has(&image, "vk_dlss_status") {
        "Load a map and check Graphics for Active."
    } else {
        "Load a map and check the console for [DLSS SR]."
    };
    let play = match preset {
        Preset::Quality => "Play with Quality",
        Preset::Dlaa => "Play with DLAA",
        Preset::Neural => "Play with NR (Subtle)",
        Preset::OpenGl(_) => unreachable!(),
    };
    let detail = format!("Files installed. {check}\nPlay switches to Vulkan and turns MSAA off.\nThe game may save these settings.");
    let chosen = ui::menu(
        "NVIDIA graphics",
        "",
        &detail,
        &[play, "Back without changing settings"],
        0,
    )? == Some(0);
    if chosen {
        remember_msaa(lock.root(), id);
    }
    Ok(chosen.then_some(preset))
}
