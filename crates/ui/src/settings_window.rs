//! Settings window: everything the user can actually change, grouped into
//! window behaviour, startup/refresh, market data and the shortcut.
//!
//! Status (feed health, watchlist size, last update) lives in the floating
//! window's footer, and the version/update row lives here as a single About
//! line, so this panel stays a list of controls and nothing else.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::DataSource;
use panban_platform::{NativeWindow, WindowController, cli_install::CliRegistrationState};
use tracing::{error, info, warn};

use crate::theme;
use panban_state::{DisplayStyle, PanBanApp, REFRESH_CHOICES};

const WIDTH: f32 = 340.0;
const HEIGHT: f32 = 876.0;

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
        let escape = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" {
                return;
            }
            if window.window_handle().window_id() != settings_id {
                return;
            }
            crate::window_shell::close_later(window, cx);
        });

        // Settings belongs to the floating widget, so it follows the widget's
        // always-on-top: a panel opened from a window that floats over other
        // apps must not end up underneath them.
        // The window was created at the floating level when the widget is on
        // top, so only a later change of that setting needs a native call.
        info!("opening the settings window");
        let floating = app.read(cx).settings.always_on_top;
        let native = crate::window_shell::adopt(window, "settings");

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
        div()
            .h(px(crate::window_shell::HEADER_HEIGHT))
            .pl_4()
            .pr_2p5()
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
                        theme::text("设置")
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                theme::close_button("settings-close")
                    .on_click(|_, window, cx| crate::window_shell::close_later(window, cx)),
            )
    }

    /// A small section heading. Kept a free function so the spacing rules live
    /// in one place.
    fn section(cx: &App, title: &'static str) -> impl IntoElement {
        div()
            // The title keeps each section distinct in the accessibility tree.
            .id(title)
            .mt_4()
            .mb_0p5()
            .child(theme::caption(cx.theme().muted_foreground, title).text_xs())
    }

    fn slider_row(
        &self,
        cx: &App,
        label: &'static str,
        percent: String,
        state: &Entity<SliderState>,
    ) -> impl IntoElement {
        div()
            .id(label)
            .flex()
            .flex_col()
            .gap_2()
            .py_2p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::text(label).text_base())
                    .child(theme::mono(percent, cx.theme().muted_foreground).text_sm()),
            )
            .child(Slider::new(state).accessibility_label(label).w_full())
    }

    /// A single-choice group. Each Button keeps its own callback so pointer and
    /// keyboard activation perform the same controlled settings update.
    fn chips<T: Copy + 'static>(
        &self,
        id: &'static str,
        choices: Vec<(T, &'static str, String, bool)>,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> ButtonGroup {
        let pick = Rc::new(pick);
        let buttons = choices
            .into_iter()
            .map(|(value, id, label, selected)| {
                let pick = pick.clone();
                Button::new(id)
                    .label(label)
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, value, cx)))
            })
            .collect::<Vec<_>>();
        ButtonGroup::new(id)
            .ghost()
            .small()
            .compact()
            .children(buttons)
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let autostart_error = app.autostart_error.clone();
        let storage_error = app.storage_error.clone();
        let cli_registration = app.cli_registration.clone();
        let cli_message = app.cli_message.clone();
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
        let cli_available = cli_registration.is_some();
        let cli_action = match &cli_registration {
            Some(registration) => match registration.state {
                CliRegistrationState::Disabled => "安装命令行工具…",
                CliRegistrationState::Current => "移除命令行工具",
                CliRegistrationState::Other => "改用内置 CLI…",
            },
            None => "命令行状态不可用",
        };
        let cli_description = match &cli_registration {
            Some(registration) if registration.state == CliRegistrationState::Other => {
                format!("当前优先使用：{}", registration.path.display())
            }
            _ => "使用 Desktop 内置的 panban，与当前版本一起更新".to_string(),
        };

        let install_supported = PanBanApp::can_self_update();
        let update_busy = app.update.is_busy();
        let update_action = match &app.update {
            panban_state::UpdateStatus::Available { .. } if install_supported => "下载并更新",
            panban_state::UpdateStatus::ReadyToRestart { .. } if install_supported => "重启并更新",
            panban_state::UpdateStatus::Downloading { .. } => "下载中…",
            panban_state::UpdateStatus::Restarting { .. } => "正在重启…",
            _ => "检查更新",
        };
        let (update_text, update_color) = match &app.update {
            panban_state::UpdateStatus::Idle => (String::new(), cx.theme().muted_foreground),
            panban_state::UpdateStatus::Checking => {
                ("检查中…".to_string(), cx.theme().muted_foreground)
            }
            panban_state::UpdateStatus::UpToDate => {
                ("已是最新".to_string(), cx.theme().muted_foreground)
            }
            panban_state::UpdateStatus::Available { version, .. } => {
                let text = if install_supported {
                    format!("{version} 可用")
                } else {
                    format!("{version} 可用，请从发布页手动更新")
                };
                (text, cx.theme().primary)
            }
            panban_state::UpdateStatus::Downloading { version } => {
                (format!("正在准备 {version}…"), cx.theme().muted_foreground)
            }
            panban_state::UpdateStatus::ReadyToRestart { version } => (
                format!("{version} 已就绪，重启完成更新"),
                cx.theme().primary,
            ),
            panban_state::UpdateStatus::Restarting { version } => (
                format!("正在协调 {version} 更新…"),
                cx.theme().muted_foreground,
            ),
            panban_state::UpdateStatus::Failed(error) => {
                (error.clone(), cx.theme().warning_foreground)
            }
        };

        let source_chips = self.chips(
            "source-options",
            DataSource::ALL
                .into_iter()
                .map(|source| {
                    let id: &'static str = match source {
                        DataSource::Eastmoney => "source-eastmoney",
                        DataSource::Sina => "source-sina",
                    };
                    let selected = source == data_source && !mock_mode;
                    (source, id, source.label().to_string(), selected)
                })
                .collect(),
            |this, source, cx| {
                this.app
                    .update(cx, |app, cx| app.set_data_source(source, cx));
            },
            cx,
        );

        let refresh_chips = self.chips(
            "refresh-options",
            REFRESH_CHOICES
                .into_iter()
                .map(|secs| {
                    // Element ids must be static; these are the only choices.
                    let id: &'static str = match secs {
                        3 => "refresh-3",
                        5 => "refresh-5",
                        10 => "refresh-10",
                        _ => "refresh-30",
                    };
                    (secs, id, format!("{secs} 秒"), secs == refresh_secs)
                })
                .collect(),
            |this, secs, cx| {
                this.app
                    .update(cx, |app, cx| app.set_refresh_secs(secs, cx));
            },
            cx,
        );

        let style_chips = self.chips(
            "style-options",
            DisplayStyle::ALL
                .into_iter()
                .map(|style| {
                    let id: &'static str = match style {
                        DisplayStyle::Standard => "style-standard",
                        DisplayStyle::Discreet => "style-discreet",
                        DisplayStyle::Minimal => "style-minimal",
                    };
                    (style, id, style.label().to_string(), style == display_style)
                })
                .collect(),
            |this, style, cx| {
                this.app
                    .update(cx, |app, cx| app.set_display_style(style, cx));
            },
            cx,
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().background)
            .child(self.header(cx))
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_5()
                    .pb_3()
                    .when_some(storage_error, |this, error| {
                        this.child(
                            div()
                                .mb_2()
                                .px_2p5()
                                .py_2p5()
                                .rounded(cx.theme().radius)
                                .bg(cx.theme().warning)
                                .child(
                                    theme::caption(
                                        cx.theme().muted_foreground,
                                        format!("本地存储异常：{error}；部分更改可能未保存"),
                                    )
                                    .text_color(cx.theme().warning_foreground),
                                ),
                        )
                    })
                    .child(Self::section(cx, "窗口"))
                    .child(theme::setting_row(
                        cx,
                        "始终置顶",
                        "浮在其他窗口之上",
                        Switch::new("settings-top")
                            .accessibility_label("始终置顶")
                            .checked(always_on_top)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_always_on_top(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        cx,
                        "点击穿透",
                        "鼠标点击落到下层应用",
                        Switch::new("settings-passthrough")
                            .accessibility_label("点击穿透")
                            .checked(passthrough)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_passthrough(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        cx,
                        "紧凑悬浮窗",
                        "更小的窗口、行高与字号",
                        Switch::new("settings-compact")
                            .accessibility_label("紧凑悬浮窗")
                            .checked(compact)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app.update(cx, |app, cx| app.set_compact(*checked, cx));
                            })),
                    ))
                    .child(theme::setting_row(
                        cx,
                        "锁定位置",
                        "拖动标题栏不再移动窗口",
                        Switch::new("settings-locked")
                            .accessibility_label("锁定位置")
                            .checked(locked)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app.update(cx, |app, cx| app.set_locked(*checked, cx));
                            })),
                    ))
                    .child(self.slider_row(cx, "悬浮窗不透明度", opacity_percent, &self.opacity))
                    .child(self.slider_row(
                        cx,
                        "详情窗不透明度",
                        detail_opacity_percent,
                        &self.detail_opacity,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .py_2p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(theme::text("显示风格").text_base())
                                    .child(div().flex().items_center().gap_1().child(style_chips)),
                            )
                            .child(
                                theme::caption(
                                    cx.theme().muted_foreground,
                                    "低调：价格不染色；极简：只靠正负号",
                                )
                                .text_xs(),
                            ),
                    )
                    .child(Self::section(cx, "启动与刷新"))
                    .child(theme::setting_row(
                        cx,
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
                            theme::caption(cx.theme().muted_foreground, error)
                                .text_color(cx.theme().warning_foreground),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py_2p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(theme::text("刷新频率").text_base())
                                    .child(
                                        theme::caption(
                                            cx.theme().muted_foreground,
                                            "隐藏时自动降到 15 秒",
                                        )
                                        .text_xs(),
                                    ),
                            )
                            .child(div().flex().items_center().gap_1().child(refresh_chips)),
                    )
                    .child(Self::section(cx, "命令行"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .py_2p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(theme::text("panban").text_base())
                                            .child(
                                                theme::caption(
                                                    cx.theme().muted_foreground,
                                                    cli_description,
                                                )
                                                .text_xs(),
                                            ),
                                    )
                                    .child(
                                        Button::new("settings-cli")
                                            .label(cli_action)
                                            .small()
                                            .disabled(!cli_available)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.app.update(cx, |app, cx| {
                                                    if app.cli_registration.as_ref().is_some_and(
                                                        |registration| {
                                                            registration.state
                                                                == CliRegistrationState::Current
                                                        },
                                                    ) {
                                                        app.remove_cli(cx);
                                                    } else {
                                                        app.install_cli(cx);
                                                    }
                                                });
                                            })),
                                    ),
                            )
                            .when_some(cli_message, |this, message| {
                                this.child(
                                    theme::caption(cx.theme().muted_foreground, message).text_xs(),
                                )
                            }),
                    )
                    .child(Self::section(cx, "行情"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .py_2p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(theme::text("数据源").text_base())
                                    .child(div().flex().items_center().gap_1().child(source_chips)),
                            )
                            .child(
                                theme::caption(cx.theme().muted_foreground, data_source.note())
                                    .text_xs(),
                            )
                            .when_some(source_error, |this, error| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().warning_foreground)
                                        .child(error),
                                )
                            }),
                    )
                    .child(Self::section(cx, "快捷键"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py_2p5()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(theme::text("唤回窗口").text_base())
                                    .child(
                                        theme::caption(
                                            cx.theme().muted_foreground,
                                            match &hotkey_error {
                                                Some(error) => error.clone(),
                                                None => "点击穿透后按它恢复交互".to_string(),
                                            },
                                        )
                                        .text_xs(),
                                    ),
                            )
                            .child(
                                theme::mono(
                                    hotkey,
                                    if hotkey_error.is_some() {
                                        cx.theme().warning_foreground
                                    } else {
                                        cx.theme().foreground
                                    },
                                )
                                .text_sm(),
                            ),
                    ),
            )
            .child(
                div()
                    .px_5()
                    .pb_4()
                    .pt_2()
                    .border_t(px(1.0))
                    .border_color(cx.theme().secondary)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        theme::caption(
                            cx.theme().muted_foreground,
                            format!("盘伴 v{}", env!("CARGO_PKG_VERSION")),
                        )
                        .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme::caption(update_color, update_text).text_xs())
                            .child(
                                Button::new("check-updates")
                                    .label(update_action)
                                    .small()
                                    .disabled(update_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app.update(cx, |app, cx| match &app.update {
                                            panban_state::UpdateStatus::Available { .. }
                                                if PanBanApp::can_self_update() =>
                                            {
                                                app.download_and_apply(cx)
                                            }
                                            panban_state::UpdateStatus::ReadyToRestart {
                                                ..
                                            } => app.relaunch_after_update(cx),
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
pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    if let Some(handle) = app.read(cx).settings_window() {
        handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .ok();
        return;
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let floating = app.read(cx).settings.always_on_top;
    let options = crate::window_shell::panel_options("盘伴 设置", bounds, floating);

    // `focus: true` only makes the new window key inside PanBan; the app itself
    // has to be active before macOS orders it in front of the current app.
    cx.activate(true);
    let app_for_window = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SettingsWindow::new(app_for_window, window, cx))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _view)) => {
            app.update(cx, |app, _| app.set_settings_window(Some(handle)));
            // Order the fresh window front explicitly: a first click that
            // arrives while another app owns the screen must still leave the
            // panel visible.
            let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
        }
        Err(error) => error!(%error, "failed to open the settings window"),
    })
    .detach();
}
