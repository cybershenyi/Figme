use std::{cell::RefCell, collections::HashMap};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::ScreenToClient,
    UI::{Shell::*, WindowsAndMessaging::*},
};
thread_local! {static ZONES:RefCell<HashMap<usize,Vec<[f32;4]>>>=RefCell::new(HashMap::new());}
pub fn sync(hwnd: HWND, handles: &[super::Handle], scale: f32) {
    let id = hwnd as usize;
    let active = ZONES.with(|z| z.borrow().contains_key(&id));
    if handles.is_empty() {
        if active {
            unsafe { RemoveWindowSubclass(hwnd, Some(filter), 1) };
            ZONES.with(|z| z.borrow_mut().remove(&id));
        }
        return;
    }
    if !active && unsafe { SetWindowSubclass(hwnd, Some(filter), 1, 0) } == 0 {
        return;
    }
    ZONES.with(|z| z.borrow_mut().insert(id, handles.iter().map(|h| h.rect.map(|v| v * scale)).collect()));
}
unsafe extern "system" fn filter(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    if msg == WM_MOUSEACTIVATE && ((l >> 16) & 65535) == WM_LBUTTONDOWN as isize {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) != 0 && ScreenToClient(hwnd, &mut p) != 0 }
            && ZONES.with(|z| {
                z.borrow()
                    .get(&(hwnd as usize))
                    .is_some_and(|rs| rs.iter().any(|r| (r[0]..r[2]).contains(&(p.x as f32)) && (r[1]..r[3]).contains(&(p.y as f32))))
            })
        {
            return MA_NOACTIVATE as _;
        }
    }
    if msg == WM_NCDESTROY {
        ZONES.with(|z| z.borrow_mut().remove(&(hwnd as usize)));
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}
pub mod vault {
    use windows_sys::Win32::{Foundation::*, Security::Credentials::*};
    fn target(a: &str) -> Vec<u16> {
        format!("{}/{}", super::super::SERVICE, a).encode_utf16().chain([0]).collect()
    }
    pub fn read(a: &str) -> Result<Option<String>, ()> {
        let mut ptr = std::ptr::null_mut();
        unsafe {
            if CredReadW(target(a).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
                return if GetLastError() == ERROR_NOT_FOUND { Ok(None) } else { Err(()) };
            }
            let c = &*ptr;
            let val = if c.CredentialBlobSize > 0 {
                String::from_utf8(std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()).map(Some).map_err(|_| ())
            } else {
                Ok(None)
            };
            CredFree(ptr.cast());
            val
        }
    }
    pub fn write(a: &str, key: Option<&str>) -> Result<(), ()> {
        let mut t = target(a);
        let ok = unsafe {
            if let Some(k) = key {
                let c = CREDENTIALW {
                    Type: CRED_TYPE_GENERIC,
                    TargetName: t.as_mut_ptr(),
                    CredentialBlob: k.as_ptr().cast_mut(),
                    CredentialBlobSize: k.len().try_into().map_err(|_| ())?,
                    Persist: CRED_PERSIST_LOCAL_MACHINE,
                    ..Default::default()
                };
                CredWriteW(&c, 0) != 0
            } else {
                CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 || GetLastError() == ERROR_NOT_FOUND
            }
        };
        ok.then_some(()).ok_or(())
    }
}
