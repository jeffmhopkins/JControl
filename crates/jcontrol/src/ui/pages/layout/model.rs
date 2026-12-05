//! What the layout page knows and decides, with no painting in the way so tests can drive it:
//! the PCs and their colours, the scale the drawing uses, a drag in progress, the crossing
//! edges as the page lists them, and the simulated pointer.

use eframe::egui::{Color32, Pos2, Rect, Vec2, vec2};
use jc_core::layout::{self, Edge, Layout, MonitorRef, Offset, Side};
use jc_proto::Fingerprint;

use crate::ui::theme::colour::pc_colours;

/// A PC in the layout, as the page names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LayoutPc {
    /// The PC.
    pub fingerprint: Fingerprint,
    /// The name the PC gave itself.
    pub name: String,
    /// Whether the link to it is up. This PC is always connected.
    pub connected: bool,
    /// Whether it is this PC.
    pub this_pc: bool,
}

/// How layout coordinates map onto the screen: a layout pixel at `(x, y)` is drawn at
/// `origin + (x, y) * k`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scale {
    origin: Pos2,
    k: f32,
}

/// Screen points per layout pixel at most, so a lone monitor isn't drawn huge.
const MAX_K: f32 = 1.0 / 12.0;

impl Scale {
    /// The scale that fits `bounds` in the middle of `area`, `pad` points in from its edges.
    pub(crate) fn fit(bounds: layout::Rect, area: Rect, pad: f32) -> Self {
        let w = bounds.width().max(1) as f32;
        let h = bounds.height().max(1) as f32;
        let k = ((area.width() - 2.0 * pad) / w)
            .min((area.height() - 2.0 * pad) / h)
            .clamp(f32::MIN_POSITIVE, MAX_K);
        let centre = vec2(
            (bounds.left as f32 + w / 2.0) * k,
            (bounds.top as f32 + h / 2.0) * k,
        );
        Self {
            origin: area.center() - centre,
            k,
        }
    }

    /// Where `r` is drawn.
    pub(crate) fn rect(&self, r: layout::Rect) -> Rect {
        Rect::from_min_max(
            self.point(r.left as f32, r.top as f32),
            self.point(r.right as f32, r.bottom as f32),
        )
    }

    /// Where the layout point `(x, y)` is drawn.
    pub(crate) fn point(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.k
    }

    /// The layout pixel under the screen point `p`.
    pub(crate) fn pixel(&self, p: Pos2) -> (i64, i64) {
        let v = (p - self.origin) / self.k;
        (v.x.floor() as i64, v.y.floor() as i64)
    }

    /// A screen distance in layout pixels.
    fn distance(&self, d: Vec2) -> (i64, i64) {
        let v = d / self.k;
        (v.x.round() as i64, v.y.round() as i64)
    }
}

/// A PC being dragged: it follows the pointer, and snaps when dropped.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Drag {
    /// The PC.
    pub pc: Fingerprint,
    /// The scale when the drag started, kept until the drop so the drawing holds still.
    pub scale: Scale,
    /// Where the pointer was pressed.
    grab: Pos2,
    /// The PC's offset when the drag started.
    start: Offset,
    /// Where the pointer has taken it, before snapping.
    pub proposed: Offset,
}

/// One crossing edge as the page lists it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Crossing {
    /// The two monitors, each with its PC's colour, and the sides that meet:
    /// `Office-PC 1 right edge` and `Ubuntu-Box left edge`.
    pub ends: [(Color32, String); 2],
    /// How many pixels cross, and where the pointer stops.
    pub detail: String,
}

/// What the simulated pointer says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pointer {
    /// Not over the layout.
    Away,
    /// Over the layout but on no monitor.
    Outside,
    /// On a monitor.
    On {
        /// The monitor's name.
        monitor: String,
        /// Its PC's colour.
        colour: Color32,
        /// The point on that monitor, from its top-left corner.
        at: (i64, i64),
        /// The PC it just came from, when it changed PC; and whether the PC it is on now is
        /// offline, so the real pointer would stop at the edge.
        crossed: Option<(String, bool)>,
    },
}

