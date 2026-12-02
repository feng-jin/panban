use std::time::Duration;

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_platform::hotkey::{Hotkey, HotkeyHandle};
use panban_platform::tray::TrayHandle;
use panban_platform::{Frame, NativeWindow, PlatformEvent, WindowController, events};
use tracing::{error, warn};

use crate::theme;

/// The floating window's default opacity. Users can lower it in settings; this
/// keeps text readable the first time the app appears.
pub const DEFAULT_OPACITY: f32 = 1.0;

const MIN_WIDTH: u32 = 260;
const MIN_HEIGHT: u32 = 340;
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(120);

/// PanBan's desktop companion window.
///
/// Phase 1 exposes the native-window capabilities directly so each one can be
/// exercised by hand before quotes and charts land on top of them.
/// Opens the floating watchlist window, docked to the top-right of the primary
/// display so it reads as a desktop widget rather than a document window.
pub fn open(cx: &mut App) -> anyhow::Result<()> {
    let window_size = size(px(300.0), px(452.0));
    let bounds = match cx.primary_display() {
        Some(display) => {
            let visible = display.visible_bounds();
            Bounds::new(
                point(
                    visible.origin.x + visible.size.width - window_size.width - px(28.0),
                    visible.origin.y + px(28.0),
                ),
                window_size,
            )
        }
        None => Bounds::centered(None, window_size, cx),
    };

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 PanBan".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Blurred,
        window_min_size: Some(size(px(MIN_WIDTH as f32), px(MIN_HEIGHT as f32))),
        // The shell draws its own title bar and moves the window itself.
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| HoverWindow::new(window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    Ok(())
}

pub struct HoverWindow {
    always_on_top: bool,
    opacity: f32,
    passthrough: bool,
    native: Option<NativeWindow>,
    native_error: Option<String>,
    hotkey_label: String,
    hotkey_error: Option<String>,
    opacity_slider: Entity<SliderState>,
    resizing: bool,
    frame: Option<Frame>,
    _hotkey: Option<HotkeyHandle>,
    _tray: Option<TrayHandle>,
    _subscriptions: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl HoverWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (native, native_error) = match NativeWindow::new(&*window) {
            Ok(native) => {
                if let Err(error) = native.make_frameless() {
                    error!(%error, "failed to hide native window chrome");
                }
                if let Err(error) = native.set_corner_radius(f64::from(theme::RADIUS_PANEL)) {
                    error!(%error, "failed to round the native window");
                }
                (Some(native), None)
            }
            Err(error) => {
                error!(%error, "failed to adopt the native window");
                (None, Some(error.to_string()))
            }
        };

        if let Some(native) = &native {
            if let Err(error) = native.set_always_on_top(true) {
                error!(%error, "failed to keep the window on top");
            }
            if let Err(error) = native.set_opacity(DEFAULT_OPACITY) {
                error!(%error, "failed to set the initial opacity");
            }
        }
        let frame = native.as_ref().and_then(|native| native.frame().ok());

        let hotkey_label = Hotkey::default().to_string();

        let tray = match TrayHandle::install() {
            Ok(tray) => Some(tray),
            Err(error) => {
                warn!(%error, "menu-bar entry unavailable");
                None
            }
        };

        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(0.6)
                .max(1.0)
                .step(0.01)
                .default_value(DEFAULT_OPACITY)
        });

        let subscription =
            cx.subscribe(&opacity_slider, |this, _state, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Change(value) | SliderEvent::Release(value) => value.start(),
                };
                this.set_opacity(value, cx);
            });

        let task = cx.spawn(async move |this, cx| {
            let mut tick: u64 = 0;
            loop {
                cx.background_executor().timer(EVENT_POLL_INTERVAL).await;
                tick += 1;
                let pending = events::drain();
                let refresh_frame = tick.is_multiple_of(4);
                if pending.is_empty() && !refresh_frame {
                    continue;
                }
                let updated = this.update(cx, |this, cx| {
                    if !pending.is_empty() {
                        this.apply_platform_events(pending, cx);
                    }
                    if refresh_frame {
                        this.refresh_frame(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });

        let mut this = Self {
            always_on_top: true,
            opacity: DEFAULT_OPACITY,
            passthrough: false,
            native,
            native_error,
            hotkey_label,
            hotkey_error: None,
            opacity_slider,
            resizing: false,
            frame,
            _hotkey: None,
            _tray: tray,
            _subscriptions: vec![subscription],
            _tasks: vec![task],
        };
        this.install_hotkey();
        this
    }

    /// Registration is separate from construction so a failure is visible in
    /// the window instead of silently removing the click-through escape hatch.
    fn install_hotkey(&mut self) {
        match HotkeyHandle::register(Hotkey::default(), || {
            events::push(PlatformEvent::RestoreInteraction);
        }) {
            Ok(handle) => {
                self._hotkey = Some(handle);
                self.hotkey_error = None;
            }
            Err(error) => {
                warn!(%error, "global hotkey unavailable");
                self.hotkey_error = Some(error.to_string());
            }
        }
    }

    fn apply_platform_events(&mut self, pending: Vec<PlatformEvent>, cx: &mut Context<Self>) {
        for event in pending {
            match event {
                PlatformEvent::RestoreInteraction => {
                    if self.passthrough {
                        self.set_passthrough(false, cx);
                    }
                    if let Some(native) = &self.native
                        && let Err(error) = native.show()
                    {
                        error!(%error, "failed to show the window");
                    }
                }
                PlatformEvent::ShowMainWindow => {
                    if let Some(native) = &self.native
                        && let Err(error) = native.show()
                    {
                        error!(%error, "failed to show the window");
                    }
                }
                PlatformEvent::HideMainWindow => {
                    if let Some(native) = &self.native
                        && let Err(error) = native.hide()
                    {
                        error!(%error, "failed to hide the window");
                    }
                }
                PlatformEvent::Quit => cx.quit(),
            }
        }
    }

    fn set_always_on_top(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.always_on_top = enabled;
        if let Some(native) = &self.native
            && let Err(error) = native.set_always_on_top(enabled)
        {
            self.native_error = Some(error.to_string());
        }
        cx.notify();
    }

    fn set_opacity(&mut self, value: f32, cx: &mut Context<Self>) {
        self.opacity = value.clamp(0.6, 1.0);
        if let Some(native) = &self.native
            && let Err(error) = native.set_opacity(self.opacity)
        {
            self.native_error = Some(error.to_string());
        }
        cx.notify();
    }

    fn set_passthrough(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.passthrough = enabled;
        if let Some(native) = &self.native
            && let Err(error) = native.set_mouse_passthrough(enabled)
        {
            self.native_error = Some(error.to_string());
        }
        cx.notify();
    }

    fn refresh_frame(&mut self, cx: &mut Context<Self>) {
        let next = self.native.as_ref().and_then(|native| native.frame().ok());
        if next != self.frame {
            self.frame = next;
            cx.notify();
        }
    }

    fn frame_summary(&self) -> String {
        match self.frame {
            Some(frame) => format!(
                "{} × {}  ·  {}, {}",
                frame.width, frame.height, frame.x, frame.y
            ),
            None => "不可用".to_string(),
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let drag_area = div()
            .id("titlebar-drag")
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(rgba(if self.passthrough {
                        theme::WARN
                    } else {
                        theme::DOWN
                    })),
            )
            .child(
                theme::text(13.0)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("盘伴"),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(rgba(theme::TEXT_FAINT))
                    .child("PANBAN"),
            );

        div()
            .h(px(40.0))
            .pl(px(12.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .child(drag_area)
            .child(
                theme::glyph_button("hide-to-tray", "×").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(native) = &this.native
                        && let Err(error) = native.hide()
                    {
                        error!(%error, "failed to hide the window");
                    }
                    cx.notify();
                })),
            )
    }

    fn passthrough_banner(&self) -> impl IntoElement {
        div()
            .mx(px(12.0))
            .mb(px(10.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .bg(rgba(0xE8B15C1F))
            .text_size(px(11.0))
            .text_color(rgba(theme::WARN))
            .child(format!(
                "鼠标穿透已开启 · 按 {} 恢复交互",
                self.hotkey_label
            ))
    }

    fn control_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(theme::setting_row(
                "始终置顶",
                "浮在其他窗口之上",
                Switch::new("always-on-top")
                    .checked(self.always_on_top)
                    .small()
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_always_on_top(*checked, cx);
                    })),
            ))
            .child(theme::setting_row(
                "鼠标穿透",
                "点击穿透到下层应用",
                Switch::new("mouse-passthrough")
                    .checked(self.passthrough)
                    .small()
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_passthrough(*checked, cx);
                    })),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .py(px(7.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(theme::text(12.5).child("窗口透明度"))
                            .child(theme::mono(
                                format!("{:.0}%", self.opacity * 100.0),
                                11.0,
                                theme::TEXT_MUTED,
                            )),
                    )
                    .child(Slider::new(&self.opacity_slider).w_full()),
            )
    }

    fn status_card(&self) -> impl IntoElement {
        let row = |label: &'static str, value: String, color: u32| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgba(theme::TEXT_FAINT))
                        .child(label),
                )
                .child(theme::mono(value, 11.0, color))
        };

        let hotkey_color = if self.hotkey_error.is_some() {
            theme::WARN
        } else {
            theme::TEXT
        };
        let hotkey_state = match &self.hotkey_error {
            Some(_) => format!("{} · 注册失败", self.hotkey_label),
            None => format!("{} · 已注册", self.hotkey_label),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(rgba(theme::SURFACE))
            .child(row("全局快捷键", hotkey_state, hotkey_color))
            .child(row("窗口位置", self.frame_summary(), theme::TEXT))
            .child(row(
                "行情数据",
                match &self.native_error {
                    Some(error) => error.clone(),
                    None => "Phase 3 接入东方财富".to_string(),
                },
                if self.native_error.is_some() {
                    theme::WARN
                } else {
                    theme::TEXT_MUTED
                },
            ))
    }

    fn resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("resize-handle")
            .absolute()
            .right(px(0.0))
            .bottom(px(0.0))
            .size(px(16.0))
            .flex()
            .items_end()
            .justify_end()
            .p(px(4.0))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _window, cx| {
                    this.resizing = true;
                    if let Some(native) = &this.native
                        && let Err(error) = native.begin_corner_resize(MIN_WIDTH, MIN_HEIGHT)
                    {
                        this.native_error = Some(error.to_string());
                    }
                    cx.notify();
                }),
            )
            .child(
                div()
                    .size(px(7.0))
                    .border_r_2()
                    .border_b_2()
                    .border_color(rgba(theme::TEXT_FAINT))
                    .rounded(px(1.0)),
            )
    }
}

