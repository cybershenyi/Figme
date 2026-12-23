use raw_window_handle::{HasWindowHandle, RawWindowHandle};
const SERVICE: &str = "Figme.BitmapEdit";
#[cfg(target_os = "macos")]
pub mod vault {
    use super::SERVICE;
    use security_framework::passwords::*;
    pub fn read(account: &str) -> Result<Option<String>, ()> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| ()),
            Err(e) if e.code() == -25300 => Ok(None),
            Err(_) => Err(()),
        }
    }
    pub fn write(account: &str, key: Option<&str>) -> Result<(), ()> {
        match key {
            Some(k) => set_generic_password(SERVICE, account, k.as_bytes()).map_err(|_| ()),
            None => delete_generic_password(SERVICE, account).or_else(|e| if e.code() == -25300 { Ok(()) } else { Err(()) }),
        }
    }
}
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::vault;

pub struct Handle<'a> {
    pub rect: [f32; 4],
    pub file: &'a std::path::Path,
    pub icon: &'a [u8],
}
pub fn sync(window: &impl HasWindowHandle, handles: &[Handle], scale: f32) {
    let Ok(raw) = window.window_handle() else { return };
    #[cfg(target_os = "macos")]
    if let RawWindowHandle::AppKit(view) = raw.as_raw() {
        unsafe extern "C" {
            fn figme_handle(view: *mut std::ffi::c_void, index: usize, rect: *const f32, path: *const std::ffi::c_char, icon: *const u8, len: usize);
        }
        let v = view.ns_view.as_ptr();
        let mut count = 0;
        for h in handles {
            let Ok(path) = std::ffi::CString::new(h.file.as_os_str().as_encoded_bytes()) else { continue };
            let rect = h.rect.map(|n| n * scale);
            // All pointers are borrowed for this call only. AppKit copies the file and image data.
            unsafe { figme_handle(v, count, rect.as_ptr(), path.as_ptr(), h.icon.as_ptr(), h.icon.len()) };
            count += 1;
        }
        unsafe { figme_handle(v, count, std::ptr::null(), std::ptr::null(), std::ptr::null(), 0) };
    }
    #[cfg(windows)]
    if let RawWindowHandle::Win32(view) = raw.as_raw() {
        win::sync(view.hwnd.get() as _, handles, scale)
    }
}
