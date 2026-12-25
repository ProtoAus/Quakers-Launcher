# quakers launcher + distribution

A Minecraft-style launcher and content-distribution setup for playtesting **quakers** (~6.3 GB) with
~100 testers, without saturating the proto.bar Pi's 40 Mbps uplink (which also runs the live game server).

Ships **Windows x64 and Linux x64** from one manifest and one object tree.

## Code signing policy

World of Surf's Windows launcher, `WOS-Launcher.exe`, is built from this repository by GitHub Actions
(`.github/workflows/windows.yml`) and signed through SignPath Foundation: free code signing provided by
[SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
Team roles, what is signed and the privacy statement: <https://proto.bar/worldofsurf/codesigning.html>.

## How it fits together

```
  dev machine                         mirror                        tester
  -----------                         ------                        ------
  publish.py  --rclone-->  dl.proto.bar                       <-->  launcher.exe
   (manifest +              = Cloudflare edge (cache)                (Rust TUI, resumable,
    objects/)                  -> Cloudflare R2 `quakers-dl`          verify + repair)
                             $0 egress, no home uplink in the path
```

- **Content-addressed:** every shippable file is stored by its hash (`objects/<hh>/<hash>`). Unchanged
  files dedupe across releases and are cached forever; a patch uploads/downloads only what changed.
- **Manifest** (`manifests/<channel>.json`) lists every file's `path / size / hash`. The launcher diffs
  local files against it: download the missing, re-fetch the corrupt (repair).
- **One manifest covers every platform.** 4,034 files (6.27 GB) of maps/textures/models/progs are
  identical everywhere and carry no `platform` tag; only the engine set differs — 6 files / 11.4 MB
  for `win64`, 5 files / 10.5 MB for `linux64`. The launcher installs `platform == "all"` plus its
  own key, so **adding Linux cost 10.5 MB of storage and zero extra bytes for a Windows tester.**
  Entries flagged `"exec": true` get `chmod +x` on unix — without that the engine downloads
  byte-perfect and then won't start.
- **Mirrors** are tried in order per file with automatic failover, but only **one** is configured:
  `dl.proto.bar` → Cloudflare **R2**. A second entry is worth adding when a second *host* exists —
  a hostname that does not resolve is not a failover, it is a guaranteed connect timeout per file.
  **The `/objects/` Cache Rule is required, not an optimisation:** blobs are hash-named with no
  file extension, and Cloudflare's default caching is extension-driven, so without the rule every
  request comes back `cf-cache-status: DYNAMIC`.
- **Why not just put the CDN in front of the Pi?** That was the setup until 2026-07-27, when one
  tester's install saturated the home uplink. The launcher had *not* bypassed Cloudflare — every
  origin request came from a Cloudflare edge IP. But the edge cache is per-*server*, and the
  launcher runs 8 parallel workers that land on different machines in the same PoP; each missed
  and fetched from origin independently. The Pi served **6.20 GB to deliver a 5.84 GB payload**
  (2.96× re-fetch). A CDN in front of a home connection does not remove the home connection from
  the path. Enabling **Smart Tiered Cache** narrows it; moving the origin to R2 ends it.
- FTE's own connect-time downloader stays on as a last-resort safety net (see `default.fmf`).

## What ships vs. what doesn't

`publish.py` assembles a clean player install from `C:\FTEQuake` + `C:\FTEQuake\quakers`
(+ `C:\FTEQuake\_engine\linux64` for the Linux engine set):
- **Ships (4,045 files / 6.28 GB):** the texture pk3s, loose `textures/` + `models/` + `maps/`,
  gfx/sounds/particles/glsl/data, the compiled `.dat`s, cfgs, and both engine binary sets.
  World textures ship as BC7 `.dds` **inside** the pk3s; a loose `textures/*.png` whose stem is
  already in a pk3 is dropped automatically, and anything under a `disable/` directory is skipped.
- **Skipped:** `src/ tools/ _prerender_backup/ _staging/`, source meshes (`.obj/.iqe/.acd/.smd/.mtl/.cmd`),
  the **editor-only** prop PNGs (the game reads the BC7 `.dds` inside the pk3s), logs/dumps/debug
  symbols, `id1/` (commercial). CS/HL/CoD content is never shipped — it's mounted from the tester's own
  installed games via `quakers/fs_addons.txt`.

Audit any run in `dist/included.txt` and `dist/excluded.txt`.

## Status

| Piece | State |
|---|---|
| `publish.py` (staging + manifest + object tree + `--prune`) | **Done, verified** — 6.28 GB / 4,045 files across both platforms |
| `quakers/textures/` trim (drop pk3-covered loose textures) | **Done** — dropped 2,861 (~1.9 GB), kept 1,059 not in any pk3 |
| Rust launcher, Windows (`quakers-launcher.exe`) | **Done, tested** — sync/resume(206)/repair/failover/dry-run all pass |
| **Rust launcher, Linux** (`quakers-launcher`) | **Done, tested** — 4.1 MB ELF; links only libc/libm/libgcc (rustls+ring, *no* OpenSSL) |
| **Linux engine** (`fteqw-gl64`, `fteqw-sv64`, box3d/hl2/cod plugins) | **Done, tested** — `deploy/build-linux.sh`; dedicated server boots the mod, loads box3d, spawns a map |
| **Multi-platform manifest** (schema 2) | **Done, tested** — platform filtering + exec-bit verified end-to-end against a local mirror |
| **Cloudflare R2** (`quakers-dl`) | **Live, verified** — 4,112 objects / 5.85 GB; `dl.proto.bar` is an R2 custom domain. A 32-file fetch through it added **0 lines** to the Pi's access log |
| Cache Rule on `/objects/` | **Live** — verified MISS→HIT after the R2 cutover, including a 474 MB part. Note `curl -I` reports `DYNAMIC` on HEAD even when cached; judge it on GETs |
| Pi mirror (nginx off the NVMe) | **Retired from serving.** Content still there, vhost kept but `limit_rate`d, and no DNS points at it. See `deploy/rclone-and-r2-setup.md` §0 for why |
| Manifest signing + launcher self-update + code-signing | **TODO** (M3) |

> **Cache ceiling.** Cloudflare's free plan will not cache a single object over 512 MB, so the
> texture pk3s are split to stay under it (`tools/split_pk3.py` in the mod repo). An oversized
> pack is not an error — it just silently never caches and hits the Pi every time.

> **Why not MinIO:** the Pi's MinIO stores data on the 7 GB root overlay, too small for the
> 6.3 GB payload. The NVMe (66 GB free) serves the tree statically via nginx — same HTTP GETs
> the launcher needs. See `deploy/nginx-quakers-dl.conf`.

## Launcher usage (tester)

Windows:
```
quakers-launcher.exe                 # read launcher.toml, sync, then launch the game
quakers-launcher.exe --verify        # full hash check + repair any corrupt/altered file
quakers-launcher.exe --no-launch     # just update
quakers-launcher.exe --dry-run       # show what would download, then exit
quakers-launcher.exe -y              # skip the confirmation prompt (scripts/CI)
```
Linux (same flags):
```
chmod +x quakers-launcher && ./quakers-launcher
```
**One file is all a tester needs.** Drop `quakers-launcher.exe` in an empty folder and run it —
every setting has a compiled-in default, so there is no companion file to lose. `launcher.toml`
is an optional override (see below), not something to hand out.

It prints where it is about to
install, how many files and how many bytes, and waits for you to confirm before writing anything.
Enter accepts (`Download to <dir>?`, or `Continue download?` if a partial install is already
there); Esc/n/q backs out. With no interactive terminal — piped, redirected, CI — it proceeds
rather than blocking forever. Kill it mid-download and re-run: it resumes each file from where it
stopped (HTTP Range).
The launcher sets `+x` on the engine binaries it downloads, so the Linux tester only ever has to
chmod the launcher itself.

**Linux runtime deps.** The launcher itself needs nothing but glibc. The *engine* dynamically links
the usual media libraries, and dlopen()s GL/X11/ALSA at runtime. On a bare Debian/Ubuntu box:
```
sudo apt install libgl1 libx11-6 libxrandr2 libxcursor1 libxxf86vm1 libasound2 \
                 libvorbisfile3 libogg0 libspeex1 libspeexdsp1 libopus0 \
                 libfreetype6 libpng16-16 libjpeg-turbo8 zlib1g
```
Most desktop installs already have all of these.

### `launcher.toml` (optional)

Never required. Place it next to the exe (or in the install dir) to override the compiled-in
defaults — useful for pointing one tester at a test mirror without building them a binary:

```toml
mirrors     = ["https://dl.proto.bar"]   # tried before the manifest's own list
channel     = "alpha"                    # picks manifests/<channel>.json
install_dir = "."                        # only honoured from the file beside the exe
concurrency = 8                          # parallel download workers
```

Precedence is **CLI flag > launcher.toml > compiled-in default > manifest**, per setting. A
missing or malformed file is silently ignored rather than an error — that is what makes the
single-file distribution work. `install_dir` is read only from the exe-adjacent copy, since it
decides where the *other* candidate file would be.

## Usage (dev machine)

```
# 1. Linux artifacts (engine + plugins + launcher), built in WSL:
MSYS_NO_PATHCONV=1 wsl -d Ubuntu-22.04 -- bash /mnt/c/FTEQuake/launcher/deploy/build-linux.sh

# 2. Windows launcher:
cargo build --release

# 3. Manifest + object tree for both platforms:
python publish.py --prune
python publish.py --report-only              # fast: classify + size only, no hashing
python publish.py --platforms win64          # Windows-only release
python publish.py --channel stable --version 2026.07.27_1

# 4. Push with rclone (see deploy/rclone-and-r2-setup.md)
```
### ⚠ Do not switch the hash algorithm after the first upload

Object names *are* content hashes, so changing `hash_algo` renames **every** blob and forces a full
6.8 GB re-upload plus a full re-download for every tester.

**This project is committed to BLAKE2b-256.** `publish.py` will silently prefer BLAKE3 if the
`blake3` module is ever installed — so **don't `pip install blake3`** on the publishing machine.
The speedup is meaningless here (a publish is ~15 s cold and ~1 s warm off the mtime cache) and
BLAKE2b-256 is in the Python stdlib, so any machine can publish with no dependencies.

## FTESurf bootstrap (separate from the Quakers profile)

`cargo build --locked --release --bin WOS-Launcher` builds the small FTESurf
entry point. Put `WOS-Launcher.exe` (Windows) or `WOS-Launcher` (Linux; before P1209 `ftesurf-launcher`)
beside the engine and `default.fmf`, not inside the gamedir. It uses its own
executable's folder as the install root, starts the real engine in that folder,
and waits for the game to exit. Engine arguments follow `--` unchanged:

```
WOS-Launcher.exe -- -window +map surf_example
WOS-Launcher.exe --offline
WOS-Launcher.exe --enable-updates
```

The first interactive launch asks permission. `--yes` enables permission for
an installer; a stored opt-out launches without a launcher feed request.
`--offline` skips the launcher check for one launch without changing permission
(the game's own native updater still reads the stored permission). The game's
Updates pane provides persistent opt-out. `--wait-for-game` is the native
restart handoff, not a general process killer. All recovery precedes launch;
failed signatures, rollback, partial repair and unsafe paths refuse to start a
mixed installation. A network outage may fall back only to a complete cached,
signed install; explicit `--offline` also permits an existing archive install.

On Linux, a hash match is not sufficient for launch readiness: a signed executable
can have lost its execute bit during extraction or interrupted recovery. The
bootstrap verifies the complete signed file set before repairing permissions,
including byte-correct archive adoption, cold recovery after rename, and signed
cached-outage fallback. Existing read/write access is preserved; execute is added
for the owner and existing readers only. Player-edited zones and custom mounts
are never chmod targets. Explicit unsigned `--offline` does not repair permissions.
`--dry-run` never performs that repair or commits recovery; an unfinished launcher
transaction refuses with guidance to rerun `--verify` without `--dry-run`.

**Move to World of Surf (P1593 stage 2).** When a legacy install (`ftesurf/`) finds
a signed worldofsurf feed at `ftesurf/worldofsurf.json`, the launcher asks (`--yes`
or no terminal answers yes; a decline is asked again next start), downloads and
checks that feed into staging, and only then renames `ftesurf/` to `worldofsurf/`
under the install lock. A failed download, a refused precondition (a non-empty
`worldofsurf/`, links) or a `default.fmf` without exactly GAME "WorldofSurf",
BASEGAME "worldofsurf" and MAINCONFIG `ftesurf` or `worldofsurf` moves nothing and
plays the legacy install. `.ftesurf-updater/migrate.json` journals the steps (intent,
renamed, ledger, marked); an interrupted move is carried forward at the next start,
or refused when the folders no longer fit it. Until the new feed's install verifies,
`pending.json` holds a barrier every engine refuses to boot on, and the legacy exe
waits in `.ftesurf-updater/legacy/` (an engine before P1593 would boot the new
`default.fmf` without the lock), so a half-moved install never starts. The ledger's
keys move with the folder, the cfg's saved legacy `update_manifest_url` line is
dropped (a custom URL or a read-only cfg stays as it is), `ftesurf.cfg` becomes
`worldofsurf.cfg` only under `MAINCONFIG worldofsurf`, and the parked exe is deleted
once the new install verifies. No feed, or one that does not verify, leaves a legacy
install exactly as it was. The in-game restart (`--wait-for-game`) never moves, and
`--manifest-url` without `--move-manifest-url` never offers the move.

Developer controls in FTESurf's `tools/test_update_launcher.py` support both
Windows and Linux (`--seed-file` supplies the private signing seed file).
`tools/test_update_posix.py` exercises real fixture launches, lost execute bits,
recovery, cached outage, dry-run and protected/link rejection. Its small runtime
fixtures use a bounded POSIX temporary directory, not a copied game install.
These synthetic controls do not prove the native Linux game's restart handoff,
release-archive integration, or minimum supported glibc compatibility.

**Bootstrap upgrade policy:** this executable is separately delivered by official
archives and is excluded from the signed ordinary update manifest. Exit BOTH
game and launcher before upgrading the bootstrap from a checksum-verified newer
archive. Never try to overwrite the running bootstrap. No automatic bootstrap
self-update or code signing is implemented. `ftesurf.bat` / `ftesurf.sh` start
this bootstrap when present and forward engine options after `--`; only a missing
bootstrap takes the direct-engine fallback. A bootstrap refusal never falls back
to the engine. Linux also refuses linked/non-executable bootstrap paths, including
dangling links. `./ftesurf.sh --debug` retains console/stderr logging.
On a first wrapper launch with neither saved consent nor terminal input, the
wrapper explicitly sends `--offline`: it starts the installed game without a
bootstrap check and leaves permission unset for in-game opt-in. A first terminal
launch retains the bootstrap's permission prompt. Subsequent wrapper launches
follow saved permission. Windows uses the built-in Windows PowerShell console
probe only while consent is absent; a failed probe conservatively selects offline.
`--offline` skips only the bootstrap's check; the native game's independent
auto-check still follows saved permission (opt out in the Updates pane to disable
both checks).

FTESurf's release script requires `-LauncherRoot <inspected source checkout>`
(or `FTESURF_LAUNCHERROOT`), rebuilds the bootstrap with locked dependencies,
checks dirty source, and records commit, complete source fingerprint, Rust
compiler/target and binary hash. Archives require the bootstrap and its full
license/dependency notice file `notices/bootstrap.txt`. Linux builds additionally
measure the bootstrap's dependencies/glibc floor; Windows verification does not
prove Linux runtime behavior. The synthetic loopback fixtures and native
handoff adapter are never distribution files or production-feed evidence.

### Optional NVIDIA DLSS

1. Close the game. Start **WOS-Launcher** normally. On Linux, open it in a terminal, not the no-terminal offline shortcut. At **Play World of Surf?** press **D** for **Get NVIDIA DLSS**. A normal **Yes** still plays without any of this.
2. Choose **Download DLSS**. The page also offers **Neural Rendering** (experimental) where the game and system can use it: Windows, with a supported RTX GPU and driver. Use the native Linux launcher on Linux, not the Windows one in Proton. Setup stops if it detects Proton.
3. Check the size and choose **Download** with the arrow keys and Enter. **Back** is the default. No administrator access, source ZIP, manual copying or NVIDIA account needed. Esc cancels downloads. A local build may finish before cancellation takes effect.
4. The page then says **NVIDIA DLSS is installed** and where to turn it on. That is always in the game: **Settings, Graphics**, set **Renderer** to **Vulkan** and restart video, set **NVIDIA DLSS** to **On**, and pick a **Render scale**: lower for more FPS, 1x to only smooth edges. Load a map and confirm **Active** on that row. DLSS does its own anti-aliasing, so the game leaves yours unused meanwhile. 0.2.11 and older have named modes and need anti-aliasing turned off by hand. The launcher only puts files in place and changes no settings. Installed files alone do not prove GPU support.

**First setup:** use an RTX GPU, current Vulkan driver, writable local drive with hard links and x64 build tools for the personal adapter. Linux needs C/C++ tools and tar (`gcc` and `tar` on CachyOS, `build-essential` and `tar` on Ubuntu). Windows needs [Visual Studio 2022 Build Tools](https://aka.ms/vs/17/release/vs_BuildTools.exe) with **Desktop development with C++** and the Windows SDK. Setup uses built-in Windows PowerShell and tar; 7-Zip in Program Files also works for NR. Setup doesn't install system software. To use both effects on a compatible Windows game, download Neural Rendering first, then return for DLSS. An adapter built for DLSS alone has no Neural Rendering: move `dlss` out of the game folder first.

**Privacy and verification:** consent is separate from game updates. No graphics downloads on automatic, offline, development, dry-run, no-launch or game-restart paths. Setup downloads pinned HTTPS inputs (NVIDIA [DLSS 310.9.16](https://github.com/NVIDIA/DLSS/blob/v310.9.16/LICENSE.txt), Vulkan headers and the [game adapter](https://github.com/ProtoAus/ftequakers/tree/4ce73684b96e6aed0ab11c69a7023e31d43aa65d/tools/dlss) via GitHub, plus NVIDIA's RTX Remix package only for NR). Hosts see requests and IP, not game files or GPU details. Review `dlss/LICENSE-DLSS.txt` and, for NR, `dlss/LICENSE-NR.txt` before use. No NVIDIA runtime or prebuilt adapter is distributed with the launcher. Local builds are for personal use, not redistribution.

Downloads have size limits and SHA-256 pins. On Windows runtime DLLs also require NVIDIA Authenticode signatures. Setup checks the newly built adapter in a separate process and keeps a local checksum for damage detection. It refuses links, conflicting files and unknown adapters. Rerunning checks installed files and can fill missing runtimes. Game updates don't manage `dlss/`.

### World of Surf launcher presentation

The Surf bootstrap now displays **World of Surf** branding: a large neon SURF
wordmark and a cyan/violet live download dashboard. There is no supplementary
illustration: the wave and earlier ramp/sun/stars scenes have been removed.
The logo is centered across the full header, with its existing slow neon sheen
also visible while awaiting Enter confirmation.
One black alternate-screen session covers consent, checking, downloading,
installation, ready-to-play and interactive errors. The 160 ms logo cadence
needs no GPU or downloaded artwork; resizing redraws the same header and palette,
not briefly restored plain-text screens. The full 32-cell wordmark remains at
80×24, 60×24 and 40×20; it compacts only below 34 columns or 18 rows.
The transport now uses four actual parallel downloads, not three cosmetic slots.
Identity and verification policy are unchanged: `WOS-Launcher` (was `ftesurf-launcher`), install paths, feed URLs, signing
keys and the game's name/configuration remain compatible pending the full rename.
The Quakers entry point retains its existing UI.

Interactive questions are small, borderless **Yes / No** choices: **Up / Down**
selects, **Enter** confirms the selected answer, and Y/N remain shortcuts.
A fresh install reads **Download World of Surf?**; its first Yes both consents to
update checks (with service/IP disclosure) and approves the first download, so
there is no second large confirmation. First-install No exits without network
requests or game files; it does not store a silent opt-out that prevents retrying.
Existing installs retain their saved permission and explicit download decision.
Download questions show only the size, never a canonical Windows `\\?\` path.
**Esc / N / Q / Ctrl-C** declines; download/play No never starts the game. On Windows, once Enter starts the game, the launcher
exits instead of waiting for it to quit. The child has no inherited launcher console
or standard handles, so a launcher-owned terminal (including `ftesurf.bat` started
from Explorer) closes while the game keeps running. An existing interactive
shell is not killed. Startup/spawn errors still fail visibly; a later game crash
is no longer reported as a launcher exit status. `--yes` skips these questions for automation;
`--no-launch` never asks to launch. Redirected output stays plain and does not
open the dashboard or add prompts; first-run permission still requires an
interactive terminal or explicit `--yes` / `--offline`. Without either (Steam,
a file manager) an installed game starts with no update check and permission
stays unset; a launcher with no game beside it still refuses.

The main percentage counts **successfully verified files**, not received bytes.
The slim downloader shows an exact **Downloaded this session** network-byte
total and smoothed receive speed, the package size/verified-file count, and four
current filenames with thin **staged-byte** meters. There are no category,
release/mirror or dashboard panels. A full worker meter says **checking** until
verification and never claims install completion. Network retry bytes can exceed
the package size; cached/resumed bytes are not falsely counted as fresh traffic. Resumed files count when
verified even if no bytes arrive from the network, and repeated/corrupt transfers
cannot manufacture completion. Incomplete percentages are floored, so 299/300
verified files still read 99%, never 100%. During transfers, Esc / N / Q / Ctrl-C
cancels through normal control flow, drains the downloader workers before
restoring the terminal, and retains partial files without installing or launching.
Smaller terminals use a compact wordmark/layout.
No artwork downloads, extra dependencies, graphics window or GPU rendering.

Development installs containing a `.git` directory **or worktree `.git` file**
keep their dev binaries: public release downloads are skipped even with saved
consent, `--yes`, `--enable-updates`, or `--verify`. This is automatic, and does
not change saved permission. An unfinished bootstrap/in-game update refuses to
launch rather than promoting public release files into the source checkout.
Ordinary archive installs without `.git` retain their signed-update behavior.

Build the shipped launcher with the existing release profile (LTO, stripped,
optimized, locked dependencies); do not deploy `target/debug` or a UI preview
build. The measured slim Windows release is 3,596,288 bytes (about 3.6 MB) versus the
previous 13,379,584-byte development preview, with the same TLS/signature checks.

Safe logo preview (sample data only, no network/install writes/game launch):

```sh
cargo build --release --locked --bin WOS-Launcher
WOS-Launcher --ui-preview
# Live sample animation only; Enter or Esc closes (interactive terminal required).
WOS-Launcher --ui-demo
cargo test --locked --lib -- --test-threads=1
# Client-free native terminal control probe (no game or official feed).
cargo build --release --locked --example world_of_surf_ui_probe
```

The control example supports `--normal-stop`, terminal cancellation, or
`--transfer <owned-empty-staging-root> <http://127.0.0.1:port>` against a deliberately
slow local fixture serving one MiB of `W` bytes. It never installs or launches a
game; transfer mode asserts that cancellation acted after staging nonzero bytes.

`--ui-preview` is plain text for easy inspection; `--ui-demo` shows live logo
animation with clearly labeled sample progress. Neither performs install, network
or game operations. Real terminal downloads use the same black slim screen.
This bootstrap is still upgraded through official archives,
not the ordinary content feed. Windows validation does not prove Linux behavior.

## Next (Quakers)

1. Create the R2 bucket + custom domain and push (`deploy/rclone-and-r2-setup.md`), then validate
   with `curl`.
2. Add manifest signing + launcher self-update + code-sign the exe (dodges SmartScreen).
3. macOS, if wanted: the manifest schema already has room for a `macos64` key — it needs an
   `arm64`/`x86_64` engine build and a notarised launcher.