impl Render for HoverWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let footer_hint = div()
            .mt(px(8.0))
            .text_size(px(10.0))
            .text_color(rgba(theme::TEXT_FAINT))
            .child("拖动标题栏移动 · 右下角缩放 · × 收进菜单栏");

        let footer = if self.passthrough {
            div()
                .mt(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .child(footer_hint)
                .child(
                    Button::new("restore-interaction")
                        .label("恢复交互")
                        .small()
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_passthrough(false, cx);
                        })),
                )
        } else {
            div()
                .mt(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .child(footer_hint)
        };

        let panel = div()
            .id("panel")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .border_1()
            .border_color(rgba(theme::HAIRLINE))
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _window, _cx| {
                if this.resizing
                    && let Some(native) = &this.native
                    && let Err(error) = native.update_corner_resize()
                {
                    this.native_error = Some(error.to_string());
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                    if this.resizing {
                        this.resizing = false;
                        if let Some(native) = &this.native {
                            let _ = native.end_corner_resize();
                        }
                        this.refresh_frame(cx);
                    }
                }),
            )
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .px(px(14.0))
                    .pb(px(10.0))
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mb(px(2.0))
                            .child(theme::caption(10.0).child("窗口能力 · PHASE 1"))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child("GPUI 0.3.15"),
                            ),
                    )
                    .child(if self.passthrough {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(self.passthrough_banner())
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(self.control_row(cx))
                    .child(div().flex_1())
                    .child(self.status_card())
                    .child(footer)
                    .child(self.resize_handle(cx)),
            );

        div().size_full().child(panel)
    }
}
