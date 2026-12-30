//! The layout wiring (M2-9): the Layout page's arrangement, saved and shared with the paired
//! PCs, and every PC's monitors in it.
//!
//! - **Monitors.** [`LayoutBook`] keeps every PC's last monitor list, this PC's included. A
//!   peer's list is [checked](checked) before it enters: at most [`MAX_MONITORS`], each with a
//!   usable size and position and a short name. Peers' lists are saved with the layout, so an
//!   offline PC is still drawn, and still crossed to once it is back, where it was.
//! - **Arrangement.** Where each PC sits is the user's. A drop on the Layout page
//!   ([`LayoutBook::edit`]) numbers a new [`Revision`], one past the one it started from, and
//!   goes to every connected peer as an [`Arrangement`]. A peer's arrangement is taken only
//!   when its revision is newer ([`LayoutBook::adopt`]), and then passed on to the other
//!   peers, so every PC ends up on the newest one. Each PC sends its own when a session opens,
//!   so two PCs that were edited apart agree as soon as they meet.
//! - **Layout.** Every PC builds the layout the same way from the arrangement and the lists
//!   ([`Layout::arranged`]), so both ends of a crossing agree with nothing more sent. Until the
//!   user first moves a PC, and for a PC the arrangement doesn't place yet, PCs go left to
//!   right by fingerprint.
//! - **Saved.** The layout is saved in the settings file ([`LayoutStore`]) whenever it
//!   changes, with its revision, so a restart keeps it.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use jc_core::layout::{Layout, Offset};
use jc_core::msg::{Arrangement, Message, Monitor, Monitors, Revision};
use jc_core::pairing::PairingStore;
use jc_core::session::Peers;
use jc_core::settings::Fingerprint;

use crate::ui::pages::layout::LayoutPc;

/// The most monitors taken from one peer's list; the rest are dropped.
pub(crate) const MAX_MONITORS: usize = 16;

/// The longest side, in pixels, a monitor may have: past any panel sold (16K is 15 360).
pub(crate) const MAX_SIDE: u32 = 32_768;

/// How far from its desktop's origin a monitor may sit, in pixels, either way.
pub(crate) const MAX_ORIGIN: i32 = 1 << 20;

/// The longest monitor name kept, in bytes; a longer one is cut at a character boundary.
pub(crate) const MAX_MONITOR_NAME: usize = 64;

/// The most places read from one arrangement; the rest are dropped. Far past any desk.
pub(crate) const MAX_PLACES: usize = 64;

/// How far from the layout's origin a PC may be placed, in pixels, either way.
pub(crate) const MAX_OFFSET: i32 = 1 << 24;

/// The highest revision number taken from a peer. Edits never get near it, so a peer can't
/// push the number to where this PC's next edit could no longer beat it.
pub(crate) const MAX_REVISION: u64 = 1 << 48;

/// Where the arrangements go: the control stream of a peer's session.
pub(crate) trait ArrangementLink: Send + Sync + 'static {
    /// Sends `arrangement` to `to`. A peer without a session drops it: it gets the arrangement
    /// again when its session opens.
    fn send_arrangement(
        &self,
        to: Fingerprint,
        arrangement: Arrangement,
    ) -> impl Future<Output = ()> + Send;
}

impl ArrangementLink for Peers {
    async fn send_arrangement(&self, to: Fingerprint, arrangement: Arrangement) {
        if let Some(connection) = self.connection(&to) {
            // A failed send is a session ending; its Disconnected event follows.
            let _ = connection.send(&Message::Arrangement(arrangement)).await;
        }
    }
}

/// Where the layout is saved, and the names the Layout page shows.
pub(crate) trait LayoutStore: Send + Sync + 'static {
    /// The layout as last saved.
    fn layout(&self) -> Layout;
    /// Saves the layout. A failure is reported and costs only the restart.
    fn save_layout(&self, layout: &Layout);
    /// This PC's name.
    fn name(&self) -> String;
    /// The paired PCs' names; a PC not listed isn't paired.
    fn paired(&self) -> HashMap<Fingerprint, String>;
}

impl LayoutStore for Arc<PairingStore> {
    fn layout(&self) -> Layout {
        PairingStore::layout(self)
    }

    fn save_layout(&self, layout: &Layout) {
        if let Err(e) = self.set_layout(layout.clone()) {
            eprintln!("jcontrol: the screen layout wasn't saved: {e}");
        }
    }

