//! Чёлка принимает файлы, текст и ссылки, перетащенные мышью (OLE drag-and-drop): несут над ней — раскрывается
//! «кармашек», отпустили — на полку или в Telegram (`tg`). И обратно: файл с полки можно вытащить мышью в любое окно.
//! Само окно ничего не читает из файлов, только пути.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::core::{implement, Ref, Result, BOOL, HRESULT, HSTRING};
use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HGLOBAL, HWND, LPARAM, POINTL, S_OK, WPARAM};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{DragQueryFileW, IShellItem, SHCreateItemFromParsingName, BHID_DataObject, HDROP};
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
    /// Перетаскивают текст или ссылку (не файл).
    pub text: Option<String>,
    pub pt: (i32, i32),
    /// Тащим сами (файл с полки) — свой же «кармашек» не открываем.
    pub own: bool,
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

/// Текст из перетаскивания (CF_UNICODETEXT), не длиннее 20 000 знаков.
fn text_of(obj: &IDataObject) -> Option<String> {
    let fmt = FORMATETC { cfFormat: CF_UNICODETEXT.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    unsafe {
        let mut med = obj.GetData(&fmt).ok()?;
        let h: HGLOBAL = med.u.hGlobal;
        let p = GlobalLock(h) as *const u16;
        let mut out = None;
        if !p.is_null() {
            let max = (GlobalSize(h) / 2).min(20_000);
            let n = (0..max).take_while(|&i| *p.add(i) != 0).count();
            out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
            let _ = GlobalUnlock(h);
        }
        ReleaseStgMedium(&mut med);
        out.filter(|t| !t.trim().is_empty())
    }
}

/// Что несут: файлы, а если их нет — текст.
fn read(obj: &IDataObject, st: &mut DragState) -> bool {
    st.files = files_of(obj);
    st.text = if st.files.is_empty() { text_of(obj) } else { None };
    !st.files.is_empty() || st.text.is_some()
}

#[implement(IDropSource)]
struct Source;

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Вытащить файл с полки мышью в другое окно (как из Проводника). Блокирует, пока кнопка мыши зажата.
pub fn drag_out(path: &Path, st: &std::sync::Mutex<DragState>) -> bool {
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path.as_os_str()), None) else { return false };
        let Ok(obj) = item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return false };
        st.lock().unwrap().own = true;
        let src: IDropSource = Source.into();
        let mut eff = DROPEFFECT(0);
        let r = DoDragDrop(&obj, &src, DROPEFFECT_COPY, &mut eff);
        st.lock().unwrap().own = false;
        r == DRAGDROP_S_DROP
    }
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
        let ok = {
            let mut st = self.st.lock().unwrap();
            st.pt = (pt.x, pt.y);
            !st.own && obj.ok().is_ok_and(|o| read(o, &mut st))
        };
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
            !st.own && (!st.files.is_empty() || st.text.is_some())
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
        let ok = {
            let mut st = self.st.lock().unwrap();
            st.pt = (pt.x, pt.y);
            !st.own && obj.ok().is_ok_and(|o| read(o, &mut st))
        };
        unsafe { *eff = effect(ok) };
        self.tell(if ok { DRAG_DROP } else { DRAG_LEAVE });
        Ok(())
    }
}
