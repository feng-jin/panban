//! The window shell: the adopted windows, the frame the user left behind, and
//! the requests the view performs on the state's behalf.
//!
//! A window's native handle, its GPUI handle and its id are created and dropped
//! together, so they are one value. There is no state in which the native window
//! outlives the GPUI handle it was adopted from, and no code path that clears one
//! without the others.
//!
//! The shell may apply OS-level attributes (always-on-top, opacity, click
//! through) and order a window in or out. It never creates, moves or lays out a
//! window: those go through [`crate::UiRequest`] and the view.

use std::collections::VecDeque;

use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_platform::NativeWindow;
use tracing::{error, warn};

use crate::{AppSettings, Frame, PanBanApp, PanelKind, StoredWindow, UiRequest};

/// A native window and its GPUI identity, adopted and released as one value.
pub(crate) struct AdoptedWindow {
    native: NativeWindow,
    handle: AnyWindowHandle,
    id: WindowId,
    applied_always_on_top: Option<bool>,
    applied_opacity: Option<f32>,
    applied_passthrough: Option<bool>,
}

impl AdoptedWindow {
    fn new(native: NativeWindow, handle: AnyWindowHandle) -> Self {
        Self {
            id: handle.window_id(),
            native,
            handle,
            applied_always_on_top: None,
            applied_opacity: None,
            applied_passthrough: None,
        }
    }

    fn set_always_on_top(&mut self, enabled: bool) -> Option<String> {
        if self.applied_always_on_top == Some(enabled) {
            return None;
        }
        match self.native.set_always_on_top(enabled) {
            Ok(()) => {
                self.applied_always_on_top = Some(enabled);
                None
            }
            Err(error) => {
                warn!(%error, window = ?self.id, "failed to set always-on-top");
                Some(format!("置顶设置未生效：{error}"))
            }
        }
    }

    fn set_opacity(&mut self, opacity: f32) -> Option<String> {
        if self.applied_opacity == Some(opacity) {
            return None;
        }
        match self.native.set_opacity(opacity) {
            Ok(()) => {
                self.applied_opacity = Some(opacity);
                None
            }
            Err(error) => {
                warn!(%error, window = ?self.id, "failed to set opacity");
                Some(format!("透明度设置未生效：{error}"))
            }
        }
    }

    fn set_passthrough(&mut self, enabled: bool) -> Option<String> {
        if self.applied_passthrough == Some(enabled) {
            return None;
        }
        match self.native.set_mouse_passthrough(enabled) {
            Ok(()) => {
                self.applied_passthrough = Some(enabled);
                None
            }
            Err(error) => {
                warn!(%error, window = ?self.id, "failed to set mouse passthrough");
                Some(format!("鼠标穿透未生效：{error}"))
            }
        }
    }
}

/// Every window the state knows about.
#[derive(Default)]
pub(crate) struct Shell {
    main: Option<AdoptedWindow>,
    panel: Option<AdoptedWindow>,
    kind: Option<PanelKind>,
    /// A panel whose native window is still being created. Prevents a burst
    /// of show requests from opening several windows only to discard all but
    /// the latest one.
    pending: Option<PanelKind>,
    generation: u64,
    /// Last observed frame, in logical points.
    frame: Option<Frame>,
    /// The frame already written to Desktop storage.
    saved_frame: Option<Frame>,
    /// The same bookkeeping for the detail window, which the user also drags.
    detail_frame: Option<Frame>,
    saved_detail_frame: Option<Frame>,
    /// Settings is resizable too, so its frame is remembered like the others.
    settings_frame: Option<Frame>,
    saved_settings_frame: Option<Frame>,
    hidden: bool,
    requests: VecDeque<UiRequest>,
}

impl Shell {
    pub fn attach_main(&mut self, native: NativeWindow, handle: AnyWindowHandle) {
        self.main = Some(AdoptedWindow::new(native, handle));
    }

    pub(crate) fn any_visible(&self) -> bool {
        !self.hidden || self.kind.is_some() || self.requests.iter().any(UiRequest::opens_panel)
    }

    fn dismiss_panel(&mut self) {
        // Invalidate both queued requests and asynchronous GPUI creations.
        self.requests.retain(|request| !request.opens_panel());
        self.generation = self.generation.wrapping_add(1);
        self.kind = None;
        self.pending = None;
        if let Some(panel) = self.panel.take() {
            // The emergency shortcut must hide everything synchronously.
            // For ordinary dismissal GPUI owns teardown and the focus change.
            if self.hidden
                && let Err(error) = panel.native.hide()
            {
                warn!(%error, "failed to hide panel before deferred removal");
            }
            self.request(UiRequest::ClosePanel(panel.handle));
        }
    }

