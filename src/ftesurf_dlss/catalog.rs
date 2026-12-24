//! Immutable inputs for personal builds. Never take a URL, filename or digest from the game,
//! launcher feed, command line or a receipt. No NVIDIA binaries are in the launcher.
use super::Asset;

const SDK: &str = "https://raw.githubusercontent.com/NVIDIA/DLSS/v310.9.16/";
const ENGINE: &str = "https://raw.githubusercontent.com/ProtoAus/ftequakers/4ce73684b96e6aed0ab11c69a7023e31d43aa65d/";

pub(super) const LICENSE: Asset = Asset(
    SDK,
    "LICENSE.txt",
    "d4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0",
);
#[cfg(not(windows))]
pub(super) const SR: Asset = Asset(
    SDK,
    "lib/Linux_x86_64/rel/libnvidia-ngx-dlss.so.310.9.16",
    "30982c937afed85c96b8d313323de9a650a2eec6de1bb0f714b21750f4ce98f6",
);
#[cfg(windows)]
pub(super) const SR: Asset = Asset(
    SDK,
    "lib/Windows_x86_64/rel/nvngx_dlss.dll",
    "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
);
pub(super) const NR: Asset = Asset(
    "https://d1oqksizpb0e3d.cloudfront.net/",
    "rtx-remix-ngx_sdk_dlnr@2.7z",
    "4bb8651b3ac2180f23df1f39422c489810a13d445a94dc836c876c18c93ecefe",
);
pub(super) const NR_HASH: &str = "2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f";
pub(super) const NR_LICENSE: &str =
    "3027f23ca5a46dd9cb8183fbd522983a86f64d7daac5982912bf9f214671f294";
pub(super) const VULKAN: Asset = Asset(
    "https://codeload.github.com/KhronosGroup/Vulkan-Headers/tar.gz/refs/tags/",
    "vulkan-sdk-1.3.275.0",
    "fcd2136a9feb0402820b334d8242773462cc47ed397aa20c8f4d04f7ea18d810",
);

#[rustfmt::skip]
pub(super) const BUILD: &[Asset] = &[
    Asset(ENGINE, "engine/vk/vk_dlss_api.h", "ef980c8210ba9ed172602d5de450168aa6d87b890dc7b73f764242db229d3472"),
    Asset(ENGINE, "tools/dlss/ngx_sr.c", "488999ef9d4afbcc1da83d8600add9fd02629190c6efa140292465c50c5a8d91"),
    Asset(SDK, "include/nvsdk_ngx.h", "dc38e7467cf415379c9d12ae1b6e4a494c453ed92720fb53e92aecb523e7b848"),
    Asset(SDK, "include/nvsdk_ngx_defs.h", "ea23f33497cd274860d1c25a97644fce807dcb0037c594547203343103fad03e"),
    Asset(SDK, "include/nvsdk_ngx_defs_vk.h", "0a24d0861ace7d6b9362a67b7f08bea1b33ea123c5ce730b19133de8a891d031"),
    Asset(SDK, "include/nvsdk_ngx_helpers.h", "5bcbadfe7478b802cf6d3aca4dc5ddd7d0889b99726e69c63f9e9bd555f44471"),
    Asset(SDK, "include/nvsdk_ngx_helpers_cuda.h", "f2851a76107bdf4fbcb7b261f3c35573c312d8ecb4bc18fb02d9e2cec7705042"),
    Asset(SDK, "include/nvsdk_ngx_helpers_d3d.h", "ec75224f36ed6580baaf250fa83620405ad81a1d98c2c436654a0c9cf6a6b8ba"),
    Asset(SDK, "include/nvsdk_ngx_helpers_vk.h", "c192bff72138f12f770db48e12c1d8f712dfc81ea0e8e055ebb27d8dd1b31623"),
    Asset(SDK, "include/nvsdk_ngx_params.h", "943bc8cc5cdae03b6303016fbad3183636f2335ae27a2d18776798c3b4efabbc"),
    Asset(SDK, "include/nvsdk_ngx_vk.h", "2d364ce7132881eb669e9498fd570d74cba563b1fbebc82c235f8e1ad2dd8b6d"),
    #[cfg(not(windows))]
    Asset(SDK, "lib/Linux_x86_64/libnvsdk_ngx.a", "d3c50bb0d9624fc35e502a8e929b8fc1e2b505017ebdb84c0d5b627e11a235df"),
    #[cfg(windows)]
    Asset(SDK, "lib/Windows_x86_64/x64/nvsdk_ngx_s.lib", "7b9a5239c1145af5f645ab472aa066f9ea79db36ac819562312aae69d65f3765"),
];
