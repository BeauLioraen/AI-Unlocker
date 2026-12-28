//! Windows system-tray integration using pure Win32 `Shell_NotifyIconW`.
//!
//! Runs a tiny hidden top-level message window on its own thread so tray clicks,
//! context menus, and `TaskbarCreated` broadcasts keep working while eframe's
//! root viewport is minimized or hidden.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, LoadIconW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SendMessageW, SetForegroundWindow, SetMenuDefaultItem, SetWindowLongPtrW, TrackPopupMenu,
    TranslateMessage, CW_USEDEFAULT, GWLP_USERDATA, HICON, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTCOLOR, LR_SHARED, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CANCELMODE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

const TRAY_ICON_ID: u32 = 1;
const ICON_RESOURCE_ID: usize = 1;
const CLASS_NAME: &str = "AIUnlockerTrayWindow";
const TASKBAR_CREATED_MSG: &str = "TaskbarCreated";

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_SHOW: u32 = WM_APP + 2;
const WM_TRAY_HIDE: u32 = WM_APP + 3;
const WM_TRAY_QUIT: u32 = WM_APP + 4;

const ID_OPEN: usize = 1001;
const ID_EXIT: usize = 1002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrayAction {
    None,
    HideToTray,
    Restore,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayEvent {
    Restore,
    Exit,
}

#[derive(Default)]
struct TrayMachine {
    in_tray: bool,
    restoring: bool,
    minimize_attempted: bool,
}

impl TrayMachine {
    fn step(&mut self, minimized: Option<bool>, events: &[TrayEvent]) -> TrayAction {
        if events.contains(&TrayEvent::Exit) {
            self.in_tray = false;
            self.restoring = false;
            return TrayAction::Exit;
        }
        if events.contains(&TrayEvent::Restore) {
            self.in_tray = false;
            self.restoring = true;
            self.minimize_attempted = false;
            return TrayAction::Restore;
        }
        if minimized != Some(true) {
            self.restoring = false;
            self.minimize_attempted = false;
        }
        if !self.in_tray && !self.restoring && !self.minimize_attempted && minimized == Some(true) {
            self.minimize_attempted = true;
            return TrayAction::HideToTray;
        }
        TrayAction::None
    }

    fn note_tray_shown(&mut self, ok: bool) {
        if ok {
            self.in_tray = true;
        }
    }
}

pub(super) struct Tray {
    hwnd: AtomicIsize,
    thread: Mutex<Option<JoinHandle<()>>>,
    events: Receiver<TrayEvent>,
    machine: TrayMachine,
}

impl Tray {
    pub(super) fn new(tooltip: String, wake: Box<dyn Fn() + Send + Sync>) -> Self {
        let (event_tx, events) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<isize>>(1);
        let tip = encode_tip(&tooltip);
        let title = wide(&tooltip);

        let handle = thread::Builder::new()
            .name("tray-icon".into())
            .spawn(move || run_tray_thread(title, tip, event_tx, wake, ready_tx))
            .ok();

        let hwnd = if handle.is_some() {
            ready_rx
                .recv_timeout(Duration::from_secs(2))
                .ok()
                .flatten()
                .unwrap_or(0)
        } else {
            0
        };

        Self {
            hwnd: AtomicIsize::new(hwnd),
            thread: Mutex::new(handle),
            events,
            machine: TrayMachine::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn inert() -> Self {
        let (_tx, events) = mpsc::channel();
        Self {
            hwnd: AtomicIsize::new(0),
            thread: Mutex::new(None),
            events,
            machine: TrayMachine::default(),
        }
    }

    pub(super) fn poll(&mut self, minimized: Option<bool>) -> TrayAction {
        let mut drained = Vec::new();
        while let Ok(ev) = self.events.try_recv() {
            drained.push(ev);
        }
        self.machine.step(minimized, &drained)
    }

    pub(super) fn show_icon(&self) -> bool {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return false;
        }
        unsafe { SendMessageW(raw as HWND, WM_TRAY_SHOW, 0, 0) != 0 }
    }

    pub(super) fn hide_icon(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        unsafe {
            PostMessageW(raw as HWND, WM_TRAY_HIDE, 0, 0);
        }
    }

    pub(super) fn note_tray_shown(&mut self, ok: bool) {
        self.machine.note_tray_shown(ok);
    }

    pub(super) fn shutdown(&self) {
        let raw = self.hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let hwnd = raw as HWND;
                PostMessageW(hwnd, WM_CANCELMODE, 0, 0);
                PostMessageW(hwnd, WM_TRAY_QUIT, 0, 0);
            }
        }
        let handle = self
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct TrayThreadState {
    hwnd: HWND,
    icon: HICON,
    tip: [u16; 128],
    visible: bool,
    taskbar_created: u32,
    events: Sender<TrayEvent>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl TrayThreadState {
    fn notify_icon_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: self.icon,
            szTip: self.tip,
            ..Default::default()
        }
    }

    fn add_icon(&mut self) -> bool {
        if self.visible {
            return true;
        }
        let nid = self.notify_icon_data();
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
        if ok {
            self.visible = true;
        }
        ok
    }

    fn delete_icon(&mut self) {
        if !self.visible {
            return;
        }
        let nid = self.notify_icon_data();
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.visible = false;
    }

    fn emit(&self, ev: TrayEvent) {
        let _ = self.events.send(ev);
        (self.wake)();
    }
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn encode_tip(text: &str) -> [u16; 128] {
    let mut buf = [0u16; 128];
    let max_units = buf.len() - 1;
    let mut len = 0;
    for ch in text.chars() {
        let ch_len = ch.len_utf16();
        if len + ch_len > max_units {
            break;
        }
        ch.encode_utf16(&mut buf[len..len + ch_len]);
        len += ch_len;
    }
    buf[len] = 0;
    buf
}

fn load_tray_icon(hmod: windows_sys::Win32::Foundation::HMODULE) -> HICON {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON);
        let cy = GetSystemMetrics(SM_CYSMICON);
        let icon = LoadImageW(
            hmod,
            ICON_RESOURCE_ID as *const u16,
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) as HICON;
        if !icon.is_null() {
            icon
        } else {
            LoadIconW(null_mut(), IDI_APPLICATION)
        }
    }
}

