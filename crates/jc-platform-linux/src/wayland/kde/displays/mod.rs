//! The monitor list on KDE Plasma, read from the compositor's Wayland outputs.
//!
//! KWin has no `org.gnome.Mutter.DisplayConfig`, and no other D-Bus service lists its
//! monitors, so [`PlasmaDisplays`] asks the compositor itself, as a Wayland client:
//!
//! - **`wl_output`** gives each monitor's connector name, the name the display settings
//!   show (its description), its current mode in real pixels and how it is turned;
//! - **`zxdg_output_v1`** gives its rectangle in KWin's global space, which is always in
//!   logical pixels: the space the InputCapture portal's zones and libei's regions use;
//! - **`kde_output_order_v1`**, where KWin offers it, gives the order of the monitors in
//!   the display settings, the first being the primary one. Without it the compositor's
//!   order stands and its first monitor is the primary.
//!
//! A monitor's scale is its real width over its logical width. From there the rules are
//! GNOME's logical layout mode ([`crate::wayland::displays`]): with one scale on every
//! monitor the desktop is in real pixels and the [`StageMap`] factor is that scale; with
//! mixed scales the desktop stays logical and the factor is 1.

mod client;

use std::sync::mpsc;
use std::time::Duration;

use jc_core::msg::Monitors;
use jc_core::platform::{Displays, DisplaysChanged, PlatformError, Sink};

use crate::wayland::displays::{DisplayState, LayoutMode, LogicalMonitor, StageMap, layout};

/// How long [`PlasmaDisplays::monitors`] waits for the display thread.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// One `wl_output` as the compositor described it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Output {
    /// Its connector name, such as `DP-1`: what `kde_output_order_v1` lists.
    pub name: String,
    /// What the display settings call it, such as the make and model.
    pub description: String,
    /// Its rectangle in the global space, in logical pixels: x, y, width, height.
    pub logical: Option<(i32, i32, i32, i32)>,
    /// Its current mode in real pixels, before turning: width, height.
    pub mode: Option<(i32, i32)>,
    /// `wl_output`'s transform: 0 to 3 turn it by quarter turns, 4 to 7 also flip it.
    pub transform: u32,
}

/// Turns the outputs into the state GNOME's layout rules take ([module docs](self)). An
/// output without a mode or a logical size yet is left out. `order` lists connector names
/// as the display settings order them; an empty one keeps the compositor's order.
pub(crate) fn display_state(outputs: &[Output], order: &[String]) -> DisplayState {
    let mut sorted: Vec<&Output> = outputs.iter().collect();
    // Stable, so outputs the order doesn't name keep the compositor's order, after the rest.
    sorted.sort_by_key(|output| {
        order
            .iter()
            .position(|name| *name == output.name)
            .unwrap_or(usize::MAX)
    });
    let monitors: Vec<LogicalMonitor> = sorted
        .into_iter()
        .filter_map(|output| {
            let (x, y, logical_width, _) = output.logical?;
            let (mode_width, mode_height) = output.mode?;
            let mode = (
                u32::try_from(mode_width).ok()?,
                u32::try_from(mode_height).ok()?,
            );
            if logical_width <= 0 || mode.0 == 0 || mode.1 == 0 {
                return None;
            }
            let pixels_wide = if output.transform % 2 == 1 {
                mode.1
            } else {
                mode.0
            };
            let scale = f64::from(pixels_wide) / f64::from(logical_width);
            let name = if output.description.is_empty() {
                output.name.clone()
            } else {
                output.description.clone()
            };
            Some(LogicalMonitor {
                x,
                y,
                scale,
                transform: output.transform,
                primary: false,
                mode: Some(mode),
                name,
            })
        })
        .collect();
    let mut state = DisplayState {
        layout_mode: LayoutMode::Logical,
        monitors,
    };
    if let Some(first) = state.monitors.first_mut() {
        first.primary = true;
    }
    state
}

/// The monitor list and the stage map for these outputs.
pub(crate) fn read(outputs: &[Output], order: &[String]) -> (Monitors, StageMap) {
    layout(&display_state(outputs, order))
}

/// A request for the display thread.
enum Request {
    Monitors(mpsc::Sender<Result<Monitors, PlatformError>>),
    StageMap(mpsc::Sender<Result<StageMap, PlatformError>>),
    Watch(Sink<DisplaysChanged>),
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Monitors(_) => "Monitors",
            Self::StageMap(_) => "StageMap",
            Self::Watch(_) => "Watch",
        })
    }
}

fn os_error(op: &'static str, error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

/// [`Displays`] on KDE Plasma ([module docs](self)). A thread of its own holds the Wayland
/// connection, so the calls work from any thread, inside an async runtime or not; it ends
/// when this is dropped.
#[derive(Debug)]
pub struct PlasmaDisplays {
    requests: client::Requests<Request>,
}

impl PlasmaDisplays {
    /// Starts the display thread, which connects to the compositor named by
    /// `WAYLAND_DISPLAY`.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread could not start. Failing to reach the
    /// compositor is reported by each later call instead.
    pub fn new() -> Result<Self, PlatformError> {
        Self::with(client::from_env)
    }

    fn with(connect: client::Connect) -> Result<Self, PlatformError> {
        Ok(Self {
            requests: client::spawn(connect)?,
        })
    }

    /// The factor between KWin's logical space, which the portals and libei use, and
    /// JControl's desktop coordinates ([module docs](self)).
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the compositor could not be reached.
    pub fn stage_map(&mut self) -> Result<StageMap, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(Request::StageMap(reply))?;
        answer
            .recv_timeout(ANSWER_TIMEOUT)
            .map_err(|e| os_error("wl_output", e))?
    }
}

