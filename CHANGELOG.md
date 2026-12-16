# Changelog

## 0.5.0 — 2026-12-16

### New
- **Fluent shell** (`[shell] style = "fluent"`): taskbar with a start menu, quick settings,
  notification centre with a calendar, snap layouts on `super+z`, and task view on `super+tab`
  with live window pictures. Title buttons sit on the right.
- **Glass shell**: menu bar, dock, control centre, app grid and frosted glass.
- **Video and shader wallpapers**: `[wallpaper] video = "..."` decodes on the GPU when VA-API
  is there. The `super+w` picker lists videos with a ▶ card, and "+" adds mp4/webm/mkv/mov.
  Built-in animated shaders cost almost no CPU. The video pauses under fullscreen windows
  and on battery.
- **Rices**: a whole look in one go, including shell, design, palette, wallpaper and app colours.
  Use `veyronctl rice list|apply|save|export|import|random|undo`. Six rices come built in.
- **Desktop widgets** between the wallpaper and the windows, with an edit mode to move and resize them.
- **Utilities**:
  - clipboard history on `super+v`;
  - shortcut sheet on `super+/`;
  - do not disturb with a timer;
  - night light through the screen's gamma table, on a schedule.
- **Welcome screen** on first login: pick a rice and see the main shortcuts.
- **Larry**: a desktop pet and agent sidebar inside the compositor.
- Settings app: themes, icon themes, shortcuts, night light.

### Better
- Shared design tokens and a component kit, used by every shell.
- Spring presets and a reduced-motion setting for every animation.
- An invalid key in the configuration skips only that part. The rest still loads.

### Fixed
- Switching from one video wallpaper to another no longer flashes the still picture.
- Hiding a layer-shell window no longer disconnects its client.
- The glass top bar hides under fullscreen windows.
