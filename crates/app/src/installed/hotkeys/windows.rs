//! Windows: low-level keyboard and mouse hooks on a thread of their own. Every event is passed on untouched.
//! Windows gives them nothing of a program that runs as administrator, unless we do too.
use std::{cell::RefCell, ptr, sync::mpsc, thread};

use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG, MSLLHOOKSTRUCT, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    },
};

use super::{Heard, Tell};
use crate::installed::keys::{Modifiers, Watcher, from_scan};

struct Here {
    watcher: Watcher,
    modifiers: Modifiers,
    tell: Tell,
}

thread_local! {
    /// A hook is called on the thread that set it.
    static HERE: RefCell<Option<Here>> = const { RefCell::new(None) };
}

pub struct Listening {
    thread: u32,
}

impl Drop for Listening {
    fn drop(&mut self) {
        // SAFETY: a message to a thread of ours; if it is gone, nothing happens.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
    }
}

fn hear(code: &'static str, down: bool) {
    HERE.with_borrow_mut(|here| {
        let Some(here) = here else { return };
        let mods = here.modifiers.hear(code, down);
        for (action, down) in here.watcher.hear(code, mods, down) {
            let _ = here.tell.unbounded_send(Heard::Action(action, down));
        }
    });
}

unsafe extern "system" fn keyboard(at: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if at >= 0 {
        // SAFETY: for this hook Windows gives a pointer to this.
        let key = unsafe { &*(about as *const KBDLLHOOKSTRUCT) };
        let down = match what as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if let (Some(down), Some(code)) = (down, from_scan(key.scanCode, key.flags & LLKHF_EXTENDED != 0)) {
            hear(code, down);
        }
    }
    // SAFETY: passing on what we were given.
    unsafe { CallNextHookEx(ptr::null_mut(), at, what, about) }
}

unsafe extern "system" fn mouse(at: i32, what: WPARAM, about: LPARAM) -> LRESULT {
    if at >= 0 && matches!(what as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        // SAFETY: for this hook Windows gives a pointer to this.
        let button = unsafe { &*(about as *const MSLLHOOKSTRUCT) }.mouseData >> 16;
        if let Some(code) = [(1, "Mouse4"), (2, "Mouse5")].iter().find(|(number, _)| *number == button) {
            hear(code.1, what as u32 == WM_XBUTTONDOWN);
        }
    }
    // SAFETY: passing on what we were given.
    unsafe { CallNextHookEx(ptr::null_mut(), at, what, about) }
}

pub fn listen(watcher: Watcher, tell: Tell) -> Option<Listening> {
    let (ready, started) = mpsc::channel();
    thread::Builder::new().name("keys".into()).spawn(move || {
        HERE.set(Some(Here { watcher, modifiers: Modifiers::default(), tell }));
        // SAFETY: the hooks are functions of this program, and are taken off before the thread ends. The message
        // structure is only filled in by Windows.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            // So that the thread has a queue before anyone posts to it.
            PeekMessageW(&mut message, ptr::null_mut(), 0, 0, 0);
            let module = GetModuleHandleW(ptr::null());
            let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
            let buttons = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
            let _ = ready.send((!keys.is_null() && !buttons.is_null()).then(|| GetCurrentThreadId()));
            if !keys.is_null() && !buttons.is_null() {
                // Hooks are only called while the thread waits for messages.
                while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {}
            }
            if !keys.is_null() {
                UnhookWindowsHookEx(keys);
            }
            if !buttons.is_null() {
                UnhookWindowsHookEx(buttons);
            }
        }
    }).ok()?;
    started.recv().ok().flatten().map(|thread| Listening { thread })
}
