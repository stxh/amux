//! Display-driver aware wgpu backend selection.
//!
//! Xilem creates its wgpu instance with [`wgpu::Backends::default`], which on
//! Windows enables D3D12, Vulkan and OpenGL at once. A display driver that
//! only partially implements one of them can kill the process before the first
//! frame:
//!
//! * D3D12 adapter enumeration panics inside `wgpu-hal` when an old Intel
//!   driver answers a shader-model query with a model it did not advertise
//!   (`unreachable!()` in `dx12/adapter.rs`), and
//! * creating the Vulkan instance can raise a foreign (SEH) exception from the
//!   loader/driver, which Rust cannot catch; the process aborts with "Rust
//!   cannot catch foreign exceptions".
//!
//! Both were seen after switching this machine to the Intel HD 520 driver
//! 21.20.16.5174, where only the OpenGL backend still initialises. The order of
//! precedence is:
//!
//! 1. `WGPU_BACKEND` from the environment (testing escape hatch),
//! 2. `wgpu_backend` from `config.toml` (`auto` probes the driver),
//! 3. probing: D3D12 if it can create a device, otherwise OpenGL.
//!
//! `auto` is the default, so a working driver keeps D3D12 and a broken one
//! still starts. Pinning a backend in the settings overlay writes the second
//! entry and skips the probe on the next launch.

#[cfg(target_os = "windows")]
use std::panic::{self, AssertUnwindSafe};

/// Environment variable read by [`wgpu::Backends::from_env`].
const BACKEND_ENV: &str = "WGPU_BACKEND";

/// A backend the user can pin in `config.toml` and in the settings overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendChoice {
    /// Value stored in `wgpu_backend` and understood by wgpu.
    pub id: &'static str,
    /// Text the settings picker shows.
    pub label: &'static str,
    /// One line explaining when to pick it.
    pub detail: &'static str,
}

pub const BACKENDS: &[BackendChoice] = &[
    BackendChoice {
        id: "auto",
        label: "自动（探测）",
        detail: "启动时探测 D3D12，失败则回退 OpenGL",
    },
    BackendChoice {
        id: "dx12",
        label: "Direct3D 12",
        detail: "Windows 首选，旧驱动可能崩溃",
    },
    BackendChoice {
        id: "gl",
        label: "OpenGL",
        detail: "旧 Intel 驱动唯一可用的后端",
    },
    BackendChoice {
        id: "vulkan",
        label: "Vulkan",
        detail: "驱动异常时会中止进程，谨慎选择",
    },
];

/// The choice whose id matches `id`, case-insensitively.
pub fn choice(id: &str) -> Option<&'static BackendChoice> {
    let id = id.trim();
    BACKENDS
        .iter()
        .find(|choice| choice.id.eq_ignore_ascii_case(id))
}

/// `id` if known, otherwise `auto` (also for empty or hand-edited values).
pub fn normalized(id: &str) -> &'static str {
    choice(id).map_or("auto", |choice| choice.id)
}

/// Human-readable name of a stored `wgpu_backend` value.
pub fn label(id: &str) -> &'static str {
    choice(id).map_or("自动（探测）", |choice| choice.label)
}

/// Choose the wgpu backend before Xilem builds its renderer.
///
/// An explicit `WGPU_BACKEND` always wins, so any backend can still be forced
/// from the shell. On Windows an explicit `wgpu_backend` is passed through
/// verbatim (it takes effect on this launch), and `auto` probes the driver.
/// Probing only exists on Windows: other platforms keep wgpu's defaults.
///
/// The pinned choices are remedies for Windows display drivers (D3D12 vs. an
/// old Intel OpenGL driver). On macOS and Linux they are ignored: macOS only
/// has Metal, and forcing `gl` there makes wgpu fail to create a surface inside
/// the AppKit callback, which aborts the process before the first frame.
pub fn select_backend(configured: &str) {
    if std::env::var_os(BACKEND_ENV).is_some() {
        log::info!("Using wgpu backend from {BACKEND_ENV}");
        return;
    }

    if choice(configured).is_none() {
        log::warn!("Unknown wgpu_backend {configured:?} in config.toml; using auto");
    }

    #[cfg(not(target_os = "windows"))]
    {
        let requested = normalized(configured);
        if requested != "auto" {
            log::warn!(
                "Ignoring wgpu_backend {requested:?} from config.toml on this platform; \
                 the pinned backends only apply to Windows display drivers"
            );
        }
    }

    #[cfg(target_os = "windows")]
    {
        let requested = normalized(configured);
        if requested != "auto" {
            std::env::set_var(BACKEND_ENV, requested);
            log::info!("Using the wgpu backend {requested:?} from config.toml");
            return;
        }
        probe_and_choose();
    }
}

/// Probe D3D12 and fall back to OpenGL when the driver cannot create a device.
#[cfg(target_os = "windows")]
fn probe_and_choose() {
    if backend_works(wgpu::Backends::DX12) {
        // Keep Vulkan out of the instance even when D3D12 works: a broken
        // Vulkan loader aborts the process during instance creation, and the
        // terminal gains nothing from it over D3D12.
        std::env::set_var(BACKEND_ENV, "dx12");
        log::info!("Using the D3D12 wgpu backend");
        return;
    }

    if backend_works(wgpu::Backends::GL) {
        std::env::set_var(BACKEND_ENV, "gl");
        log::warn!(
            "D3D12 is not usable on this display driver; falling back to the OpenGL wgpu backend"
        );
        return;
    }

    log::warn!(
        "Neither the D3D12 nor the OpenGL wgpu backend could be initialised; \
         leaving wgpu on its defaults"
    );
}

/// Whether `backends` can enumerate an adapter and create a device.
#[cfg(target_os = "windows")]
fn backend_works(backends: wgpu::Backends) -> bool {
    // A broken driver makes wgpu-hal panic while enumerating adapters. The
    // fallback is expected, so keep the default panic message out of the log.
    let previous_hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(AssertUnwindSafe(|| probe(backends)));
    panic::set_hook(previous_hook);

    match result {
        Ok(works) => works,
        Err(_) => {
            log::warn!("wgpu backend {backends:?} panicked while probing");
            false
        }
    }
}

#[cfg(target_os = "windows")]
fn probe(backends: wgpu::Backends) -> bool {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });
    let adapters = pollster::block_on(instance.enumerate_adapters(backends));
    let Some(adapter) = adapters.first() else {
        return false;
    };

    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("amux backend probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
    }))
    .is_ok()
}