    fn name(&self) -> String {
        PairingStore::name(self)
    }

    fn paired(&self) -> HashMap<Fingerprint, String> {
        PairingStore::paired(self)
            .into_iter()
            .map(|pc| (pc.fingerprint, pc.name))
            .collect()
    }
}

/// Where the Layout page's view goes: the layout and its PCs' names, each time either changes.
pub(crate) type LayoutView = Box<dyn Fn(Layout, Vec<LayoutPc>) + Send + Sync>;

/// What the layout wiring needs beside the monitors: the peers to share the arrangement with,
/// the store to save it in, and the page to show it on.
pub(crate) struct LayoutWiring<A, S> {
    /// The peers' sessions.
    pub link: A,
    /// The settings.
    pub store: S,
    /// The Layout page.
    pub view: LayoutView,
}

/// A peer's monitor list as it may enter the layout: monitors with no size, too large or too
/// far out are dropped, at most [`MAX_MONITORS`] are kept, and long names are cut.
pub(crate) fn checked(monitors: Monitors) -> Monitors {
    let usable = |m: &Monitor| {
        (1..=MAX_SIDE).contains(&m.width)
            && (1..=MAX_SIDE).contains(&m.height)
            && (-MAX_ORIGIN..=MAX_ORIGIN).contains(&m.origin.x)
            && (-MAX_ORIGIN..=MAX_ORIGIN).contains(&m.origin.y)
    };
    Monitors(
        monitors
            .0
            .into_iter()
            .filter(usable)
            .take(MAX_MONITORS)
            .map(|mut m| {
                let mut end = m.name.len().min(MAX_MONITOR_NAME);
                while !m.name.is_char_boundary(end) {
                    end -= 1;
                }
                m.name.truncate(end);
                m
            })
            .collect(),
    )
}

/// Every PC's last monitor list, the arrangement, and the layout built from them.
#[derive(Debug)]
pub(crate) struct LayoutBook {
    me: Fingerprint,
    lists: HashMap<Fingerprint, Monitors>,
    /// The arrangement's revision; `None` until the user first moves a PC.
    revision: Option<Revision>,
    /// Each PC's place in the arrangement.
    places: HashMap<Fingerprint, Offset>,
    layout: Layout,
}

impl LayoutBook {
    /// The book of the PC `me`, whose own monitors are `local`, starting from the `saved`
    /// layout: its arrangement, and the other PCs' monitors as last seen.
    pub(crate) fn new(me: Fingerprint, local: Monitors, saved: &Layout) -> Self {
        let mut lists: HashMap<Fingerprint, Monitors> = saved
            .pcs()
            .iter()
            .filter(|pc| pc.fingerprint() != &me)
            .map(|pc| (*pc.fingerprint(), checked(Monitors(pc.monitors().to_vec()))))
            .collect();
        lists.insert(me, checked(local));
        let revision = saved.revision();
        let places = if revision.is_some() {
            saved.places().into_iter().collect()
        } else {
            HashMap::new()
        };
        let mut book = Self {
            me,
            lists,
            revision,
            places,
            layout: Layout::new(),
        };
        book.build();
        book
    }

    /// This PC's own monitors.
    pub(crate) fn local(&self) -> Monitors {
        self.lists
            .get(&self.me)
            .cloned()
            .unwrap_or_else(|| Monitors(Vec::new()))
    }

    /// The layout as it stands.
    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The arrangement to share; `None` before the user first moved a PC.
    pub(crate) fn arrangement(&self) -> Option<Arrangement> {
        self.layout.arrangement()
    }

    /// Records `pc`'s monitors, checked. Returns whether the layout changed.
    pub(crate) fn set(&mut self, pc: Fingerprint, monitors: Monitors) -> bool {
        let monitors = checked(monitors);
        if self.lists.get(&pc) == Some(&monitors) {
            return false;
        }
        self.lists.insert(pc, monitors);
        self.build()
    }

    /// Forgets a peer, when its pairing is deleted. Returns whether the layout changed.
    pub(crate) fn forget(&mut self, pc: &Fingerprint) -> bool {
        if *pc == self.me {
            return false;
        }
        let known = self.lists.remove(pc).is_some() | self.places.remove(pc).is_some();
        known && self.build()
    }

