//! Dynamic loading of the NDI runtime.
//!
//! The viewer never links against libndi at build time. At runtime we look for
//! an installed NDI runtime, load the newest dynamic API table it provides and
//! keep the library alive for as long as the process uses NDI.
//!
//! Supported runtimes:
//!   * NDI 6.3+  (`NDIlib_v6_3_load`)
//!   * NDI 6.0-6.2 (`NDIlib_v6_load`)
//!   * NDI 5.x   (`NDIlib_v5_load`)
//!
//! The v6.3 table starts with an ABI-identical copy of the v5 table, so a
//! single Rust struct layout is safe for all of them. Features that only exist
//! in newer runtimes are guarded by [`ApiEra`].

use std::env;
use std::ffi::CStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use libloading::Library;
use log::{debug, info, warn};

use super::bindings as sys;

/// Which API table the loaded runtime handed to us.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApiEra {
    /// NDI 5.x. Full NDI and (depending on the install) NDI|HX2.
    V5,
    /// NDI 6.0 - 6.2. Adds native NDI|HX2 and NDI|HX3 decoding.
    V6,
    /// NDI 6.3+. Same receiver API, plus advertiser/listener extras.
    V63,
}

impl ApiEra {
    pub fn label(self) -> &'static str {
        match self {
            ApiEra::V5 => "NDI 5 (libndi v5 API)",
            ApiEra::V6 => "NDI 6 (libndi v6 API)",
            ApiEra::V63 => "NDI 6.3+ (libndi v6.3 API)",
        }
    }

    pub fn has_native_hx3(self) -> bool {
        self >= ApiEra::V6
    }
}

impl fmt::Display for ApiEra {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A loaded, initialized NDI runtime.
///
/// Cheap to clone via `Arc`; NDI itself is thread-safe.
pub struct NdiRuntime {
    api: *const sys::NDIlib_v6_3,
    version: String,
    era: ApiEra,
    lib_path: PathBuf,
    initialized: bool,
    // Keep the shared object mapped for as long as the API table is in use.
    _lib: Library,
}

// The API table is immutable for the lifetime of the runtime and NDI's API is
// documented as thread-safe. The Library handle is only used for unmapping in
// Drop, which cannot race with clones because NdiRuntime is only dropped when
// the last Arc goes away.
unsafe impl Send for NdiRuntime {}
unsafe impl Sync for NdiRuntime {}

impl NdiRuntime {
    /// Load and initialize the NDI runtime.
    ///
    /// `explicit` may point at a specific `libndi.so` (from `--ndi-lib`).
    pub fn load(explicit: Option<&Path>) -> Result<Arc<Self>> {
        let mut attempts: Vec<String> = Vec::new();

        for path in candidate_paths(explicit) {
            debug!("trying NDI runtime at {}", path.display());
            match unsafe { Self::try_load(&path) } {
                Ok(runtime) => {
                    info!(
                        "loaded {} from {} (API {})",
                        runtime.version,
                        runtime.lib_path.display(),
                        runtime.era
                    );
                    return Ok(Arc::new(runtime));
                }
                Err(err) => {
                    debug!("  not usable: {err:#}");
                    attempts.push(format!("{}: {err}", path.display()));
                }
            }
        }

        let details = if attempts.is_empty() {
            "no NDI runtime candidate paths were found".to_string()
        } else {
            attempts.join("\n  ")
        };

        bail!(
            "could not load an NDI runtime.\n\
             Install the NDI 6 runtime (recommended) or the NDI 5 runtime, or pass \
             `--ndi-lib /path/to/libndi.so`.\n\
             Tried:\n  {details}"
        )
    }

    unsafe fn try_load(path: &Path) -> Result<Self> {
        let lib =
            unsafe { Library::new(path) }.with_context(|| format!("dlopen({})", path.display()))?;

        let (era, api) = unsafe { load_api_table(&lib) }
            .with_context(|| format!("{} is not an NDI runtime", path.display()))?;

        let api_ref = unsafe { &*api };

        let initialize = api_ref
            .initialize
            .context("runtime has no NDIlib_initialize entry")?;
        if !unsafe { initialize() } {
            bail!("NDIlib_initialize() returned false");
        }

        let version = match api_ref.version {
            Some(version) => {
                let ptr = unsafe { version() };
                if ptr.is_null() {
                    "unknown".to_string()
                } else {
                    unsafe { CStr::from_ptr(ptr) }
                        .to_string_lossy()
                        .into_owned()
                }
            }
            None => "unknown".to_string(),
        };

        if let Some(supported) = api_ref.is_supported_CPU {
            if !unsafe { supported() } {
                warn!("the NDI runtime reports that this CPU is not fully supported");
            }
        }

        Ok(Self {
            api,
            version,
            era,
            lib_path: path.to_path_buf(),
            initialized: true,
            _lib: lib,
        })
    }

