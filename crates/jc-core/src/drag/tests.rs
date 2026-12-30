//! The file drag against the real crossing on A, with B (and C) to its right, and the drop
//! sent over in-memory streams.

use std::path::PathBuf;
use std::sync::Arc;

use jc_proto::msg::{
    Activation, ButtonEvent, Input, KeyEvent, Monitor, Monitors, Orientation, Position, Stamp,
};
use jc_transfer::{IncomingTransfer, Landing, TransferControl, TransferError};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf, duplex, split};
use tokio::sync::{Mutex, mpsc};

use super::*;
use crate::crossing::{Crossing, Effect};
use crate::layout::Layout;
use crate::platform::fake::FakeDragDrop;

fn fp(digit: char) -> Fingerprint {
    let nibble = u8::try_from(digit.to_digit(16).expect("a hex digit")).expect("small");
    Fingerprint([nibble << 4 | nibble; 32])
}

fn monitor() -> Monitor {
    Monitor {
        name: String::from("main"),
        origin: Position { x: 0, y: 0 },
        width: 1920,
        height: 1080,
        orientation: Orientation::Landscape,
        primary: true,
        scale_percent: 100,
    }
}

const fn pos(x: i32, y: i32) -> Position {
    Position { x, y }
}

/// A's crossing and file drag, with B right of A and C right of B, both connected.
struct Pc {
    crossing: Crossing,
    drag: FileDrag<FakeDragDrop>,
    fake: FakeDragDrop,
}

impl Pc {
    fn new() -> Self {
        let mut layout = Layout::new();
        for pc in ['a', 'b', 'c'] {
            layout.set_monitors(&fp(pc), Monitors(vec![monitor()]));
        }
        let mut crossing = Crossing::new(fp('a'), layout);
        let mut effects = Vec::new();
        crossing.connected(fp('b'), &mut effects);
        crossing.connected(fp('c'), &mut effects);
        let fake = FakeDragDrop::default();
        Self {
            crossing,
            drag: FileDrag::new(fake.clone()),
            fake,
        }
    }

    /// The local `event`, run as the wiring does: crossing, then drag, then effects.
    fn local(&mut self, event: CapturedEvent) -> (Vec<Effect>, Option<Dropped>) {
        let before = self.crossing.holder();
        let mut effects = Vec::new();
        self.crossing.captured(event, &mut effects);
        let ended_before = self.fake.ended();
        let dropped = self.drag.captured(event, before, self.crossing.holder());
        // A drag that left was ended before any of the crossing's effects ran.
        if self.fake.ended() > ended_before {
            assert!(self.drag.carried().is_some());
        }
        (effects, dropped)
    }

    fn received(&mut self, from: char, input: Input) {
        let mut effects = Vec::new();
        self.crossing.received(fp(from), input, &mut effects);
        self.drag.moved(self.crossing.holder());
    }

    fn button(&mut self, button: Button, press: Press) -> Option<Dropped> {
        self.local(CapturedEvent::Button(ButtonEvent { button, press }))
            .1
    }

    /// The pointer moves to A's right edge and pushes on into B.
    fn cross_to_b(&mut self) -> Vec<Effect> {
        assert_eq!(self.local(CapturedEvent::PointerAt(pos(1900, 500))).1, None);
        let (effects, dropped) = self.local(CapturedEvent::PointerAt(pos(1919, 500)));
        assert_eq!(dropped, None);
        assert!(matches!(self.crossing.holder(), Holder::Away { peer, .. } if peer == fp('b')));
        effects
    }
}

/// B makes `pc` active, the pointer landing at `at` there.
fn activation(pc: char, at: Position) -> Input {
    Input::Active(Activation {
        pc: fp(pc),
        at: Some(at),
        stamp: Stamp {
            seq: 2,
            by: fp('b'),
        },
    })
}

fn files() -> Vec<PathBuf> {
    vec![
        PathBuf::from("C:/Users/me/big.iso"),
        PathBuf::from("C:/Users/me/notes.txt"),
    ]
}