fn run_tray_thread(
    title: Vec<u16>,
    tip: [u16; 128],
    events: Sender<TrayEvent>,
    wake: Box<dyn Fn() + Send + Sync>,
    ready_tx: mpsc::SyncSender<Option<isize>>,
) {
    let class_name = wide(CLASS_NAME);
    let hmod = unsafe { GetModuleHandleW(null()) };

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hmod,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };

    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        let _ = ready_tx.send(None);
        return;
    }

    // Hidden top-level window (not HWND_MESSAGE) so shell broadcasts like
    // TaskbarCreated still reach us after an Explorer restart.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            null_mut(),
            null_mut(),
            hmod,
            null(),
        )
    };
    if hwnd.is_null() {
        let _ = ready_tx.send(None);
        return;
    }

    let taskbar_created = unsafe { RegisterWindowMessageW(wide(TASKBAR_CREATED_MSG).as_ptr()) };
    let state = Box::new(TrayThreadState {
        hwnd,
        icon: load_tray_icon(hmod),
        tip,
        visible: false,
        taskbar_created,
        events,
        wake,
    });
    let state_ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    let _ = ready_tx.send(Some(hwnd as isize));

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Guard against any path where WM_DESTROY did not free the state pointer.
    let leftover = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    if leftover != 0 {
        let mut state = unsafe { Box::from_raw(leftover as *mut TrayThreadState) };
        state.delete_icon();
    }
}