    /// Takes the user's drop on the Layout page: every PC's place in `edited` becomes the
    /// arrangement, numbered one past the last. Returns the arrangement to share, or `None`
    /// when no PC moved.
    pub(crate) fn edit(&mut self, edited: &Layout) -> Option<Arrangement> {
        let places: HashMap<Fingerprint, Offset> = edited
            .places()
            .into_iter()
            .filter(|(pc, _)| self.lists.contains_key(pc))
            .collect();
        let current: HashMap<Fingerprint, Offset> = self.layout.places().into_iter().collect();
        if places.is_empty() || places == current {
            return None;
        }
        let number = self.revision.map_or(1, |r| r.number.saturating_add(1));
        self.revision = Some(Revision {
            number,
            editor: self.me.0,
        });
        self.places = places;
        self.build();
        self.arrangement()
    }

    /// Takes a peer's arrangement when it is newer than this one and its number is at most
    /// [`MAX_REVISION`]. Places of PCs that aren't `paired` (nor this PC) are ignored; a PC it
    /// doesn't place keeps its place here. Returns whether it was taken.
    pub(crate) fn adopt(
        &mut self,
        arrangement: Arrangement,
        paired: impl Fn(&Fingerprint) -> bool,
    ) -> bool {
        if arrangement.revision.number > MAX_REVISION
            || self
                .revision
                .is_some_and(|mine| arrangement.revision <= mine)
        {
            return false;
        }
        let mut places = if self.revision.is_some() {
            std::mem::take(&mut self.places)
        } else {
            // Before any edit, each PC's place is where the fallback put it.
            self.layout.places().into_iter().collect()
        };
        for place in arrangement.places.into_iter().take(MAX_PLACES) {
            let usable = (-MAX_OFFSET..=MAX_OFFSET).contains(&place.x)
                && (-MAX_OFFSET..=MAX_OFFSET).contains(&place.y);
            if usable && (place.pc == self.me || paired(&place.pc)) {
                places.insert(
                    place.pc,
                    Offset {
                        x: place.x,
                        y: place.y,
                    },
                );
            }
        }
        self.revision = Some(arrangement.revision);
        self.places = places;
        self.build();
        true
    }

    /// Builds the layout again. Returns whether it changed.
    fn build(&mut self) -> bool {
        let places: Vec<(Fingerprint, Offset)> =
            self.places.iter().map(|(pc, at)| (*pc, *at)).collect();
        let lists = self.lists.iter().map(|(pc, m)| (*pc, m.clone()));
        let layout = Layout::arranged(self.revision, &places, lists);
        if layout == self.layout {
            return false;
        }
        self.layout = layout;
        true
    }

