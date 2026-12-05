//! The drop target: a hand-made COM `IDropTarget` that reads a drag's `CF_HDROP` files as it
//! enters, and accepts nothing (`DROPEFFECT_NONE`), so a drop on it drops nothing.
//!
//! `windows-sys` has no COM interfaces, so the object and its table of methods are laid out
//! here as COM expects: a pointer to the method table first, then this object's own fields.
//! Every call reaches it on the drag thread, the single-threaded apartment that registered
//! it, so its state is a plain `Rc<RefCell<…>>`.

use core::ffi::c_void;
use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use jc_core::platform::PlatformError;
use windows_sys::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HWND, POINTL, S_OK};
use windows_sys::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
use windows_sys::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT_NONE, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows_sys::Win32::UI::Shell::DragQueryFileW;
use windows_sys::core::{GUID, HRESULT, IID_IUnknown};

use super::win32::hide_window;

/// `IID_IDropTarget`.
const IID_IDROPTARGET: GUID = GUID::from_u128(0x0000_0122_0000_0000_c000_0000_0000_0046);

/// What the drop target has seen of drags over its window.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// How many drags have entered since the last [`Seen::reset`].
    pub(super) entered: u32,
    /// The files the last drag to enter carries, if it carries any.
    pub(super) files: Option<Vec<PathBuf>>,
}

impl Seen {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The COM method table of `IDropTarget`, in its order.
#[repr(C)]
struct Vtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    drag_enter:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    drag_over: unsafe extern "system" fn(*mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    drop: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
}

static VTBL: Vtbl = Vtbl {
    query_interface,
    add_ref,
    release,
    drag_enter,
    drag_over,
    drag_leave,
    drop: drop_on,
};

/// The start of `IDataObject`'s method table: only `GetData` is called.
#[repr(C)]
struct DataObjectVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
}

/// The COM object. Its method table comes first, as COM requires.
#[repr(C)]
struct DropTarget {
    vtbl: *const Vtbl,
    refs: AtomicU32,
    window: HWND,
    seen: Rc<RefCell<Seen>>,
}

/// The drop target registered on a window, revoked and released on drop. Not `Send`: it
/// stays on the thread that registered it.
pub(super) struct Registered {
    window: HWND,
    object: *mut DropTarget,
}

impl Registered {
    /// Registers a drop target on `window`, a live window of this thread, which has
    /// initialized OLE. It reports what it sees into `seen`, and hides `window` once a drag
    /// leaves it or drops on it.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when `RegisterDragDrop` fails.
    pub(super) fn new(window: HWND, seen: Rc<RefCell<Seen>>) -> Result<Self, PlatformError> {
        let object = Box::into_raw(Box::new(DropTarget {
            vtbl: &raw const VTBL,
            refs: AtomicU32::new(1),
            window,
            seen,
        }));
        // SAFETY: `window` is a live window of this thread, which initialized OLE; `object`
        // is a valid `IDropTarget`, which the call AddRefs and keeps until revoked.
        let result = unsafe { RegisterDragDrop(window, object.cast()) };
        if result < 0 {
            // SAFETY: `object` holds the one reference made above, given up here.
            unsafe { release(object.cast()) };
            return Err(PlatformError::Os {
                op: "RegisterDragDrop",
                message: format!("HRESULT {result:#010x}"),
            });
        }
        Ok(Self { window, object })
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        // SAFETY: the window is still live (it is destroyed after this), and was registered
        // above; revoking releases OLE's reference.
        unsafe { RevokeDragDrop(self.window) };
        // SAFETY: gives up the reference `new` made, which frees the object if OLE holds
        // none.
        unsafe { release(self.object.cast()) };
    }
}

/// The object behind `this`.
///
/// # Safety
/// `this` points to a live [`DropTarget`], as every call through [`VTBL`] passes.
unsafe fn object<'a>(this: *mut c_void) -> &'a DropTarget {
    // SAFETY: as the caller promises.
    unsafe { &*this.cast::<DropTarget>() }
}

fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

unsafe extern "system" fn query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM passes a valid IID pointer, checked non-null above.
    let iid = unsafe { &*iid };
    if same(iid, &IID_IUnknown) || same(iid, &IID_IDROPTARGET) {
        // SAFETY: `this` is our live object, and `out` is a valid place for the answer.
        unsafe {
            add_ref(this);
            *out = this;
        }
        S_OK
    } else {
        // SAFETY: `out` is a valid place for the answer, checked non-null above.
        unsafe { *out = core::ptr::null_mut() };
        E_NOINTERFACE
    }
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is our live object.
    unsafe { object(this) }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is our live object.
    let left = unsafe { object(this) }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone, so nothing else uses the object, which was
        // made by `Box::into_raw` in `Registered::new`.
        core::mem::drop(unsafe { Box::from_raw(this.cast::<DropTarget>()) });
    }
    left
}

/// Answers "nothing would be dropped" wherever OLE asks.
///
/// # Safety
/// `effect` is null or valid to write.
unsafe fn accept_nothing(effect: *mut u32) {
    if !effect.is_null() {
        // SAFETY: as the caller promises.
        unsafe { *effect = DROPEFFECT_NONE };
    }
}

