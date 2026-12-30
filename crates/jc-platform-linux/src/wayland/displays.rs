//! The monitor list on GNOME, read from Mutter's display settings
//! (`org.gnome.Mutter.DisplayConfig`), and the map between the compositor's stage
//! coordinates and the desktop coordinates `jc-proto` uses.
//!
//! **Stage and desktop.** The portals and libei speak in the compositor's stage coordinates.
//! When Mutter's layout mode is physical, those already are physical pixels. When it is
//! logical (fractional scaling), a monitor at scale `s` covers `1/s` of its pixels on the
//! stage. JControl's desktop coordinates are the stage's times one desktop-wide factor:
//!
//! - layout mode physical: factor 1;
//! - layout mode logical, every monitor at the same scale `s`: factor `s`, so positions and
//!   sizes are the monitors' real pixels;
//! - layout mode logical, monitors at different scales: factor 1, so the desktop stays in
//!   logical pixels. Scaling each monitor's origin by its own scale would make monitors
//!   overlap or leave gaps between them, and the crossing needs them to touch.
//!
//! One factor for every point keeps the two spaces a plain scaling of each other, which
//! [`StageMap`] does both ways.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use futures_util::StreamExt;
use jc_core::msg::{Monitor, Monitors, Orientation, Position};
use jc_core::platform::{Displays, DisplaysChanged, PlatformError, Sink};
use zbus::OwnedVariant as OwnedValue;

const DESTINATION: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const INTERFACE: &str = "org.gnome.Mutter.DisplayConfig";

/// How long [`GnomeDisplays::monitors`] waits for Mutter's answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// The scaling between the compositor's stage coordinates and JControl's desktop
/// coordinates, the same for every point ([module docs](self)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StageMap {
    factor: f64,
}

impl Default for StageMap {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl StageMap {
    /// Stage and desktop coordinates are the same.
    pub const IDENTITY: Self = Self { factor: 1.0 };

    /// Desktop pixels per stage pixel. Always finite and positive.
    #[must_use]
    pub const fn factor(self) -> f64 {
        self.factor
    }

    /// The desktop position of a point on the stage, rounded down to its pixel.
    #[must_use]
    pub fn to_desktop(self, x: f64, y: f64) -> Position {
        Position {
            x: to_i32((x * self.factor).floor()),
            y: to_i32((y * self.factor).floor()),
        }
    }

    /// The stage position of a desktop pixel's top-left corner.
    #[must_use]
    pub fn to_stage(self, at: Position) -> (f64, f64) {
        (f64::from(at.x) / self.factor, f64::from(at.y) / self.factor)
    }

    /// A desktop coordinate on the stage, rounded to the nearest stage pixel.
    #[must_use]
    pub fn coordinate_to_stage(self, desktop: i32) -> i32 {
        to_i32((f64::from(desktop) / self.factor).round())
    }
}

/// Saturates a float into `i32`; NaN becomes 0.
fn to_i32(value: f64) -> i32 {
    if value.is_nan() {
        0
    } else {
        // Clamped into range first, so the cast only drops the fraction.
        value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

/// Saturates a non-negative float into `u32`.
fn to_u32(value: f64) -> u32 {
    if value.is_nan() || value <= 0.0 {
        0
    } else {
        // Clamped into range first, so the cast only drops the fraction.
        value.min(f64::from(u32::MAX)) as u32
    }
}

/// How Mutter lays out its stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutMode {
    /// Stage coordinates are logical pixels: a monitor at scale `s` covers its pixels / `s`.
    Logical,
    /// Stage coordinates are physical pixels.
    Physical,
}

/// One logical monitor from Mutter's current state: a monitor, or several mirrored ones.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LogicalMonitor {
    /// Its top-left corner on the stage.
    pub x: i32,
    /// Its top-left corner on the stage.
    pub y: i32,
    /// Its scale.
    pub scale: f64,
    /// Mutter's transform: 0 to 3 turn it by quarter turns, 4 to 7 also flip it.
    pub transform: u32,
    /// Whether it is the primary monitor.
    pub primary: bool,
    /// The current mode of its first monitor, as the panel reports it: width then height.
    /// `None` when Mutter reported no current mode.
    pub mode: Option<(u32, u32)>,
    /// The name the display settings show for its first monitor.
    pub name: String,
}

/// What [`layout`] needs from Mutter's `GetCurrentState`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DisplayState {
    /// The layout mode.
    pub layout_mode: LayoutMode,
    /// The logical monitors, in Mutter's order.
    pub monitors: Vec<LogicalMonitor>,
}