#[test]
fn files_dragged_off_the_edge_drop_on_the_peer_at_the_release() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    let effects = a.cross_to_b();

    // The drag ended here, and the crossing still releases the button here (R-INPUT-001).
    assert_eq!(a.fake.ended(), 1);
    assert_eq!(a.drag.carried(), Some(files().as_slice()));
    assert!(effects.contains(&Effect::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Up,
    })));

    // Motion on B carries the files; the release drops them there.
    assert_eq!(
        a.local(CapturedEvent::Motion(jc_proto::msg::PointerMotion {
            dx: 40,
            dy: 3
        }))
        .1,
        None
    );
    let (effects, dropped) = a.local(CapturedEvent::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Up,
    }));
    assert_eq!(
        dropped,
        Some(Dropped {
            to: fp('b'),
            files: files(),
        })
    );
    // B never saw the press, so it gets no release either.
    assert!(effects.is_empty());
    assert_eq!(a.drag.carried(), None);
    // A second release drops nothing.
    assert_eq!(a.button(Button::Left, Press::Up), None);
    assert_eq!(a.drag.take_error(), None);
}

#[test]
fn a_crossing_without_a_held_button_never_asks_the_platform() {
    let mut a = Pc::new();
    // A drag the platform reports while no button is held is stale: nothing is carried.
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    assert_eq!(a.fake.ended(), 0);
    assert_eq!(a.drag.carried(), None);
    assert_eq!(a.button(Button::Left, Press::Down), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
}

#[test]
fn a_held_button_with_no_files_crosses_as_a_plain_drag() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.cross_to_b();
    assert_eq!(a.fake.ended(), 0);
    assert_eq!(a.drag.carried(), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
}

#[test]
fn a_button_released_before_the_edge_carries_nothing() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    assert_eq!(a.drag.carried(), None);
}

#[test]
fn a_right_button_drag_drops_on_the_right_release() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Right, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    // Another button's release on B doesn't drop.
    assert_eq!(a.button(Button::Left, Press::Up), None);
    assert_eq!(
        a.button(Button::Right, Press::Up).map(|d| d.to),
        Some(fp('b'))
    );
}

#[test]
fn escape_on_the_peer_abandons_the_drag() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    let escape = |press| CapturedEvent::Key(KeyEvent { key: ESCAPE, press });
    assert_eq!(a.local(escape(Press::Down)).1, None);
    assert_eq!(a.local(escape(Press::Up)).1, None);
    assert_eq!(a.drag.carried(), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
}

#[test]
fn coming_home_before_the_release_drops_nothing() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    // B hands the pointer back, past its left edge onto A.
    a.received('b', activation('a', pos(1919, 500)));
    assert_eq!(a.crossing.holder(), Holder::Here);
    assert_eq!(a.drag.carried(), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
}

#[test]
fn a_session_closing_drops_nothing() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    let mut effects = Vec::new();
    a.crossing.disconnected(fp('b'), &mut effects);
    a.drag.moved(a.crossing.holder());
    assert_eq!(a.drag.carried(), None);
}

#[test]
fn the_files_follow_the_pointer_onto_a_third_pc() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    // B passes the pointer on past its right edge, onto C.
    a.received('b', activation('c', pos(0, 500)));
    assert!(matches!(a.crossing.holder(), Holder::Away { peer, .. } if peer == fp('c')));
    assert_eq!(
        a.button(Button::Left, Press::Up).map(|d| d.to),
        Some(fp('c'))
    );
}

/// A platform whose drag can't be seen.
#[derive(Debug)]
struct Blind(PlatformError);

