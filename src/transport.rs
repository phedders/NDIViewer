//! NDI transport discovery for the HUD.
//!
//! The public NDI SDK does not expose the negotiated transport of a receiver
//! connection. The runtime does log `receiving via <transport>` when NDI
//! logging is enabled, so this module makes a private copy of the user's NDI
//! configuration, enables logging in that copy and tails the per-process log.
//!
//! The user's own NDI configuration (transport modes, adapters, groups, ...)
//! is preserved; only `ndi.log` is replaced in the temporary copy.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use log::{debug, warn};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportKind {
    Unknown,
    Tcp,
    Udp,
    Rudp,
    Multicast,
}

impl TransportKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "NDI",
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
            Self::Rudp => "RUDP",
            Self::Multicast => "MULTICAST",
        }
    }
}

/// Tails the NDI runtime log to discover the negotiated transport.
pub struct TransportMonitor {
    kind: Arc<Mutex<TransportKind>>,
    raw: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _config_dir: PathBuf,
}

impl TransportMonitor {
    /// Prepare an NDI config with logging enabled and start the log tail.
    ///
    /// Must be called before `NdiRuntime::load`, because NDI reads its config
    /// during `NDIlib_initialize`. If `discovery_server` is set it overrides
    /// `ndi.networks.discovery` in the private config copy.
    pub fn install(discovery_server: Option<&str>) -> Option<Arc<Self>> {
        match Self::try_install(discovery_server) {
            Ok(monitor) => Some(Arc::new(monitor)),
            Err(err) => {
                warn!("transport monitor disabled: {err:#}");
                None
            }
        }
    }

    fn try_install(discovery_server: Option<&str>) -> anyhow::Result<Self> {
        let base_dir = env::var_os("NDI_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".ndi")))
            .unwrap_or_else(|| PathBuf::from(".ndi"));
        let base_config = base_dir.join("ndi-config.v1.json");

        let mut root: Value = match fs::read_to_string(&base_config) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => {
                    warn!("could not parse {}: {err}", base_config.display());
                    json!({})
                }
            },
            Err(_) => json!({}),
        };
        if !root.is_object() {
            root = json!({});
        }

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let config_dir =
            env::temp_dir().join(format!("ndi-viewer-{}-{}", std::process::id(), unique));
        let log_dir = config_dir.join("logs");
        fs::create_dir_all(&log_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&config_dir, fs::Permissions::from_mode(0o700));
        }

        // Preserve other NDI config files (plugin registration etc.).
        if let Ok(entries) = fs::read_dir(&base_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let _ = fs::copy(&path, config_dir.join(entry.file_name()));
                }
            }
        }

        let ndi = root
            .as_object_mut()
            .expect("root was forced to an object")
            .entry("ndi")
            .or_insert_with(|| json!({}));
        if !ndi.is_object() {
            *ndi = json!({});
        }
        if let Some(discovery) = discovery_server {
            let networks = ndi
                .as_object_mut()
                .expect("ndi was forced to an object")
                .entry("networks")
                .or_insert_with(|| json!({}));
            if !networks.is_object() {
                *networks = json!({});
            }
            networks["discovery"] = json!(discovery);
        }
        ndi["log"] = json!({
            "enable": true,
            "level": 3,
            "dir": log_dir.to_string_lossy(),
        });

        let config_text = serde_json::to_vec_pretty(&root)?;
        let config_path = config_dir.join("ndi-config.v1.json");
        fs::write(&config_path, config_text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600));
        }

        // SAFETY: this runs on the main thread before the NDI runtime is
        // loaded, and no other thread is reading the process environment at
        // this point.
        unsafe {
            env::set_var("NDI_CONFIG_DIR", &config_dir);
        }

        let log_path = log_dir.join(format!("ndi_log_{}.txt", std::process::id()));
        let kind = Arc::new(Mutex::new(TransportKind::Unknown));
        let raw = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));

        let thread_kind = Arc::clone(&kind);
        let thread_raw = Arc::clone(&raw);
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("ndi-transport".into())
            .spawn(move || tail_log(log_path, thread_kind, thread_raw, thread_stop))?;

        debug!(
            "transport monitor enabled (config {}, log {})",
            config_dir.display(),
            log_dir.display()
        );

        Ok(Self {
            kind,
            raw,
            stop,
            thread: Some(thread),
            _config_dir: config_dir,
        })
    }

    pub fn kind(&self) -> TransportKind {
        self.kind
            .lock()
            .map(|k| *k)
            .unwrap_or(TransportKind::Unknown)
    }

    pub fn label(&self) -> &'static str {
        self.kind().label()
    }

    pub fn detail(&self) -> Option<String> {
        self.raw.lock().ok().and_then(|raw| raw.clone())
    }
}

impl Drop for TransportMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn tail_log(
    log_path: PathBuf,
    kind: Arc<Mutex<TransportKind>>,
    raw_out: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
) {
    let mut last_size = 0usize;
    let mut last_raw = String::new();

    while !stop.load(Ordering::Relaxed) {
        if let Ok(text) = fs::read_to_string(&log_path) {
            // Ignore partial lines: only parse complete lines.
            let complete = &text[..text.rfind('\n').map_or(0, |i| i + 1)];
            if complete.len() != last_size {
                last_size = complete.len();
                if let Some(raw) = parse_transport(complete) {
                    if raw != last_raw {
                        last_raw = raw.clone();
                        let parsed = map_transport(&raw);
                        if let Ok(mut current) = kind.lock() {
                            *current = parsed;
                        }
                        if let Ok(mut stored) = raw_out.lock() {
                            *stored = Some(raw.clone());
                        }
                        debug!("NDI transport: {raw} -> {}", parsed.label());
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn parse_transport(log: &str) -> Option<String> {
    log.lines().rev().find_map(|line| {
        line.split_once("receiving via ")
            .map(|(_, transport)| transport.trim().to_string())
            .filter(|transport| !transport.is_empty())
    })
}

fn map_transport(raw: &str) -> TransportKind {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("multicast") {
        TransportKind::Multicast
    } else if lower.contains("quic") || lower.contains("rudp") {
        TransportKind::Rudp
    } else if lower.contains("tcp") {
        TransportKind::Tcp
    } else if lower.contains("udp") {
        TransportKind::Udp
    } else {
        TransportKind::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ndi_transport_lines() {
        let log = "[info] Camera receiving via multi-TCP\n\
                   [info] Camera receiving via UDP unicast\n";
        assert_eq!(parse_transport(log).as_deref(), Some("UDP unicast"));
        assert_eq!(map_transport("multi-TCP"), TransportKind::Tcp);
        assert_eq!(map_transport("single-TCP"), TransportKind::Tcp);
        assert_eq!(map_transport("UDP unicast"), TransportKind::Udp);
        assert_eq!(map_transport("QUIC"), TransportKind::Rudp);
        assert_eq!(map_transport("UDP multicast"), TransportKind::Multicast);
    }
}