/// A scale as [`Monitor::scale_percent`]; one that is no number or out of range is
/// [`Monitor::NO_SCALE`].
fn scale_percent(scale: f64) -> u16 {
    let percent = (scale * 100.0).round();
    if percent >= f64::from(*Monitor::SCALES.start())
        && percent <= f64::from(*Monitor::SCALES.end())
    {
        // In range, so the cast only drops a fraction that rounding already removed.
        percent as u16
    } else {
        Monitor::NO_SCALE
    }
}

/// Turns Mutter's state into the monitor list, in desktop coordinates, and the stage map.
/// A logical monitor with no current mode is left out.
pub(crate) fn layout(state: &DisplayState) -> (Monitors, StageMap) {
    let first_scale = state.monitors.first().map_or(1.0, |m| m.scale);
    let uniform = state
        .monitors
        .iter()
        .all(|m| (m.scale - first_scale).abs() < 1e-6);
    let factor = match state.layout_mode {
        LayoutMode::Logical if uniform && first_scale.is_finite() && first_scale > 0.0 => {
            first_scale
        }
        LayoutMode::Logical | LayoutMode::Physical => 1.0,
    };
    let map = StageMap { factor };

    let monitors = state
        .monitors
        .iter()
        .filter_map(|lm| {
            let (mode_width, mode_height) = lm.mode?;
            let turned = matches!(lm.transform % 4, 1 | 3);
            let (pixels_wide, pixels_tall) = if turned {
                (mode_height, mode_width)
            } else {
                (mode_width, mode_height)
            };
            // The monitor's size in desktop pixels: its real pixels, unless the desktop is
            // logical while this monitor is scaled.
            let (width, height) = match state.layout_mode {
                LayoutMode::Physical => (pixels_wide, pixels_tall),
                LayoutMode::Logical => {
                    let per_pixel = factor / lm.scale;
                    if (per_pixel - 1.0).abs() < 1e-6 {
                        (pixels_wide, pixels_tall)
                    } else {
                        (
                            to_u32((f64::from(pixels_wide) * per_pixel).round()),
                            to_u32((f64::from(pixels_tall) * per_pixel).round()),
                        )
                    }
                }
            };
            let origin = Position {
                x: to_i32((f64::from(lm.x) * factor).round()),
                y: to_i32((f64::from(lm.y) * factor).round()),
            };
            let orientation = match lm.transform % 4 {
                1 => Orientation::Portrait,
                2 => Orientation::LandscapeFlipped,
                3 => Orientation::PortraitFlipped,
                _ => Orientation::Landscape,
            };
            Some(Monitor {
                name: lm.name.clone(),
                origin,
                width,
                height,
                orientation,
                primary: lm.primary,
                scale_percent: scale_percent(match state.layout_mode {
                    // Desktop pixels are real pixels, `scale` of them to a unit.
                    LayoutMode::Physical => lm.scale,
                    // The desktop is the stage scaled by `factor`, and the stage's pixels
                    // are the units.
                    LayoutMode::Logical => factor,
                }),
            })
        })
        .collect();
    (Monitors(monitors), map)
}

/// A monitor's id in `GetCurrentState`: connector, vendor, product and serial.
type MonitorSpec = (String, String, String, String);
/// A mode: id, width, height, refresh rate, preferred scale, supported scales, properties.
type Mode = (
    String,
    i32,
    i32,
    f64,
    f64,
    Vec<f64>,
    HashMap<String, OwnedValue>,
);
/// A physical monitor: its id, its modes and its properties.
type PhysicalMonitor = (MonitorSpec, Vec<Mode>, HashMap<String, OwnedValue>);
/// A logical monitor: x, y, scale, transform, primary, its monitors and its properties.
type Logical = (
    i32,
    i32,
    f64,
    u32,
    bool,
    Vec<MonitorSpec>,
    HashMap<String, OwnedValue>,
);
/// `GetCurrentState`'s reply.
type CurrentState = (
    u32,
    Vec<PhysicalMonitor>,
    Vec<Logical>,
    HashMap<String, OwnedValue>,
);

