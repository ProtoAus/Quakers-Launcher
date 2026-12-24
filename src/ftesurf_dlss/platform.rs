//! Only fixed local tools. Do not run scripts, executables or adapters from the game folder.
#[cfg(windows)]
use super::{NR_DLL, NR_NOTICE};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn proton() -> bool {
    cfg!(windows)
        && ["STEAM_COMPAT_DATA_PATH", "WINEPREFIX", "WINELOADERNOEXEC"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
}

pub(super) fn gpu_hint() -> String {
    // A local hint only. A GPU name cannot establish a supported driver or an active effect.
    #[cfg(windows)]
    let smi = system("nvidia-smi.exe").ok();
    #[cfg(not(windows))]
    let smi = Some(std::path::PathBuf::from("/usr/bin/nvidia-smi"));
    let name = smi
        .and_then(|path| {
            Command::new(path)
                .args(["--query-gpu=name", "--format=csv,noheader"])
                .output()
                .ok()
        })
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|s| {
            s.lines()
                .find(|line| line.contains("RTX") && !line.contains(char::is_control))
                .map(|s| s.chars().take(45).collect())
        });
    name.unwrap_or_else(|| "Requires an NVIDIA RTX card and Vulkan.".to_owned())
}

#[cfg(windows)]
fn system(name: &str) -> Result<std::path::PathBuf> {
    let path = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").context("Missing Windows system folder")?,
    )
    .join("System32")
    .join(name);
    ensure!(
        path.is_absolute() && path.is_file(),
        "Windows tool unavailable: {name}"
    );
    Ok(path)
}

#[cfg(windows)]
fn powershell() -> Result<Command> {
    let mut cmd = Command::new(system(r"WindowsPowerShell\v1.0\powershell.exe")?);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    Ok(cmd)
}

#[cfg(windows)]
fn vs() -> Result<std::path::PathBuf> {
    let help = "First setup needs Microsoft VS 2022 Build Tools. Select Desktop development with C++ and Windows SDK, then reopen setup. https://aka.ms/vs/17/release/vs_BuildTools.exe";
    let locator = std::path::PathBuf::from(std::env::var_os("ProgramFiles(x86)").context(help)?)
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    ensure!(locator.is_absolute(), "{help}");
    let result = Command::new(locator)
        .args([
            "-utf8",
            "-latest",
            "-products",
            "*",
            "-version",
            "[17.0,18.0)",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ])
        .output()
        .context(help)?;
    let path = std::path::PathBuf::from(std::str::from_utf8(&result.stdout)?.trim())
        .join(r"Common7\Tools\Microsoft.VisualStudio.DevShell.dll");
    ensure!(
        result.status.success() && path.is_absolute() && path.is_file(),
        "{help}"
    );
    Ok(path)
}

#[cfg(windows)]
fn seven_zip() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?).join(r"7-Zip\7z.exe");
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub(super) fn require_closed(exe: &Path) -> Result<()> {
    let help = "Close World of Surf before installing NVIDIA graphics.";
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(exe)
            .context(help)?;
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let game = fs::metadata(exe)?;
        for process in fs::read_dir("/proc")?.flatten() {
            if process.file_name().to_string_lossy().parse::<u32>().is_ok() {
                if let Ok(running) = fs::metadata(process.path().join("exe")) {
                    ensure!(
                        (running.dev(), running.ino()) != (game.dev(), game.ino()),
                        "{help}"
                    );
                }
            }
        }
    }
    Ok(())
}

pub(super) fn preflight(build: bool, archive: bool) -> Result<()> {
    #[cfg(windows)]
    {
        powershell()?;
        if build {
            vs()?;
            system("tar.exe")?;
        }
        if archive && seven_zip().is_none() {
            system("tar.exe")?;
        }
    }
    #[cfg(not(windows))]
    {
        ensure!(!archive, "Windows NR is not available on Linux");
        if build {
            ensure!(Path::new("/usr/bin/cc").is_file() && Path::new("/usr/bin/tar").is_file(),
                "First setup needs a C compiler and tar. On CachyOS install gcc and tar using your software manager. On Ubuntu install build-essential and tar.");
        }
    }
    Ok(())
}

