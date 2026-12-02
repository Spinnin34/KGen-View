use super::super::video::TIMER_VIDEO_PANEL;
use super::*;
use crate::platform::playback::{WM_PLAYBACK, WM_PLAYBACK_CLOSED};
use crate::ui::video::{
    WM_PANEL_INPUT, WM_VIDEO_MENU_INPUT, WM_VOLUME_INPUT, set_video_cursor_hidden,
    video_cursor_hidden,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_TAB, VK_UP},
    WindowsAndMessaging::{
        ENDSESSION_CLOSEAPP, SW_HIDE, SW_RESTORE, SetCursor, ShowWindow, WA_INACTIVE, WM_ACTIVATE,
        WM_ENDSESSION, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOVE, WM_QUERYENDSESSION, WM_RBUTTONUP,
        WM_SETCURSOR,
    },
};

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
    let state = unsafe { &mut *pointer };
    let taskbar_created = crate::platform::tray::taskbar_created_message();
    if taskbar_created != 0 && message == taskbar_created && state.tray_icon_added {
        if let Err(error) = crate::platform::tray::add(hwnd) {
            let error = wide(&error);
            unsafe {
                let _ = MessageBoxW(
                    Some(hwnd),
                    PCWSTR(error.as_ptr()),
                    w!("KGen View"),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        return LRESULT(0);
    }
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
                state.bitmaps.clear();
                state.target = None;
                state.chrome.reset_render_resources();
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
            if let Some(target) = &state.target {
                let width = loword(lparam.0 as usize) as u32;
                let height = hiword(lparam.0 as usize) as u32;
                if width > 0
                    && height > 0
                    && unsafe { target.Resize(&D2D_SIZE_U { width, height }) }.is_err()
                {
                    state.target = None;
                    state.bitmaps.clear();
                    state.chrome.reset_render_resources();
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
                state.rebuild_menu();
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
            {
                state
                    .catalog_loader
                    .submit(state.generation, path.to_path_buf(), hwnd);
            }
            state.video_activation_changed(active);
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_SETCURSOR if video_cursor_hidden() => {
            unsafe { SetCursor(None) };
            LRESULT(1)
        }
        WM_SETTINGCHANGE => {
            if state.settings.theme == ThemeMode::System {
                unsafe {
                    state.apply_theme();
                    state.rebuild_menu();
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
        WM_MEASUREITEM => {
            let handled = state.menu.as_ref().is_some_and(|menu| unsafe {
                menu.measure(lparam.0 as *mut windows::Win32::UI::Controls::MEASUREITEMSTRUCT)
            });
            if handled {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_DRAWITEM => {
            let handled = state.menu.as_ref().is_some_and(|menu| unsafe {
                menu.draw(lparam.0 as *mut windows::Win32::UI::Controls::DRAWITEMSTRUCT)
            });
            if handled {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_COMMAND => {
            match loword(wparam.0) as usize {
                crate::platform::tray::SHOW_WINDOW_COMMAND => {
                    if state.tray_icon_added {
                        crate::platform::tray::remove(hwnd);
                        state.tray_icon_added = false;
                    }
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
                crate::platform::tray::EXIT_COMMAND => {
                    state.request_leave(PendingAction::Exit);
                }
                id => state.handle_command(id),
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u32 == u32::from(VK_ESCAPE.0) && state.cancel_canvas_pick() {
                return LRESULT(0);
            }
            handle_key(state, wparam.0 as u32);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = hiword(wparam.0) as i16;
            if state.video_wheel_at(point_from_lparam(lparam), delta) {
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
        WM_LBUTTONDOWN => {
            if state.video_canvas_click() {
                return LRESULT(0);
            }
            let point = point_from_lparam(lparam);
            if state.sample_canvas_color(point) {
                return LRESULT(0);
            }
            let layout = state.chrome_layout();
            if state.chrome.menu.press(&layout, point).is_some()
                || state.chrome.toolbar.press(&layout, point).is_some()
            {
                unsafe {
                    SetCapture(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if point.y >= state.image_area().top && point.y < state.image_area().bottom {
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
                return LRESULT(0);
            }
            let point = point_from_lparam(lparam);
            let layout = state.chrome_layout();
            let menu_changed = state.chrome.menu.update_hover(&layout, point);
            let toolbar_changed = state.chrome.toolbar.update_hover(&layout, point);
            if menu_changed || toolbar_changed {
                unsafe {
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
                && let Some(previous) = state.middle_start.replace(point)
                && state.document.is_some()
            {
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
                return LRESULT(0);
            }
            let point = point_from_lparam(lparam);
            let layout = state.chrome_layout();
            let menu_interaction = state.chrome.menu.pressed.is_some();
            let toolbar_interaction = state.chrome.toolbar.pressed.is_some();
            let menu_index = state.chrome.menu.release(&layout, point);
            let command = state.chrome.toolbar.release(&layout, point);
            unsafe {
                let _ = ReleaseCapture();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if menu_interaction {
                if let Some(index) = menu_index {
                    state.show_menu(index, &layout);
                }
            } else if toolbar_interaction {
                if let Some(command) = command {
                    state.handle_command(command);
                }
            } else {
                state.finish_selection();
            }
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            if state.video().is_some() {
                return LRESULT(0);
            }
            state.middle_start = Some(point_from_lparam(lparam));
            unsafe {
                SetCapture(hwnd);
            }
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            state.middle_start = None;
            unsafe {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let drop = windows::Win32::UI::Shell::HDROP(wparam.0 as *mut c_void);
            let length = unsafe { DragQueryFileW(drop, 0, None) };
            if (1..=32_767).contains(&length) {
                let mut buffer = vec![0u16; length as usize + 1];
                unsafe {
                    DragQueryFileW(drop, 0, Some(&mut buffer));
                }
                let path = PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize]));
                state
                    .catalog_loader
                    .prefer_explorer_window(unsafe { GetForegroundWindow() });
                state.request_leave(PendingAction::Load(path));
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
                    let _ = KillTimer(Some(hwnd), TIMER_FOLDER_REFRESH);
                    if !event.supported {
                        let _ = SetTimer(
                            Some(hwnd),
                            TIMER_FOLDER_REFRESH,
                            FOLDER_REFRESH_INTERVAL_MS,
                            None,
                        );
                    }
                }
                state.cache.clear();
                state.cache_bytes = 0;
                if state.load_started.is_some() {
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
        WM_UPLOAD_DONE => {
            if let Some(payload) = state.upload_result.take() {
                state.accept_upload(payload);
            }
            LRESULT(0)
        }
        WM_UPDATE_DONE => {
            state.accept_update_event();
            LRESULT(0)
        }
        WM_MCP_REQUEST => {
            let request = state
                .mcp_requests
                .as_ref()
                .and_then(|receiver| receiver.try_recv().ok());
            if let Some(request) = request
                && let Some(response) =
                    state.handle_mcp_request(&request.message, request.reply.clone())
            {
                let _ = request.reply.send(response);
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
            if wparam.0 == TIMER_ANIMATION {
                state.change_frame(1);
            } else if wparam.0 == TIMER_VIDEO_PANEL {
                state.video_tick();
            } else if wparam.0 == TIMER_VIDEO_PREFERENCES {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_VIDEO_PREFERENCES);
                }
                state.settings.save_video_preferences();
            } else if wparam.0 == TIMER_WHEEL_NAVIGATION {
                state.flush_wheel_navigation();
            } else if wparam.0 == TIMER_VIEW {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_VIEW);
                }
                state.request_view();
            } else if (wparam.0 == TIMER_SLIDESHOW
                || (wparam.0 == TIMER_AUTO_ADVANCE
                    && !unsafe { IsIconic(hwnd).as_bool() }
                    && state.load_started.is_none()
                    && !state.file_busy
                    && state.pending_action.is_none()
                    && (state
                        .document
                        .as_ref()
                        .is_some_and(|document| !document.dirty)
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
            } else if wparam.0 == TIMER_STARTUP_WINDOW {
                state.present_startup_window();
            } else if wparam.0 == TIMER_UPDATE_CHECK {
                state.begin_update_check();
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION if lparam.0 & ENDSESSION_CLOSEAPP as isize != 0 => {
            let can_close =
                !state.file_busy && state.document.as_ref().is_none_or(|doc| !doc.dirty);
            LRESULT(isize::from(can_close))
        }
        WM_ENDSESSION if lparam.0 & ENDSESSION_CLOSEAPP as isize != 0 => {
            if wparam.0 != 0 {
                state.perform_action(PendingAction::Close);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if state.settings.capture_enabled {
                if !state.tray_icon_added {
                    if let Err(error) = crate::platform::tray::add(hwnd) {
                        let error = wide(&error);
                        unsafe {
                            let _ = MessageBoxW(
                                Some(hwnd),
                                PCWSTR(error.as_ptr()),
                                w!("KGen View"),
                                MB_OK | MB_ICONERROR,
                            );
                        }
                        return LRESULT(0);
                    }
                    state.tray_icon_added = true;
                }
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                return LRESULT(0);
            }
            state.request_leave(PendingAction::Close);
            LRESULT(0)
        }
        crate::platform::tray::WM_TRAY_ICON => {
            match lparam.0 as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    if state.tray_icon_added {
                        crate::platform::tray::remove(hwnd);
                        state.tray_icon_added = false;
                    }
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
                WM_RBUTTONUP => {
                    if let Err(error) = crate::platform::tray::show_context_menu(hwnd, state.lang())
                    {
                        let error = wide(&error);
                        unsafe {
                            let _ = MessageBoxW(
                                Some(hwnd),
                                PCWSTR(error.as_ptr()),
                                w!("KGen View"),
                                MB_OK | MB_ICONERROR,
                            );
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            set_video_cursor_hidden(false);
            state.alive.store(false, Ordering::Release);
            state.upload_result.close();
            state.update_events.close();
            if state.tray_icon_added {
                crate::platform::tray::remove(hwnd);
                state.tray_icon_added = false;
            }
            state.settings.save();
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

fn handle_key(state: &mut AppState, key: u32) {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    if state.video().is_some() && !ctrl {
        if state.video_menu_key(key, shift) {
            return;
        }
        match key {
            k if k == VK_PRIOR.0 as u32 => return state.video_seek_relative(-5_000),
            k if k == VK_NEXT.0 as u32 => return state.video_seek_relative(5_000),
            k if k == VK_UP.0 as u32 => return state.video_audio(5, false),
            k if k == VK_DOWN.0 as u32 => return state.video_audio(-5, false),
            k if k == VK_TAB.0 as u32 => return state.video_focus(shift),
            k if k == VK_RETURN.0 as u32 => return state.video_activate_focus(),
            0x30..=0x39 if !shift => return state.video_seek_percent((key - 0x30) * 10),
            0x42 => return state.video_loop(),
            0x45 => return state.video_next_frame(),
            0x4A => return state.video_seek_relative(-10_000),
            0x4C => return state.video_seek_relative(10_000),
            0x4D => return state.video_audio(0, true),
            _ => {}
        }
    }
    match key {
        k if k == VK_LEFT.0 as u32 => state.navigate(-1),
        k if k == VK_RIGHT.0 as u32 => state.navigate(1),
        k if k == VK_HOME.0 as u32 => state.navigate_edge(true),
        k if k == VK_END.0 as u32 => state.navigate_edge(false),
        k if k == VK_DELETE.0 as u32 => state.delete_current(),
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
        0x49 if !ctrl => state.info(),
        0x4F if ctrl => state.open_dialog(),
        0x53 if ctrl && shift => {
            state.save_as_dialog();
        }
        0x43 if ctrl => state.copy_image(),
        0x58 if ctrl && shift => state.crop(),
        0x5A if ctrl => state.handle_command(cmd::UNDO),
        0x59 if ctrl => state.handle_command(cmd::REDO),
        _ => {}
    }
}
