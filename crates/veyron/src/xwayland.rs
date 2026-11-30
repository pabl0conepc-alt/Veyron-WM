//! X11 applications through `xwayland-satellite`.
//!
//! Veyron does not embed an X11 window manager. Like niri and driftwm it runs
//! [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite),
//! which starts Xwayland rootless and turns every X11 window into an ordinary
//! `xdg_toplevel` on Veyron's socket, so X11 windows tile, float and get
//! decorations like any other. Veyron only picks a free display number,
//! starts the satellite and exports `DISPLAY` to the programs it launches.
//!
//! Nothing happens when `behavior.xwayland` is off or the binary is not on
//! `PATH`; Wayland clients are unaffected either way.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
    process::{Child, Command, Stdio},
};

/// Program looked up on `PATH`.
const SATELLITE: &str = "xwayland-satellite";
/// Display numbers tried, after `:0` which a host X server usually owns.
const DISPLAYS: std::ops::RangeInclusive<u32> = 1..=32;

/// The running satellite. Dropping it stops the satellite; it would also exit
/// by itself once Veyron's Wayland socket goes away.
#[derive(Debug)]
pub struct XWayland {
    child: Child,
    display: String,
}

impl XWayland {
    /// Start the satellite for the Wayland socket `wayland_display`. Returns
    /// `None` (and logs why) when X11 support is unavailable.
    pub fn start(wayland_display: &OsStr) -> Option<Self> {
        if !crate::state::on_path(SATELLITE) {
            tracing::info!(
                "{SATELLITE} is not installed: X11 applications will not open \
                 (install it to enable XWayland)"
            );
            return None;
        }
        let Some(number) = free_display(Path::new("/tmp")) else {
            tracing::warn!("no free X11 display number between :1 and :32");
            return None;
        };
        let x_display = format!(":{number}");
        let spawned = Command::new(SATELLITE)
            .arg(&x_display)
            .env("WAYLAND_DISPLAY", wayland_display)
            .env_remove("DISPLAY")
            // The satellite reports readiness to systemd when this is set;
            // that notification belongs to whoever started Veyron.
            .env_remove("NOTIFY_SOCKET")
            .stdin(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => {
                tracing::info!(display = %x_display, "XWayland started through {SATELLITE}");
                Some(Self {
                    child,
                    display: x_display,
                })
            }
            Err(error) => {
                tracing::warn!(%error, "could not start {SATELLITE}");
                None
            }
        }
    }

    /// The `DISPLAY` variable to hand to child processes.
    pub fn env(&self) -> (OsString, OsString) {
        ("DISPLAY".into(), self.display.clone().into())
    }
}

impl Drop for XWayland {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lowest display number in [`DISPLAYS`] with neither an X socket nor a
/// lock file under `tmp` (normally `/tmp`).
fn free_display(tmp: &Path) -> Option<u32> {
    DISPLAYS.into_iter().find(|number| {
        !tmp.join(format!(".X11-unix/X{number}")).exists()
            && !tmp.join(format!(".X{number}-lock")).exists()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_display_without_socket_or_lock_is_picked() {
        let tmp = std::env::temp_dir().join(format!("veyron-x11-test-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join(".X11-unix")).expect("test dir");
        assert_eq!(free_display(&tmp), Some(1));

        std::fs::write(tmp.join(".X11-unix/X1"), b"").expect("socket stand-in");
        std::fs::write(tmp.join(".X2-lock"), b"").expect("lock");
        assert_eq!(
            free_display(&tmp),
            Some(3),
            "a socket or a lock means taken"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
