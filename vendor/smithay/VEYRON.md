# Smithay 0.7.0, patched for Veyron

Copy of the crates.io `smithay` 0.7.0 package (`.github` and `.cargo-ok` left
out), used through `[patch.crates-io]` in the workspace `Cargo.toml`.

One change, backported from upstream commit
`ed563d9367` ("wlr_layer, session_lock: skip the pre-commit hook once the role
object is destroyed"):

- `src/wayland/shell/wlr_layer/handlers.rs`: the layer surface pre-commit hook
  returns early when the `zwlr_layer_surface_v1` is no longer alive.
- `src/wayland/session_lock/lock.rs`: same for `ext_session_lock_surface_v1`.

Why: destroying a layer surface resets its cached state (size 0, no anchors)
but leaves the hook on the `wl_surface`. GTK hides a layer-shell window by
destroying the role object and committing a null buffer on the same surface;
the hook then posted "width 0 requested without setting left and right
anchors" and the client was disconnected. Regression test:
`hiding_a_layer_window_keeps_the_client_connected` in
`crates/veyron/tests/headless.rs`.

Remove this directory and the `[patch.crates-io]` entry once Veyron moves to a
Smithay release that contains the fix (0.7.0 does not).

Also: `src/lib.rs` starts with `#![allow(warnings, clippy::all)]`. Cargo caps
lints for crates.io dependencies but not for path dependencies, so without it
`cargo clippy -- -D warnings` would fail on Smithay's own warnings.
