//! [`X11Displays`]: the monitor list from RandR, and its changes.
//!
//! RandR 1.5 lists the monitors as the display settings arrange them, each with its place
//! on the root window, its size as turned and whether it is primary. The name a user knows a
//! monitor by is the model in its EDID; a monitor without one is named by its connector, such
//! as `DP-1`.

use std::sync::Arc;

use jc_core::msg::{Monitor, Monitors, Orientation, Position};
use jc_core::platform::{Displays, DisplaysChanged, PlatformError, Sink};
use x11rb::CURRENT_TIME;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _, NotifyMask};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use super::input::thread::EventThread;
use super::input::{open, os_error, require_randr};

/// The name of the capture thread's sibling that watches for monitor changes.
const THREAD_NAME: &str = "jc-x11-displays";
/// How much of an EDID to read, in 32-bit units: its 128-byte base block.
const EDID_LONGS: u32 = 32;

/// Reads the monitors of an X server through RandR, and reports when they change.
#[derive(Debug)]
pub struct X11Displays {
    conn: Arc<RustConnection>,
    root: Window,
    watcher: Option<EventThread>,
}

impl X11Displays {
    /// Connects to the X server `display`, or to `$DISPLAY` when `None`, and checks that it
    /// has RandR 1.5.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] without RandR 1.5, or [`PlatformError::Os`] when the X
    /// server can't be reached.
    pub fn connect(display: Option<&str>) -> Result<Self, PlatformError> {
        let (conn, root) = open(display)?;
        require_randr(&conn)?;
        Ok(Self {
            conn: Arc::new(conn),
            root,
            watcher: None,
        })
    }
}

impl Displays for X11Displays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        read_monitors(&self.conn, self.root)
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        if let Some(watcher) = self.watcher.take() {
            watcher.stop();
        }
        self.conn
            .randr_select_input(
                self.root,
                NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE,
            )
            .map_err(os_error("RRSelectInput"))?;
        self.conn.flush().map_err(os_error("XFlush"))?;
        let watcher = EventThread::spawn(&self.conn, self.root, THREAD_NAME, move |_, event| {
            if matches!(
                event,
                Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_)
            ) {
                sink.push(DisplaysChanged);
            }
        })?;
        self.watcher = Some(watcher);
        Ok(())
    }
}

/// How much of the root window's X resources is read, in 4-byte units: far more than the
/// few lines desktops keep there.
const RESOURCE_LONGS: u32 = 16 * 1024;

/// The desktop's scale in percent from the X resources, where desktops keep it as
/// `Xft.dpi`: 96 at 100%, 192 at 200%. `None` when it isn't there or isn't a number.
fn xft_scale(resources: &[u8]) -> Option<u16> {
    let dpi: f64 = String::from_utf8_lossy(resources)
        .lines()
        .find_map(|line| line.strip_prefix("Xft.dpi:"))?
        .trim()
        .parse()
        .ok()?;
    let percent = (dpi * 100.0 / 96.0).round();
    // In range, so the cast only drops a fraction that rounding already removed.
    (percent >= f64::from(*Monitor::SCALES.start()) && percent <= f64::from(*Monitor::SCALES.end()))
        .then_some(percent as u16)
}

/// Reads the monitors of the screen whose root window is `root`, on a connection that has
/// negotiated RandR 1.5.
pub(crate) fn read_monitors(
    conn: &RustConnection,
    root: Window,
) -> Result<Monitors, PlatformError> {
    let reply = conn
        .randr_get_monitors(root, true)
        .map_err(os_error("RRGetMonitors"))?
        .reply()
        .map_err(os_error("RRGetMonitors"))?;
    let edid = conn
        .intern_atom(true, b"EDID")
        .map_err(os_error("XInternAtom"))?
        .reply()
        .map_err(os_error("XInternAtom"))?
        .atom;

    // X11 has one scale for the whole desktop. A failure to read it is no reason to report
    // no monitors.
    let scale_percent = conn
        .get_property(
            false,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            0,
            RESOURCE_LONGS,
        )
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|resources| xft_scale(&resources.value))
        .unwrap_or(Monitor::NO_SCALE);

    let mut monitors = Vec::with_capacity(reply.monitors.len());
    for info in &reply.monitors {
        let connector = conn
            .get_atom_name(info.name)
            .map_err(os_error("XGetAtomName"))?
            .reply()
            .map_err(os_error("XGetAtomName"))?
            .name;
        let output = info.outputs.first().copied();
        let rotation = match output {
            Some(output) => rotation_of(conn, output)?,
            None => u16::from(randr::Rotation::ROTATE0),
        };
        let model = match output {
            Some(output) if edid != u32::from(AtomEnum::NONE) => conn
                .randr_get_output_property(output, edid, AtomEnum::ANY, 0, EDID_LONGS, false, false)
                .map_err(os_error("RRGetOutputProperty"))?
                .reply()
                .map_err(os_error("RRGetOutputProperty"))
                .map(|property| edid_name(&property.data))?,
            _ => None,
        };
        monitors.push(Monitor {
            name: model.unwrap_or_else(|| String::from_utf8_lossy(&connector).into_owned()),
            origin: Position {
                x: info.x.into(),
                y: info.y.into(),
            },
            width: info.width.into(),
            height: info.height.into(),
            orientation: orientation_of(rotation),
            primary: info.primary,
            scale_percent,
        });
    }
    Ok(Monitors(monitors))
}

