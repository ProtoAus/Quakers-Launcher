//! Personal DLSS setup, deliberately separate from the signed game feed. The player must
//! ask for it on the Play screen. No server-supplied install paths, commands or code URLs.
//! It only puts files in place: DLSS is turned on and off in the game's own settings.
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

struct Asset(&'static str, &'static str, &'static str);
impl Asset {
    fn name(&self) -> &'static str {
        self.1.rsplit('/').next().unwrap()
    }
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
    /// Everything Neural Rendering needs, from nothing.
    #[cfg(test)]
    const NEURAL: Self = Self {
        build: true,
        runtime: true,
        license: true,
        nr_license: true,
        neural: true,
    };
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
                        "Neural Rendering needs a new adapter: move the dlss folder out of the game folder, then come back here.");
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
    fn size(&self) -> String {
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
        if size == 0 {
            "under 1 MiB".into()
        } else {
            format!("{size} MiB")
        }
    }
    fn disclosure(&self) -> String {
        let mut text = format!(
            "{} from NVIDIA and GitHub, who see your IP.\nNothing is uploaded. Saved in the dlss folder.",
            self.size()
        );
        if self.build {
            text += "\nOne small part is built on this PC.";
        }
        text += if self.neural {
            "\nLicences: dlss/LICENSE-DLSS.txt and LICENSE-NR.txt"
        } else {
            "\nNVIDIA's licence: dlss/LICENSE-DLSS.txt"
        };
        text + "\nFor personal use only. Close the game first."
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
        ui::optional_progress("Downloading NVIDIA DLSS", detail, &self.cancel)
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
        transfer.status("Building the part that connects DLSS to the game")?;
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

const ABOUT: &str = "The game draws a smaller picture and your RTX card\nenlarges it: more FPS, nearly the same look.\nThis only downloads the files.\nYou turn it on in the game's settings.";
const TURN_ON: &str = "Turn it on in the game, in Settings, Graphics:\nRenderer: Vulkan, then Restart video";
const SR_ON: &str = "\nNVIDIA DLSS: On\nRender scale: lower gives more FPS";
const NR_ON: &str = "\nDLSS 5 NR: Subtle, Medium or Full";

/// The page's title, text and downloads (label, Neural Rendering) for what is installed.
/// `nr`: None where this game or system has no Neural Rendering, an error where the files here have none.
fn page(sr: &Plan, nr: Option<&Result<Plan>>, card: Option<&str>) -> (&'static str, String, Vec<(String, bool)>) {
    let mut downloads = Vec::new();
    if !sr.done() {
        downloads.push((format!("Download DLSS ({})", sr.size()), false));
    }
    if let Some(plan) = nr.and_then(|nr| nr.as_ref().ok()).filter(|plan| !plan.done()) {
        downloads.push((
            format!("Download Neural Rendering ({}, experimental)", plan.size()),
            true,
        ));
    }
    let nr_ready = nr.is_some_and(|nr| nr.as_ref().is_ok_and(Plan::done));
    if sr.done() || nr_ready {
        let title = if sr.done() {
            "NVIDIA DLSS is installed"
        } else {
            "Neural Rendering is installed"
        };
        let mut text = TURN_ON.to_owned();
        if sr.done() {
            text += SR_ON;
        }
        if nr_ready {
            text += NR_ON;
        }
        if let Some(Err(error)) = nr {
            text += &format!("\n{error:#}");
        }
        return (title, text, downloads);
    }
    let card = card.map_or("DLSS needs an NVIDIA RTX card.".into(), |name| {
        format!("Your card: {name}")
    });
    let first = if downloads.len() > 1 {
        "\nWant both? Download Neural Rendering first."
    } else {
        ""
    };
    let mut text = format!("{ABOUT}\n{card}{first}");
    if let Some(Err(error)) = nr {
        text += &format!("\n{error:#}");
    }
    ("NVIDIA DLSS", text, downloads)
}

/// Only called from the interactive Play menu, while the game's install lock is held.
pub async fn setup(lock: &InstallLock, id: Identity) -> Result<()> {
    ensure!(
        cfg!(all(
            target_arch = "x86_64",
            any(windows, target_os = "linux")
        )),
        "Setup needs Windows or Linux x64."
    );
    ensure!(!platform::proton(), "This does not work through Proton. Use the Linux version of this launcher. No files changed.");
    let exe = update::checked_path(lock.root(), id.exec(), id)?;
    ensure!(
        inspect(&exe)?.is_some_and(|m| m.len() <= 128 * MIB),
        "Cannot identify this game build."
    );
    let has_nr = capability(&fs::read(&exe)?, cfg!(windows))?;
    let card = platform::gpu();
    let dest = lock.root().join("dlss");
    loop {
        let sr = Plan::inspect(&dest, false)?;
        // An adapter built for DLSS alone is an error here.
        let nr = has_nr.then(|| Plan::inspect(&dest, true));
        let (title, detail, downloads) = page(&sr, nr.as_ref(), card.as_deref());
        let labels: Vec<_> = downloads
            .iter()
            .map(|(label, _)| label.as_str())
            .chain(["Back"])
            .collect();
        let choice = ui::menu(title, "", &detail, &labels, 0)?;
        let Some(&(_, neural)) = choice.and_then(|index| downloads.get(index)) else {
            return Ok(());
        };
        let plan = Plan::inspect(&dest, neural)?;
        platform::preflight(plan.build, plan.archive())?;
        platform::require_closed(&exe)?;
        if !ui::optional_consent(
            if neural {
                "Download experimental Neural Rendering?"
            } else {
                "Download NVIDIA DLSS?"
            },
            &plan.disclosure(),
        )? {
            continue;
        }
        let transfer = Transfer::new()?;
        let cancelled = async {
            while !transfer.cancel.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            result = install(lock, id, &plan, &transfer) => result?,
            _ = cancelled => continue,
        }
        ensure!(
            Plan::inspect(&dest, neural)?.done(),
            "The download is incomplete. Try again to check your files."
        );
    }
}