    pub fn api(&self) -> &sys::NDIlib_v6_3 {
        // Safe: the pointer is owned by the runtime and the library is kept
        // loaded for at least as long as `self`.
        unsafe { &*self.api }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Just the numeric runtime version, e.g. `6.3.2.0`.
    pub fn version_short(&self) -> &str {
        self.version
            .split_whitespace()
            .last()
            .unwrap_or(&self.version)
    }

    pub fn era(&self) -> ApiEra {
        self.era
    }

    pub fn lib_path(&self) -> &Path {
        &self.lib_path
    }

    /// Human readable summary of which NDI flavours this runtime can decode.
    pub fn hx_support(&self) -> &'static str {
        if self.era.has_native_hx3() {
            "Full NDI, NDI|HX2 and NDI|HX3 (native decoding in the runtime)"
        } else {
            "Full NDI; NDI|HX2 if the runtime provides it; NDI|HX3 needs NDI 6+"
        }
    }

    /// Whether the connected source reports tally support (only meaningful
    /// after a receiver is created).
    pub fn has_source_name_api(&self) -> bool {
        self.era >= ApiEra::V63
    }
}

impl Drop for NdiRuntime {
    fn drop(&mut self) {
        if self.initialized {
            if let Some(destroy) = self.api().destroy {
                // SAFETY: initialize() succeeded and this is the last owner.
                unsafe { destroy() };
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Symbol lookup
// ---------------------------------------------------------------------------

type LoadFn = unsafe extern "C" fn() -> *const sys::NDIlib_v6_3;

unsafe fn load_api_table(lib: &Library) -> Option<(ApiEra, *const sys::NDIlib_v6_3)> {
    let loaders: [(&[u8], ApiEra); 3] = [
        (b"NDIlib_v6_3_load\0", ApiEra::V63),
        (b"NDIlib_v6_load\0", ApiEra::V6),
        (b"NDIlib_v5_load\0", ApiEra::V5),
    ];

    for (symbol, era) in loaders {
        let Ok(load) = (unsafe { lib.get::<LoadFn>(symbol) }) else {
            continue;
        };
        let api = unsafe { load() };
        if !api.is_null() {
            return Some((era, api));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Discovery of the shared library
// ---------------------------------------------------------------------------

fn candidate_paths(explicit: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();

    if let Some(path) = explicit {
        paths.push(path.to_path_buf());
    }
    if let Some(path) = env::var_os("NDI_VIEWER_LIB") {
        paths.push(path.into());
    }

    for var in [
        "NDI_RUNTIME_DIR_V6",
        "NDI_RUNTIME_DIR_V5",
        "NDI_RUNTIME_DIR",
    ] {
        if let Some(dir) = env::var_os(var) {
            let dir = PathBuf::from(dir);
            for name in library_names() {
                paths.push(dir.join(name));
            }
        }
    }

    let mut base_dirs = vec![
        PathBuf::from("/usr/local/lib"),
        PathBuf::from("/usr/lib"),
        PathBuf::from("/usr/lib/x86_64-linux-gnu"),
        PathBuf::from("/opt/ndi/lib"),
    ];
    if let Some(home) = env::var_os("HOME") {
        base_dirs.push(PathBuf::from(home).join(".local/lib"));
    }
    for dir in base_dirs {
        for name in library_names() {
            paths.push(dir.join(name));
        }
    }

    // Bare sonames let the dynamic linker search its normal paths.
    for name in library_names() {
        paths.push(PathBuf::from(name));
    }

    paths.dedup();
    paths
}

fn library_names() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &["libndi.dylib", "libndi.6.dylib", "libndi.5.dylib"]
    }
    #[cfg(not(target_os = "macos"))]
    {
        &["libndi.so.6", "libndi.so.5", "libndi.so"]
    }
}