    fn begin_panel(&mut self, kind: PanelKind) -> u64 {
        self.dismiss_panel();
        self.kind = Some(kind);
        self.pending = Some(kind);
        self.generation
    }

    /// Drops the adopted window whose GPUI window is gone.
    pub fn detach(&mut self, id: WindowId) -> bool {
        if self.main.as_ref().is_some_and(|window| window.id == id) {
            self.main = None;
            self.frame = None;
            return true;
        }
        if self.panel.as_ref().is_some_and(|window| window.id == id) {
            self.panel = None;
            self.kind = None;
            self.pending = None;
        }
        false
    }

    pub fn main_id(&self) -> Option<WindowId> {
        self.main.as_ref().map(|window| window.id)
    }

    pub fn handle(&self) -> Option<AnyWindowHandle> {
        self.main.as_ref().map(|window| window.handle)
    }

    fn panel_handle(&self, kind: PanelKind) -> Option<AnyWindowHandle> {
        self.panel
            .as_ref()
            .filter(|_| self.kind == Some(kind))
            .map(|window| window.handle)
    }

    pub fn detail(&self) -> Option<AnyWindowHandle> {
        self.panel_handle(PanelKind::Detail)
    }

    pub fn apply_main(&mut self, settings: &AppSettings) -> Option<String> {
        let mut error = None;
        if let Some(main) = &mut self.main {
            for next in [
                main.set_always_on_top(settings.always_on_top),
                main.set_opacity(settings.opacity),
                main.set_passthrough(settings.passthrough),
            ]
            .into_iter()
            .flatten()
            {
                error.get_or_insert(next);
            }
        }
        error
    }

    pub(crate) fn apply_panel(&mut self, opacity: f32, topmost: bool) -> Option<String> {
        let mut error = None;
        if let Some(panel) = &mut self.panel {
            if self.kind == Some(PanelKind::Detail) {
                error = panel.set_opacity(opacity);
            }
            if let Some(next) = panel.set_always_on_top(topmost) {
                error.get_or_insert(next);
            }
        }
        error
    }

    pub fn frame(&self) -> Option<Frame> {
        self.frame
    }

    /// Records the latest GPUI bounds. A short-lived debounce task coalesces the
    /// write instead of persisting every pointer move.
    pub fn remember(&mut self, bounds: Bounds<Pixels>) {
        self.frame = Some(Frame::from_bounds(bounds));
    }

    /// The frame that still has to be written. The checkpoint advances only
    /// after Desktop storage confirms the write.
    pub fn unsaved_frame(&self) -> Option<Frame> {
        self.frame.filter(|frame| self.saved_frame != Some(*frame))
    }

    pub fn mark_frame_saved(&mut self, frame: Frame) {
        self.saved_frame = Some(frame);
    }

    /// Records where the detail window sits. The same debounce task coalesces
    /// main and detail geometry writes.
    pub fn remember_detail_frame(&mut self, frame: Frame) {
        self.detail_frame = Some(frame);
    }

    /// The detail frame that still has to be written.
    pub fn unsaved_detail_frame(&self) -> Option<Frame> {
        self.detail_frame
            .filter(|frame| self.saved_detail_frame != Some(*frame))
    }

    pub fn mark_detail_frame_saved(&mut self, frame: Frame) {
        self.saved_detail_frame = Some(frame);
    }

    pub fn remember_settings_frame(&mut self, frame: Frame) {
        self.settings_frame = Some(frame);
    }

    pub fn unsaved_settings_frame(&self) -> Option<Frame> {
        self.settings_frame
            .filter(|frame| self.saved_settings_frame != Some(*frame))
    }

    pub fn mark_settings_frame_saved(&mut self, frame: Frame) {
        self.saved_settings_frame = Some(frame);
    }