impl Displays for PlasmaDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.requests.send(Request::Monitors(reply))?;
        answer
            .recv_timeout(ANSWER_TIMEOUT)
            .map_err(|e| os_error("wl_output", e))?
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        self.requests.send(Request::Watch(sink))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use jc_core::msg::{Orientation, Position};

    /// A stage map with this factor, as every monitor at that scale gives.
    pub(crate) fn map_at(scale: f64) -> StageMap {
        let mode = 1000_u32;
        let logical = (f64::from(mode) / scale).round() as i32;
        let output = Output {
            name: String::from("DP-1"),
            logical: Some((0, 0, logical, logical)),
            mode: Some((mode as i32, mode as i32)),
            ..Output::default()
        };
        read(&[output], &[]).1
    }

    fn output(name: &str, logical: (i32, i32, i32, i32), mode: (i32, i32)) -> Output {
        Output {
            name: String::from(name),
            description: format!("Monitor on {name}"),
            logical: Some(logical),
            mode: Some(mode),
            transform: 0,
        }
    }

    #[test]
    fn unscaled_monitors_are_reported_as_they_are() {
        let outputs = [
            output("DP-1", (0, 0, 1920, 1080), (1920, 1080)),
            output("HDMI-A-1", (1920, 0, 2560, 1440), (2560, 1440)),
        ];
        let (monitors, map) = read(&outputs, &[]);
        assert_eq!(map, StageMap::IDENTITY);
        assert_eq!(monitors.0.len(), 2);
        assert_eq!(monitors.0[0].name, "Monitor on DP-1");
        assert!(monitors.0[0].primary);
        assert!(!monitors.0[1].primary);
        assert_eq!(monitors.0[1].origin, Position { x: 1920, y: 0 });
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (2560, 1440));
    }

    #[test]
    fn one_scale_everywhere_reports_real_pixels() {
        // Two 4K monitors at 150 %: 2560 logical pixels wide each.
        let outputs = [
            output("DP-1", (0, 0, 2560, 1440), (3840, 2160)),
            output("DP-2", (2560, 0, 2560, 1440), (3840, 2160)),
        ];
        let (monitors, map) = read(&outputs, &[]);
        assert!((map.factor() - 1.5).abs() < 1e-9);
        assert_eq!(monitors.0[1].origin, Position { x: 3840, y: 0 });
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (3840, 2160));
    }

    #[test]
    fn mixed_scales_stay_logical_and_touching() {
        let outputs = [
            output("eDP-1", (0, 0, 1280, 800), (2560, 1600)),
            output("DP-1", (1280, 0, 1920, 1080), (1920, 1080)),
        ];
        let (monitors, map) = read(&outputs, &[]);
        assert_eq!(map, StageMap::IDENTITY);
        assert_eq!((monitors.0[0].width, monitors.0[0].height), (1280, 800));
        assert_eq!(monitors.0[1].origin, Position { x: 1280, y: 0 });
    }

    #[test]
    fn a_turned_monitor_stands_tall_and_keeps_its_scale() {
        let mut tall = output("DP-2", (1920, 0, 1080, 1920), (1920, 1080));
        tall.transform = 1;
        let outputs = [output("DP-1", (0, 0, 1920, 1080), (1920, 1080)), tall];
        let (monitors, map) = read(&outputs, &[]);
        assert_eq!(map, StageMap::IDENTITY);
        assert_eq!(monitors.0[1].orientation, Orientation::Portrait);
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (1080, 1920));
    }

    #[test]
    fn the_display_settings_order_names_the_primary() {
        let outputs = [
            output("DP-1", (0, 0, 1920, 1080), (1920, 1080)),
            output("HDMI-A-1", (1920, 0, 1920, 1080), (1920, 1080)),
        ];
        let order = [String::from("HDMI-A-1"), String::from("DP-1")];
        let (monitors, _) = read(&outputs, &order);
        assert_eq!(monitors.0[0].name, "Monitor on HDMI-A-1");
        assert!(monitors.0[0].primary);
        assert!(!monitors.0[1].primary);
    }

    #[test]
    fn an_output_not_yet_described_is_left_out() {
        let mut half = output("DP-2", (1920, 0, 1920, 1080), (1920, 1080));
        half.logical = None;
        let mut no_mode = output("DP-3", (3840, 0, 1920, 1080), (1920, 1080));
        no_mode.mode = None;
        let outputs = [
            output("DP-1", (0, 0, 1920, 1080), (1920, 1080)),
            half,
            no_mode,
        ];
        let (monitors, _) = read(&outputs, &[]);
        assert_eq!(monitors.0.len(), 1);
    }

    #[test]
    fn without_a_description_the_connector_names_it() {
        let mut bare = output("DP-1", (0, 0, 1920, 1080), (1920, 1080));
        bare.description.clear();
        let (monitors, _) = read(&[bare], &[]);
        assert_eq!(monitors.0[0].name, "DP-1");
    }
}