pub(super) fn verify_runtime(dir: &Path, name: &str) -> Result<()> {
    #[cfg(windows)]
    {
        // In addition to the embedded hash, require a valid NVIDIA publisher signature.
        // Windows PowerShell 5.1 providers do not understand Rust's verbatim paths.
        let path = dir.join(name);
        let path = path
            .to_str()
            .context("Cannot verify the Windows file path")?;
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        ensure!(
            Path::new(path).is_absolute(),
            "Install DLSS on a local drive."
        );
        run(powershell()?.env("WOS_RUNTIME", path).arg(r#"
            $ErrorActionPreference = 'Stop'
            $s = Get-AuthenticodeSignature -LiteralPath $env:WOS_RUNTIME
            if ($s.Status -ne 'Valid' -or $s.SignerCertificate.GetNameInfo('SimpleName', $false) -ne 'NVIDIA Corporation') { exit 1 }
        "#), system(r"WindowsPowerShell\v1.0\powershell.exe")?.parent().unwrap(), "Windows could not verify the NVIDIA signature. Check your clock and connection.")?;
    }
    #[cfg(not(windows))]
    let _ = (dir, name); // Linux runtime verified against the embedded SHA256.
    Ok(())
}

fn run(cmd: &mut Command, work: &Path, error: &str) -> Result<()> {
    // Only the fixed archive members/flags above; never inherit user tar switches.
    let output = cmd
        .env_remove("TAR_OPTIONS")
        .current_dir(work)
        .stdin(Stdio::null())
        .output()
        .context(error.to_owned())?;
    ensure!(output.status.success(), "{error}");
    Ok(())
}

pub(super) fn extract_nr(dir: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        // The archive has already passed its pinned hash. Extract only the release x64 payload.
        let members = [
            "LICENSE.txt",
            "lib/Windows_x86_64/rel/nvngx_dlssnr.dll",
            "include/nvsdk_ngx_defs_dlssnr.h",
            "include/nvsdk_ngx_helpers_dlssnr_vk.h",
        ];
        let mut cmd = if let Some(seven) = seven_zip() {
            let mut cmd = Command::new(seven);
            cmd.args(["x", "nr.7z", "-onr"]);
            cmd
        } else {
            fs::create_dir(dir.join("nr"))?;
            let mut cmd = Command::new(system("tar.exe")?);
            cmd.args(["-xf", "nr.7z", "-C", "nr"]);
            cmd
        };
        run(
            cmd.args(members),
            dir,
            "Cannot extract NR. Install 7-Zip in Program Files and retry.",
        )?;
        fs::rename(dir.join("nr").join(members[0]), dir.join(NR_NOTICE))?;
        fs::rename(dir.join("nr").join(members[1]), dir.join(NR_DLL))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        anyhow::bail!("Neural Rendering requires a Windows client")
    }
}

pub(super) fn build(dir: &Path, neural: bool) -> Result<()> {
    #[cfg(windows)]
    let tar = system("tar.exe")?;
    #[cfg(not(windows))]
    let tar = "/usr/bin/tar";
    run(
        Command::new(tar).args([
            "-xzf",
            "headers.tar.gz",
            "Vulkan-Headers-vulkan-sdk-1.3.275.0/include",
        ]),
        dir,
        "Could not unpack the Vulkan headers.",
    )?;
    fs::write(dir.join("probe.c"), include_bytes!("probe.c"))?;
    #[cfg(not(windows))]
    {
        ensure!(!neural, "NR needs Windows");
        let mut cc = Command::new("/usr/bin/cc");
        cc.args([
            "-std=gnu11",
            "-O2",
            "-fPIC",
            "-fvisibility=hidden",
            "-shared",
            "-Wl,--exclude-libs,ALL,-z,defs",
            "-IVulkan-Headers-vulkan-sdk-1.3.275.0/include",
            "-isystem",
            "include",
            "tools/dlss/ngx_sr.c",
            "lib/Linux_x86_64/libnvsdk_ngx.a",
            "-lstdc++",
            "-ldl",
            "-pthread",
            "-o",
            super::BRIDGE,
        ]);
        run(
            &mut cc,
            dir,
            "Could not build the DLSS adapter. Install the C/C++ development tools and retry.",
        )?;
        run(
            Command::new("/usr/bin/cc").args(["probe.c", "-ldl", "-o", "probe"]),
            dir,
            "Could not build the adapter check.",
        )?;
        run(
            &mut Command::new(dir.join("probe")),
            dir,
            "DLSS adapter check failed. Use a drive that allows running programs.",
        )?;
    }
    #[cfg(windows)]
    {
        // The command is fixed. User paths are never formatted into PowerShell or cmd text.
        let mut cmd = powershell()?;
        cmd.env("WOS_DEV_SHELL", vs()?)
            .env("WOS_BUILD_NR", if neural { "1" } else { "0" });
        cmd.arg(r#"
            $ErrorActionPreference = 'Stop'
            Import-Module -Name $env:WOS_DEV_SHELL
            $vs = (Get-Item -LiteralPath $env:WOS_DEV_SHELL).Directory.Parent.Parent.FullName
            Enter-VsDevShell -VsInstallPath $vs -DevCmdArguments '-arch=x64 -host_arch=x64' -SkipAutomaticLocation
            $flags = @('/nologo', '/TC', '/std:c11', '/MT', '/O2', '/LD', '/Iinclude', '/IVulkan-Headers-vulkan-sdk-1.3.275.0/include')
            if ($env:WOS_BUILD_NR -eq '1') { $flags += @('/DFTE_DLSS_NR', '/Inr/include') }
            & cl.exe @flags 'tools/dlss/ngx_sr.c' /link /OUT:fte-ngx-sr.dll /MACHINE:X64 'lib/Windows_x86_64/x64/nvsdk_ngx_s.lib' advapi32.lib wintrust.lib crypt32.lib version.lib shell32.lib ole32.lib shlwapi.lib
            if ($LASTEXITCODE -ne 0) { exit 1 }
            & cl.exe /nologo /TC /std:c11 /MT probe.c
            exit $LASTEXITCODE
        "#);
        run(
            &mut cmd,
            dir,
            "Could not build the adapter. Check the Windows SDK and VS 2022 C++ tools.",
        )?;
        let mut probe = Command::new(dir.join("probe.exe"));
        if neural {
            probe.arg("nr");
        }
        run(
            &mut probe,
            dir,
            "Windows could not verify the DLSS adapter.",
        )?;
    }
    Ok(())
}
