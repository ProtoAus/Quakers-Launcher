//! World of Surf presentation for the signed FTESurf bootstrap: check, update, launch.
use anyhow::{ensure, Context, Result};
use clap::Parser;
use quakers_launcher::{
    download, ftesurf_dlss as dlss, ftesurf_folder as folder, ftesurf_migrate as migrate,
    ftesurf_ui as ui, ftesurf_update as u, ftesurf_update::Identity,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "World of Surf",
    about = "World of Surf Launcher. Update, verify, then play. Settings and mounted games are never updated."
)]
struct Args {
    /// Render sample logo/progress only; no network, install writes or game launch.
    #[arg(long)]
    ui_preview: bool,
    /// Animate the centered logo with sample data only; Enter or Esc closes the preview.
    #[arg(long, conflicts_with = "ui_preview")]
    ui_demo: bool,
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Consent once without the interactive first-run question (automation/installers).
    #[arg(long)]
    yes: bool,
    /// Enable automatic checks again after choosing offline mode.
    #[arg(long)]
    enable_updates: bool,
    /// Skip this update check and play the existing installation.
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    no_launch: bool,
    /// In-game handoff: wait briefly for the exiting game to release its install lock.
    #[arg(long)]
    wait_for_game: bool,
    /// Checks always hash every managed file; retained as an explicit repair entry point.
    #[arg(long)]
    verify: bool,
    #[arg(long)]
    dry_run: bool,
    /// Default: the install identity's feed.
    #[arg(long)]
    manifest_url: Option<String>,
    /// Harness only: the worldofsurf feed a legacy install may move to. With --manifest-url and
    /// without this, no move is offered.
    #[arg(long, hide = true)]
    move_manifest_url: Option<String>,
    /// Harness only: allow HTTP to localhost. Signatures are still mandatory.
    #[arg(long)]
    allow_insecure: bool,
    #[arg(last = true)]
    game_args: Vec<String>,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    if args.ui_preview {
        print!("{}", ui::preview());
        return;
    }
    if args.ui_demo {
        if let Err(e) = ui::demo() {
            eprintln!("World of Surf preview: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let screen = match ui::Session::begin() {
        Ok(screen) => screen,
        Err(e) => {
            eprintln!("World of Surf display: {e:#}");
            std::process::exit(1);
        }
    };
    let result = run(&args).await;
    if let Err(e) = &result {
        if screen.is_some() && !args.no_launch && !args.yes {
            // Path prettification is display-only; checked filesystem paths are untouched.
            let detail = format!("{e:#}").replace("\\\\?\\", "");
            let _ = ui::dismiss("Unable to continue", &detail);
        }
    }
    drop(screen);
    if let Err(e) = result {
        eprintln!("World of Surf: {e:#}\nThe launcher did not complete. Close the game and retry; partial updates are resumed, never launched.");
        std::process::exit(1);
    }
}

/// P2558: the feed is ~280 KB and grows every release. The old 8 s limit on the whole request
/// cut slow or distant connections off mid-body, which reqwest reports only as "error decoding
/// response body" (players saw "Update service unavailable"). An attempt now fails when nothing
/// arrives for `stall` or the whole takes `total`. Only a server that answered is retried (its
/// body broke off, or 5xx/408/429): no answer at all (offline, a dead link) still falls back to
/// offline play within `headers`, as quickly as before. Esc cancels at once.
#[derive(Clone, Copy)]
struct Limits {
    /// The whole request, body included.
    total: Duration,
    /// Until the response headers.
    headers: Duration,
    /// Between body chunks.
    stall: Duration,
    /// Before attempt n+1: n times this.
    backoff: Duration,
}
const FEED: Limits = Limits {
    total: Duration::from_secs(90),
    headers: Duration::from_secs(30),
    stall: Duration::from_secs(20),
    backoff: Duration::from_secs(2),
};
const FEED_ATTEMPTS: u32 = 3;

#[derive(Debug)]
struct Stalled(Duration);
impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no data for {} s", self.0.as_secs())
    }
}
impl std::error::Error for Stalled {}

fn reqwest_errors(e: &anyhow::Error) -> impl Iterator<Item = &reqwest::Error> {
    e.chain().filter_map(|c| c.downcast_ref::<reqwest::Error>())
}

/// One attempt's failure, and whether another attempt could read the feed.
struct Failure {
    error: anyhow::Error,
    retry: bool,
}
fn failed(error: impl Into<anyhow::Error>, retry: bool) -> Failure {
    Failure { error: error.into(), retry }
}