    /// Orders the floating window in or out.
    pub fn set_hidden(&mut self, hidden: bool) {
        if let Some(main) = &self.main {
            let result = if hidden {
                main.native.hide()
            } else {
                main.native.show()
            };
            if let Err(error) = result {
                error!(%error, hidden, "failed to order the floating window");
            }
        }
        self.hidden = hidden;
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn request(&mut self, request: UiRequest) {
        if request.opens_panel() {
            // Only the latest destination is relevant before the view drains.
            self.requests.retain(|queued| !queued.opens_panel());
        }
        if matches!(request, UiRequest::RecreateMainWindow) {
            self.requests
                .retain(|queued| !matches!(queued, UiRequest::RecreateMainWindow));
        }
        self.requests.push_back(request);
    }

    pub fn take_request(&mut self) -> Option<UiRequest> {
        self.requests.pop_front()
    }
}

impl UiRequest {
    fn opens_panel(&self) -> bool {
        matches!(
            self,
            Self::OpenSearch | Self::OpenSettings | Self::OpenSettingsAbout
        )
    }
}

impl PanBanApp {
    /// Writes both window frames when they changed since the last successful save.
    pub fn persist_window_if_changed(&mut self) {
        if let Some(frame) = self.shell.unsaved_frame()
            && self.save_window("main", frame)
        {
            self.shell.mark_frame_saved(frame);
        }
        if let Some(frame) = self.shell.unsaved_detail_frame()
            && self.save_window("detail", frame)
        {
            self.shell.mark_detail_frame_saved(frame);
        }
        if let Some(frame) = self.shell.unsaved_settings_frame()
            && self.save_window("settings", frame)
        {
            self.shell.mark_settings_frame_saved(frame);
        }
    }

    pub(crate) fn save_window(&mut self, name: &str, frame: Frame) -> bool {
        let window = StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        };
        let Some(desktop) = self.desktop.as_mut() else {
            self.storage_error.get_or_insert_with(|| {
                "Desktop 配置不可用，本次运行不会保存窗口与桌面设置".to_string()
            });
            return false;
        };
        match desktop.save_window(name, window) {
            Ok(()) => true,
            Err(error) => {
                warn!(%error, name, "failed to persist desktop window state");
                self.storage_error = Some(format!("保存窗口位置失败：{error}"));
                false
            }
        }
    }

    pub fn attach_main_window(&mut self, native: NativeWindow, handle: AnyWindowHandle) {
        self.shell.attach_main(native, handle);
        if self.shell.is_hidden() {
            self.shell.set_hidden(true);
        }
        self.apply_settings();
    }

    pub fn begin_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) -> u64 {
        if kind != PanelKind::Status {
            self.window_error = None;
        }
        let generation = self.shell.begin_panel(kind);
        self.sync_menu();
        cx.notify();
        generation
    }

    pub fn panel_kind(&self) -> Option<PanelKind> {
        self.shell.kind
    }

    pub fn panel_handle(&self) -> Option<AnyWindowHandle> {
        self.shell.panel.as_ref().map(|panel| panel.handle)
    }

    pub fn panel_is_current(&self, generation: u64) -> bool {
        self.shell.generation == generation && self.shell.kind.is_some()
    }

    pub fn panel_pending(&self, kind: PanelKind) -> bool {
        self.shell.pending == Some(kind)
    }

    pub fn attach_panel(
        &mut self,
        native: NativeWindow,
        handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.shell.panel = Some(AdoptedWindow::new(native, handle));
        self.shell.pending = None;
        self.apply_panel_settings();
        cx.notify();
    }

    pub fn apply_panel_settings(&mut self) {
        if let Some(error) = self
            .shell
            .apply_panel(self.detail_opacity, self.settings.always_on_top)
        {
            self.window_error = Some(error);
        }
    }

    pub fn set_drag_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.drag_active != active {
            self.drag_active = active;
            cx.notify();
        }
    }

    pub fn dismiss_window_error(&mut self, cx: &mut Context<Self>) {
        if self.window_error.take().is_some() {
            cx.notify();
        }
    }

    pub fn dismiss_panel(&mut self, cx: &mut Context<Self>) {
        self.commit_previews();
        self.shell.dismiss_panel();
        self.sync_menu();
        cx.notify();
    }

    pub fn panel_failed(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.panel_is_current(generation) {
            self.window_error = Some("窗口打开失败，请重试".to_string());
            self.dismiss_panel(cx);
        }
    }

    /// Drops native handles whose GPUI window no longer exists.
    pub(crate) fn window_closed(&mut self, window_id: WindowId) {
        self.persist_window_if_changed();
        self.shell.detach(window_id);
        self.sync_menu();
    }

    /// Width the user last used in the active density profile. The view clamps
    /// it to that profile's own range.
    pub fn remembered_width(&self) -> f32 {
        if self.settings.compact {
            self.settings.compact_width
        } else {
            self.settings.standard_width
        }
    }

    /// Drains one queued window action. The view calls this after a
    /// notification and performs the request; the state never opens a window.
    pub fn take_ui_request(&mut self) -> Option<UiRequest> {
        self.shell.take_request()
    }

    /// Whether the floating window is currently ordered out.
    pub fn is_hidden(&self) -> bool {
        self.shell.is_hidden()
    }

    /// The floating window's GPUI handle, for the view that owns it.
    pub fn main_window_handle(&self) -> Option<AnyWindowHandle> {
        self.shell.handle()
    }

    /// Records the latest GPUI window bounds and schedules a coalesced write.
    pub fn record_frame(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let frame = Frame::from_bounds(bounds);
        self.stored_main_window = Some(StoredWindow {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        });
        self.shell.remember(bounds);
        self.schedule_window_save(cx);
    }

    /// Hide first. Filesystem sync and the slower subscription must never
    /// delay ordering the windows out.
    pub fn hide_main_window(&mut self, cx: &mut Context<Self>) {
        if self.drag_active {
            self.request_drag_cancel(cx);
        }
        self.shell.set_hidden(true);
        self.dismiss_panel(cx);
        self.persist_window_if_changed();
        self.restart_quote_subscription(cx);
    }

    pub(crate) fn show_main_window(&mut self, cx: &mut Context<Self>) {
        if self.settings.passthrough {
            self.set_passthrough(false, cx);
        }
        // Native show orders the window without activating the user's app.
        self.shell.set_hidden(false);
        self.restart_quote_subscription(cx);
        self.sync_menu();
        cx.notify();
    }

    /// Handles of auxiliary windows, attached by their views at creation.
    pub fn detail_window(&self) -> Option<AnyWindowHandle> {
        self.shell.detail()
    }

    pub fn settings_window(&self) -> Option<AnyWindowHandle> {
        self.shell.panel_handle(PanelKind::Settings)
    }

    pub fn search_window(&self) -> Option<AnyWindowHandle> {
        self.shell.panel_handle(PanelKind::Search)
    }
}

