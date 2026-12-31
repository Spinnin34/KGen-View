use super::super::pdf::{TIMER_PDF_CLOCK, TIMER_PDF_SCROLL};
use super::super::video::{TIMER_VIDEO_LOOK, TIMER_VIDEO_PANEL};
use super::*;
use crate::platform::playback::{WM_PLAYBACK, WM_PLAYBACK_CLOSED};
use crate::ui::layout::OVERFLOW_MENU_INDEX;
use crate::ui::video::{
    WM_PANEL_INPUT, WM_VIDEO_MENU_INPUT, WM_VOLUME_INPUT, set_video_cursor_hidden,
    video_cursor_hidden,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_OEM_COMMA, VK_OEM_PERIOD};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCHITTEST, WM_SIZING,
};
use windows::Win32::UI::{
    Controls::WM_MOUSELEAVE,
    Input::KeyboardAndMouse::{
        GetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_F2, VK_F10, VK_MENU,
        VK_RETURN, VK_TAB, VK_UP,
    },
    WindowsAndMessaging::{
        ENDSESSION_CLOSEAPP, GetCursorPos, HMENU, HTCLIENT, SC_KEYMENU, SW_RESTORE, SetCursor,
        ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_ACTIVATEAPP, WM_CAPTURECHANGED, WM_CHAR,
        WM_ENDSESSION, WM_EXITSIZEMOVE, WM_INITMENUPOPUP, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK,
        WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOVE, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETCURSOR,
        WM_SHOWWINDOW, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_XBUTTONUP,
    },
};

const KEYBOARD_MENU: usize = usize::MAX;
const WM_STYLE_MENU_POPUP: u32 = WM_APP + 18;
const CLOAKED_ANIMATION_MS: u32 = 500;
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_millis(UPDATE_CHECK_INTERVAL_MS as u64);

/// The window is on another virtual desktop, where nothing it draws is seen.
fn window_cloaked(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut cloaked = 0u32;
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    result.is_ok() && cloaked != 0
}

