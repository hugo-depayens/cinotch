//! Чёлка принимает файлы, перетащенные мышью (OLE drag-and-drop): несут над ней — раскрывается «кармашек»,
//! отпустили — файлы уходят в Telegram (`tg`). Само окно ничего не читает из файлов, только пути.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, LPARAM, POINTL, WPARAM};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

pub const WM_APP_DRAG: u32 = 0x8000 + 6;
pub const DRAG_ENTER: usize = 1;
pub const DRAG_OVER: usize = 2;
pub const DRAG_LEAVE: usize = 3;
pub const DRAG_DROP: usize = 4;

/// Что несут и где курсор (экранные пиксели).
#[derive(Default)]
pub struct DragState {
    pub files: Vec<PathBuf>,
    pub pt: (i32, i32),
}

#[implement(IDropTarget)]
pub struct Target {
    hwnd: isize,
    st: Arc<Mutex<DragState>>,
}

impl Target {
    pub fn new(hwnd: isize, st: Arc<Mutex<DragState>>) -> IDropTarget {
        Target { hwnd, st }.into()
    }

    fn tell(&self, what: usize) {
        unsafe {
            SendMessageW(HWND(self.hwnd as *mut _), WM_APP_DRAG, Some(WPARAM(what)), Some(LPARAM(0)));
        }
    }
}

/// Пути файлов из перетаскивания (только настоящие файлы: CF_HDROP).
fn files_of(obj: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let mut out = Vec::new();
    unsafe {
        let Ok(mut med) = obj.GetData(&fmt) else { return out };
        let h = HDROP(med.u.hGlobal.0);
        let n = DragQueryFileW(h, u32::MAX, None);
        for i in 0..n.min(50) {
            let len = DragQueryFileW(h, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(h, i, Some(&mut buf));
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
        }
        ReleaseStgMedium(&mut med);
    }
    out
}

fn effect(ok: bool) -> DROPEFFECT {
    if ok {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, obj: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        let files = obj.ok().map(files_of).unwrap_or_default();
        let ok = !files.is_empty();
        {
            let mut st = self.st.lock().unwrap();
            st.files = files;
            st.pt = (pt.x, pt.y);
        }
        unsafe { *eff = effect(ok) };
        if ok {
            self.tell(DRAG_ENTER);
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        let ok = {
            let mut st = self.st.lock().unwrap();
            st.pt = (pt.x, pt.y);
            !st.files.is_empty()
        };
        unsafe { *eff = effect(ok) };
        if ok {
            self.tell(DRAG_OVER);
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.tell(DRAG_LEAVE);
        Ok(())
    }

    fn Drop(&self, obj: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        let files = obj.ok().map(files_of).unwrap_or_default();
        let ok = !files.is_empty();
        {
            let mut st = self.st.lock().unwrap();
            st.files = files;
            st.pt = (pt.x, pt.y);
        }
        unsafe { *eff = effect(ok) };
        self.tell(if ok { DRAG_DROP } else { DRAG_LEAVE });
        Ok(())
    }
}