    /// The PCs in the layout as the page names them.
    pub(crate) fn view(
        &self,
        name: &str,
        paired: &HashMap<Fingerprint, String>,
        connected: &HashSet<Fingerprint>,
    ) -> Vec<LayoutPc> {
        self.layout
            .pcs()
            .iter()
            .map(|pc| {
                let fingerprint = *pc.fingerprint();
                let this_pc = fingerprint == self.me;
                LayoutPc {
                    fingerprint,
                    name: if this_pc {
                        name.to_owned()
                    } else {
                        paired.get(&fingerprint).cloned().unwrap_or_default()
                    },
                    connected: this_pc || connected.contains(&fingerprint),
                    this_pc,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use jc_core::msg::{Orientation, Place, Position};

    use super::*;

    fn fp(byte: u8) -> Fingerprint {
        Fingerprint([byte; 32])
    }

    fn monitor(name: &str, x: i32, y: i32, width: u32, height: u32) -> Monitor {
        Monitor {
            name: name.to_owned(),
            origin: Position { x, y },
            width,
            height,
            orientation: if height > width {
                Orientation::Portrait
            } else {
                Orientation::Landscape
            },
            primary: x == 0 && y == 0,
            scale_percent: 100,
        }
    }

    fn one(width: u32, height: u32) -> Monitors {
        Monitors(vec![monitor("main", 0, 0, width, height)])
    }

    fn offset(book: &LayoutBook, pc: Fingerprint) -> Option<Offset> {
        book.layout().pc(&pc).map(jc_core::layout::PlacedPc::offset)
    }

    /// A drag of `pc` to `to` on the page: the page's layout with that PC moved, snapped.
    fn dragged(book: &LayoutBook, pc: Fingerprint, to: Offset) -> Layout {
        let mut page = book.layout().clone();
        page.move_pc(&pc, to).expect("moves");
        page
    }

    #[test]
    fn a_peers_list_is_checked_before_it_enters_the_layout() {
        let mut list = vec![
            monitor("ok", 0, 0, 1920, 1080),
            monitor("no width", 1920, 0, 0, 1080),
            monitor("too tall", 1920, 0, 1080, MAX_SIDE + 1),
            monitor("far out", MAX_ORIGIN + 1, 0, 1920, 1080),
            monitor(&"é".repeat(MAX_MONITOR_NAME), -1920, 0, 1920, 1080),
        ];
        list.extend((0..MAX_MONITORS).map(|i| {
            let x = i32::try_from(i).expect("small") * 100 + 4000;
            monitor("extra", x, 0, 100, 100)
        }));
        let checked = checked(Monitors(list));
        assert_eq!(checked.0.len(), MAX_MONITORS);
        assert_eq!(checked.0[0].name, "ok");
        // The two-byte name is cut on a character boundary, at or under the limit.
        assert_eq!(checked.0[1].name, "é".repeat(MAX_MONITOR_NAME / 2));
        assert!(
            checked
                .0
                .iter()
                .all(|m| m.width > 0 && m.height <= MAX_SIDE)
        );
        assert!(checked.0.iter().all(|m| m.origin.x <= MAX_ORIGIN));
    }

    #[test]
    fn before_any_edit_both_pcs_go_left_to_right_by_fingerprint() {
        for (a, b) in [(fp(1), fp(2)), (fp(9), fp(3))] {
            let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
            assert!(on_a.set(b, one(2560, 1440)));
            let mut on_b = LayoutBook::new(b, one(2560, 1440), &Layout::new());
            assert!(on_b.set(a, one(1920, 1080)));
            assert_eq!(on_a.layout(), on_b.layout());
            let first = if a.0 < b.0 { a } else { b };
            assert_eq!(offset(&on_a, first), Some(Offset::default()));
            assert_eq!(on_a.layout().edges().len(), 1, "they meet at one edge");
            assert_eq!(on_a.arrangement(), None, "nothing to share yet");
        }
    }

    #[test]
    fn an_edit_is_numbered_shared_and_taken_by_the_peer() {
        let (a, b) = (fp(1), fp(2));
        let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
        on_a.set(b, one(1920, 1080));
        let mut on_b = LayoutBook::new(b, one(1920, 1080), &Layout::new());
        on_b.set(a, one(1920, 1080));

        // On A, the user drags B above A.
        let edited = dragged(&on_a, b, Offset { x: 0, y: -1080 });
        let shared = on_a.edit(&edited).expect("B moved");
        assert_eq!(shared.revision.number, 1);
        assert_eq!(shared.revision.editor, a.0);
        assert_eq!(offset(&on_a, b), Some(Offset { x: 0, y: -1080 }));
        assert_eq!(
            on_a.edit(&edited),
            None,
            "dropping it where it is changes nothing"
        );

        // B takes it, and both build the same layout: they cross at the same edge.
        assert!(on_b.adopt(shared.clone(), |pc| *pc == a));
        assert_eq!(on_b.layout(), on_a.layout());
        assert!(
            !on_b.adopt(shared, |pc| *pc == a),
            "the same one again is old"
        );
    }

    #[test]
    fn the_newer_revision_wins_whichever_pc_hears_first() {
        let (a, b) = (fp(1), fp(2));
        let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
        on_a.set(b, one(1920, 1080));
        let mut on_b = LayoutBook::new(b, one(1920, 1080), &Layout::new());
        on_b.set(a, one(1920, 1080));
        // Each user edits apart, while the PCs are disconnected: both make revision 1.
        let from_a = on_a
            .edit(&dragged(&on_a, b, Offset { x: 0, y: -1080 }))
            .expect("moved");
        let from_b = on_b
            .edit(&dragged(&on_b, b, Offset { x: -1920, y: 0 }))
            .expect("moved");
        // They meet and swap: the tie goes to the higher editor, B, on both.
        assert!(!on_b.adopt(from_a.clone(), |_| true));
        assert!(on_a.adopt(from_b, |_| true));
        assert_eq!(on_a.layout(), on_b.layout());
        assert_eq!(offset(&on_a, b), Some(Offset { x: -1920, y: 0 }));
        // A later edit on A is newer than both.
        let next = on_a
            .edit(&dragged(&on_a, b, Offset { x: 1920, y: 0 }))
            .expect("moved");
        assert_eq!(next.revision.number, 2);
        assert!(on_b.adopt(next, |_| true));
        assert_eq!(on_a.layout(), on_b.layout());
    }

    #[test]
    fn an_arrangement_cannot_place_strangers_or_go_far_out() {
        let (a, b, stranger) = (fp(1), fp(2), fp(7));
        let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
        on_a.set(b, one(1920, 1080));
        let arrangement = Arrangement {
            revision: Revision {
                number: 3,
                editor: b.0,
            },
            places: vec![
                Place {
                    pc: stranger,
                    x: 0,
                    y: 0,
                },
                Place {
                    pc: b,
                    x: MAX_OFFSET + 1,
                    y: 0,
                },
                Place {
                    pc: a,
                    x: 0,
                    y: 500,
                },
            ],
        };
        assert!(on_a.adopt(arrangement, |pc| *pc == b));
        assert!(on_a.layout().pc(&stranger).is_none());
        // B's far-out place was dropped: it keeps where it was, beside A.
        assert_eq!(offset(&on_a, a), Some(Offset { x: 0, y: 500 }));
        assert_eq!(on_a.layout().edges().len(), 1);
    }

    #[test]
    fn a_revision_past_the_cap_is_refused_so_later_edits_still_win() {
        let (a, b) = (fp(1), fp(2));
        let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
        on_a.set(b, one(1920, 1080));
        let far = |number| Arrangement {
            revision: Revision {
                number,
                editor: b.0,
            },
            places: vec![Place {
                pc: b,
                x: -1920,
                y: 0,
            }],
        };
        assert!(!on_a.adopt(far(u64::MAX), |_| true));
        assert!(!on_a.adopt(far(MAX_REVISION + 1), |_| true));
        assert!(on_a.adopt(far(MAX_REVISION), |_| true));
        assert_eq!(offset(&on_a, b), Some(Offset { x: -1920, y: 0 }));
    }

    #[test]
    fn a_restart_keeps_the_arrangement_and_the_offline_peers_monitors() {
        let (a, b) = (fp(1), fp(2));
        let mut on_a = LayoutBook::new(a, one(1920, 1080), &Layout::new());
        on_a.set(b, one(2560, 1440));
        on_a.edit(&dragged(&on_a, b, Offset { x: -2560, y: 0 }))
            .expect("moved");
        let saved = on_a.layout().clone();

        let again = LayoutBook::new(a, one(1920, 1080), &saved);
        assert_eq!(again.layout(), &saved);
        assert_eq!(offset(&again, b), Some(Offset { x: -2560, y: 0 }));
        assert_eq!(again.arrangement(), on_a.arrangement());
    }

    #[test]
    fn a_deleted_pairing_leaves_and_this_pc_never_does() {
        let mut book = LayoutBook::new(fp(1), one(1920, 1080), &Layout::new());
        assert!(book.set(fp(2), one(1920, 1080)));
        assert!(!book.set(fp(2), one(1920, 1080)));
        assert_eq!(book.layout().pcs().len(), 2);
        assert!(book.forget(&fp(2)));
        assert!(!book.forget(&fp(2)));
        assert!(!book.forget(&fp(1)), "this PC never leaves its own layout");
        assert_eq!(book.layout().pcs().len(), 1);
        // A PC with no monitor isn't placed.
        assert!(!book.set(fp(3), Monitors(Vec::new())));
        assert_eq!(book.layout().pcs().len(), 1);
    }

    #[test]
    fn the_page_names_each_pc_and_says_which_are_online() {
        let (me, peer) = (fp(1), fp(2));
        let mut book = LayoutBook::new(me, one(1920, 1080), &Layout::new());
        book.set(peer, one(1920, 1080));
        let paired = HashMap::from([(peer, "Den-Laptop".to_owned())]);
        let pcs = book.view("Office-PC", &paired, &HashSet::new());
        assert_eq!(pcs.len(), 2);
        assert!(pcs[0].this_pc && pcs[0].connected && pcs[0].name == "Office-PC");
        assert!(!pcs[1].this_pc && !pcs[1].connected && pcs[1].name == "Den-Laptop");
        let pcs = book.view("Office-PC", &paired, &HashSet::from([peer]));
        assert!(pcs[1].connected);
    }
}
