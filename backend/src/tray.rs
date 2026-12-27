#[cfg(windows)]
mod imp {
    use crate::database::TrackDatabase;
    use crate::loudness::LoudnessAnalyzer;
    use crate::streamer::Streamer;
    use crate::track_cache::TrackCache;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::runtime::Handle;
    use tokio::sync::watch;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
        DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
        CW_USEDEFAULT, IDI_APPLICATION, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
        WNDCLASSW,
    };

    const WM_TRAY: u32 = WM_APP + 1;
    const CMD_HEADER: usize = 1001;
    const CMD_REFRESH_DB: usize = 1002;
    const CMD_CLEAR_CACHE: usize = 1003;
    const CMD_OPEN_LOG: usize = 1004;
    const CMD_OPEN_DIR: usize = 1005;
    const CMD_EXIT: usize = 1006;

    pub struct TrayHandle {
        hwnd: isize,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for TrayHandle {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    struct TrayContext {
        port: u16,
        log_path: PathBuf,
        app_dir: PathBuf,
        rt: Handle,
        db: Arc<TrackDatabase>,
        track_cache: Arc<TrackCache>,
        streamer: Arc<Streamer>,
        loudness: Arc<LoudnessAnalyzer>,
        shutdown_tx: watch::Sender<bool>,
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn wide_path(p: &std::path::Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn set_tip(nid: &mut NOTIFYICONDATAW, text: &str) {
        let mut units: Vec<u16> = text.encode_utf16().take(127).collect();
        units.push(0);
        for (dst, src) in nid.szTip.iter_mut().zip(units.iter()) {
            *dst = *src;
        }
    }

    fn shell_open(target: &std::path::Path) {
        let verb = wide("open");
        let file = wide_path(target);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }

    static mut TRAY_CTX: *mut TrayContext = std::ptr::null_mut();

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY => {
                let event = lparam as u32;
                if event == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                } else if event == WM_LBUTTONDBLCLK && !TRAY_CTX.is_null() {
                    let ctx = &*TRAY_CTX;
                    shell_open(&ctx.log_path);
                }
                0
            }
            WM_COMMAND => {
                let cmd_id = (wparam & 0xFFFF) as usize;
                if !TRAY_CTX.is_null() {
                    let ctx = &*TRAY_CTX;
                    match cmd_id {
                        CMD_REFRESH_DB => {
                            let db = ctx.db.clone();
                            ctx.rt.spawn(async move {
                                let _ = db.refresh(true).await;
                            });
                        }
                        CMD_CLEAR_CACHE => {
                            let tc = ctx.track_cache.clone();
                            let st = ctx.streamer.clone();
                            let ln = ctx.loudness.clone();
                            ctx.rt.spawn(async move {
                                tc.clear_all().await;
                                st.clear_cache().await;
                                ln.clear_cache().await;
                            });
                        }
                        CMD_OPEN_LOG => shell_open(&ctx.log_path),
                        CMD_OPEN_DIR => shell_open(&ctx.app_dir),
                        CMD_EXIT => {
                            let _ = ctx.shutdown_tx.send(true);
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        if TRAY_CTX.is_null() {
            return;
        }
        let ctx = &*TRAY_CTX;
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }

        let header = wide(&format!(
            "Spicetify Uncensor v{} (:{})",
            env!("CARGO_PKG_VERSION"),
            ctx.port
        ));
        let m_refresh = wide("Обновить базу треков");
        let m_clear = wide("Очистить кэш аудио");
        let m_log = wide("Открыть лог-файл");
        let m_dir = wide("Открыть папку программы");
        let m_exit = wide("Выход");

        AppendMenuW(menu, MF_STRING | MF_GRAYED, CMD_HEADER, header.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_REFRESH_DB, m_refresh.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_CLEAR_CACHE, m_clear.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_OPEN_LOG, m_log.as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_OPEN_DIR, m_dir.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_EXIT, m_exit.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
    }

    pub fn spawn(
        port: u16,
        log_path: PathBuf,
        rt: Handle,
        db: Arc<TrackDatabase>,
        track_cache: Arc<TrackCache>,
        streamer: Arc<Streamer>,
        loudness: Arc<LoudnessAnalyzer>,
        shutdown_tx: watch::Sender<bool>,
    ) -> TrayHandle {
        let app_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));

        let (hwnd_tx, hwnd_rx) = std::sync::mpsc::sync_channel::<isize>(1);

        let thread = std::thread::spawn(move || unsafe {
            let hinstance = GetModuleHandleW(std::ptr::null());
            let class_name = wide("SpicetifyUncensorTrayWindow");

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            );

            if hwnd.is_null() {
                let _ = hwnd_tx.send(0);
                return;
            }

            let ctx = Box::new(TrayContext {
                port,
                log_path,
                app_dir,
                rt,
                db,
                track_cache,
                streamer,
                loudness,
                shutdown_tx,
            });
            TRAY_CTX = Box::into_raw(ctx);

            let mut icon = LoadIconW(hinstance, 1 as *const u16);
            if icon.is_null() {
                icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY;
            nid.hIcon = icon;
            set_tip(&mut nid, &format!("Spicetify Uncensor (:{port})"));
            Shell_NotifyIconW(NIM_ADD, &nid);

            let _ = hwnd_tx.send(hwnd as isize);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            Shell_NotifyIconW(NIM_DELETE, &nid);
            if !TRAY_CTX.is_null() {
                drop(Box::from_raw(TRAY_CTX));
                TRAY_CTX = std::ptr::null_mut();
            }
        });

        let hwnd = hwnd_rx.recv().unwrap_or(0);
        TrayHandle {
            hwnd,
            thread: Some(thread),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::database::TrackDatabase;
    use crate::loudness::LoudnessAnalyzer;
    use crate::streamer::Streamer;
    use crate::track_cache::TrackCache;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::runtime::Handle;
    use tokio::sync::watch;

    pub struct TrayHandle;

    pub fn spawn(
        _port: u16,
        _log_path: PathBuf,
        _rt: Handle,
        _db: Arc<TrackDatabase>,
        _track_cache: Arc<TrackCache>,
        _streamer: Arc<Streamer>,
        _loudness: Arc<LoudnessAnalyzer>,
        _shutdown_tx: watch::Sender<bool>,
    ) -> TrayHandle {
        TrayHandle
    }
}

pub use imp::{spawn, TrayHandle};
