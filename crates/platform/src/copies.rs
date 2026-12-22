//! Starting again right after a crash.

#![allow(unsafe_code)]

use std::{
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
    UI::WindowsAndMessaging::FindWindowW,
};

/// Wait while a copy of the app is ending.
///
/// `tauri-plugin-single-instance` knows a running copy by its mutex and tells
/// it to come to the front through a window. While a copy that crashed is being
/// cleaned up, its window is already gone but its mutex is not. The plugin then
/// ends this copy, too, without a word. `identifier` is that of the app.
pub fn wait_for_ending_copy(identifier: &str) {
    const LIMIT: Duration = Duration::from_secs(10);
    let wide = |suffix: &str| -> Vec<u16> {
        let name = format!("{identifier}-{suffix}\0");
        name.encode_utf16().collect()
    };
    let (mutex, class, window) = (wide("sim"), wide("sic"), wide("siw"));
    let start = Instant::now();
    while start.elapsed() < LIMIT {
        // SAFETY: the name ends with a zero and outlives the call.
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, mutex.as_ptr()) };
        if handle.is_null() {
            return;
        }
        // SAFETY: the handle is valid and closed only here. If it stayed open,
        // it would keep the mutex alive.
        unsafe { CloseHandle(handle) };
        // SAFETY: both names end with a zero and outlive the call.
        let is_running = unsafe { !FindWindowW(class.as_ptr(), window.as_ptr()).is_null() };
        if is_running {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use windows_sys::Win32::System::Threading::CreateMutexW;

    use super::*;

    #[test]
    fn a_copy_that_is_ending_is_waited_for() {
        let identifier = format!("peekwire.test.{}", std::process::id());
        let start = Instant::now();
        wait_for_ending_copy(&identifier);
        assert!(start.elapsed() < Duration::from_millis(500));

        let name: Vec<u16> = format!("{identifier}-sim\0").encode_utf16().collect();
        // SAFETY: the name ends with a zero and outlives the call.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) } as usize;
        let ending = thread::spawn(move || {
            thread::sleep(Duration::from_millis(700));
            // SAFETY: the handle is valid and closed only here.
            unsafe { CloseHandle(handle as _) };
        });
        let start = Instant::now();
        wait_for_ending_copy(&identifier);
        let waited = start.elapsed();
        ending.join().unwrap();
        assert!(
            waited > Duration::from_millis(500) && waited < Duration::from_secs(5),
            "{waited:?}"
        );
    }
}