unsafe fn show_context_menu(hwnd: HWND, state: &TrayThreadState) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let open_label = wide("Открыть");
    let exit_label = wide("Выход");
    unsafe {
        AppendMenuW(menu, MF_STRING, ID_OPEN, open_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, ID_EXIT, exit_label.as_ptr());
        SetMenuDefaultItem(menu, ID_OPEN as u32, 0);
    }

    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt);
        // MSDN KB135788: ensure the menu dismisses cleanly on outside clicks.
        SetForegroundWindow(hwnd);
    }
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        )
    };
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }

    match cmd as usize {
        ID_OPEN => state.emit(TrayEvent::Restore),
        ID_EXIT => state.emit(TrayEvent::Exit),
        _ => {}
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw_state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw_state == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *(raw_state as *mut TrayThreadState) };

    match msg {
        WM_TRAY_SHOW => return i32::from(state.add_icon()) as LRESULT,
        WM_TRAY_HIDE => {
            state.delete_icon();
            return 0;
        }
        WM_TRAY_QUIT => {
            state.delete_icon();
            unsafe {
                DestroyWindow(hwnd);
            }
            return 0;
        }
        WM_TRAY_CALLBACK => {
            match (lparam as u32) & 0xFFFF {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => state.emit(TrayEvent::Restore),
                WM_RBUTTONUP | WM_CONTEXTMENU => unsafe { show_context_menu(hwnd, state) },
                _ => {}
            }
            return 0;
        }
        WM_DESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            if ptr != 0 {
                let mut owned = unsafe { Box::from_raw(ptr as *mut TrayThreadState) };
                owned.delete_icon();
            }
            unsafe {
                PostQuitMessage(0);
            }
            return 0;
        }
        _ => {
            if state.taskbar_created != 0 && msg == state.taskbar_created {
                if state.visible {
                    let nid = state.notify_icon_data();
                    unsafe {
                        Shell_NotifyIconW(NIM_ADD, &nid);
                    }
                }
                return 0;
            }
        }
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_tip_handles_ascii_cyrillic_and_truncation() {
        let short = encode_tip("AI Unlocker — Тест");
        let end = short.iter().position(|&u| u == 0).expect("null terminator");
        assert_eq!(String::from_utf16_lossy(&short[..end]), "AI Unlocker — Тест");

        let long = format!("{}😀", "я".repeat(126));
        let encoded = encode_tip(&long);
        assert_eq!(encoded[127], 0);
        // 126 Cyrillic BMP chars fit; the 2-unit emoji would exceed 127 units and is dropped intact.
        assert_eq!(encoded[126], 0);
        let decoded = String::from_utf16_lossy(&encoded[..126]);
        assert_eq!(decoded, "я".repeat(126));
    }

    #[test]
    fn minimize_hides_to_tray_once_and_ignores_repeated_ticks() {
        let mut machine = TrayMachine::default();
        assert_eq!(machine.step(Some(false), &[]), TrayAction::None);
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
        machine.note_tray_shown(true);
        assert_eq!(machine.step(Some(true), &[]), TrayAction::None);
        assert_eq!(machine.step(None, &[]), TrayAction::None);
    }

    #[test]
    fn failed_tray_add_does_not_hide_or_retry_until_restored() {
        let mut machine = TrayMachine::default();
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
        machine.note_tray_shown(false);
        assert_eq!(machine.step(Some(true), &[]), TrayAction::None);
        assert_eq!(machine.step(Some(false), &[]), TrayAction::None);
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
    }

    #[test]
    fn restore_clears_tray_and_ignores_stale_minimized_tick() {
        let mut machine = TrayMachine::default();
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
        machine.note_tray_shown(true);
        assert_eq!(
            machine.step(Some(true), &[TrayEvent::Restore]),
            TrayAction::Restore
        );
        // Next tick still reports minimized before winit processes Restore.
        assert_eq!(machine.step(Some(true), &[]), TrayAction::None);
        assert_eq!(machine.step(Some(false), &[]), TrayAction::None);
        // Subsequent minimize works again.
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
    }

    #[test]
    fn exit_event_takes_precedence_over_restore_and_minimized() {
        let mut machine = TrayMachine::default();
        assert_eq!(machine.step(Some(true), &[]), TrayAction::HideToTray);
        machine.note_tray_shown(true);
        assert_eq!(
            machine.step(Some(true), &[TrayEvent::Restore, TrayEvent::Exit]),
            TrayAction::Exit
        );
    }
}
