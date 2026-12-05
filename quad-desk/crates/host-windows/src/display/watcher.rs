//! Win32 `WM_DISPLAYCHANGE` Display Topology Hot-Plug Watcher.
//!
//! Creates a hidden top-level window on a dedicated message-pump thread (Windows broadcasts
//! `WM_DISPLAYCHANGE` to top-level windows, not `HWND_MESSAGE` message-only windows).
//! Debounces rapid MttVDD multi-monitor plug-in bursts (250 ms) before re-enumerating
//! `IDXGIOutput` topology and publishing the updated `DisplayTopologySnapshot` + `TopologyDiff`.

use std::sync::mpsc::Receiver;

use quad_desk_protocol::DisplayTopologySnapshot;

use crate::display::topology::TopologyDiff;
use crate::error::HostError;

#[derive(Clone, Debug)]
pub struct DisplayTopologyEvent {
    pub snapshot: DisplayTopologySnapshot,
    pub diff: TopologyDiff,
}

#[cfg(windows)]
pub struct DisplayChangeWatcher {
    hwnd_raw: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl DisplayChangeWatcher {
    /// Spawns the `WM_DISPLAYCHANGE` listener thread and returns `(watcher, event_receiver)`.
    pub fn spawn(
        initial_snapshot: DisplayTopologySnapshot,
    ) -> Result<(Self, Receiver<DisplayTopologyEvent>), HostError> {
        use std::sync::mpsc;

        let (event_tx, event_rx) = mpsc::channel::<DisplayTopologyEvent>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, HostError>>();

        let thread = std::thread::Builder::new()
            .name("quaddesk-wm-displaychange".to_string())
            .spawn(move || {
                win32_impl::run_message_loop(initial_snapshot, event_tx, ready_tx);
            })
            .map_err(|e| HostError::Win32(format!("failed to spawn watcher thread: {e}")))?;

        let hwnd_raw = ready_rx
            .recv()
            .map_err(|_| HostError::Win32("watcher thread exited before window creation".into()))??;

        Ok((
            Self {
                hwnd_raw,
                thread: Some(thread),
            },
            event_rx,
        ))
    }

    pub fn stop(&mut self) {
        if self.hwnd_raw != 0 {
            win32_impl::post_shutdown(self.hwnd_raw);
            self.hwnd_raw = 0;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
impl Drop for DisplayChangeWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod win32_impl {
    use std::sync::mpsc::Sender;

    use quad_desk_protocol::DisplayTopologySnapshot;
    use tracing::{error, info, warn};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowLongPtrW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer,
        SetWindowLongPtrW, TranslateMessage, CREATESTRUCTW, CW_USEDEFAULT, GWLP_USERDATA, MSG,
        WINDOW_EX_STYLE, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_NCCREATE, WM_TIMER,
        WNDCLASSEXW, WS_OVERLAPPED,
    };

    use crate::display::topology::{diff_topology, enumerate_display_topology};
    use crate::display::watcher::DisplayTopologyEvent;
    use crate::error::HostError;

    const WM_APP_SHUTDOWN: u32 = WM_APP + 1;
    const DEBOUNCE_TIMER_ID: usize = 1;
    const DEBOUNCE_DELAY_MS: u32 = 250;

    struct WindowState {
        last_snapshot: DisplayTopologySnapshot,
        generation: u64,
        event_tx: Sender<DisplayTopologyEvent>,
    }

    pub fn post_shutdown(hwnd_raw: isize) {
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_APP_SHUTDOWN, WPARAM(0), LPARAM(0));
        }
    }

    pub fn run_message_loop(
        initial_snapshot: DisplayTopologySnapshot,
        event_tx: Sender<DisplayTopologyEvent>,
        ready_tx: Sender<Result<isize, HostError>>,
    ) {
        unsafe {
            let hmodule = match GetModuleHandleW(None) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready_tx.send(Err(HostError::Win32(e.to_string())));
                    return;
                }
            };

            let class_name = w!("QuadDeskDisplayChangeWatcher");
            let wc = WNDCLASSEXW {
                cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hmodule.into(),
                lpszClassName: class_name,
                ..Default::default()
            };

            // Ignore ERROR_CLASS_ALREADY_EXISTS if watcher is restarted in the same process
            let _ = RegisterClassExW(&wc);

            let state = Box::new(WindowState {
                generation: initial_snapshot.generation,
                last_snapshot: initial_snapshot,
                event_tx,
            });
            let state_ptr = Box::into_raw(state);

            // Top-level hidden window (no HWND_MESSAGE parent) so Windows delivers WM_DISPLAYCHANGE
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("QuadDesk Display Watcher"),
                WS_OVERLAPPED,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                HWND::default(),
                None,
                hmodule,
                Some(state_ptr as *const core::ffi::c_void),
            ) {
                Ok(h) => h,
                Err(e) => {
                    drop(Box::from_raw(state_ptr));
                    let _ = ready_tx.send(Err(HostError::Win32(e.to_string())));
                    return;
                }
            };

            let _ = ready_tx.send(Ok(hwnd.0 as isize));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCCREATE => {
                let cs = &*(lparam.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            WM_DISPLAYCHANGE => {
                info!("Received WM_DISPLAYCHANGE; scheduling 250ms DXGI topology re-enumeration");
                let _ = SetTimer(hwnd, DEBOUNCE_TIMER_ID, DEBOUNCE_DELAY_MS, None);
                LRESULT(0)
            }

            WM_TIMER if wparam.0 == DEBOUNCE_TIMER_ID => {
                let _ = KillTimer(hwnd, DEBOUNCE_TIMER_ID);
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
                if !ptr.is_null() {
                    let state = &mut *ptr;
                    let next_gen = state.generation.saturating_add(1);
                    match enumerate_display_topology(next_gen) {
                        Ok(snapshot) => {
                            let diff = diff_topology(Some(&state.last_snapshot), &snapshot);
                            state.generation = next_gen;
                            state.last_snapshot = snapshot.clone();
                            if diff.has_changes() {
                                if state.event_tx.send(DisplayTopologyEvent { snapshot, diff }).is_err() {
                                    warn!("Display topology receiver dropped; shutting down watcher");
                                    let _ = DestroyWindow(hwnd);
                                }
                            }
                        }
                        Err(e) => {
                            error!("Failed to re-enumerate IDXGIOutput topology after WM_DISPLAYCHANGE: {e}");
                        }
                    }
                }
                LRESULT(0)
            }

            WM_APP_SHUTDOWN => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }

            WM_DESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState;
                if !ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
                PostQuitMessage(0);
                LRESULT(0)
            }

            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(windows))]
pub struct DisplayChangeWatcher;

#[cfg(not(windows))]
impl DisplayChangeWatcher {
    pub fn spawn(
        _initial_snapshot: DisplayTopologySnapshot,
    ) -> Result<(Self, Receiver<DisplayTopologyEvent>), HostError> {
        Err(HostError::UnsupportedPlatform)
    }

    pub fn stop(&mut self) {}
}