/// Resolves once the player pressed Esc (never in a plain-text run).
async fn cancel_pressed() {
    while !ui::cancelled() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What the player reads when the feed cannot be read: the cause in words, then the details.
fn explain(e: &anyhow::Error, host: &str) -> String {
    let why = if e.chain().any(|c| c.is::<Stalled>()) || reqwest_errors(e).any(|r| r.is_timeout())
    {
        format!("{host} is answering too slowly from here")
    } else if reqwest_errors(e).any(|r| r.is_connect()) {
        format!("could not connect to {host}")
    } else if let Some(s) = reqwest_errors(e).find_map(|r| r.status()) {
        format!("{host} answered HTTP {}", s.as_u16())
    } else if reqwest_errors(e).next().is_some() {
        format!("the connection to {host} broke off")
    } else {
        format!("{host} sent something unexpected")
    };
    format!("{why} ({e:#})")
}

async fn fetch_once(
    client: &reqwest::Client,
    url: reqwest::Url,
    limits: Limits,
    mut progress: impl FnMut(u64, Option<u64>),
) -> std::result::Result<String, Failure> {
    let send = client
        .get(url)
        .timeout(limits.total)
        .header("Cache-Control", "no-cache")
        .send();
    // No answer (DNS, connect, TLS, no headers): not retried, so offline play starts soon.
    let r = match tokio::time::timeout(limits.headers, send).await {
        Err(_) => return Err(failed(Stalled(limits.headers), false)),
        Ok(Err(e)) => return Err(failed(e, false)),
        Ok(Ok(r)) => r,
    };
    let status = r.status();
    let mut r = r.error_for_status().map_err(|e| {
        failed(e, status.is_server_error() || matches!(status.as_u16(), 408 | 429))
    })?;
    let total = r.content_length();
    if total.is_some_and(|n| n > u::MAX_FEED as u64) {
        return Err(failed(anyhow::anyhow!("manifest too large"), false));
    }
    let mut bytes = Vec::new();
    loop {
        // The server answered: a body that stalls or breaks off is worth another attempt.
        let chunk = match tokio::time::timeout(limits.stall, r.chunk()).await {
            Err(_) => return Err(failed(Stalled(limits.stall), true)),
            Ok(Err(e)) => return Err(failed(e, true)),
            Ok(Ok(None)) => break,
            Ok(Ok(Some(chunk))) => chunk,
        };
        if bytes.len() + chunk.len() > u::MAX_FEED {
            return Err(failed(anyhow::anyhow!("manifest too large"), false));
        }
        bytes.extend_from_slice(&chunk);
        progress(bytes.len() as u64, total);
    }
    String::from_utf8(bytes)
        .map_err(|e| failed(anyhow::Error::new(e).context("manifest is not UTF-8"), false))
}

/// Reads a signed feed's bytes (verification is the caller's), retrying network failures.
async fn fetch(client: &reqwest::Client, args: &Args, url: &str, attempts: u32) -> Result<String> {
    fetch_with(client, args.allow_insecure, url, attempts, FEED).await
}

async fn fetch_with(
    client: &reqwest::Client,
    allow_insecure: bool,
    url: &str,
    attempts: u32,
    limits: Limits,
) -> Result<String> {
    let url = reqwest::Url::parse(url)?;
    ensure!(
        url.scheme() == "https"
            || (allow_insecure
                && url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
        "manifest must use HTTPS (test HTTP is loopback only)"
    );
    let host = url.host_str().unwrap_or("the update server").to_string();
    let mut attempt = 1;
    loop {
        let started = Instant::now();
        let mut shown = started;
        let once = fetch_once(client, url.clone(), limits, |got, total| {
            // A fast connection never sees this; a slow one sees that it is moving.
            if shown.elapsed() >= Duration::from_millis(500) {
                shown = Instant::now();
                let _ = ui::message(
                    "Checking for updates\u{2026}",
                    &format!(
                        "Reading the release list from {host}: {}{}",
                        ui::human(got),
                        total.map_or(String::new(), |t| format!(" of {}", ui::human(t)))
                    ),
                );
            }
        });
        let result = tokio::select! {
            r = once => r,
            () = cancel_pressed() => anyhow::bail!("launcher cancelled"),
        };
        match result {
            Ok(text) => return Ok(text),
            Err(f) if f.retry && attempt < attempts => {
                ui::message(
                    "Checking for updates\u{2026}",
                    &format!(
                        "{}.\nTrying again ({} of {attempts})\u{2026}",
                        explain(&f.error, &host),
                        attempt + 1
                    ),
                )?;
                tokio::select! {
                    () = tokio::time::sleep(limits.backoff * attempt) => (),
                    () = cancel_pressed() => anyhow::bail!("launcher cancelled"),
                }
                attempt += 1;
            }
            Err(f) if attempt > 1 => return Err(f.error.context(format!("{attempt} attempts"))),
            Err(f) => return Err(f.error),
        }
    }
}

/// P2558: the folder the launcher works in, and what the player said about it.
struct Pick {
    root: PathBuf,
    /// The player chose to install into a folder with no install: the first-run download
    /// question ("Download World of Surf?") was answered by that choice.
    approved: bool,
    /// The folder came from the question, so it is remembered and given a launcher.
    asked: bool,
}

/// P2558: --dir, an automated start and a launcher that sits in an install use the launcher's
/// folder, as always. Otherwise the player sees where the game would go (the remembered install,
/// else the launcher's folder) and may choose another. None: cancelled.
fn pick_root(a: &Args) -> Result<Option<Pick>> {
    let here = std::env::current_exe()?
        .parent()
        .context("launcher location")?
        .to_path_buf();
    if let Some(dir) = &a.dir {
        return Ok(Some(Pick { root: dir.clone(), approved: false, asked: false }));
    }
    if a.yes || a.wait_for_game || !ui::interactive(false) || folder::is_install(&here)? {
        return Ok(Some(Pick { root: here, approved: false, asked: false }));
    }
    let config = folder::config_dir();
    let remembered = folder::remembered(config.as_deref());
    if a.offline || a.dry_run {
        // Nothing would be installed: play or check the remembered install, else as before.
        return Ok(Some(Pick { root: remembered.unwrap_or(here), approved: false, asked: false }));
    }
    let mut proposal = remembered.unwrap_or_else(|| here.clone());
    let mut problem = String::new();
    const OTHER: &str = "Choose another folder\u{2026}";
    loop {
        let shown = folder::show(&proposal);
        ui::update_info(|i| {
            i.folder = shown.clone();
            i.installed.clear();
            i.latest.clear();
        });
        let kind = folder::kind(&proposal);
        if !matches!(kind, Ok(folder::Kind::Install)) {
            if let Some(install) = folder::enclosing_install(&proposal) {
                // A second install inside the first (its game data, say) is never offered.
                problem = format!("{shown} is inside this install; use it, or choose a folder outside it.");
                proposal = install;
                continue;
            }
        }
        let (title, note, first) = match &kind {
            Ok(folder::Kind::Install) => (
                "World of Surf is installed here",
                "Checks for updates and plays this install.".to_string(),
                "Use this install",
            ),
            Ok(folder::Kind::Missing) => (
                "Install World of Surf here?",
                "The folder will be created.".to_string(),
                "Install here",
            ),
            Ok(folder::Kind::Empty) => ("Install World of Surf here?", String::new(), "Install here"),
            Ok(folder::Kind::Other(_)) => (
                "Install World of Surf here?",
                "This folder already holds other files; the game's files go beside them. Choose an empty folder to keep them apart.".to_string(),
                "Install here",
            ),
            Err(e) => ("Choose a folder for World of Surf", format!("{e:#}"), ""),
        };
        let fresh = !matches!(kind, Ok(folder::Kind::Install));
        // Most important first: a short terminal cuts the end. Installing here is consent to
        // the downloads, so their privacy note comes before the folder's own note.
        let privacy = if fresh {
            "Automatic updates; services see your IP.\nproto.bar / dl.proto.bar \u{b7} no files uploaded."
        } else {
            ""
        };
        let detail = [problem.as_str(), privacy, note.as_str()]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let mut options = Vec::new();
        if !first.is_empty() {
            options.push(first);
        }
        options.extend([OTHER, "Cancel"]);
        match ui::menu(title, &shown, &detail, &options, 0)?.map(|i| options[i]) {
            Some(OTHER) => {
                let Some(text) = ui::input(
                    "Where should World of Surf go?",
                    "Type or paste a full folder path. A folder that does not exist yet is created.",
                    &shown,
                )?
                else {
                    continue;
                };
                match folder::parse(&text, folder::home_dir().as_deref()) {
                    Ok(p) => {
                        proposal = p;
                        problem.clear();
                    }
                    Err(e) => problem = format!("{e:#}"),
                }
            }
            Some(choice) if choice == first => {
                // The install's own path rules (no linked folders) refuse here, not after.
                let usable = u::checked_path(&proposal, u::LOCK_PATH, u::FRESH_INSTALL)
                    .and_then(|_| if fresh { folder::prepare(&proposal) } else { Ok(()) });
                match usable {
                    Ok(()) => {
                        return Ok(Some(Pick { root: proposal, approved: fresh, asked: true }))
                    }
                    Err(e) => problem = format!("This folder cannot be used: {e:#}"),
                }
            }
            _ => return Ok(None),
        }
    }
}

/// Downloads into staging what is not already there under its signed hash (a staged move, an
/// interrupted run); recover() checks every staged file again before installing it. Returns
/// the failed downloads.
async fn stage(
    client: &reqwest::Client,
    m: &quakers_launcher::manifest::Manifest,
    staging: &std::path::Path,
    jobs: &[quakers_launcher::manifest::FileEntry],
    id: Identity,
    from: &str,
) -> Result<Vec<(String, String)>> {
    let mut fetch = Vec::new();
    for j in jobs {
        if !u::matches(staging, j, id).await? {
            fetch.push(j.clone());
        }
    }
    if fetch.is_empty() {
        return Ok(Vec::new());
    }
    let total_bytes = fetch.iter().map(|f| f.size).sum();
    let outcome = download::download_all_ftesurf_with_ui(
        client.clone(),
        m.mirrors.clone(),
        m.hash_algo.clone(),
        staging.to_path_buf(),
        fetch,
        total_bytes,
        4,
        id,
        quakers_launcher::ui::Header {
            system: String::new(),
            platform: quakers_launcher::manifest::platform_key().into(),
            release: m.version.clone(),
            mirror: m.mirrors.join(" · "),
            from: from.into(),
        },
    )
    .await?;
    Ok(outcome.failed)
}

/// P1593 stage 2: everything that can fail without moving anything goes first: the move's
/// preconditions, the worldofsurf feed's download into staging, its default.fmf. Then the move.
async fn stage_move(
    client: &reqwest::Client,
    lock: &u::InstallLock,
    envelope: &str,
    m: &quakers_launcher::manifest::Manifest,
    allow_insecure: bool,
) -> Result<()> {
    let root = lock.root();
    migrate::check_start(root)?;
    let old = u::load_state(root, Identity::Legacy)?;
    let jobs = migrate::plan_moved(m, root, &old).await?;
    let staging = u::checked_path(root, ".ftesurf-updater/download", Identity::WorldOfSurf)?;
    let failed = stage(
        client,
        m,
        &staging,
        &jobs,
        Identity::WorldOfSurf,
        &old.version,
    )
    .await?;
    ensure!(failed.is_empty(), "download failed: {failed:?}");
    migrate::check_feed(root, &staging, m, &jobs).await?;
    ui::message(
        "Moving to World of Surf\u{2026}",
        "ftesurf/ \u{2192} worldofsurf/",
    )?;
    migrate::start(lock, envelope, u::PUBLIC_KEY, allow_insecure)
}

/// The update after its download question: stage (downloading only with a client), install
/// (P1593: the move's cfg step first), verify, finish a move, record the identity.
#[allow(clippy::too_many_arguments)]
async fn install_feed(
    lock: &u::InstallLock,
    client: Option<&reqwest::Client>,
    allow_insecure: bool,
    envelope: &str,
    m: &quakers_launcher::manifest::Manifest,
    old: quakers_launcher::state::State,
    jobs: &[quakers_launcher::manifest::FileEntry],
    id: Identity,
    moving: bool,
) -> Result<()> {
    let root = lock.root();
    let staging = u::checked_path(root, ".ftesurf-updater/download", id)?;
    if !jobs.is_empty() {
        let failed = match client {
            Some(client) => stage(client, m, &staging, jobs, id, &old.version).await?,
            None => {
                let mut missing = Vec::new();
                for j in jobs {
                    if !u::matches(&staging, j, id).await? {
                        missing.push((j.path.clone(), "not staged; updates are off".into()));
                    }
                }
                missing
            }
        };
        ensure!(
            failed.is_empty(),
            "download failed: {:?}; {}",
            failed,
            if moving {
                "the move to World of Surf finishes at the next start; the game cannot start until then"
            } else {
                "existing installation was not changed"
            }
        );
        ui::message("Installing World of Surf…", "Downloads verified.")?;
        if moving {
            migrate::before_install(lock, &staging, m, jobs).await?;
        }
        u::begin(root, envelope, jobs, id)?;
        u::recover(root, allow_insecure, id).await?;
    } else {
        if moving {
            migrate::before_install(lock, &staging, m, jobs).await?;
        }
        // Adopt only after bytes AND executable permissions are ready.
        u::prepare_install(root, m, id).await?;
        let mut st = old;
        for f in m.files_for_platform() {
            if u::matches(root, f, id).await? {
                st.files.insert(f.path.clone(), f.hash.clone());
            }
        }
        st.version = m.version.clone();
        u::write_meta(root, "state.json", &serde_json::to_vec_pretty(&st)?, id)?;
        u::write_meta(root, "installed.json", envelope.as_bytes(), id)?;
    }
    u::check_complete(root, m, id).await?;
    if moving {
        finish_move(lock, m).await?;
    }
    u::establish_identity(root, id) // P1593: the first verified install records it
}

/// P1593: a ftesurf/ that came back after the move may hold the player's last settings (an
/// exiting engine saves its cfg after releasing the lock); said every start until it is gone.
/// Best effort: an unreadable folder is named, never fatal (finish() still refuses on it).
fn report_leftovers(root: &std::path::Path) -> Result<()> {
    let found = match migrate::legacy_leftovers(root) {
        Ok(left) if left.is_empty() => return Ok(()),
        Ok(left) => format!("It holds {}.", left.join(", ")),
        Err(e) => format!("{e:#}."),
    };
    ui::message(
        "ftesurf/ came back after the move to World of Surf.",
        &format!("{found} Move anything you want to keep into worldofsurf/, then delete ftesurf/."),
    )
}

/// The install verified, so a failed clean-up (the old exe in use) only waits for the next start.
async fn finish_move(
    lock: &u::InstallLock,
    m: &quakers_launcher::manifest::Manifest,
) -> Result<()> {
    match migrate::finish(lock, m).await {
        Ok(()) => ui::message("Moved to World of Surf.", "ftesurf/ is now worldofsurf/."),
        Err(e) => ui::message(
            "The move to World of Surf has its clean-up left; the launcher tries it again every start.",
            &format!("{e:#}"),
        ),
    }
}

async fn run(a: &Args) -> Result<()> {
    u::checked_game_args(&a.game_args)?;
    ui::welcome()?;
    // P2558: the folder is chosen before anything (even the lock) is written in it.
    let Some(pick) = pick_root(a)? else {
        ui::message("Cancelled. Nothing was installed.", "")?;
        return Ok(());
    };
    let root = pick.root.clone();
    ensure!(root.is_dir(), "install directory is missing");
    // P1593: the install's identity decides which feed, exe and gamedir every check below accepts.
    let mut id = u::install_identity(&root)?;
    // Check the root before canonicalizing (which would hide a junction).
    u::checked_path(&root, ".ftesurf-updater/install.lock", id)?;
    let root = root.canonicalize()?;
    let mut attempts = 0;
    let lock = loop {
        match u::InstallLock::try_acquire(&root, id) {
            Ok(lock) => break lock,
            Err(_) if a.wait_for_game && attempts < 200 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => {
                return Err(e)
                    .context("FTESurf or another updater is running; close it before updating")
            }
        }
    };
    ensure!(
        u::install_identity(&root)? == id,
        "the install's game folder changed while waiting for its lock; start the launcher again"
    );
    if pick.asked && !a.dry_run {
        // Best effort: neither stops an install or a game.
        let _ = folder::remember(folder::config_dir().as_deref(), &root);
        if let Err(e) = folder::place_launcher(&root, &std::env::current_exe()?) {
            ui::message(
                "Could not put a launcher copy in the game folder; the game still installs.",
                &format!("{e:#}"),
            )?;
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
    }
    let have = u::load_state(&root, id)
        .map(|s| s.version)
        .unwrap_or_default();
    ui::update_info(|i| {
        i.folder = folder::show(&root);
        i.installed = if have.is_empty() { "none".into() } else { have.clone() };
        i.latest.clear();
    });
    // A source checkout must never be repaired back to the public release.
    let development = root.join(".git").try_exists()?;
    let journal = u::checked_path(&root, migrate::JOURNAL, id)?.exists();
    ensure!(
        !development
            || (!journal && !u::checked_path(&root, ".ftesurf-updater/pending.json", id)?.exists()),
        "unfinished release update in a development checkout; resolve it before launching (no files were promoted)"
    );
    // Recovery precedes ALL launch paths, but a dry run must not commit a transaction.
    ensure!(
        !a.dry_run || !u::checked_path(&root, ".ftesurf-updater/pending.json", id)?.exists(),
        "unfinished update: dry run does not recover it; rerun --verify to finish safely"
    );
    ensure!(
        !a.dry_run || !journal,
        "unfinished move to World of Surf: a dry run does not resume it"
    );
    // P1593 stage 2: an interrupted folder move is carried forward (or refused) before anything
    // reads the install as one identity or recovers an update, but only on a start the player
    // makes: on the in-game restart (--wait-for-game) the exiting engine still saves its cfg
    // after releasing the lock (cl_main.c), so a move neither starts nor continues then.
    let mut moving = if a.wait_for_game && journal {
        ensure!(
            migrate::read_journal(&root)? == Some(migrate::Step::Marked)
                && !migrate::awaits_update(&root)?,
            "the move to World of Surf continues when you start WOS-Launcher yourself (nothing was started)"
        );
        false // installed and verified; its clean-up waits for that start
    } else {
        migrate::resume(&lock, u::PUBLIC_KEY, a.allow_insecure)?
    };
    if moving {
        id = u::install_identity(&root)?;
        ensure!(
            id == Identity::WorldOfSurf,
            "the World of Surf move left no marker"
        );
        report_leftovers(&root)?;
    }
    u::recover(&root, a.allow_insecure, id).await?;
    // P1593 stage 2: a move with only its clean-up left finishes now, from the installed release
    // (offline too), so no later feed can hold it; it is retried every start until it succeeds.
    if moving && !migrate::awaits_update(&root)? {
        match migrate::finish_installed(&lock, u::PUBLIC_KEY, a.allow_insecure).await {
            Ok(_) => ui::message("Moved to World of Surf.", "ftesurf/ is now worldofsurf/.")?,
            Err(e) => ui::message(
                "The move to World of Surf has its clean-up left; the launcher tries it again every start.",
                &format!("{e:#}"),
            )?,
        }
        moving = false;
    }
    let ingame_journal = u::checked_path(&root, ".ftesurf-updater/ingame/journal.json", id)?;
    let ingame_pending = ingame_journal.exists();
    let consent = u::checked_path(&root, ".ftesurf-updater/consent", id)?;
    let installed = u::checked_path(&root, id.exec(), id)?.is_file()
        && u::checked_path(&root, "default.fmf", id)?.is_file();
    let mut install_approved = false;
    let enabled = if development {
        ui::message(
            "Development checkout: public release updates skipped; keeping your dev build.",
            "",
        )?;
        false
    } else if pick.approved {
        // P2558: "Install here" answered the first-run download question.
        install_approved = !installed;
        if !a.dry_run {
            u::write_meta(&root, "consent", b"1\n", id)?;
        }
        true
    } else if a.yes || a.enable_updates {
        if !a.dry_run {
            u::write_meta(&root, "consent", b"1\n", id)?;
        }
        true
    } else if a.offline {
        false
    } else if consent.exists() && (installed || fs::read_to_string(&consent)?.trim() == "1") {
        fs::read_to_string(&consent)?.trim() == "1"
    } else if installed && !ui::interactive(false) && !(a.no_launch || a.verify || a.dry_run) {
        // P2713: Steam and file managers start this without a terminal, where the question below could
        // only fail unseen. As ftesurf.sh: play what is installed and leave permission unset, so the
        // game's Play online or a later start in a terminal still asks.
        ui::message("No terminal to ask about updates in: starting the installed game.", "")?;
        false
    } else {
        ensure!(
            ui::interactive(false),
            "first launch needs an interactive terminal; use --yes to enable updates or --offline to skip"
        );
        let on = ui::choose(
            if installed { "Enable automatic updates?" } else { "Download World of Surf?" },
            "Automatic updates; services see your IP.\nproto.bar / dl.proto.bar · no files uploaded.",
            false,
        )?;
        if !installed && !on {
            ui::message("Download cancelled.", "No game was started.")?;
            return Ok(());
        }
        install_approved = !installed && on;
        if !a.dry_run {
            u::write_meta(&root, "consent", if on { b"1\n" } else { b"0\n" }, id)?;
        }
        on
    };
    ensure!(!ingame_pending || (enabled && !a.offline), "unfinished in-game update: enable updates so the launcher can verify and repair the complete signed release");
    let mut launch_manifest = None;
    ui::update_info(|i| {
        i.latest = if development {
            "not checked (development checkout)".into()
        } else if !enabled || a.offline {
            "not checked (updates off)".into()
        } else {
            "checking\u{2026}".into()
        }
    });
    let client = if enabled && !a.offline {
        // P1208: say what is installed before anything is fetched.
        ui::message(
            "Checking for updates…",
            &if have.is_empty() {
                "Verifying the signed release.".to_string()
            } else {
                format!("Installed: World of Surf {have}. Verifying the signed release.")
            },
        )?;
        Some(
            reqwest::Client::builder()
                .user_agent("FTESurf-Launcher/0.1")
                // P2558: 4 s refused far or lossy links before TLS finished.
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
                .build()?,
        )
    } else {
        None
    };
    // P1593 stage 2: a legacy install moves once a signed worldofsurf feed answers. No answer,
    // or one that does not verify, keeps the legacy feed exactly as before. Never on the in-game
    // restart (see above; that run also never asks).
    if let Some(client) = client.as_ref().filter(|_| {
        !moving
            && !ingame_pending
            && !a.wait_for_game
            && (a.manifest_url.is_none() || a.move_manifest_url.is_some())
    }) {
        if migrate::eligible(&root)? {
            let url = a
                .move_manifest_url
                .as_deref()
                .unwrap_or(Identity::WorldOfSurf.feed_url());
            if let Ok(text) = fetch(client, a, url, 1).await {
                match migrate::offer(
                    &text,
                    u::PUBLIC_KEY,
                    a.allow_insecure,
                    &u::load_state(&root, id)?,
                ) {
                    Ok(m) if a.dry_run => {
                        ui::message(
                            &format!("World of Surf {} is available: ftesurf/ would move to worldofsurf/.", m.version),
                            "",
                        )?;
                        return Ok(());
                    }
                    Ok(m) => {
                        if ui::choose(
                            "Move to World of Surf?",
                            &format!(
                                "World of Surf {}  \u{b7}  ftesurf/ becomes worldofsurf/; settings, runs and maps move with it.",
                                m.version
                            ),
                            a.yes,
                        )? {
                            match stage_move(client, &lock, &text, &m, a.allow_insecure).await {
                                Ok(()) => {
                                    id = Identity::WorldOfSurf;
                                    moving = true;
                                }
                                // Nothing moved: this start stays on the legacy install.
                                Err(e) if migrate::read_journal(&root)?.is_none() => ui::message(
                                    "World of Surf is not installed yet; playing FTESurf this time.",
                                    &format!("{e:#}"),
                                )?,
                                Err(e) => return Err(e),
                            }
                        } else {
                            ui::message("Keeping FTESurf for now.", "")?;
                        }
                    }
                    Err(e) => ui::message("Staying on FTESurf updates.", &format!("{e:#}"))?,
                }
            }
        }
    }
    // P1593 stage 2: a move waiting for its update installs exactly the release it approved,
    // from staging; the network is needed only for objects staging lacks.
    if moving && migrate::awaits_update(&root)? {
        let (envelope, m) = migrate::approved_feed(&root, u::PUBLIC_KEY, a.allow_insecure)?;
        let old = u::load_state(&root, id)?;
        if !old.version.is_empty() {
            ensure!(
                u::version(&m.version)? >= u::version(&old.version)?,
                "refusing an older signed release"
            );
        }
        let (jobs, kept) = u::plan(&m, &root, &old, id).await?;
        for p in &kept {
            ui::message(&format!("Keeping your local file: {p}"), "")?;
        }
        install_feed(
            &lock,
            client.as_ref(),
            a.allow_insecure,
            &envelope,
            &m,
            old,
            &jobs,
            id,
            true,
        )
        .await?;
        ui::message(&format!("World of Surf {} is ready.", m.version), "")?;
        ui::update_info(|i| {
            i.installed = m.version.clone();
            i.latest = m.version.clone();
        });
        launch_manifest = Some(m);
    }
    if let Some(client) = client.as_ref().filter(|_| launch_manifest.is_none()) {
        let url = a.manifest_url.as_deref().unwrap_or(id.feed_url());
        match fetch(client, a, url, FEED_ATTEMPTS).await {
            Ok(envelope) => {
                // Bad signatures/formats do NOT fall back and launch as if this were a network outage.
                let m = u::decode(&envelope, u::PUBLIC_KEY, a.allow_insecure, id)?;
                ui::update_info(|i| i.latest = m.version.clone());
                let old = u::load_state(&root, id)?;
                let from = old.version.clone(); // P1208: empty for a fresh or adopted install
                let change = if from.is_empty() || from == m.version {
                    format!("World of Surf {}", m.version)
                } else {
                    format!("World of Surf {} \u{2192} {}", from, m.version)
                };
                if !old.version.is_empty() {
                    ensure!(
                        u::version(&m.version)? >= u::version(&old.version)?,
                        "refusing an older signed release"
                    );
                }
                let (jobs, kept) = u::plan(&m, &root, &old, id).await?;
                for p in &kept {
                    ui::message(&format!("Keeping your local file: {p}"), "")?;
                }
                if a.dry_run {
                    ui::message(
                        &format!("{} file(s) would update: {change}", jobs.len()),
                        "",
                    )?;
                    return Ok(());
                }
                if !jobs.is_empty()
                    && !install_approved
                    && !ui::choose(
                        if installed {
                            "Update World of Surf?"
                        } else {
                            "Download World of Surf?"
                        },
                        &format!(
                            "{change}  \u{b7}  {}",
                            ui::human(jobs.iter().map(|f| f.size).sum())
                        ),
                        a.yes,
                    )?
                {
                    ui::message("Download cancelled. No game was started.", "")?;
                    return Ok(());
                }
                let unchanged = jobs.is_empty();
                install_feed(
                    &lock,
                    Some(client),
                    a.allow_insecure,
                    &envelope,
                    &m,
                    old,
                    &jobs,
                    id,
                    false, // a move's own update ran above; its clean-up ran after recovery
                )
                .await?;
                if ingame_pending {
                    // The fetched signed feed, not untrusted old journal entries, determines
                    // every repair. Preserve the old journal only after the full set verifies.
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_nanos();
                    let saved = u::checked_path(
                        &root,
                        &format!(".ftesurf-updater/recovered-ingame-{stamp}.json"),
                        id,
                    )?;
                    fs::rename(&ingame_journal, saved)?;
                    ui::message("Recovered the interrupted in-game update.", "")?;
                }
                ui::message(
                    &if from == m.version && unchanged {
                        format!("World of Surf {} is up to date.", m.version)
                    } else if !from.is_empty() && from != m.version {
                        format!("Updated World of Surf {} \u{2192} {}.", from, m.version)
                    } else {
                        format!("World of Surf {} is ready.", m.version)
                    },
                    "",
                )?;
                ui::update_info(|i| i.installed = m.version.clone());
                launch_manifest = Some(m);
            }
            Err(e) => {
                let host = reqwest::Url::parse(url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_else(|| "the update server".into());
                let why = explain(&e, &host);
                ui::update_info(|i| i.latest = "unavailable".into());
                ensure!(!ingame_pending, "cannot repair the unfinished in-game update while the update service is unavailable: {why}");
                ui::message(
                    "Update service unavailable. Checking the installed copy for offline play\u{2026}",
                    &why,
                )?;
                let cached = u::checked_path(&root, ".ftesurf-updater/installed.json", id)?;
                ensure!(cached.is_file(), "World of Surf could not be downloaded: {why}.\nCheck your connection and start the launcher again. (An install unpacked from the 7z archive starts with --offline.)");
                let mut m = u::decode(
                    &fs::read_to_string(cached)?,
                    u::PUBLIC_KEY,
                    a.allow_insecure,
                    id,
                )?;
                u::without_absent_ext(&root, &mut m, id)?; // P1668: a plugin this install never received
                if a.dry_run {
                    u::check_complete(&root, &m, id).await?;
                } else {
                    u::prepare_install(&root, &m, id).await?;
                }
                launch_manifest = Some(m);
            }
        }
    }
    if a.dry_run || a.no_launch {
        return Ok(());
    }
    let exe = u::checked_path(&root, id.exec(), id)?;
    ensure!(
        exe.is_file() && u::checked_path(&root, "default.fmf", id)?.is_file(),
        "FTESurf is not installed here; enable updates to install it"
    );
    // Optional graphics never inherit game/update consent. Leave automation, the offline
    // switch, development checkouts and the engine's restart handoff exactly as they were.
    let play = if ui::interactive(a.yes) && !a.offline && !development && !a.wait_for_game {
        loop {
            match ui::play_menu()? {
                Some(0) => break true,
                Some(2) => {
                    if let Err(error) = dlss::setup(&lock, id).await {
                        ui::dismiss(
                            "The NVIDIA download stopped. You can still play.",
                            &format!("{error:#}"),
                        )?;
                    }
                }
                _ => break false,
            }
        }
    } else {
        ui::confirm("Play World of Surf?", a.yes)?
    };
    if !play {
        ui::message(
            "Launch cancelled. Your installation is ready for next time.",
            "",
        )?;
        return Ok(());
    }
    if let Some(m) = &launch_manifest {
        ui::message("Verifying World of Surf…", "")?;
        u::check_complete(&root, m, id).await?;
    }
    ui::message("Starting World of Surf…", "")?;
    // The engine takes this same lock BEFORE loading plugins/progs. Drop ours before spawn;
    // if another launcher wins that small gap, the engine refuses to boot, not a mixed set.
    lock.unlock()?;
    let mut game = std::process::Command::new(exe);
    game.args(["-manifest", "default.fmf"]);
    game.args(&a.game_args).current_dir(&root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // The game must not keep the launcher's console window alive.
        game.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x00000008 | 0x00000200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        game.spawn().context("could not start FTESurf")?;
    }
    #[cfg(not(windows))]
    {
        ui::hand_over();
        let status = game.status()?;
        ensure!(status.success(), "game exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const BODY_LEN: usize = 6000;

    #[derive(Clone, Copy, Debug)]
    enum Reply {
        /// The body in 10 pieces, `gap` apart.
        Trickle(Duration),
        /// Half the body, then nothing for `wait`.
        Stall(Duration),
        /// Half the body, then the connection closes.
        Cut,
        Status(u16),
        /// Reads the request, never answers.
        Silent,
    }

    /// One HTTP/1.1 server on loopback answering request n with replies[min(n, last)].
    async fn serve(replies: Vec<Reply>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/update.json", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let n = seen.fetch_add(1, Ordering::SeqCst);
                let reply = replies[n.min(replies.len() - 1)];
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let mut got = Vec::new();
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(k) => got.extend_from_slice(&buf[..k]),
                        }
                    }
                    let body = vec![b'x'; BODY_LEN];
                    if let Reply::Silent = reply {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return;
                    }
                    if let Reply::Status(code) = reply {
                        let head = format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        let _ = sock.write_all(head.as_bytes()).await;
                        return;
                    }
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {BODY_LEN}\r\nConnection: close\r\n\r\n");
                    let _ = sock.write_all(head.as_bytes()).await;
                    match reply {
                        Reply::Trickle(gap) => {
                            for piece in body.chunks(BODY_LEN / 10) {
                                tokio::time::sleep(gap).await;
                                if sock.write_all(piece).await.is_err() {
                                    return;
                                }
                                let _ = sock.flush().await;
                            }
                        }
                        Reply::Stall(wait) => {
                            let _ = sock.write_all(&body[..BODY_LEN / 2]).await;
                            let _ = sock.flush().await;
                            tokio::time::sleep(wait).await;
                        }
                        Reply::Cut => {
                            let _ = sock.write_all(&body[..BODY_LEN / 2]).await;
                            let _ = sock.flush().await;
                        }
                        Reply::Status(_) | Reply::Silent => unreachable!(),
                    }
                });
            }
        });
        (url, count)
    }

    const QUICK: Limits = Limits {
        total: Duration::from_secs(10),
        headers: Duration::from_secs(5),
        stall: Duration::from_millis(400),
        backoff: Duration::from_millis(10),
    };

    fn client() -> reqwest::Client {
        reqwest::Client::builder().build().unwrap()
    }

    #[tokio::test]
    async fn a_slow_steady_feed_is_read_whole() {
        // 2 s in all: four times the stall limit, yet no gap reaches it (the old fixed 8 s cap on
        // a 280 KB feed failed exactly this way on slow links).
        let (url, count) = serve(vec![Reply::Trickle(Duration::from_millis(200))]).await;
        let t = Instant::now();
        let text = fetch_with(&client(), true, &url, 1, QUICK).await.unwrap();
        assert_eq!(text.len(), BODY_LEN);
        assert!(t.elapsed() >= Duration::from_millis(1800));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_stall_is_named_and_retried() {
        let (url, count) = serve(vec![Reply::Stall(Duration::from_secs(3))]).await;
        let e = fetch_with(&client(), true, &url, 2, QUICK).await.unwrap_err();
        assert!(e.chain().any(|c| c.is::<Stalled>()), "{e:#}");
        assert_eq!(count.load(Ordering::SeqCst), 2);
        let why = explain(&e, "proto.bar");
        assert!(why.starts_with("proto.bar is answering too slowly"), "{why}");
        assert!(why.contains("2 attempts"), "{why}");
    }

    #[tokio::test]
    async fn a_cut_connection_is_retried_until_it_reads() {
        let (url, count) = serve(vec![Reply::Cut, Reply::Status(503), Reply::Trickle(Duration::ZERO)]).await;
        let text = fetch_with(&client(), true, &url, 3, QUICK).await.unwrap();
        assert_eq!(text.len(), BODY_LEN);
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_cut_body_is_reported_as_the_connection_breaking() {
        let (url, _) = serve(vec![Reply::Cut]).await;
        let e = fetch_with(&client(), true, &url, 1, QUICK).await.unwrap_err();
        let why = explain(&e, "proto.bar");
        assert!(why.starts_with("the connection to proto.bar broke off"), "{why}");
    }

    #[tokio::test]
    async fn a_missing_feed_is_not_retried() {
        let (url, count) = serve(vec![Reply::Status(404)]).await;
        let e = fetch_with(&client(), true, &url, 3, QUICK).await.unwrap_err();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(explain(&e, "proto.bar").starts_with("proto.bar answered HTTP 404"));
    }

    #[tokio::test]
    async fn nothing_listening_is_one_connect_failure() {
        // Port 1 (tcpmux) has no listener here; a freed ephemeral port could be reused by a
        // parallel test's server. Offline play must not wait for retries.
        let e = fetch_with(&client(), true, "http://127.0.0.1:1/update.json", 3, QUICK)
            .await
            .unwrap_err();
        assert!(!format!("{e:#}").contains("attempts"), "{e:#}");
        assert!(explain(&e, "proto.bar").starts_with("could not connect to proto.bar"));
    }

    #[tokio::test]
    async fn a_server_that_never_answers_is_not_retried() {
        let (url, count) = serve(vec![Reply::Silent]).await;
        let limits = Limits { headers: Duration::from_millis(300), ..QUICK };
        let t = Instant::now();
        let e = fetch_with(&client(), true, &url, 3, limits).await.unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(3));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(explain(&e, "proto.bar").starts_with("proto.bar is answering too slowly"));
    }

    #[tokio::test]
    async fn plain_http_needs_the_harness_flag_and_loopback() {
        let e = fetch_with(&client(), false, "http://127.0.0.1:9/update.json", 3, QUICK)
            .await
            .unwrap_err();
        assert!(format!("{e}").contains("HTTPS"));
        let e = fetch_with(&client(), true, "http://example.invalid/update.json", 3, QUICK)
            .await
            .unwrap_err();
        assert!(format!("{e}").contains("HTTPS"));
    }
}