fn os_error(op: &'static str, error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

fn bool_property(properties: &HashMap<String, OwnedValue>, key: &str) -> bool {
    properties
        .get(key)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

/// Turns a `GetCurrentState` reply into a [`DisplayState`].
fn display_state(reply: CurrentState) -> DisplayState {
    let (_serial, physical, logical, properties) = reply;
    let layout_mode = match properties
        .get("layout-mode")
        .and_then(|value| u32::try_from(value).ok())
    {
        Some(1) => LayoutMode::Logical,
        _ => LayoutMode::Physical,
    };
    let monitors = logical
        .into_iter()
        .map(|(x, y, scale, transform, primary, specs, _props)| {
            let found = specs
                .first()
                .and_then(|spec| physical.iter().find(|(id, _, _)| id == spec));
            let mode = found.and_then(|(_, modes, _)| {
                modes
                    .iter()
                    .find(|mode| bool_property(&mode.6, "is-current"))
                    .and_then(|mode| {
                        Some((u32::try_from(mode.1).ok()?, u32::try_from(mode.2).ok()?))
                    })
            });
            let name = found
                .and_then(|((connector, vendor, product, _), _, props)| {
                    props
                        .get("display-name")
                        .and_then(|value| String::try_from(value.clone()).ok())
                        .or_else(|| {
                            let joined = format!("{vendor} {product}");
                            let joined = joined.trim();
                            Some(if joined.is_empty() {
                                connector.clone()
                            } else {
                                joined.to_owned()
                            })
                        })
                })
                .unwrap_or_default();
            LogicalMonitor {
                x,
                y,
                scale,
                transform,
                primary,
                mode,
                name,
            }
        })
        .collect();
    DisplayState {
        layout_mode,
        monitors,
    }
}

async fn proxy(connection: &zbus::Connection) -> Result<zbus::Proxy<'static>, PlatformError> {
    zbus::Proxy::new(connection, DESTINATION, PATH, INTERFACE)
        .await
        .map_err(|e| os_error("DisplayConfig", e))
}

/// Reads Mutter's current state.
async fn read_state(proxy: &zbus::Proxy<'_>) -> Result<DisplayState, PlatformError> {
    let reply: CurrentState = proxy
        .call("GetCurrentState", &())
        .await
        .map_err(|e| os_error("GetCurrentState", e))?;
    Ok(display_state(reply))
}

/// Reads the monitor list and the stage map from Mutter.
///
/// # Errors
/// [`PlatformError::Os`] when Mutter's display settings could not be read, such as on a
/// desktop other than GNOME.
pub async fn read_layout(
    connection: &zbus::Connection,
) -> Result<(Monitors, StageMap), PlatformError> {
    let proxy = proxy(connection).await?;
    Ok(layout(&read_state(&proxy).await?))
}

/// Reads the [`StageMap`] from Mutter.
///
/// # Errors
/// As [`read_layout`].
pub async fn read_stage_map(connection: &zbus::Connection) -> Result<StageMap, PlatformError> {
    Ok(read_layout(connection).await?.1)
}

enum Request {
    Monitors(mpsc::Sender<Result<Monitors, PlatformError>>),
    Watch(Sink<DisplaysChanged>),
}

/// [`Displays`] on GNOME: reads Mutter's display settings over D-Bus, on a thread of its own
/// so that the calls work from any thread, inside an async runtime or not.
#[derive(Debug)]
pub struct GnomeDisplays {
    requests: tokio::sync::mpsc::UnboundedSender<Request>,
}

impl GnomeDisplays {
    /// Connects to the session bus on a new thread.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread could not start.
    pub fn new() -> Result<Self, PlatformError> {
        let (requests, receiver) = tokio::sync::mpsc::unbounded_channel();
        thread::Builder::new()
            .name(String::from("jc-gnome-displays"))
            .spawn(move || serve(receiver))
            .map_err(|e| os_error("spawn display thread", e))?;
        Ok(Self { requests })
    }

    fn send(&self, request: Request) -> Result<(), PlatformError> {
        self.requests
            .send(request)
            .map_err(|_| os_error("DisplayConfig", "the display thread stopped"))
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Monitors(_) => "Monitors",
            Self::Watch(_) => "Watch",
        })
    }
}

