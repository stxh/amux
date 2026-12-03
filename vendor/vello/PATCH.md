# Vendored Vello 0.8.0

This is an unmodified copy of the `vello` 0.8.0 crate from crates.io except for
the changes described below.

## Why

Vello initialises its compute pipelines on several threads (two on most
machines) by default. On Windows, wgpu's WGL backend holds the OpenGL context
while a pipeline is compiled and panics if another thread cannot acquire the
context within one second:

```
Could not lock adapter context. This is most-likely a deadlock.
```

The second thread then panics Vello's scoped thread, and the application aborts
before the first frame. Slow OpenGL drivers need longer than that second per
pipeline; the old Intel driver 21.20.16.5174 (Skylake) is one of them. That
driver is also the one amux uses after `src/gpu.rs` falls back from D3D12 to
OpenGL, so the fallback could not paint anything.

## The change

`RendererOptions::default()` now sets `num_init_threads: Some(1)` on Windows, so
the shaders are built serially and never contend for the WGL lock. The existing
macOS behaviour (`Some(1)`) is unchanged; other platforms keep the upstream
default (`None`).

The diff is:

```diff
             #[cfg(target_os = "macos")]
             num_init_threads: NonZeroUsize::new(1),
+            #[cfg(target_os = "windows")]
+            num_init_threads: NonZeroUsize::new(1),
+            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
             num_init_threads: None,
```

## Lint cleanup

`src/scene.rs` carried five `#[expect(single_use_lifetimes)]` attributes around
methods with a single lifetime. The upstream false positive
([rust-lang/rust#129255](https://github.com/rust-lang/rust/issues/129255)) has
since been fixed, so the expectations became unfulfilled and every build
printed five warnings. The attributes were removed; no code changed.

## Removing the patch

When Vello stops parallelising shader initialisation on Windows, or wgpu stops
using a one-second WGL lock timeout, delete this directory and the
`[patch.crates-io]` entry in the workspace `Cargo.toml`.