#[cfg(test)]
mod tests {
    use super::Shell;
    use crate::UiRequest;
    use gpui_kit::{Bounds, point, px, size};

    fn bounds(x: f32, y: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(150.0), px(126.0)))
    }

    #[test]
    fn a_frame_stays_pending_until_the_write_succeeds() {
        let mut shell = Shell::default();
        assert_eq!(shell.unsaved_frame(), None, "nothing recorded yet");

        shell.remember(bounds(10.0, 20.0));
        let frame = shell.unsaved_frame().expect("pending");
        assert_eq!((frame.x, frame.y), (10, 20));
        assert_eq!(shell.unsaved_frame(), Some(frame), "failed writes retry");
        shell.mark_frame_saved(frame);
        assert_eq!(shell.unsaved_frame(), None, "checkpoint advanced");
    }

    #[test]
    fn the_same_bounds_twice_is_one_write() {
        let mut shell = Shell::default();
        shell.remember(bounds(10.0, 20.0));
        let frame = shell.unsaved_frame().expect("pending");
        shell.mark_frame_saved(frame);
        shell.remember(bounds(10.0, 20.0));
        assert_eq!(shell.unsaved_frame(), None);
    }

    #[test]
    fn a_moved_window_is_pending_again() {
        let mut shell = Shell::default();
        shell.remember(bounds(0.0, 0.0));
        let frame = shell.unsaved_frame().expect("pending");
        shell.mark_frame_saved(frame);
        shell.remember(bounds(40.0, 0.0));
        let frame = shell.unsaved_frame().expect("moved");
        assert_eq!(frame.x, 40);
    }

    #[test]
    fn requests_drain_in_push_order() {
        let mut shell = Shell::default();
        assert!(shell.take_request().is_none());

        shell.request(UiRequest::RecreateMainWindow);
        shell.request(UiRequest::OpenSettings);
        assert_eq!(shell.take_request(), Some(UiRequest::RecreateMainWindow));
        assert_eq!(shell.take_request(), Some(UiRequest::OpenSettings));
        assert!(shell.take_request().is_none());
    }

    #[test]
    fn rapid_requests_keep_the_last_panel_and_preserve_window_work() {
        let mut shell = Shell::default();
        shell.request(UiRequest::OpenSearch);
        shell.request(UiRequest::RecreateMainWindow);
        shell.request(UiRequest::OpenSettingsAbout);
        assert_eq!(shell.take_request(), Some(UiRequest::RecreateMainWindow));
        assert_eq!(shell.take_request(), Some(UiRequest::OpenSettingsAbout));
        assert!(shell.take_request().is_none());
    }

    #[test]
    fn a_hidden_window_reads_as_hidden() {
        let mut shell = Shell::default();
        assert!(!shell.is_hidden());
        shell.set_hidden(true);
        assert!(shell.is_hidden());
        shell.set_hidden(false);
        assert!(!shell.is_hidden());
    }
}
