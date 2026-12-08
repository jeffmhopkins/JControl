//! Other mouse-sharing apps running on this PC. One that hooks the mouse beside JControl
//! fights it over the pointer, which can leave the pointer hidden on every PC, so the window
//! warns while one runs.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Mouse Without Borders, standalone or in PowerToys.
pub const MOUSE_WITHOUT_BORDERS: &str = "Mouse Without Borders";

/// The executables each app runs as, lower case. PowerToys runs Mouse Without Borders only
/// while it is switched on there.
const EXECUTABLES: [(&str, &str); 4] = [
    ("powertoys.mousewithoutborders.exe", MOUSE_WITHOUT_BORDERS),
    (
        "powertoys.mousewithoutbordershelper.exe",
        MOUSE_WITHOUT_BORDERS,
    ),
    ("mousewithoutborders.exe", MOUSE_WITHOUT_BORDERS),
    ("mousewithoutbordershelper.exe", MOUSE_WITHOUT_BORDERS),
];

/// The name of another mouse-sharing app running on this PC, if one is; `None` too when the
/// process list can't be read.
#[must_use]
pub fn other_sharing_app() -> Option<&'static str> {
    let snapshot = Snapshot::processes()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..PROCESSENTRY32W::default()
    };
    // SAFETY: `snapshot.0` is a live process snapshot and `entry` a PROCESSENTRY32W with its
    // size set, as the call requires.
    let mut more = unsafe { Process32FirstW(snapshot.0, &raw mut entry) } != 0;
    while more {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        if let Some(app) = app_of(&String::from_utf16_lossy(&entry.szExeFile[..end])) {
            return Some(app);
        }
        // SAFETY: as for Process32FirstW.
        more = unsafe { Process32NextW(snapshot.0, &raw mut entry) } != 0;
    }
    None
}

/// The app an executable's file name belongs to, in any case.
fn app_of(executable: &str) -> Option<&'static str> {
    let executable = executable.to_ascii_lowercase();
    EXECUTABLES
        .iter()
        .find(|(name, _)| *name == executable)
        .map(|(_, app)| *app)
}

/// A snapshot of the running processes, closed on drop.
struct Snapshot(HANDLE);

impl Snapshot {
    fn processes() -> Option<Self> {
        // SAFETY: takes plain flags; a process id of 0 means every process.
        let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the snapshot this value opened and nothing else closes.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_without_borders_is_known_by_each_of_its_executables_in_any_case() {
        for name in [
            "PowerToys.MouseWithoutBorders.exe",
            "PowerToys.MouseWithoutBordersHelper.exe",
            "MouseWithoutBorders.exe",
            "MOUSEWITHOUTBORDERSHELPER.EXE",
        ] {
            assert_eq!(app_of(name), Some(MOUSE_WITHOUT_BORDERS), "{name}");
        }
        for name in ["PowerToys.exe", "jcontrol.exe", "explorer.exe", ""] {
            assert_eq!(app_of(name), None, "{name}");
        }
    }

    #[test]
    fn reading_the_process_list_finds_no_sharing_app_on_ci() {
        // CI runners don't run Mouse Without Borders; this checks the snapshot walk runs.
        assert_eq!(other_sharing_app(), None);
    }
}
