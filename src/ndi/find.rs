//! NDI source discovery.

use std::ffi::{CStr, CString};
use std::sync::Arc;

use anyhow::{bail, Result};
use log::debug;

use super::bindings as sys;
use super::loader::NdiRuntime;

/// A discovered NDI source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Human readable name, e.g. `STUDIO-PC (Camera 1)`.
    pub name: String,
    /// Direct URL (`host:port`) when the runtime provides one.
    pub url: Option<String>,
}

impl Source {
    /// Exact (case-insensitive), then substring match. Used by `--source`.
    pub fn matches(&self, needle: &str) -> bool {
        let needle = needle.trim();
        if needle.is_empty() {
            return true;
        }
        if self.name.eq_ignore_ascii_case(needle) {
            return true;
        }
        self.name
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    }

    /// Value to hand to `NDIlib_recv_create_v3`. The runtime resolves the name
    /// itself, which is more robust than connecting to a cached URL.
    pub fn connect_name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Debug)]
pub struct DiscoveryOptions {
    pub show_local_sources: bool,
    pub groups: Option<String>,
    pub extra_ips: Option<String>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            show_local_sources: true,
            groups: None,
            extra_ips: None,
        }
    }
}

/// An NDI finder. Not `Sync`: NDI explicitly forbids calling the source list
/// asynchronously. The viewer owns one finder in its discovery thread.
pub struct Finder {
    _runtime: Arc<NdiRuntime>,
    instance: sys::NDIlib_find_instance_t,
    _groups: Option<CString>,
    _extra_ips: Option<CString>,
}

// The finder instance is only ever used from the thread that created it. This
// makes it possible to move it into that thread.
unsafe impl Send for Finder {}

impl Finder {
    pub fn new(runtime: Arc<NdiRuntime>, options: &DiscoveryOptions) -> Result<Self> {
        let groups = options
            .groups
            .as_ref()
            .map(|g| CString::new(g.as_str()))
            .transpose()?;
        let extra_ips = options
            .extra_ips
            .as_ref()
            .map(|i| CString::new(i.as_str()))
            .transpose()?;

        let settings = sys::NDIlib_find_create_t {
            show_local_sources: options.show_local_sources,
            p_groups: groups.as_ref().map_or(std::ptr::null(), |g| g.as_ptr()),
            p_extra_ips: extra_ips.as_ref().map_or(std::ptr::null(), |i| i.as_ptr()),
        };

        let api = runtime.api();
        let Some(create) = api.find_create_v2 else {
            bail!("the NDI runtime has no find_create_v2 entry");
        };
        // SAFETY: settings is valid for the duration of the call; the pointers
        // it contains stay alive in `groups`/`extra_ips` for as long as the
        // finder exists.
        let instance = unsafe { create(&settings) };
        if instance.is_null() {
            bail!("NDIlib_find_create_v2() returned null");
        }

        Ok(Self {
            _runtime: runtime,
            instance,
            _groups: groups,
            _extra_ips: extra_ips,
        })
    }

    /// Block until sources appear or the timeout expires. Returns true if at
    /// least one source was found.
    pub fn wait_for_sources(&self, timeout_ms: u32) -> bool {
        let api = self._runtime.api();
        match api.find_wait_for_sources {
            // SAFETY: instance is valid, timeout is plain data.
            Some(wait) => unsafe { wait(self.instance, timeout_ms) },
            None => false,
        }
    }

    /// Current source list. The returned pointers are owned by the finder, so
    /// everything is copied out immediately.
    pub fn sources(&self) -> Vec<Source> {
        let api = self._runtime.api();
        let Some(get_sources) = api.find_get_current_sources else {
            return Vec::new();
        };

        let mut count: u32 = 0;
        // SAFETY: instance is valid; `count` is a valid out pointer. The list
        // remains valid until the next finder call, and we copy it now.
        let list = unsafe { get_sources(self.instance, &mut count) };
        if list.is_null() {
            return Vec::new();
        }

        let mut sources = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            // SAFETY: the runtime returned `count` initialized entries.
            let entry = unsafe { &*list.add(index) };
            let Some(source) = source_from_raw(entry) else {
                continue;
            };
            sources.push(source);
        }

        debug!("discovery returned {} source(s)", sources.len());
        sources
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        if let Some(destroy) = self._runtime.api().find_destroy {
            // SAFETY: instance was created by this finder and is destroyed once.
            unsafe { destroy(self.instance) };
        }
    }
}

pub(crate) fn source_from_raw(raw: &sys::NDIlib_source_t) -> Option<Source> {
    if raw.p_ndi_name.is_null() {
        return None;
    }
    // SAFETY: NDI guarantees a NUL-terminated UTF-8 string.
    let name = unsafe { CStr::from_ptr(raw.p_ndi_name) }
        .to_string_lossy()
        .into_owned();
    if name.is_empty() {
        return None;
    }

    let url = if raw.p_url_address.is_null() {
        None
    } else {
        // SAFETY: same guarantee as above.
        let url = unsafe { CStr::from_ptr(raw.p_url_address) }
            .to_string_lossy()
            .into_owned();
        if url.is_empty() {
            None
        } else {
            Some(url)
        }
    };

    Some(Source { name, url })
}
