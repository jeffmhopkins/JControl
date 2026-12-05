//! The drag thread against the real desktop of the Windows CI runner, where no drag is ever
//! under way.

use std::time::{Duration, Instant};

use jc_core::platform::DragDrop;

use super::{LOOK_WAIT, WindowsDragDrop};

#[test]
fn with_no_drag_under_the_pointer_there_are_no_files_and_nothing_to_end() {
    let mut drag = WindowsDragDrop::new().expect("starts");
    for _ in 0..2 {
        let started = Instant::now();
        assert_eq!(drag.dragged_files().expect("looks"), None);
        assert!(started.elapsed() < LOOK_WAIT + Duration::from_secs(1));
        // No drag was found, so no Escape is tapped.
        assert!(!drag.found);
        drag.end_drag().expect("nothing to end");
    }
    drop(drag);
    // A second drag thread in the same process registers its window class again.
    let mut again = WindowsDragDrop::new().expect("starts again");
    assert_eq!(again.dragged_files().expect("looks"), None);
}
