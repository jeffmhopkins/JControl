use jc_core::platform::{DragDrop, PlatformError};

use super::{WHY, WaylandDragDrop};

#[test]
fn a_drag_is_never_seen() {
    let mut drag = WaylandDragDrop::new();
    assert_eq!(drag.dragged_files(), Err(PlatformError::Unsupported(WHY)));
}

#[test]
fn ending_a_drag_does_nothing() {
    let mut drag = WaylandDragDrop::new();
    assert_eq!(drag.end_drag(), Ok(()));
    assert_eq!(drag.end_drag(), Ok(()));
}

/// The pointer leaving with the button held crosses as a plain pointer: nothing is carried,
/// nothing is reported as an error, and its release over there drops nothing.
#[test]
fn a_drag_crosses_as_a_plain_pointer() {
    use jc_core::crossing::Holder;
    use jc_core::drag::FileDrag;
    use jc_core::msg::{Button, ButtonEvent, Position, Press};
    use jc_core::platform::CapturedEvent;
    use jc_core::settings::Fingerprint;

    let left = |press| {
        CapturedEvent::Button(ButtonEvent {
            button: Button::Left,
            press,
        })
    };
    let away = Holder::Away {
        peer: Fingerprint([0xbb; 32]),
        from: Position { x: 1919, y: 500 },
    };
    let mut drag = FileDrag::new(WaylandDragDrop::new());

    assert_eq!(
        drag.captured(left(Press::Down), Holder::Here, Holder::Here),
        None
    );
    // The pointer reaching the edge takes it away with the button held.
    let push = CapturedEvent::PointerAt(Position { x: 1919, y: 500 });
    assert_eq!(drag.captured(push, Holder::Here, away), None);
    assert_eq!(drag.carried(), None);
    assert_eq!(drag.take_error(), None);
    assert_eq!(drag.captured(left(Press::Up), away, away), None);
}
