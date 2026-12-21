# Known issues

- The Larry sidebar: keys typed into its fields do not repeat when held (the
  compositor does not repeat keys for its own widgets yet); rows appear
  without the entry animation the GTK version had; the Processos list does
  not show the malware database line.
- The standalone session (`--drm`: DRM/KMS, GBM, libinput, libseat) builds,
  passes clippy and fails cleanly when the seat is taken, but has not yet been
  started from a TTY or display manager on the target laptop. Check first:
  the panel lights up at its preferred mode, the pointer moves (hardware
  cursor plane), `ctrl+alt+F2` and back resumes the picture, the `[input]`
  layout applies, and a GL client (kitty, foot) maps.
- The standalone session drives one display: the internal panel when it is
  connected, else the first connected connector. Other monitors stay dark;
  when the driven one disconnects the next connected one takes over, keeping
  the first output name. There is no output scaling or rotation.

- The nested GLES compositor has not yet been visually exercised in the target
  Plasma Wayland session. Headless integration tests do not validate GPU
  presentation.
- Sparse 2D workspace navigation, transfer and state coordinates now have
  passing CI coverage. The visible nested title indicator and navigation still
  need validation in the target Plasma session.
- Floating windows can be moved (`super` + left drag) and resized (`super` +
  right drag, or `super` + `shift` + left drag) with the pointer, and clients
  can start the same grabs from their own title bars (`xdg_toplevel.move/resize`).
  Tiled windows are resized the same way against their neighbours (split
  tree, column width, master ratio) but cannot be moved by dragging; the
  pointer path of tiled resizing was checked through the core and the
  keyboard/IPC path on screen, not with a real mouse drag. Menus take the
  keyboard and pointer through `xdg_popup.grab` (keyboard handover is tested
  headlessly); drag-and-drop is not wired, and the pointer side of the grabs
  has not been runtime-tested (the harness cannot inject pointer input).
- Rendering now uses Smithay's output damage tracker and buffer age when
  available. The nested implementation has not yet been runtime-checked on the
  target EGL driver, and must fall back to full redraw if age is unavailable.
- Layouts (master-stack, dwindle, auto), smart gaps, window rules, scratchpad
  and per-app floating geometry memory exist in the core and are unit-tested.
  Rules now match the real app id and title the client announces on its first
  commit, but they have not been visually validated in a nested session.
- The nested scene graph animates window positions between layouts and slides a
  newly active workspace in from the direction of travel, with a per-rule
  `animation = false` opt-out. New windows rise
  24 px and fade in; client sizes still configure at their target, closing is
  not animated, and no visible nested-session check has
  been performed.
- The renderer draws each window with the opacity its rules request (scene
  elements are built per window instead of with one space-wide alpha). Blur
  reaches the snapshot but is not drawn; rounded corners and shadows are
  absent. Opacity has compiled and passed headless tests only, with no visual
  check on the target GPU.
- Snap zones, picture-in-picture, window groups and smart focus are implemented
  and tested in the core, and reach the compositor through the snapshot, but
  they have not been exercised in a nested session.
- Pointer tiling (`tree`) moves focus and windows in list order, not by
  direction across the split tree. Split borders can be moved (pointer and
  `resize`); the ratios are not saved by session recall.
- Canvas zoom scales client buffers, so zoomed-in text is blurry, and
  zoomed windows lose the shader decorations (rounded corners, shadows).
  Pointer input while zoomed was checked by reasoning and code paths, not
  yet clicked through on hardware; drag-to-move uses canvas coordinates.
- Touchpad swipes act once when the fingers lift; the view does not follow
  the fingers continuously as in niri. Gestures were tested through the
  recogniser's unit tests only, not yet on a physical touchpad. There is no
  exposé-style overview grid.
- Veyron Profiles are parsed, validated and applied by the core and accepted by
  the action/IPC grammar; `super+p` cycles them with `profile next`. The
  renderer still ignores the motion settings a profile can change.