pub(super) unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let state = unsafe { (*create).lpCreateParams as *mut AppState };
        if !state.is_null() {
            unsafe {
                (*state).hwnd = hwnd;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            }
        }
    }
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState };
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    if message == WM_OPEN_APPLICATION_MENU {
        unsafe { track_application_menu(hwnd, pointer, wparam.0) };
        return LRESULT(0);
    }
    if message == WM_STYLE_MENU_POPUP {
        let frame = unsafe { &*pointer }
            .active_menu
            .as_ref()
            .and_then(|menu| menu.popup_frame(HMENU(wparam.0 as *mut c_void)));
        if let Some(frame) = frame {
            frame.apply();
        }
        return LRESULT(0);
    }
    let state = unsafe { &mut *pointer };
    match message {
        WM_CREATE => {
            unsafe {
                state.create_controls();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let minimized = unsafe { IsIconic(hwnd).as_bool() };
            state.loader.set_suspended(minimized);
            if minimized {
                state.cache.clear();
                state.cache_bytes = 0;
                state.release_graphics();
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_SLIDESHOW);
                    let _ = KillTimer(Some(hwnd), TIMER_AUTO_ADVANCE);
                }
            } else if state.slideshow {
                unsafe {
                    let _ = SetTimer(
                        Some(hwnd),
                        TIMER_SLIDESHOW,
                        state.settings.slideshow_ms,
                        None,
                    );
                }
            }
            if !minimized && state.pdf_is_active() {
                state.pdf_resize();
            }
            if !minimized && state.auto_advance {
                unsafe {
                    let _ = SetTimer(
                        Some(hwnd),
                        TIMER_AUTO_ADVANCE,
                        state.settings.auto_advance_ms,
                        None,
                    );
                }
            }
            state.set_animation_timer();
            state.schedule_view();
            state.layout_video();
            if minimized {
                state.video_window_minimized();
                state.trim_memory();
            } else {
                state.refresh_dirty_folder();
            }
            if let Some(target) = &state.target {
                let width = loword(lparam.0 as usize) as u32;
                let height = hiword(lparam.0 as usize) as u32;
                if width > 0
                    && height > 0
                    && unsafe { target.Resize(&D2D_SIZE_U { width, height }) }.is_err()
                {
                    state.release_graphics();
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                state.layout_video();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOVE => {
            state.render_video_panel();
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_ACTIVATE => {
            let active = u32::from(loword(wparam.0)) != WA_INACTIVE;
            if active
                && crate::platform::explorer::is_explorer_window(HWND(lparam.0 as *mut c_void))
                && state.load_started.is_none()
                && let Some(path) = state.current_path()
                && MediaKind::of(path) == MediaKind::Image
                && state.active_archive.is_none()
                && state.remote_catalog.is_none()
            {
                state
                    .catalog_loader
                    .submit(state.generation, path.to_path_buf(), hwnd);
            }
            state.video_activation_changed(active);
            if active
                && state
                    .update_last_check
                    .is_some_and(|last| last.elapsed() >= UPDATE_CHECK_INTERVAL)
            {
                state.begin_update_check(false);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_ACTIVATEAPP if wparam.0 == 0 => {
            state.video_activation_changed(false);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_NCCALCSIZE if wparam.0 != 0 && state.video_is_mini() => LRESULT(0),
        // Without borders there is nothing to paint around the picture.
        WM_NCACTIVATE if state.video_is_mini() => unsafe {
            DefWindowProcW(hwnd, message, wparam, LPARAM(-1))
        },
        WM_NCHITTEST if state.video_is_mini() => {
            LRESULT(state.mini_video_hit(point_from_lparam(lparam)) as isize)
        }
        WM_SIZING if state.video_is_mini() => {
            let area = unsafe { &mut *(lparam.0 as *mut RECT) };
            *area = state.mini_video_sizing(wparam.0 as u32, *area);
            LRESULT(1)
        }
        crate::platform::media_keys::WM_MEDIA_KEY => {
            state.media_key(wparam.0);
            LRESULT(0)
        }
        WM_SETCURSOR if video_cursor_hidden() => {
            unsafe { SetCursor(None) };
            LRESULT(1)
        }
        WM_SETCURSOR
            if loword(lparam.0 as usize) == HTCLIENT as u16
                && wparam.0 == hwnd.0 as usize
                && (state.image_cursor() || state.pdf_cursor()) =>
        {
            LRESULT(1)
        }
        WM_SETTINGCHANGE => {
            if state.settings.theme == ThemeMode::System {
                unsafe {
                    state.apply_theme();
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                BeginPaint(hwnd, &mut ps);
                state.paint(ps.hdc);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_INITMENUPOPUP if state.active_menu.is_some() => {
            // The popup window is assigned after native menu initialization.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_STYLE_MENU_POPUP, wparam, LPARAM(0));
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        WM_MEASUREITEM => {
            let value = lparam.0 as *mut windows::Win32::UI::Controls::MEASUREITEMSTRUCT;
            let handled = state
                .active_menu
                .as_ref()
                .zip(unsafe { value.as_mut() })
                .is_some_and(|(menu, value)| menu.measure(value));
            if handled {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_DRAWITEM => {
            let value = lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT;
            let handled = state
                .active_menu
                .as_ref()
                .zip(unsafe { value.as_ref() })
                .is_some_and(|(menu, value)| menu.draw(value));
            if handled {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_COMMAND => {
            state.handle_command(loword(wparam.0) as usize);
            LRESULT(0)
        }
        WM_SYSCOMMAND if wparam.0 & 0xFFF0 == SC_KEYMENU as usize && lparam.0 == 0 => {
            post_menu(hwnd, KEYBOARD_MENU);
            LRESULT(0)
        }
        WM_SYSKEYDOWN if lparam.0 & (1 << 29) != 0 && state.video().is_some() => {
            if let Some(direction) = arrow_direction(wparam.0 as u32) {
                state.navigate(direction as isize);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_SYSKEYDOWN if lparam.0 & (1 << 29) != 0 && state.pdf_is_active() => {
            if let Some(direction) = arrow_direction(wparam.0 as u32) {
                state.pdf_history(direction > 0);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_CHAR if state.pdf_is_active() => {
            state.pdf_char(wparam.0 as u16);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if !state.pdf_is_active()
                && wparam.0 == VK_DELETE.0 as usize
                && lparam.0 & (1 << 30) != 0
            {
                return LRESULT(0);
            }
            if wparam.0 == VK_F10.0 as usize {
                if lparam.0 & (1 << 30) == 0 {
                    post_menu(hwnd, KEYBOARD_MENU);
                }
                return LRESULT(0);
            }
            if wparam.0 as u32 == u32::from(VK_ESCAPE.0) && state.cancel_canvas_pick() {
                return LRESULT(0);
            }
            if wparam.0 as u32 == u32::from(VK_ESCAPE.0) && state.close_loupe() {
                return LRESULT(0);
            }
            if state.picker_key(wparam.0 as u32) {
                return LRESULT(0);
            }
            handle_key(state, wparam.0 as u32);
            LRESULT(0)
        }
        WM_KEYUP if wparam.0 == 0x4C => {
            state.release_loupe();
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            state.release_loupe();
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_MOUSEWHEEL => {
            let delta = hiword(wparam.0) as i16;
            if state.gallery_wheel(delta) {
                return LRESULT(0);
            }
            if state.video_wheel_at(point_from_lparam(lparam), delta) {
                return LRESULT(0);
            }
            let mut client = point_from_lparam(lparam);
            unsafe {
                let _ = ScreenToClient(hwnd, &mut client);
            }
            if state.loupe_wheel(delta) || state.compare_wheel(delta, client) {
                return LRESULT(0);
            }
            if state.pdf_is_active() {
                state.pdf_wheel(client, delta, false);
                return LRESULT(0);
            }
            if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
                if state.video().is_some() {
                    state.video_audio(if delta > 0 { 5 } else { -5 }, false);
                } else {
                    let mut point = point_from_lparam(lparam);
                    unsafe {
                        let _ = ScreenToClient(hwnd, &mut point);
                    }
                    state.change_zoom_at(if delta > 0 { 1.15 } else { 1.0 / 1.15 }, Some(point));
                }
            } else {
                state.navigate_wheel(if delta > 0 { -1 } else { 1 });
            }
            LRESULT(0)
        }
        WM_MOUSEHWHEEL if state.pdf_is_active() => {
            let mut client = point_from_lparam(lparam);
            unsafe {
                let _ = ScreenToClient(hwnd, &mut client);
            }
            state.pdf_wheel(client, hiword(wparam.0) as i16, true);
            LRESULT(0)
        }
        WM_XBUTTONUP if state.pdf_is_active() => {
            state.pdf_history(hiword(wparam.0) == 2);
            LRESULT(1)
        }
        WM_RBUTTONUP if state.pdf_is_active() => {
            state.pdf_context_menu(point_from_lparam(lparam));
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let point = point_from_lparam(lparam);
            if state.video_canvas_click(point) {
                return LRESULT(0);
            }
            if state.sample_canvas_color(point) || state.pick_color(point) {
                return LRESULT(0);
            }
            if state.gallery_press(point) || state.compare_press(point, message == WM_LBUTTONDBLCLK)
            {
                return LRESULT(0);
            }
            let layout = state.chrome_layout();
            if state.pdf_press(point, message == WM_LBUTTONDBLCLK) {
                unsafe {
                    SetCapture(hwnd);
                }
            } else if state.chrome.menu.press(&layout, point).is_some()
                || (!state.pdf_is_active() && state.chrome.toolbar.press(&layout, point).is_some())
            {
                unsafe {
                    SetCapture(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if state.pdf.is_none()
                && point.y >= state.image_area().top
                && point.y < state.image_area().bottom
            {
                if message == WM_LBUTTONDBLCLK
                    && state.document.is_some()
                    && state.video().is_none()
                {
                    state.set_zoom(ZoomMode::Fit);
                    return LRESULT(0);
                }
                state.selection_start = Some(point);
                state.selection_end = Some(point);
                unsafe {
                    SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if state.video().is_some() {
                state.canvas_press_moved(point_from_lparam(lparam));
                return LRESULT(0);
            }
            let point = point_from_lparam(lparam);
            if state.compare_drag(point) {
                return LRESULT(0);
            }
            let gallery_changed = state.gallery_hover(point);
            state.move_loupe(point);
            state.hover_color(point);
            if state.pdf_is_active() {
                if state.pdf_hover(point) {
                    return LRESULT(0);
                }
                unsafe {
                    let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    });
                }
            }
            let layout = state.chrome_layout();
            let was_hovered =
                state.chrome.menu.hovered.is_some() || state.chrome.toolbar.hovered.is_some();
            let menu_changed = state.chrome.menu.update_hover(&layout, point);
            let toolbar_changed =
                !state.pdf_is_active() && state.chrome.toolbar.update_hover(&layout, point);
            if menu_changed || toolbar_changed || gallery_changed || state.loupe.is_some() {
                unsafe {
                    if !was_hovered {
                        let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            ..Default::default()
                        });
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            if state.selection_start.is_some() {
                state.selection_end = Some(point);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            if wparam.0 & 0x0010 != 0
                && let Some(previous) = state.middle_start
                && state.document.is_some()
            {
                state.middle_start = Some(point);
                state.zoom_mode = ZoomMode::Custom;
                state.center.0 -= (point.x - previous.x) as f32 / state.zoom;
                state.center.1 -= (point.y - previous.y) as f32 / state.zoom;
                state.schedule_view();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.video().is_some() {
                state.end_canvas_press(true);
                unsafe {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                return LRESULT(0);
            }
            if state.compare_release() {
                return LRESULT(0);
            }
            let point = point_from_lparam(lparam);
            if state.pdf_release(point) {
                unsafe {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                return LRESULT(0);
            }
            let layout = state.chrome_layout();
            let menu_interaction = state.chrome.menu.pressed.is_some();
            let toolbar_interaction = state.chrome.toolbar.pressed.is_some();
            let menu_index = state.chrome.menu.release(&layout, point);
            let command = state.chrome.toolbar.release(&layout, point);
            if !menu_interaction && !toolbar_interaction && state.selection_start.is_some() {
                state.selection_end = Some(point);
                state.finish_selection();
            }
            let release = state.middle_start.is_none() && unsafe { GetCapture() } == hwnd;
            if let Some(index) = menu_index {
                post_menu(hwnd, index);
            } else if let Some(command) = command {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(command), LPARAM(0)) };
            }
            unsafe {
                if release {
                    let _ = ReleaseCapture();
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.pdf_leave();
            let outside = POINT { x: -1, y: -1 };
            let gallery_changed = state.gallery_hover(outside);
            state.move_loupe(outside);
            let menu = state.chrome.menu.hovered.take();
            let toolbar = state.chrome.toolbar.hovered.take();
            if menu.is_some() || toolbar.is_some() || gallery_changed || state.loupe.is_some() {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            state.end_canvas_press(false);
            state.pdf_cancel_grab();
            state.compare_release();
            let menu = state.chrome.menu.pressed.take();
            let toolbar = state.chrome.toolbar.pressed.take();
            let selection = state.selection_start.take();
            state.selection_end = None;
            state.middle_start = None;
            if menu.is_some() || toolbar.is_some() || selection.is_some() {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            if state.video().is_some() {
                return LRESULT(0);
            }
            state.pdf_pan(point_from_lparam(lparam));
            state.middle_start = Some(point_from_lparam(lparam));
            unsafe {
                SetCapture(hwnd);
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            state.pdf_release(point_from_lparam(lparam));
            state.middle_start = None;
            unsafe {
                if GetCapture() == hwnd
                    && state.selection_start.is_none()
                    && state.chrome.menu.pressed.is_none()
                    && state.chrome.toolbar.pressed.is_none()
                {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let drop = windows::Win32::UI::Shell::HDROP(wparam.0 as *mut c_void);
            let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
            let paths: Vec<_> = (0..count.min(playlist::Playlist::LIMIT as u32))
                .filter_map(|index| {
                    let length = unsafe { DragQueryFileW(drop, index, None) };
                    (1..=32_767).contains(&length).then(|| {
                        let mut buffer = vec![0u16; length as usize + 1];
                        unsafe {
                            DragQueryFileW(drop, index, Some(&mut buffer));
                        }
                        PathBuf::from(OsString::from_wide(&buffer[..length as usize]))
                    })
                })
                .collect();
            if !paths.is_empty() {
                state
                    .catalog_loader
                    .prefer_explorer_window(unsafe { GetForegroundWindow() });
                state.open_dropped(paths);
                unsafe {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            unsafe { DragFinish(drop) };
            LRESULT(0)
        }
        WM_LOAD_DONE => {
            if let Some(payload) = state.loader.take_load() {
                state.accept_load(payload);
            }
            LRESULT(0)
        }
        WM_FAST_PREVIEW_DONE => {
            if let Some(payload) = state.loader.take_fast_preview() {
                state.accept_fast_preview(payload);
            }
            LRESULT(0)
        }
        WM_THUMBNAILS => {
            state.accept_thumbnails();
            LRESULT(0)
        }
        WM_AUX_RENDER => {
            state.accept_aux_renders();
            LRESULT(0)
        }
        WM_DUPLICATES => {
            state.accept_duplicates();
            LRESULT(0)
        }
        WM_SLIDES => {
            state.accept_slides();
            LRESULT(0)
        }
        WM_TAGS => {
            state.accept_tags();
            LRESULT(0)
        }
        WM_PREFETCH_DONE => {
            if let Some(payload) = state.loader.take_prefetch() {
                state.accept_prefetch(payload);
                state.loader.ack_prefetch();
            }
            LRESULT(0)
        }
        WM_CATALOG_DONE => {
            if let Some(payload) = state.catalog_loader.take_result() {
                state.accept_catalog(payload);
            }
            LRESULT(0)
        }
        WM_PLAYBACK => {
            state.accept_video_status();
            LRESULT(0)
        }
        WM_PANEL_INPUT => {
            state.video_input(wparam.0 as u32, point_from_lparam(lparam));
            LRESULT(0)
        }
        WM_VIDEO_MENU_INPUT => {
            state.video_menu_input(wparam.0 as u32, point_from_lparam(lparam));
            LRESULT(0)
        }
        WM_VOLUME_INPUT => {
            state.video_volume_input(wparam.0 as u32, point_from_lparam(lparam));
            LRESULT(0)
        }
        WM_PLAYBACK_CLOSED => {
            if state.video.as_ref().is_some_and(|view| view.closing) {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_FOLDER_CHANGED => {
            if let Some(event) = state.folder_watcher.take()
                && let Some(path) = state
                    .current_path()
                    .filter(|path| {
                        path.parent() == Some(event.folder.as_path())
                            && state.active_archive_member(path).is_none()
                    })
                    .map(Path::to_path_buf)
            {
                unsafe {
                    if event.supported {
                        let _ = KillTimer(Some(hwnd), TIMER_FOLDER_REFRESH);
                    } else {
                        let _ = SetTimer(
                            Some(hwnd),
                            TIMER_FOLDER_REFRESH,
                            FOLDER_REFRESH_INTERVAL_MS,
                            None,
                        );
                    }
                }
                state.folder_watch_supported = event.supported;
                if event.supported {
                    state.folder_watch_retry_delay_ms = FOLDER_REFRESH_INTERVAL_MS;
                    state.folder_watch_retry_at = None;
                } else if state.folder_watch_retry_at.is_none() {
                    state.folder_watch_retry_delay_ms = FOLDER_REFRESH_INTERVAL_MS;
                    state.folder_watch_retry_at = Some(
                        Instant::now() + Duration::from_millis(FOLDER_REFRESH_INTERVAL_MS as u64),
                    );
                }
                state.gallery.mark_stale();
                state.library.mark_stale();
                if state.load_started.is_none() {
                    // A file that was incomplete or in use can be ready now.
                    state.failed_paths.clear();
                }
                if !event.started {
                    state.loader.invalidate_prefetch();
                    state.cache.clear();
                    state.cache_bytes = 0;
                }
                if state.load_started.is_some() || unsafe { IsIconic(hwnd).as_bool() } {
                    // Nobody sees the list now. It is read again when it is needed.
                    state.folder_dirty = true;
                } else {
                    state
                        .catalog_loader
                        .submit(state.generation, path, state.hwnd);
                }
            }
            LRESULT(0)
        }
        WM_FILE_DONE => {
            if let Some(result) = state.file_service.take() {
                state.accept_file_result(result);
            }
            LRESULT(0)
        }
        crate::platform::image_tools::WM_IMAGE_TOOL => {
            state.image_tool_message(HWND(wparam.0 as *mut c_void), lparam.0);
            LRESULT(0)
        }
        WM_VIEW_DONE => {
            if let Some(payload) = state.loader.take_view() {
                state.accept_view(payload);
            }
            LRESULT(0)
        }
        WM_REMOTE_DONE => {
            if let Some(payload) = state.remote_result.take() {
                state.accept_remote(payload);
            }
            LRESULT(0)
        }
        WM_REMOTE_CATALOG_DONE => {
            if let Some(payload) = state.remote_manifest_result.take() {
                state.accept_remote(payload);
            }
            LRESULT(0)
        }
        WM_UPDATE_DONE => {
            state.accept_update_event();
            LRESULT(0)
        }
        WM_BACKGROUND_DONE => {
            state.accept_background_results();
            LRESULT(0)
        }
        WM_PDF_DONE => {
            state.accept_pdf_results();
            LRESULT(0)
        }
        WM_MCP_REQUEST => {
            // An input can close the window, so nothing uses the state after it.
            if let Some(input) = state.accept_assistant_request() {
                input.send(hwnd);
            }
            LRESULT(0)
        }
        WM_CONVERSION_CLOSED => {
            if state.conversion_window.0 as isize == lparam.0 {
                state.conversion_window = HWND::default();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if (state.active_menu.is_some()
                || !state.properties_window.0.is_null()
                || !state.resize_window.0.is_null())
                && matches!(
                    wparam.0,
                    TIMER_ANIMATION | TIMER_SLIDESHOW | TIMER_AUTO_ADVANCE
                )
            {
                return LRESULT(0);
            }
            if wparam.0 == TIMER_REDRAW {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_REDRAW);
                }
                state.invalidate();
            } else if wparam.0 == TIMER_MOTION {
                state.advance_motion();
            } else if wparam.0 == TIMER_RESIZE {
                if state
                    .resize_finished
                    .is_some_and(|end| end.elapsed() >= Duration::from_millis(180))
                {
                    state.resize_started = None;
                    state.resize_finished = None;
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_RESIZE);
                    }
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if wparam.0 == TIMER_ANIMATION {
                if window_cloaked(hwnd) {
                    // Keep the frame and look again later.
                    unsafe { SetTimer(Some(hwnd), TIMER_ANIMATION, CLOAKED_ANIMATION_MS, None) };
                } else {
                    state.change_frame(1);
                }
            } else if wparam.0 == TIMER_FADE {
                state.fade_tick();
            } else if wparam.0 == TIMER_PDF_SCROLL {
                state.pdf_scroll_tick();
            } else if wparam.0 == TIMER_PDF_CLOCK {
                state.pdf_clock();
            } else if wparam.0 == TIMER_VIDEO_PANEL {
                state.video_tick();
            } else if wparam.0 == TIMER_VIDEO_LOOK {
                state.apply_video_look();
            } else if wparam.0 == TIMER_VIDEO_PREFERENCES {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_VIDEO_PREFERENCES);
                }
                state.settings.save_video_preferences();
            } else if wparam.0 == TIMER_WHEEL_NAVIGATION {
                state.flush_wheel_navigation();
            } else if wparam.0 == TIMER_REMOTE_ORIGINAL {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_REMOTE_ORIGINAL);
                }
                state.upgrade_remote_preview();
            } else if wparam.0 == TIMER_VIEW {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_VIEW);
                }
                state.request_view();
            } else if ((wparam.0 == TIMER_SLIDESHOW && state.load_started.is_none())
                || (wparam.0 == TIMER_AUTO_ADVANCE
                    && !unsafe { IsIconic(hwnd).as_bool() }
                    && state.load_started.is_none()
                    && !state.file_busy
                    && state.pending_action.is_none()
                    && (state
                        .document
                        .as_ref()
                        .is_some_and(|document| !document.dirty && !document.metadata_dirty)
                        || state.video().is_some())))
                && !state.video_in_progress()
            {
                state.navigate(1);
            } else if wparam.0 == TIMER_FOLDER_REFRESH
                && state.load_started.is_none()
                && !unsafe { IsIconic(hwnd).as_bool() }
                && let Some(path) = state.current_path()
                && state.active_archive_member(path).is_none()
            {
                if folder_modified(path) != state.catalog_stamp {
                    state
                        .catalog_loader
                        .submit(state.generation, path.to_path_buf(), state.hwnd);
                }
                if !state.folder_watch_supported
                    && state
                        .folder_watch_retry_at
                        .is_some_and(|retry_at| Instant::now() >= retry_at)
                {
                    state.folder_watcher.start(state.hwnd);
                    state.folder_watcher.retry();
                    let delay = state.folder_watch_retry_delay_ms;
                    state.folder_watch_retry_delay_ms = delay.saturating_mul(2).min(60_000);
                    state.folder_watch_retry_at = Some(
                        Instant::now()
                            + Duration::from_millis(state.folder_watch_retry_delay_ms as u64),
                    );
                }
            } else if wparam.0 == TIMER_STARTUP_WINDOW {
                state.present_startup_window();
            } else if wparam.0 == TIMER_UPDATE_CHECK {
                state.accept_update_event();
                // Coming back to the window makes the check that is skipped here.
                if !unsafe { IsIconic(hwnd).as_bool() } {
                    state.begin_update_check(false);
                }
            }
            LRESULT(0)
        }
        WM_SHOWWINDOW if wparam.0 == 0 && lparam.0 == 0 => {
            state.video_window_hidden();
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_QUERYENDSESSION if lparam.0 & ENDSESSION_CLOSEAPP as isize != 0 => {
            let can_close = !state.file_busy
                && !state
                    .pdf
                    .as_ref()
                    .is_some_and(|view| view.saving || view.modified())
                && state
                    .document
                    .as_ref()
                    .is_none_or(|doc| !doc.dirty && !doc.metadata_dirty);
            LRESULT(isize::from(can_close))
        }
        WM_ENDSESSION if lparam.0 & ENDSESSION_CLOSEAPP as isize != 0 => {
            if wparam.0 != 0 {
                state.perform_action(PendingAction::Close);
            }
            LRESULT(0)
        }
        WM_ENDSESSION => {
            // Windows ends the process without closing the window.
            if wparam.0 != 0 {
                state.remember_window();
                state.remember_video_place();
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            state.remember_window();
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_CLOSE => {
            state.request_leave(PendingAction::Close);
            LRESULT(0)
        }
        WM_DESTROY => {
            set_video_cursor_hidden(false);
            state.alive.store(false, Ordering::Release);
            state.cancel_remote_open_request();
            state.remote_result.close();
            state.remote_manifest_result.close();
            if let Some(catalog) = &state.remote_catalog {
                catalog.cancel();
            }
            state.update_events.close();
            state.settings.save();
            state.remember_window();
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn post_menu(hwnd: HWND, index: usize) {
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            WM_OPEN_APPLICATION_MENU,
            WPARAM(index),
            LPARAM(0),
        )
    };
}

unsafe fn track_application_menu(hwnd: HWND, pointer: *mut AppState, index: usize) {
    let (handle, anchor) = {
        let state = unsafe { &mut *pointer };
        if state.active_menu.is_some() || unsafe { GetForegroundWindow() } != hwnd {
            return;
        }
        if index == PDF_MENU {
            let Some((entries, anchor)) = state.take_pdf_popup() else {
                return;
            };
            let dark = state.settings.is_dark();
            match ThemedMenu::list(hwnd, dark, &entries, anchor) {
                Ok(mut menu) => {
                    let handle = menu.begin(OVERFLOW_MENU_INDEX);
                    state.active_menu = Some(menu);
                    return unsafe { show_menu(hwnd, pointer, handle, anchor) };
                }
                Err(error) => {
                    eprintln!("KGen View could not create the menu: {error}");
                    return;
                }
            }
        }
        let (handle_index, active_index, anchor) = if index == MENU_AT_CURSOR {
            let mut cursor = POINT::default();
            if unsafe { GetCursorPos(&mut cursor) }.is_err() {
                return;
            }
            (
                OVERFLOW_MENU_INDEX,
                None,
                RECT {
                    left: cursor.x,
                    top: cursor.y,
                    right: cursor.x,
                    bottom: cursor.y,
                },
            )
        } else {
            let layout = state.chrome_layout();
            let item = if index == KEYBOARD_MENU {
                layout.menu_items.first()
            } else {
                layout.menu_items.iter().find(|item| item.index == index)
            };
            let Some(item) = item else { return };
            let Some(anchor) = menu_anchor(hwnd, &layout, item.rect) else {
                return;
            };
            let handle_index = if index == KEYBOARD_MENU {
                OVERFLOW_MENU_INDEX
            } else {
                item.index
            };
            (handle_index, Some(item.index), anchor)
        };
        let mut menu = match state.build_menu(handle_index, anchor) {
            Ok(menu) => menu,
            Err(error) => {
                eprintln!("KGen View could not create the menu: {error}");
                return;
            }
        };
        let handle = menu.begin(handle_index);
        if handle.0.is_null() {
            return;
        }
        state.active_menu = Some(menu);
        state.chrome.menu.open = active_index;
        (handle, anchor)
    };
    unsafe { show_menu(hwnd, pointer, handle, anchor) };
}

unsafe fn show_menu(hwnd: HWND, pointer: *mut AppState, handle: HMENU, anchor: RECT) {
    // The native menu runs a nested message loop. Keep it alive without
    // borrowing AppState across drawing callbacks and worker notifications.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
    }
    let command = ThemedMenu::track(hwnd, handle, anchor);
    let state = unsafe { &mut *pointer };
    state.active_menu = None;
    state.chrome.menu.open = None;
    state.chrome.menu.hovered = None;
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
        if command != 0 {
            let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(command), LPARAM(0));
        }
    }
}

fn menu_anchor(hwnd: HWND, layout: &ChromeLayout, rect: crate::ui::layout::PxRect) -> Option<RECT> {
    let mut top_left = POINT {
        x: rect.left.round() as i32,
        y: rect.top.round() as i32,
    };
    let mut bottom_right = POINT {
        x: rect.right.round() as i32,
        y: (layout.menu.bottom + 2.0 * layout.scale).round() as i32,
    };
    if !unsafe { ClientToScreen(hwnd, &mut top_left) }.as_bool()
        || !unsafe { ClientToScreen(hwnd, &mut bottom_right) }.as_bool()
    {
        return None;
    }
    Some(RECT {
        left: top_left.x,
        top: top_left.y,
        right: bottom_right.x,
        bottom: bottom_right.y,
    })
}

fn arrow_direction(key: u32) -> Option<i32> {
    match key {
        k if k == u32::from(VK_LEFT.0) => Some(-1),
        k if k == u32::from(VK_RIGHT.0) => Some(1),
        _ => None,
    }
}

fn handle_key(state: &mut AppState, key: u32) {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    if state.pdf_is_active() {
        // AltGr arrives as Ctrl+Alt and writes characters.
        let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
        return state.pdf_key(key, ctrl && !alt, shift);
    }
    if state.gallery_key(key, ctrl) || state.compare_key(key, ctrl) {
        return;
    }
    if state.video().is_some() && !ctrl && state.video_menu_key(key, shift) {
        return;
    }
    if state.video().is_some()
        && let Some(direction) = arrow_direction(key)
    {
        return state.video_seek_relative(i64::from(direction) * 10_000);
    }
    if state.video().is_some() && !ctrl {
        let short_seek_ms = if shift { 1_000 } else { 5_000 };
        match key {
            k if k == VK_PRIOR.0 as u32 => return state.video_seek_relative(-short_seek_ms),
            k if k == VK_NEXT.0 as u32 => return state.video_seek_relative(short_seek_ms),
            k if k == VK_UP.0 as u32 => return state.video_audio(5, false),
            k if k == VK_DOWN.0 as u32 => return state.video_audio(-5, false),
            k if k == VK_TAB.0 as u32 => return state.video_focus(shift),
            k if k == VK_RETURN.0 as u32 => return state.video_activate_focus(),
            0x30..=0x39 if !shift => return state.video_seek_percent((key - 0x30) * 10),
            0x42 => return state.video_loop(),
            0x45 if shift => return state.video_previous_frame(),
            0x45 => return state.video_next_frame(),
            0x47 => return state.video_go_to(),
            0x49 => return state.toggle_mini_video(),
            0x52 => return state.video_section(),
            0x58 => return state.video_subtitle_delay(100),
            0x5A => return state.video_subtitle_delay(-100),
            k if k == VK_OEM_COMMA.0 as u32 => {
                return state.video_previous_frame();
            }
            k if k == VK_OEM_PERIOD.0 as u32 => {
                return state.video_next_frame();
            }
            k if k == VK_ADD.0 as u32 || k == VK_OEM_PLUS.0 as u32 => {
                return state.video_zoom_step(1);
            }
            k if k == VK_SUBTRACT.0 as u32 || k == VK_OEM_MINUS.0 as u32 => {
                return state.video_zoom_step(-1);
            }
            k if k == VK_ESCAPE.0 as u32 && state.video_is_mini() => {
                return state.leave_mini_video();
            }
            0x4A => return state.video_seek_relative(-10_000),
            0x4C => return state.video_seek_relative(10_000),
            0x4D => return state.video_audio(0, true),
            _ => {}
        }
    }
    match key {
        0x30..=0x35 if ctrl && !shift => {
            state.handle_command(cmd::RATE_NONE + (key - 0x30) as usize);
        }
        k if k == VK_LEFT.0 as u32 => state.navigate_arrow(-1),
        k if k == VK_RIGHT.0 as u32 => state.navigate_arrow(1),
        k if k == VK_HOME.0 as u32 => state.navigate_edge(true),
        k if k == VK_END.0 as u32 => state.navigate_edge(false),
        k if k == VK_DELETE.0 as u32 => state.handle_command(cmd::DELETE),
        k if k == VK_F11.0 as u32 => state.toggle_fullscreen(),
        k if k == VK_F5.0 as u32 => state.toggle_slideshow(),
        k if k == VK_F9.0 as u32 => state.handle_command(cmd::RELOAD),
        k if k == VK_SPACE.0 as u32 => state.handle_command(cmd::PAUSE_ANIMATION),
        k if k == VK_PRIOR.0 as u32 => state.handle_command(cmd::PREVIOUS_FRAME),
        k if k == VK_NEXT.0 as u32 => state.handle_command(cmd::NEXT_FRAME),
        k if k == VK_ESCAPE.0 as u32 => {
            if state.fullscreen {
                state.toggle_fullscreen();
            } else {
                state.hide_video_panel();
            }
        }
        k if k == VK_ADD.0 as u32 || k == VK_OEM_PLUS.0 as u32 => state.change_zoom(1.15),
        k if k == VK_SUBTRACT.0 as u32 || k == VK_OEM_MINUS.0 as u32 => {
            state.change_zoom(1.0 / 1.15)
        }
        0x31 if !ctrl => state.set_zoom(ZoomMode::Actual),
        0x46 if !ctrl => state.set_zoom(ZoomMode::Fit),
        0x41 if !ctrl => state.handle_command(cmd::ADJUST),
        0x47 if !ctrl => state.handle_command(cmd::GALLERY),
        0x54 if !ctrl => state.handle_command(cmd::FILMSTRIP),
        0x49 if !ctrl => state.info(),
        0x4F if ctrl => state.open_dialog(),
        0x55 if ctrl => state.open_video_link(),
        0x4F => state.handle_command(cmd::READ_TEXT),
        0x53 if ctrl && shift => state.handle_command(cmd::SAVE_AS),
        k if k == VK_F2.0 as u32 => state.handle_command(cmd::RENAME),
        0x43 if ctrl => state.handle_command(cmd::COPY),
        0x43 => state.handle_command(cmd::COMPARE),
        0x4B if !ctrl => state.handle_command(cmd::PICK_COLOR),
        0x4C if !ctrl => state.open_loupe(true),
        0x44 if !ctrl => state.handle_command(cmd::COMIC_SPREAD),
        0x4D if !ctrl => state.handle_command(cmd::COMIC_RIGHT_TO_LEFT),
        0x50 if !ctrl => state.handle_command(cmd::MARK_KEEP),
        0x55 if !ctrl => state.handle_command(cmd::MARK_NONE),
        0x56 if !ctrl => state.handle_command(cmd::COMPARE_CURTAIN),
        0x57 if ctrl => state.handle_command(cmd::WALLPAPER),
        0x58 if ctrl && shift => state.handle_command(cmd::CROP),
        0x58 if !ctrl => state.handle_command(cmd::MARK_DISCARD),
        0x5A if ctrl => state.handle_command(cmd::UNDO),
        0x59 if ctrl => state.handle_command(cmd::REDO),
        _ => {}
    }
}

#[test]
fn horizontal_arrows_follow_playback_order() {
    assert_eq!(arrow_direction(VK_LEFT.0.into()), Some(-1));
    assert_eq!(arrow_direction(VK_RIGHT.0.into()), Some(1));
    assert_eq!(arrow_direction(VK_UP.0.into()), None);
}
