//! Settings window: everything the user can actually change, grouped into
//! window behaviour, startup/refresh, market data and the shortcut.
//!
//! Status (feed health, watchlist size, last update) lives in the floating
//! window's footer, and the version/update row lives here as a single About
//! line, so this panel stays a list of controls and nothing else.

use gpui_kit::component::Sizable;
use gpui_kit::component::button::Button;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::DataSource;
use panban_platform::{NativeWindow, WindowController};
use tracing::warn;

use crate::theme;
use panban_state::{DisplayStyle, PanBanApp, REFRESH_CHOICES};

const WIDTH: f32 = 340.0;
const HEIGHT: f32 = 764.0;

pub struct SettingsWindow {
    app: Entity<PanBanApp>,
    opacity: Entity<SliderState>,
    detail_opacity: Entity<SliderState>,
    scroll: ScrollHandle,
    /// Native handle of this panel, used to follow the floating window's level.
    native: Option<NativeWindow>,
    /// Last always-on-top value applied to this window.
    floating: bool,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (opacity_value, detail_opacity_value) = {
            let state = app.read(cx);
            (state.settings.opacity, state.detail_opacity)
        };
        let (min_opacity, max_opacity) = PanBanApp::opacity_bounds();
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(min_opacity)
                .max(max_opacity)
                .step(0.01)
                .default_value(opacity_value)
        });
        let subscription = cx.subscribe(&opacity, |this, _state, event: &SliderEvent, cx| {
            // Dragging only previews; the write happens once on release.
            match event {
                SliderEvent::Change(value) => {
                    let value = value.start();
                    this.app
                        .update(cx, |app, cx| app.preview_opacity(value, cx));
                }
                SliderEvent::Release(value) => {
                    let value = value.start();
                    this.app.update(cx, |app, cx| app.set_opacity(value, cx));
                }
            }
        });

        let detail_opacity = cx.new(|_| {
            SliderState::new()
                .min(min_opacity)
                .max(max_opacity)
                .step(0.01)
                .default_value(detail_opacity_value)
        });
        let detail_subscription = cx.subscribe(
            &detail_opacity,
            |this, _state, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    let value = value.start();
                    this.app
                        .update(cx, |app, cx| app.preview_detail_opacity(value, cx));
                }
                SliderEvent::Release(value) => {
                    let value = value.start();
                    this.app
                        .update(cx, |app, cx| app.set_detail_opacity(value, cx));
                }
            },
        );

        // Escape closes the panel, matching the floating window's habit. The
        // interceptor is app-wide, so it is scoped to this window's id.
        let settings_id = window.window_handle().window_id();
        let escape = cx.intercept_keystrokes(move |event, window, _cx| {
            if event.keystroke.key != "escape" {
                return;
            }
            if window.window_handle().window_id() != settings_id {
                return;
            }
            window.remove_window();
        });

        // Settings belongs to the floating widget, so it follows the widget's
        // always-on-top: a panel opened from a window that floats over other
        // apps must not end up underneath them.
        let floating = app.read(cx).settings.always_on_top;
        let native = crate::window_shell::adopt(window, theme::RADIUS_PANEL, "settings");
        if let Some(native) = &native
            && let Err(error) = native.set_always_on_top(floating)
        {
            warn!(%error, "failed to pin the settings window on top");
        }

        let observe = cx.observe(&app, move |this, app, cx| {
            // The switch can be flipped from this very panel; keep the panel on
            // the same level as the window it configures.
            let floating = app.read(cx).settings.always_on_top;
            if floating != this.floating {
                this.floating = floating;
                if let Some(native) = &this.native
                    && let Err(error) = native.set_always_on_top(floating)
                {
                    warn!(%error, "failed to change the settings window level");
                }
            }
            cx.notify();
        });
        Self {
            app,
            opacity,
            detail_opacity,
            scroll: ScrollHandle::new(),
            native,
            floating,
            _observe: observe,
            _subscriptions: vec![subscription, detail_subscription, escape],
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = cx;
        div()
            .h(px(40.0))
            .pl(px(theme::space::XL))
            .pr(px(theme::space::M))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("settings-titlebar")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, window, _| window.start_window_move()),
                    )
                    .child(
                        theme::text(theme::type_size::TITLE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设置"),
                    ),
            )
            .child(
                theme::glyph_button("settings-close", "×")
                    .on_click(|_, window, _| window.remove_window()),
            )
    }

    /// A small section heading. Kept a free function so the spacing rules live
    /// in one place.
    fn section(title: &'static str) -> impl IntoElement {
        div()
            .mt(px(12.0))
            .mb(px(2.0))
            .child(theme::caption(theme::type_size::SMALL).child(title))
    }

    fn slider_row(
        &self,
        label: &'static str,
        percent: String,
        state: &Entity<SliderState>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(theme::space::S))
            .py(px(theme::space::M))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::text(theme::type_size::BODY).child(label))
                    .child(theme::mono(
                        percent,
                        theme::type_size::LABEL,
                        theme::TEXT_MUTED,
                    )),
            )
            .child(Slider::new(state).w_full())
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let autostart_error = app.autostart_error.clone();
        let data_source = app.data_source;
        let source_error = app.source_error.clone();
        let mock_mode = app.is_mock();
        let refresh_secs = settings.refresh_secs;
        let display_style = settings.display_style;

        let always_on_top = settings.always_on_top;
        let passthrough = settings.passthrough;
        let compact = settings.compact;
        let locked = settings.locked;
        let launch_at_login = settings.launch_at_login;
        let opacity_percent = format!("{:.0}%", settings.opacity * 100.0);
        let detail_opacity_percent = format!("{:.0}%", app.detail_opacity * 100.0);

        let install_supported = PanBanApp::can_self_update();
        let update_action = match &app.update {
            panban_state::UpdateStatus::Available { .. } if install_supported => "下载并更新",
            panban_state::UpdateStatus::Installed { .. } if install_supported => "重启以更新",
            panban_state::UpdateStatus::Downloading { .. } => "下载中…",
            _ => "检查更新",
        };
        let (update_text, update_color) = match &app.update {
            panban_state::UpdateStatus::Idle => (String::new(), theme::TEXT_FAINT),
            panban_state::UpdateStatus::Checking => ("检查中…".to_string(), theme::TEXT_MUTED),
            panban_state::UpdateStatus::UpToDate => ("已是最新".to_string(), theme::TEXT_MUTED),
            panban_state::UpdateStatus::Available { version, .. } => {
                let text = if install_supported {
                    format!("{version} 可用")
                } else {
                    format!("{version} 可用，请从发布页手动更新")
                };
                (text, theme::ACCENT)
            }
            panban_state::UpdateStatus::Downloading { version } => {
                (format!("正在下载 {version}…"), theme::TEXT_MUTED)
            }
            panban_state::UpdateStatus::Installed { version } => {
                (format!("{version} 已安装，重启生效"), theme::ACCENT)
            }
            panban_state::UpdateStatus::Failed(error) => (error.clone(), theme::WARN),
        };

        let source_chips: Vec<AnyElement> = DataSource::ALL
            .into_iter()
            .map(|source| {
                let selected = source == data_source && !mock_mode;
                let id: &'static str = match source {
                    DataSource::Eastmoney => "source-eastmoney",
                    DataSource::Sina => "source-sina",
                };
                div()
                    .id(id)
                    .px(px(theme::space::L))
                    .py(px(theme::space::XS))
                    .rounded(px(6.0))
                    .text_size(px(theme::type_size::SMALL))
                    .cursor(CursorStyle::PointingHand)
                    .bg(rgba(if selected {
                        theme::ACCENT
                    } else {
                        theme::SURFACE_HOVER
                    }))
                    .text_color(rgba(if selected {
                        theme::TEXT
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(source.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.set_data_source(source, cx));
                    }))
                    .into_any_element()
            })
            .collect();

        let refresh_chips: Vec<AnyElement> = REFRESH_CHOICES
            .into_iter()
            .map(|secs| {
                let selected = secs == refresh_secs;
                // Element ids must be static; these are the only choices.
                let id: &'static str = match secs {
                    3 => "refresh-3",
                    5 => "refresh-5",
                    10 => "refresh-10",
                    _ => "refresh-30",
                };
                div()
                    .id(id)
                    .px(px(theme::space::M))
                    .py(px(theme::space::XS))
                    .rounded(px(6.0))
                    .text_size(px(theme::type_size::SMALL))
                    .cursor(CursorStyle::PointingHand)
                    .bg(rgba(if selected {
                        theme::ACCENT
                    } else {
                        theme::SURFACE_HOVER
                    }))
                    .text_color(rgba(if selected {
                        theme::TEXT
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(format!("{secs} 秒"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.set_refresh_secs(secs, cx));
                    }))
                    .into_any_element()
            })
            .collect();

        let style_chips: Vec<AnyElement> = DisplayStyle::ALL
            .into_iter()
            .map(|style| {
                let selected = style == display_style;
                // Element ids must be static; these are the only choices.
                let id: &'static str = match style {
                    DisplayStyle::Standard => "style-standard",
                    DisplayStyle::Discreet => "style-discreet",
                    DisplayStyle::Minimal => "style-minimal",
                };
                div()
                    .id(id)
                    .px(px(theme::space::M))
                    .py(px(theme::space::XS))
                    .rounded(px(6.0))
                    .text_size(px(theme::type_size::SMALL))
                    .cursor(CursorStyle::PointingHand)
                    .bg(rgba(if selected {
                        theme::ACCENT
                    } else {
                        theme::SURFACE_HOVER
                    }))
                    .text_color(rgba(if selected {
                        theme::TEXT
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .child(style.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.set_display_style(style, cx));
                    }))
                    .into_any_element()
            })
            .collect();

        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .child(self.header(cx))
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(theme::space::XXL))
                    .pb(px(theme::space::L))
                    .child(Self::section("窗口"))
                    .child(theme::setting_row(
                        "始终置顶",
                        "浮在其他窗口之上",
                        Switch::new("settings-top")
                            .checked(always_on_top)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_always_on_top(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        "点击穿透",
                        "鼠标点击落到下层应用",
                        Switch::new("settings-passthrough")
                            .checked(passthrough)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_passthrough(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        "紧凑悬浮窗",
                        "更小的窗口、行高与字号",
                        Switch::new("settings-compact")
                            .checked(compact)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app.update(cx, |app, cx| app.set_compact(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        "锁定位置",
                        "拖动标题栏不再移动窗口",
                        Switch::new("settings-locked")
                            .checked(locked)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app.update(cx, |app, cx| app.set_locked(*checked, cx));
                            })),
                    ))
                    .child(self.slider_row("悬浮窗不透明度", opacity_percent, &self.opacity))
                    .child(self.slider_row(
                        "详情窗不透明度",
                        detail_opacity_percent,
                        &self.detail_opacity,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::space::XS))
                            .py(px(theme::space::M))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(theme::text(theme::type_size::BODY).child("显示风格"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(theme::space::XS))
                                            .children(style_chips),
                                    ),
                            )
                            .child(
                                theme::caption(theme::type_size::SMALL)
                                    .child("低调：价格不染色；极简：只靠正负号"),
                            ),
                    )
                    .child(Self::section("启动与刷新"))
                    .child(theme::setting_row(
                        "开机自动启动",
                        "登录后自动打开盘伴",
                        Switch::new("settings-autostart")
                            .checked(launch_at_login)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_launch_at_login(*checked, cx));
                            })),
                    ))
                    .when_some(autostart_error, |this, error| {
                        this.child(
                            div()
                                .text_size(px(theme::type_size::CAPTION))
                                .text_color(rgba(theme::WARN))
                                .child(error),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py(px(theme::space::M))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(theme::space::XXS))
                                    .child(theme::text(theme::type_size::BODY).child("刷新频率"))
                                    .child(
                                        theme::caption(theme::type_size::SMALL)
                                            .child("隐藏时自动降到 15 秒"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::space::XS))
                                    .children(refresh_chips),
                            ),
                    )
                    .child(Self::section("行情"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(theme::space::XS))
                            .py(px(theme::space::M))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(theme::text(theme::type_size::BODY).child("数据源"))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(theme::space::XS))
                                            .children(source_chips),
                                    ),
                            )
                            .child(
                                theme::caption(theme::type_size::SMALL).child(data_source.note()),
                            )
                            .when_some(source_error, |this, error| {
                                this.child(
                                    div()
                                        .text_size(px(theme::type_size::CAPTION))
                                        .text_color(rgba(theme::WARN))
                                        .child(error),
                                )
                            }),
                    )
                    .child(Self::section("快捷键"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py(px(theme::space::M))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(theme::space::XXS))
                                    .child(theme::text(theme::type_size::BODY).child("唤回窗口"))
                                    .child(theme::caption(theme::type_size::SMALL).child(
                                        match &hotkey_error {
                                            Some(error) => error.clone(),
                                            None => "点击穿透后按它恢复交互".to_string(),
                                        },
                                    )),
                            )
                            .child(theme::mono(
                                hotkey,
                                11.0,
                                if hotkey_error.is_some() {
                                    theme::WARN
                                } else {
                                    theme::TEXT
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .px(px(theme::space::XXL))
                    .pb(px(theme::space::XL))
                    .pt(px(theme::space::S))
                    .border_t(px(1.0))
                    .border_color(rgba(theme::SURFACE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(theme::type_size::CAPTION))
                            .text_color(rgba(theme::TEXT_FAINT))
                            .child(format!("盘伴 v{}", env!("CARGO_PKG_VERSION"))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(theme::space::S))
                            .child(
                                div()
                                    .text_size(px(theme::type_size::CAPTION))
                                    .text_color(rgba(update_color))
                                    .child(update_text),
                            )
                            .child(
                                Button::new("check-updates")
                                    .label(update_action)
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app.update(cx, |app, cx| match &app.update {
                                            panban_state::UpdateStatus::Available { .. }
                                                if PanBanApp::can_self_update() =>
                                            {
                                                app.download_and_apply(cx)
                                            }
                                            panban_state::UpdateStatus::Installed { .. } => {
                                                app.relaunch_after_update(cx)
                                            }
                                            _ => app.check_updates(cx),
                                        });
                                    })),
                            ),
                    ),
            )
    }
}

/// Focuses the settings window or creates it.
///
/// A click on the gear is delivered even while another app is frontmost (the
/// floating window accepts first mouse), so the panel has to bring PanBan
/// forward itself. Otherwise it is created — or re-ordered — behind the app the
/// user is looking at, and clicking the gear again changes nothing.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    if let Some(handle) = app.read(cx).settings_window() {
        if handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
        {
            return Ok(());
        }
        app.update(cx, |app, _| app.set_settings_window(None));
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(crate::window_shell::titlebar("盘伴 设置")),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    // `focus: true` only makes the new window key inside PanBan; the app itself
    // has to be active before macOS orders it in front of the current app.
    cx.activate(true);
    let app_for_window = app.clone();
    let (handle, _view) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SettingsWindow::new(app_for_window, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    app.update(cx, |app, _| app.set_settings_window(Some(handle)));
    // Order the fresh window front explicitly: a first click that arrives while
    // another app owns the screen must still leave the panel visible.
    let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
    Ok(())
}