impl Pointer {
    /// The pointer line under the drawing: the text before the monitor's name, the name, and
    /// the text after it.
    pub(crate) fn line(&self) -> (String, Option<(String, Color32)>, String) {
        match self {
            Pointer::Away => (
                "Pointer: move over the layout to try it".to_owned(),
                None,
                String::new(),
            ),
            Pointer::Outside => (
                "Outside every screen: the real pointer stops at the last edge it touched"
                    .to_owned(),
                None,
                String::new(),
            ),
            Pointer::On {
                monitor,
                colour,
                at,
                crossed,
            } => {
                let mut after = format!(" at {}, {}", at.0, at.1);
                if let Some((from, offline)) = crossed {
                    after.push_str(&format!(" (just crossed from {from}"));
                    if *offline {
                        after.push_str("; offline, so it would stop at the edge");
                    }
                    after.push(')');
                }
                (
                    "Pointer on ".to_owned(),
                    Some((monitor.clone(), *colour)),
                    after,
                )
            }
        }
    }
}

/// The page's state, kept between frames.
#[derive(Debug, Clone, Default)]
pub(crate) struct LayoutPage {
    layout: Layout,
    pcs: Vec<LayoutPc>,
    /// The drag in progress.
    pub drag: Option<Drag>,
    /// Set when a drop moved a PC, until the core takes the layout.
    edited: bool,
    /// The PC the simulated pointer was last on.
    last_pc: Option<Fingerprint>,
}

impl LayoutPage {
    /// Replaces the layout and the PCs' names, as the core last sent them. A drag in progress
    /// carries on while its PC is still in the layout.
    pub(crate) fn set(&mut self, layout: Layout, pcs: Vec<LayoutPc>) {
        if let Some(drag) = &self.drag
            && layout.pc(&drag.pc).is_none()
        {
            self.drag = None;
        }
        self.layout = layout;
        self.pcs = pcs;
    }

    /// The layout once a drop changed it, for the core to save and send; `None` until then.
    pub(crate) fn take_edited(&mut self) -> Option<Layout> {
        std::mem::take(&mut self.edited).then(|| self.layout.clone())
    }

    /// The layout as stored.
    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The layout as drawn: with the dragged PC where it would snap if dropped now.
    pub(crate) fn shown(&self) -> Layout {
        let mut shown = self.layout.clone();
        if let Some(drag) = &self.drag {
            // An overlap with nothing to snap to leaves it where it was.
            let _ = shown.move_pc(&drag.pc, drag.proposed);
        }
        shown
    }

    /// Whether any monitor is known, so there is something to draw.
    pub(crate) fn has_monitors(&self) -> bool {
        self.layout.bounds().is_some()
    }

    /// The PC's name; its short fingerprint until the core names it.
    pub(crate) fn name(&self, pc: &Fingerprint) -> String {
        self.info(pc).map_or_else(
            || {
                let [a, b, c, d, ..] = pc.0;
                crate::ui::theme::colour::format_fingerprint([a, b, c, d])
            },
            |p| p.name.clone(),
        )
    }

    /// Whether the PC is offline. A PC the core didn't name counts as offline.
    pub(crate) fn offline(&self, pc: &Fingerprint) -> bool {
        self.info(pc).is_none_or(|p| !p.connected)
    }

    fn info(&self, pc: &Fingerprint) -> Option<&LayoutPc> {
        self.pcs.iter().find(|p| &p.fingerprint == pc)
    }

    /// The PC's colour, computed over every PC in the layout the way the shell computes it
    /// over this PC and the paired ones, so a PC has the same colour on every page.
    pub(crate) fn colour(&self, pc: &Fingerprint) -> Color32 {
        let fps: Vec<[u8; 4]> = self
            .layout
            .pcs()
            .iter()
            .map(|p| {
                let [a, b, c, d, ..] = p.fingerprint().0;
                [a, b, c, d]
            })
            .collect();
        let index = self.layout.pcs().iter().position(|p| p.fingerprint() == pc);
        index
            .and_then(|i| pc_colours(&fps).get(i).copied())
            .unwrap_or(crate::ui::theme::colour::PC_COLOURS[0])
    }

    /// The monitor's name: its PC's name, numbered when the PC has more than one.
    pub(crate) fn monitor_name(&self, m: &MonitorRef) -> String {
        let name = self.name(&m.pc);
        let count = self.layout.pc(&m.pc).map_or(0, |p| p.monitors().len());
        if count > 1 {
            format!("{name} {}", m.index + 1)
        } else {
            name
        }
    }

    /// The name of this PC, for the note shown while no PC touches it.
    pub(crate) fn this_pc_name(&self) -> String {
        self.pcs
            .iter()
            .find(|p| p.this_pc)
            .map_or_else(|| "this PC".to_owned(), |p| p.name.clone())
    }