unsafe extern "system" fn drag_enter(
    this: *mut c_void,
    data: *mut c_void,
    _keys: u32,
    _at: POINTL,
    effect: *mut u32,
) -> HRESULT {
    // Read before borrowing: a call into another process can let other calls in meanwhile.
    // SAFETY: OLE passes the drag's live data object, or null.
    let files = unsafe { files_of(data) };
    // SAFETY: `this` is our live object.
    let target = unsafe { object(this) };
    if let Ok(mut seen) = target.seen.try_borrow_mut() {
        seen.entered = seen.entered.saturating_add(1);
        seen.files = files;
    }
    // SAFETY: OLE passes a valid effect to write.
    unsafe { accept_nothing(effect) };
    S_OK
}

unsafe extern "system" fn drag_over(
    _this: *mut c_void,
    _keys: u32,
    _at: POINTL,
    effect: *mut u32,
) -> HRESULT {
    // SAFETY: OLE passes a valid effect to write.
    unsafe { accept_nothing(effect) };
    S_OK
}

unsafe extern "system" fn drag_leave(this: *mut c_void) -> HRESULT {
    // SAFETY: `this` is our live object.
    hide_window(unsafe { object(this) }.window);
    S_OK
}

unsafe extern "system" fn drop_on(
    this: *mut c_void,
    _data: *mut c_void,
    _keys: u32,
    _at: POINTL,
    effect: *mut u32,
) -> HRESULT {
    // SAFETY: OLE passes a valid effect to write.
    unsafe { accept_nothing(effect) };
    // SAFETY: `this` is our live object.
    hide_window(unsafe { object(this) }.window);
    S_OK
}

/// The files a drag's data object carries as `CF_HDROP`, or `None` if it carries none.
///
/// # Safety
/// `data` is null or a live `IDataObject`.
unsafe fn files_of(data: *mut c_void) -> Option<Vec<PathBuf>> {
    if data.is_null() {
        return None;
    }
    // SAFETY: a COM object starts with a pointer to its method table, and `IDataObject`'s
    // starts with the four entries `DataObjectVtbl` names.
    let vtbl = unsafe { &**data.cast::<*const DataObjectVtbl>() };
    let format = FORMATETC {
        cfFormat: CF_HDROP,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL.cast_unsigned(),
    };
    let mut medium = STGMEDIUM::default();
    // SAFETY: `data` is live; `format` and `medium` are valid for the call to read and fill.
    let result = unsafe { (vtbl.get_data)(data, &raw const format, &raw mut medium) };
    if result < 0 {
        return None;
    }
    let files = if medium.tymed == TYMED_HGLOBAL.cast_unsigned() {
        // SAFETY: the medium is an HGLOBAL holding a DROPFILES, which is what an HDROP is.
        Some(unsafe { drop_files(medium.u.hGlobal) })
    } else {
        None
    };
    // SAFETY: `medium` was filled in by a successful GetData, and is released once.
    unsafe { ReleaseStgMedium(&raw mut medium) };
    files.filter(|files| !files.is_empty())
}

/// The paths in an `HDROP`.
///
/// # Safety
/// `hdrop` is a live `HDROP`.
unsafe fn drop_files(hdrop: *mut c_void) -> Vec<PathBuf> {
    // SAFETY: index 0xFFFFFFFF with no buffer asks for the count.
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, core::ptr::null_mut(), 0) };
    (0..count)
        .filter_map(|index| {
            // SAFETY: with no buffer, asks for the length of the path, without its NUL.
            let len = unsafe { DragQueryFileW(hdrop, index, core::ptr::null_mut(), 0) };
            let mut buffer = vec![0_u16; usize::try_from(len).ok()? + 1];
            // SAFETY: `buffer` holds `len + 1` characters, as the last argument says.
            let got = unsafe { DragQueryFileW(hdrop, index, buffer.as_mut_ptr(), len + 1) };
            buffer.truncate(usize::try_from(got).ok()?);
            (got > 0).then(|| PathBuf::from(OsString::from_wide(&buffer)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_object(seen: &Rc<RefCell<Seen>>) -> *mut c_void {
        Box::into_raw(Box::new(DropTarget {
            vtbl: &raw const VTBL,
            refs: AtomicU32::new(1),
            window: core::ptr::null_mut(),
            seen: Rc::clone(seen),
        }))
        .cast()
    }

    #[test]
    fn the_target_answers_com_and_records_a_drag_without_files() {
        let seen = Rc::new(RefCell::new(Seen::default()));
        let this = new_object(&seen);
        let mut out = core::ptr::null_mut();
        // SAFETY: `this` is a live object made above, and `out` a valid place to answer.
        unsafe {
            assert_eq!(query_interface(this, &IID_IDROPTARGET, &raw mut out), S_OK);
            assert_eq!(out, this);
            let other = GUID::from_u128(0x1234);
            assert_eq!(
                query_interface(this, &raw const other, &raw mut out),
                E_NOINTERFACE
            );
            assert!(out.is_null());
            // The reference QueryInterface added.
            assert_eq!(release(this), 1);

            let mut effect = 7;
            let at = POINTL { x: 0, y: 0 };
            assert_eq!(
                drag_enter(this, core::ptr::null_mut(), 0, at, &raw mut effect),
                S_OK
            );
            assert_eq!(effect, DROPEFFECT_NONE);
            effect = 7;
            assert_eq!(drag_over(this, 0, at, &raw mut effect), S_OK);
            assert_eq!(effect, DROPEFFECT_NONE);
        }
        assert_eq!(seen.borrow().entered, 1);
        assert_eq!(seen.borrow().files, None);
        // SAFETY: the last reference, which frees the object.
        assert_eq!(unsafe { release(this) }, 0);
        assert_eq!(Rc::strong_count(&seen), 1);
    }
}