impl Displays for GnomeDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.send(Request::Monitors(reply))?;
        answer
            .recv_timeout(ANSWER_TIMEOUT)
            .map_err(|e| os_error("GetCurrentState", e))?
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        self.send(Request::Watch(sink))
    }
}

/// The display thread: answers requests and turns `MonitorsChanged` into
/// [`DisplaysChanged`] until the [`GnomeDisplays`] is dropped.
fn serve(mut requests: tokio::sync::mpsc::UnboundedReceiver<Request>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async move {
        let connection = zbus::Connection::session()
            .await
            .map_err(|e| os_error("session bus", e));
        let proxy = match &connection {
            Ok(connection) => proxy(connection).await,
            Err(e) => Err(e.clone()),
        };
        let mut changes = match &proxy {
            Ok(proxy) => proxy.receive_signal("MonitorsChanged").await.ok(),
            Err(_) => None,
        };
        let mut watcher: Option<Sink<DisplaysChanged>> = None;
        loop {
            tokio::select! {
                request = requests.recv() => match request {
                    None => break,
                    Some(Request::Watch(sink)) => watcher = Some(sink),
                    Some(Request::Monitors(reply)) => {
                        let result = match &proxy {
                            Ok(proxy) => read_state(proxy).await.map(|state| layout(&state).0),
                            Err(e) => Err(e.clone()),
                        };
                        // The caller may have timed out and gone; nothing to do then.
                        let _ = reply.send(result);
                    }
                },
                Some(_) = async {
                    match changes.as_mut() {
                        Some(stream) => stream.next().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some(sink) = &watcher {
                        sink.push(DisplaysChanged);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(x: i32, y: i32, scale: f64, mode: (u32, u32)) -> LogicalMonitor {
        LogicalMonitor {
            x,
            y,
            scale,
            transform: 0,
            primary: x == 0 && y == 0,
            mode: Some(mode),
            name: String::from("Dell Inc. 27\""),
        }
    }

    #[test]
    fn a_physical_layout_reports_the_stage_as_is() {
        let state = DisplayState {
            layout_mode: LayoutMode::Physical,
            monitors: vec![
                monitor(0, 0, 1.0, (2560, 1440)),
                monitor(2560, 0, 2.0, (3840, 2160)),
            ],
        };
        let (monitors, map) = layout(&state);
        assert_eq!(map, StageMap::IDENTITY);
        assert_eq!(monitors.0[1].origin, Position { x: 2560, y: 0 });
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (3840, 2160));
        assert!(monitors.0[0].primary);
        // Real pixels, so each monitor's own scale says how many make a unit.
        assert_eq!(monitors.0[0].scale_percent, 100);
        assert_eq!(monitors.0[1].scale_percent, 200);
    }

    #[test]
    fn a_logical_layout_at_one_scale_reports_real_pixels() {
        // Two 4K monitors at 150%: each covers 2560 by 1440 of the stage.
        let state = DisplayState {
            layout_mode: LayoutMode::Logical,
            monitors: vec![
                monitor(0, 0, 1.5, (3840, 2160)),
                monitor(2560, 0, 1.5, (3840, 2160)),
            ],
        };
        let (monitors, map) = layout(&state);
        assert!((map.factor() - 1.5).abs() < f64::EPSILON);
        assert_eq!(monitors.0[1].origin, Position { x: 3840, y: 0 });
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (3840, 2160));
        // The right edge of the first is the left edge of the second.
        let first = &monitors.0[0];
        assert_eq!(
            first.origin.x + i32::try_from(first.width).expect("fits"),
            monitors.0[1].origin.x
        );
        // The stage point at the second monitor's left edge maps to its desktop edge.
        assert_eq!(map.to_desktop(2560.0, 10.0), Position { x: 3840, y: 15 });
        assert_eq!(map.to_stage(Position { x: 3840, y: 15 }), (2560.0, 10.0));
        assert_eq!(map.coordinate_to_stage(3840), 2560);
        assert_eq!(monitors.0[0].scale_percent, 150);
        assert_eq!(monitors.0[1].scale_percent, 150);
    }

    #[test]
    fn a_logical_layout_at_mixed_scales_stays_logical_and_touching() {
        // A 4K laptop panel at 200% left of a 1080p monitor at 100%.
        let state = DisplayState {
            layout_mode: LayoutMode::Logical,
            monitors: vec![
                monitor(0, 0, 2.0, (3840, 2160)),
                monitor(1920, 0, 1.0, (1920, 1080)),
            ],
        };
        let (monitors, map) = layout(&state);
        assert_eq!(map, StageMap::IDENTITY);
        assert_eq!((monitors.0[0].width, monitors.0[0].height), (1920, 1080));
        assert_eq!(monitors.0[1].origin, Position { x: 1920, y: 0 });
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (1920, 1080));
        // The desktop is in units already, on both.
        assert_eq!(monitors.0[0].scale_percent, 100);
        assert_eq!(monitors.0[1].scale_percent, 100);
    }

    #[test]
    fn a_scale_that_is_no_number_counts_as_none() {
        assert_eq!(scale_percent(1.25), 125);
        for odd in [f64::NAN, f64::INFINITY, 0.0, -2.0, 0.49, 10.01] {
            assert_eq!(scale_percent(odd), Monitor::NO_SCALE, "{odd}");
        }
    }

    #[test]
    fn a_turned_monitor_stands_tall() {
        let mut tall = monitor(0, 0, 1.0, (1920, 1080));
        tall.transform = 1;
        let mut flipped = monitor(1080, 0, 1.0, (1920, 1080));
        flipped.transform = 6; // flipped and upside down
        let state = DisplayState {
            layout_mode: LayoutMode::Physical,
            monitors: vec![tall, flipped],
        };
        let (monitors, _) = layout(&state);
        assert_eq!(monitors.0[0].orientation, Orientation::Portrait);
        assert_eq!((monitors.0[0].width, monitors.0[0].height), (1080, 1920));
        assert_eq!(monitors.0[0].resolution(), (1920, 1080));
        assert_eq!(monitors.0[1].orientation, Orientation::LandscapeFlipped);
        assert_eq!((monitors.0[1].width, monitors.0[1].height), (1920, 1080));
    }

    #[test]
    fn a_monitor_without_a_current_mode_is_left_out() {
        let mut off = monitor(1920, 0, 1.0, (1920, 1080));
        off.mode = None;
        let state = DisplayState {
            layout_mode: LayoutMode::Physical,
            monitors: vec![monitor(0, 0, 1.0, (1920, 1080)), off],
        };
        assert_eq!(layout(&state).0.0.len(), 1);
    }

    #[test]
    fn a_reply_from_mutter_becomes_the_state() {
        let spec = (
            String::from("DP-1"),
            String::from("DEL"),
            String::from("DELL U2720Q"),
            String::from("ABC123"),
        );
        let mut current = HashMap::new();
        current.insert(String::from("is-current"), OwnedValue::from(true));
        let modes = vec![
            (
                String::from("3840x2160@60"),
                3840,
                2160,
                60.0,
                1.5,
                vec![1.0, 1.5, 2.0],
                current,
            ),
            (
                String::from("1920x1080@60"),
                1920,
                1080,
                60.0,
                1.0,
                vec![1.0],
                HashMap::new(),
            ),
        ];
        let mut monitor_props = HashMap::new();
        monitor_props.insert(
            String::from("display-name"),
            OwnedValue::try_from(zbus::Variant::from("Dell 27\"")).expect("owned"),
        );
        let mut props = HashMap::new();
        props.insert(String::from("layout-mode"), OwnedValue::from(1_u32));
        let reply: CurrentState = (
            7,
            vec![(spec.clone(), modes, monitor_props)],
            vec![(-100, 50, 1.5, 0, true, vec![spec], HashMap::new())],
            props,
        );
        let state = display_state(reply);
        assert_eq!(state.layout_mode, LayoutMode::Logical);
        assert_eq!(
            state.monitors,
            vec![LogicalMonitor {
                x: -100,
                y: 50,
                scale: 1.5,
                transform: 0,
                primary: true,
                mode: Some((3840, 2160)),
                name: String::from("Dell 27\""),
            }]
        );
    }
}