    /// The scale that fits the layout as drawn into `area`, or the drag's while one runs.
    pub(crate) fn scale(&self, area: Rect, pad: f32) -> Option<Scale> {
        if let Some(drag) = &self.drag {
            return Some(drag.scale);
        }
        Some(Scale::fit(self.layout.bounds()?, area, pad))
    }

    /// Starts dragging the PC whose monitor is under `at`, drawn at `scale`. `false` when no
    /// monitor is there.
    pub(crate) fn press(&mut self, at: Pos2, scale: Scale) -> bool {
        let (x, y) = scale.pixel(at);
        let Some(hit) = self.layout.locate(x, y) else {
            return false;
        };
        let Some(start) = self.layout.pc(&hit.pc).map(layout::PlacedPc::offset) else {
            return false;
        };
        self.drag = Some(Drag {
            pc: hit.pc,
            scale,
            grab: at,
            start,
            proposed: start,
        });
        true
    }

    /// Moves the dragged PC, as one unit, with the pointer now at `at`.
    pub(crate) fn drag_to(&mut self, at: Pos2) {
        if let Some(drag) = &mut self.drag {
            let (dx, dy) = drag.scale.distance(at - drag.grab);
            let x = i64::from(drag.start.x) + dx;
            let y = i64::from(drag.start.y) + dy;
            if let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) {
                drag.proposed = Offset { x, y };
            }
        }
    }

    /// Drops the dragged PC: it snaps to the nearest edge of another PC's monitor. `true` when
    /// the layout changed.
    pub(crate) fn drop_pc(&mut self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        match self.layout.move_pc(&drag.pc, drag.proposed) {
            Ok(offset) if offset != drag.start => {
                self.edited = true;
                true
            }
            _ => false,
        }
    }

    /// Every crossing edge of the layout as drawn, in the words the page lists them in.
    pub(crate) fn crossings(&self) -> Vec<Crossing> {
        let shown = self.shown();
        shown
            .edges()
            .iter()
            .map(|e| self.crossing(&shown, e))
            .collect()
    }

    fn crossing(&self, shown: &Layout, e: &Edge) -> Crossing {
        let rect = |m: &MonitorRef| {
            shown
                .pc(&m.pc)
                .and_then(|p| p.rects().nth(m.index))
                .unwrap_or(layout::Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                })
        };
        let (a, b) = (rect(&e.from), rect(&e.to));
        let longer = match e.side {
            Side::Left | Side::Right => a.height().max(b.height()),
            Side::Top | Side::Bottom => a.width().max(b.width()),
        };
        let crossing = i64::try_from(e.pixels()).unwrap_or(i64::MAX);
        let detail = if crossing < longer {
            format!(
                "{crossing} px cross. On the other {} px of the longer edge the pointer stops.",
                longer - crossing
            )
        } else {
            format!("{crossing} px cross: the whole edge.")
        };
        Crossing {
            ends: [
                (
                    self.colour(&e.from.pc),
                    format!("{} {} edge", self.monitor_name(&e.from), side_name(e.side)),
                ),
                (
                    self.colour(&e.to.pc),
                    format!(
                        "{} {} edge",
                        self.monitor_name(&e.to),
                        side_name(opposite(e.side))
                    ),
                ),
            ],
            detail,
        }
    }

    /// The simulated pointer at `at`, drawn at `scale`; `None` when it isn't over the layout.
    /// Remembers the PC it is on, to say when it crossed.
    pub(crate) fn hover(&mut self, at: Option<Pos2>, scale: Scale) -> Pointer {
        let Some(at) = at else {
            return Pointer::Away;
        };
        let (x, y) = scale.pixel(at);
        let Some(m) = self.layout.locate(x, y) else {
            return Pointer::Outside;
        };
        let Some(rect) = self.layout.pc(&m.pc).and_then(|p| p.rects().nth(m.index)) else {
            return Pointer::Outside;
        };
        let crossed = self
            .last_pc
            .filter(|last| last != &m.pc)
            .map(|last| (self.name(&last), self.offline(&m.pc)));
        self.last_pc = Some(m.pc);
        Pointer::On {
            monitor: self.monitor_name(&m),
            colour: self.colour(&m.pc),
            at: (x - rect.left, y - rect.top),
            crossed,
        }
    }
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
        Side::Top => "top",
        Side::Bottom => "bottom",
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}