- The launcher resolves XDG desktop entries by name or id and starts the command
  directly. It refuses `Terminal=true` entries, ignores desktop actions and does
  not use D-Bus activation, so applications relying on either need an explicit
  `spawn` binding.
- `zwlr_layer_shell_v1` surfaces receive frame callbacks and pointer input
  (overlay/top layers above windows, bottom/background layers where no window
  is), and their exclusive zones shrink the tiling/floating viewport.
  Keyboard interactivity is honoured: a mapped overlay/top surface asking for
  `exclusive` holds the keyboard until it unmaps (compositor bindings still
  work), `on_demand` surfaces take it on click and give it back when a window
  is clicked or focused, `none` never gets it. Exclusive zones and exclusive
  keyboard focus are covered by headless tests; click-to-focus for
  `on_demand` is untested (the harness cannot inject pointer input), and none
  of it has been checked with real waybar/rofi/fuzzel in a nested session.
- While a window is fullscreen it covers the whole output (no outer margin,
  no panel zone) and top-layer surfaces such as bars are drawn below it; a
  launcher on the top layer is therefore hidden and does not take the
  keyboard during fullscreen. Launchers on the overlay layer are unaffected.
- Only one exclusive layer surface holds the keyboard at a time (the
  front-most, overlay before top); with several, the others wait.
- Pointer focus previously passed a surface-relative point where Smithay
  expects the surface's global origin, so clients saw wrong local coordinates;
  this is fixed and subsurfaces/popups under the pointer are now resolved.
- The workspace overview is geometry plus IPC (`veyronctl overview`); the
  compositor does not draw an overview surface.
- Smart workspace placement is off by default (`behavior.smart_workspace`). It
  learns from windows the core itself places and focuses, keeps one entry per
  app id (no title granularity), and never overrides a rule that pins a
  workspace.
- `canvas <dx> <dy>` only moves floating windows of the active workspace; tiled
  windows are untouched and each window stops at the output edge, so a canvas
  with windows already against both edges does not move.
- Veyron Recall saves and restores validated TOML through `veyronctl session
  save|restore`. Restore recreates policy state in the core; it does not launch
  applications or reconnect restored records to future client surfaces.
  Capture records the app id and title a client announces, so a saved session
  identifies windows by application.
- Multi-output policy exists in the core (runtime add/remove, per-output
  workspaces and viewports, monitor-directed focus and window/workspace moves)
  but both backends still create a single output, so per-monitor rendering is
  untested.
- XWayland needs the external `xwayland-satellite` binary; without it X11
  applications do not open.
- Screencopy offers shared-memory buffers only: no dmabuf frames, so screen
  sharing copies every frame through the CPU. Captures fail while the session
  is locked and in headless mode.
- Input methods, a stable external shell API, plugin isolation and
  multi-monitor output are not supported.
- No target-machine runtime baseline for RAM, CPU, frame pacing, startup or
  input latency has been measured. Do not make performance claims.
- IPC is local to the user's runtime directory and has message bounds and
  versioning, and its control socket is restricted to the current user.
  External plugins are not implemented; spawned commands intentionally execute
  with the user's own privileges.
- Veyron Theme generates Material You schemes and draws solid window borders;
  theme files are exported only in a real (non-headless) session. Borders are
  square (no rounded corners) and have not been visually checked on the
  target GPU. Runtime `theme`, `gaps` and `opacity` changes are not written
  back to `veyron.toml`, so `reload` restores the file's values.
- On Intel HD Graphics 3000 in the nested window, the faint outer edge of the
  GPU shadows shows a slight dotted (dithered) pattern. It is cosmetic; the
  `flat` design draws no shadows and avoids it.
- `install.sh` supports glibc systems only (no Alpine or other musl systems)
  and cannot install system packages on image-based systems such as Fedora
  Atomic: it warns and leaves the libraries to the user.