impl DragDrop for Blind {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        Err(self.0.clone())
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[test]
fn a_platform_that_cant_see_drags_just_crosses() {
    let here = Holder::Here;
    let away = Holder::Away {
        peer: fp('b'),
        from: pos(1919, 500),
    };
    let down = CapturedEvent::Button(ButtonEvent {
        button: Button::Left,
        press: Press::Down,
    });
    let at = CapturedEvent::PointerAt(pos(1919, 500));

    let mut drag = FileDrag::new(Blind(PlatformError::Unsupported("drag")));
    assert_eq!(drag.captured(down, here, here), None);
    assert_eq!(drag.captured(at, here, away), None);
    assert_eq!(drag.carried(), None);
    assert_eq!(drag.take_error(), None);

    let failed = PlatformError::Os {
        op: "DoDragDrop",
        message: String::from("no"),
    };
    let mut drag = FileDrag::new(Blind(failed.clone()));
    assert_eq!(drag.captured(down, here, here), None);
    assert_eq!(drag.captured(at, here, away), None);
    assert_eq!(drag.carried(), None);
    assert_eq!(drag.take_error(), Some(failed));
}

// ---- Sending what was dropped -------------------------------------------------------------

type Far = (ReadHalf<DuplexStream>, WriteHalf<DuplexStream>);

/// Streams to an in-memory peer: each one opened hands its far end to the peer.
#[derive(Clone)]
struct Pipe(Arc<Mutex<mpsc::UnboundedSender<Far>>>);

impl OpenTransfer for Pipe {
    type Write = WriteHalf<DuplexStream>;
    type Read = ReadHalf<DuplexStream>;

    async fn open_transfer(&self) -> Result<(Self::Write, Self::Read), TransferError> {
        let (near, far) = duplex(64 * 1024);
        self.0
            .lock()
            .await
            .send(split(far))
            .map_err(|_| TransferError::Ended)?;
        let (read, write) = split(near);
        Ok((write, read))
    }
}

#[tokio::test]
async fn dropped_files_land_on_the_peer_and_a_folder_is_skipped() {
    let src = tempfile::tempdir().expect("scratch folder");
    let one = src.path().join("one.bin");
    let two = src.path().join("two.txt");
    let folder = src.path().join("photos");
    std::fs::write(&one, vec![7_u8; 300_000]).expect("writes");
    std::fs::write(&two, b"hello").expect("writes");
    std::fs::create_dir(&folder).expect("creates");

    let out = tempfile::tempdir().expect("scratch folder");
    let landing = Landing::new(out.path().join("JControl"));
    let (opened, mut incoming) = mpsc::unbounded_channel::<Far>();
    let receiver = tokio::spawn(async move {
        let mut landed = Vec::new();
        while let Some((read, write)) = incoming.recv().await {
            let transfer = IncomingTransfer::read_offer(read, write)
                .await
                .expect("an offer");
            landed.push(
                transfer
                    .land(&landing, &TransferControl::new())
                    .await
                    .expect("lands"),
            );
        }
        landed
    });

    let link = Pipe(Arc::new(Mutex::new(opened)));
    let outgoing = send_dropped(&link, vec![one.clone(), folder.clone(), two.clone()]);
    drop(link);
    let mut results = Vec::new();
    for file in outgoing {
        let result = file.task.await.expect("the task ran");
        results.push((file.path, result.is_ok(), file.control.progress().done));
    }
    assert_eq!(
        results,
        [(one, true, 300_000), (folder, false, 0), (two, true, 5)]
    );

    let mut landed: Vec<String> = receiver
        .await
        .expect("the receiver ran")
        .iter()
        .map(|p| {
            p.file_name()
                .expect("a name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    landed.sort();
    assert_eq!(landed, ["one.bin", "two.txt"]);
}

#[test]
fn a_lost_capture_while_away_drops_nothing() {
    let mut a = Pc::new();
    assert_eq!(a.button(Button::Left, Press::Down), None);
    a.fake.user_drags(Some(files()));
    a.cross_to_b();
    assert_eq!(a.local(CapturedEvent::CaptureLost).1, None);
    assert_eq!(a.crossing.holder(), Holder::Here);
    assert_eq!(a.drag.carried(), None);
    assert_eq!(a.button(Button::Left, Press::Up), None);
}