/// The rotation of the CRTC that drives `output`, as RandR's bits; unrotated when it is off.
fn rotation_of(conn: &RustConnection, output: randr::Output) -> Result<u16, PlatformError> {
    let crtc = conn
        .randr_get_output_info(output, CURRENT_TIME)
        .map_err(os_error("RRGetOutputInfo"))?
        .reply()
        .map_err(os_error("RRGetOutputInfo"))?
        .crtc;
    if crtc == x11rb::NONE {
        return Ok(u16::from(randr::Rotation::ROTATE0));
    }
    Ok(conn
        .randr_get_crtc_info(crtc, CURRENT_TIME)
        .map_err(os_error("RRGetCrtcInfo"))?
        .reply()
        .map_err(os_error("RRGetCrtcInfo"))?
        .rotation
        .into())
}

/// How a monitor is turned, from RandR's rotation bits; reflection is ignored.
fn orientation_of(rotation: u16) -> Orientation {
    let turned = |bit: randr::Rotation| rotation & u16::from(bit) != 0;
    if turned(randr::Rotation::ROTATE90) {
        Orientation::Portrait
    } else if turned(randr::Rotation::ROTATE180) {
        Orientation::LandscapeFlipped
    } else if turned(randr::Rotation::ROTATE270) {
        Orientation::PortraitFlipped
    } else {
        Orientation::Landscape
    }
}

/// The first eight bytes of every EDID.
const EDID_HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
/// Where the base block's four 18-byte display descriptors start.
const DESCRIPTORS: [usize; 4] = [54, 72, 90, 108];
/// The tag of the descriptor holding the monitor's name.
const NAME_TAG: u8 = 0xFC;

/// The monitor's name from its EDID's name descriptor, such as "DELL U2720Q".
fn edid_name(edid: &[u8]) -> Option<String> {
    if edid.get(..8)? != EDID_HEADER {
        return None;
    }
    DESCRIPTORS.iter().find_map(|&start| {
        let descriptor = edid.get(start..start + 18)?;
        if descriptor[..3] != [0, 0, 0] || descriptor[3] != NAME_TAG {
            return None;
        }
        let text = &descriptor[5..];
        let end = text.iter().position(|&b| b == 0x0A).unwrap_or(text.len());
        let name: String = text[..end]
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    char::from(b)
                } else {
                    '?'
                }
            })
            .collect();
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_scale_comes_from_xft_dpi() {
        assert_eq!(
            xft_scale(b"Xcursor.size:\t24\nXft.dpi:\t192\nXft.rgba:\trgb\n"),
            Some(200)
        );
        assert_eq!(xft_scale(b"Xft.dpi: 96"), Some(100));
        assert_eq!(xft_scale(b"Xft.dpi:\t120.5\n"), Some(126));
        assert_eq!(xft_scale(b"Xft.rgba:\trgb\n"), None);
        assert_eq!(xft_scale(b"Xft.dpi:\tlarge\n"), None);
        assert_eq!(xft_scale(b"Xft.dpi:\t0\n"), None);
        assert_eq!(xft_scale(b"Xft.dpi:\t1e9\n"), None);
    }

    fn edid_with(descriptors: &[(usize, [u8; 18])]) -> Vec<u8> {
        let mut edid = vec![0_u8; 128];
        edid[..8].copy_from_slice(&EDID_HEADER);
        for (start, descriptor) in descriptors {
            edid[*start..*start + 18].copy_from_slice(descriptor);
        }
        edid
    }

    fn name_descriptor(name: &[u8]) -> [u8; 18] {
        let mut descriptor = [0x20_u8; 18];
        descriptor[..5].copy_from_slice(&[0, 0, 0, NAME_TAG, 0]);
        descriptor[5..5 + name.len()].copy_from_slice(name);
        if name.len() < 13 {
            descriptor[5 + name.len()] = 0x0A;
        }
        descriptor
    }

    #[test]
    fn the_name_comes_from_the_name_descriptor() {
        let serial = {
            let mut descriptor = name_descriptor(b"ABC123");
            descriptor[3] = 0xFF;
            descriptor
        };
        let edid = edid_with(&[(54, serial), (72, name_descriptor(b"DELL U2720Q"))]);
        assert_eq!(edid_name(&edid).as_deref(), Some("DELL U2720Q"));
        let edid = edid_with(&[(108, name_descriptor(b"LG HDR 4K 27X"))]);
        assert_eq!(edid_name(&edid).as_deref(), Some("LG HDR 4K 27X"));
    }

    #[test]
    fn an_edid_without_a_name_or_broken_has_none() {
        assert_eq!(edid_name(&edid_with(&[])), None);
        assert_eq!(
            edid_name(&edid_with(&[(54, name_descriptor(b"   "))])),
            None
        );
        assert_eq!(edid_name(&[]), None);
        assert_eq!(edid_name(&[0_u8; 128]), None);
        let mut short = edid_with(&[(108, name_descriptor(b"X"))]);
        short.truncate(120);
        assert_eq!(edid_name(&short), None);
    }

    #[test]
    fn rotation_bits_give_the_orientation() {
        let bits = |rotation: randr::Rotation| u16::from(rotation);
        assert_eq!(
            orientation_of(bits(randr::Rotation::ROTATE0)),
            Orientation::Landscape
        );
        assert_eq!(
            orientation_of(bits(randr::Rotation::ROTATE90)),
            Orientation::Portrait
        );
        assert_eq!(
            orientation_of(bits(randr::Rotation::ROTATE180)),
            Orientation::LandscapeFlipped
        );
        assert_eq!(
            orientation_of(bits(randr::Rotation::ROTATE270)),
            Orientation::PortraitFlipped
        );
        assert_eq!(
            orientation_of(bits(randr::Rotation::ROTATE90) | bits(randr::Rotation::REFLECT_X)),
            Orientation::Portrait
        );
        assert_eq!(orientation_of(0), Orientation::Landscape);
    }
}
