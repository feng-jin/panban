//! Tabbed settings: general behavior, appearance, quotes and About.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{DataSource, Direction};
use panban_platform::cli_install::CliRegistrationState;

use crate::{metrics::MainLayout, rows::QuoteRow, theme};
use panban_state::{DisplayStyle, PanBanApp, REFRESH_CHOICES};

const WIDTH: f32 = 400.0;
const MIN_WIDTH: f32 = 360.0;
const MIN_HEIGHT: f32 = 240.0;
const HEIGHT: f32 = 320.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Feed,
    About,
}

impl SettingsTab {
    const ALL: [Self; 4] = [Self::General, Self::Appearance, Self::Feed, Self::About];

    fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Appearance => "外观",
            Self::Feed => "行情",
            Self::About => "关于",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Appearance => IconName::PanelTop,
            Self::Feed => IconName::ChartLine,
            Self::About => IconName::Info,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::Appearance => 1,
            Self::Feed => 2,
            Self::About => 3,
        }
    }
}

fn fitted_height(preferred: f32, available: Option<f32>) -> f32 {
    preferred.min(available.unwrap_or(preferred).max(MIN_HEIGHT))
}

/// The platform formats shortcuts as either glyphs or plus-separated names.
fn key_caps(hotkey: &str) -> impl Iterator<Item = &str> {
    hotkey
        .split('+')
        .flat_map(|part| part.split_inclusive(['⌥', '⇧', '⌃', '⌘']))
}

pub struct SettingsWindow {
    app: Entity<PanBanApp>,
    tab: SettingsTab,
    opacity: Entity<SliderState>,
    detail_opacity: Entity<SliderState>,
    scroll: ScrollHandle,
    cli_expanded: bool,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(
        app: Entity<PanBanApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
        initial_tab: SettingsTab,
    ) -> Self {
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
        let subscription =
            cx.subscribe(
                &opacity,
                |this, _state, event: &SliderEvent, cx| match event {
                    SliderEvent::Change(value) => {
                        let value = value.start();
                        this.app
                            .update(cx, |app, cx| app.preview_opacity(value, cx));
                    }
                    SliderEvent::Release(value) => {
                        let value = value.start();
                        this.app.update(cx, |app, cx| app.set_opacity(value, cx));
                    }
                },
            );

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

        let settings_id = window.window_handle().window_id();
        let close_app = app.clone();
        let settings_view = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != settings_id {
                return;
            }
            let close_shortcut =
                event.keystroke.key == "w" && event.keystroke.modifiers.secondary(cx);
            if event.keystroke.key == "escape" || close_shortcut {
                crate::window_shell::close_later_and_refocus(window, close_app.clone(), cx);
                cx.stop_propagation();
                return;
            }
            if event.keystroke.modifiers.secondary(cx) {
                let tab = match event.keystroke.key.as_str() {
                    "1" => Some(SettingsTab::General),
                    "2" => Some(SettingsTab::Appearance),
                    "3" => Some(SettingsTab::Feed),
                    "4" => Some(SettingsTab::About),
                    _ => None,
                };
                if let Some(tab) = tab {
                    let _ = settings_view.update(cx, |this, cx| this.select_tab(tab, cx));
                    cx.stop_propagation();
                }
            }
        });

        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            tab: initial_tab,
            opacity,
            detail_opacity,
            scroll: ScrollHandle::new(),
            cli_expanded: false,
            _observe: observe,
            _subscriptions: vec![subscription, detail_subscription, keys],
        }
    }

    fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        // Reset the viewport including the top inset, even on short displays.
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = SettingsTab::ALL.map(|tab| {
            let selected = self.tab == tab;
            let color = if selected {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground
            };
            Button::new(("settings-tab", tab.index()))
                .ghost()
                .selected(selected)
                .toggled(selected)
                .accessibility_label(tab.label())
                .w(px(58.))
                .h(px(42.))
                .p_0()
                .rounded(cx.theme().radius)
                .bg(if selected {
                    cx.theme().accent
                } else {
                    transparent_black()
                })
                .text_color(color)
                .on_click(cx.listener(move |this, _, _, cx| this.select_tab(tab, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(2.))
                        .child(Icon::new(tab.icon()).size(px(16.)).text_color(color))
                        .child(
                            theme::caption(color, tab.label())
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(11.))
                                .line_height(px(14.)),
                        ),
                )
        });
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(px(54.))
            .px(px(15.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("settings-titlebar")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(
                        theme::text("设置")
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(div().flex().gap(px(4.)).children(tabs))
            .child(div().flex_1().flex().justify_end().child(
                theme::close_button("settings-close").on_click(cx.listener(
                    |this, _, window, cx| {
                        crate::window_shell::close_later_and_refocus(window, this.app.clone(), cx);
                    },
                )),
            ))
    }

    fn page() -> Div {
        div().flex().flex_col().gap(px(12.))
    }

    fn group(cx: &App, rows: impl IntoIterator<Item = AnyElement>) -> Div {
        div()
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .rounded(px(9.))
            .bg(cx.theme().muted)
            .border_1()
            .border_color(cx.theme().border)
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                // Draw dividers inside the row to keep the control centres 36pt apart.
                div().relative().child(row).when(i > 0, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(1.))
                            .bg(cx.theme().border),
                    )
                })
            }))
    }

    fn row(label: &'static str, control: impl IntoElement) -> AnyElement {
        div()
            .id(label)
            .flex()
            .items_center()
            .justify_between()
            .h(px(36.))
            .child(theme::text(label).text_size(px(12.)))
            .child(control)
            .into_any_element()
    }

    fn toggle(
        label: &'static str,
        checked: bool,
        set: fn(&mut PanBanApp, bool, &mut Context<PanBanApp>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Self::row(
            label,
            Switch::new(label)
                .small()
                .color(cx.theme().button_primary)
                .accessibility_label(label)
                .checked(checked)
                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                    this.app.update(cx, |app, cx| set(app, *checked, cx));
                })),
        )
    }

    fn footer(color: Hsla, note: impl Into<SharedString>, action: Button) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(3.))
            .min_h(px(24.))
            .child(
                div().flex_1().min_w(px(0.)).child(
                    theme::caption(color, note)
                        .text_size(px(10.5))
                        .line_height(px(15.)),
                ),
            )
            .child(action.text_size(px(11.)))
    }

    fn reset_button(cx: &App) -> Button {
        Button::new("reset")
            .ghost()
            .small()
            .compact()
            .label("恢复默认")
            .text_color(cx.theme().primary)
    }

    fn slider(
        cx: &App,
        label: &'static str,
        value: f32,
        state: &Entity<SliderState>,
    ) -> AnyElement {
        Self::row(
            label,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(Slider::new(state).accessibility_label(label).w(px(137.)))
                .child(
                    div().w(px(34.)).flex().justify_end().child(
                        theme::digits(format!("{:.0}%", value * 100.), cx.theme().muted_foreground)
                            .text_size(px(11.)),
                    ),
                ),
        )
    }

    fn chips<T: Copy + 'static>(
        &self,
        id: &'static str,
        choices: Vec<(T, &'static str, String, bool)>,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> ButtonGroup {
        let pick = Rc::new(pick);
        let selected_bg = theme::selected_segment(cx);
        let selected_fg = cx.theme().foreground;
        let normal_fg = cx.theme().muted_foreground;
        let buttons = choices
            .into_iter()
            .map(|(value, id, label, selected)| {
                let pick = pick.clone();
                Button::new(id)
                    .accessibility_label(label.clone())
                    .p_0()
                    .h(px(20.))
                    .selected(selected)
                    .bg(transparent_black())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(8.))
                            .h(px(20.))
                            .rounded(px(5.))
                            .text_size(px(11.))
                            .text_color(if selected { selected_fg } else { normal_fg })
                            .when(selected, |this| {
                                this.bg(selected_bg)
                                    .shadow_sm()
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, value, cx)))
            })
            .collect::<Vec<_>>();
        ButtonGroup::new(id)
            .ghost()
            .small()
            .compact()
            .p(px(2.))
            .rounded(px(7.))
            .bg(cx.theme().secondary)
            .children(buttons)
    }

    fn general_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let autostart_error = app.autostart_error.clone();
        let hotkey = if hotkey_error.is_some() {
            "不可用".to_owned()
        } else {
            hotkey
        };
        let (color, note) = if let Some(error) = autostart_error.or(hotkey_error) {
            (cx.theme().warning_foreground, error)
        } else {
            let note = if settings.passthrough {
                "可从托盘恢复，或收起后再显示"
            } else {
                "更改自动保存"
            };
            (cx.theme().muted_foreground, note.to_owned())
        };
        let behavior = [
            Self::toggle(
                "始终置顶",
                settings.always_on_top,
                PanBanApp::set_always_on_top,
                cx,
            ),
            Self::toggle("锁定位置", settings.locked, PanBanApp::set_locked, cx),
            Self::toggle(
                "鼠标穿透",
                settings.passthrough,
                PanBanApp::set_passthrough,
                cx,
            ),
        ];
        let startup = [
            Self::toggle(
                "登录后启动",
                settings.launch_at_login,
                PanBanApp::set_launch_at_login,
                cx,
            ),
            Self::row(
                "全部收起或显示",
                div()
                    .flex()
                    .gap(px(3.))
                    .children(key_caps(&hotkey).map(|key| {
                        Kbd::label(key.to_owned())
                            .outline()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .px(px(5.))
                            .py(px(3.))
                    })),
            ),
        ];
        Self::page()
            .child(Self::group(cx, behavior))
            .child(Self::group(cx, startup))
            .child(Self::footer(
                color,
                note,
                Self::reset_button(cx).on_click(cx.listener(|this, _, _, cx| {
                    this.app
                        .update(cx, |app, cx| app.reset_general_settings(cx))
                })),
            ))
            .into_any_element()
    }

    fn appearance_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let detail_opacity = app.detail_opacity;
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
                    (
                        style,
                        id,
                        style.label().to_string(),
                        style == settings.display_style,
                    )
                })
                .collect(),
            |this, style, cx| {
                this.app
                    .update(cx, |app, cx| app.set_display_style(style, cx));
            },
            cx,
        );
        let layout = self.chips(
            "layout-options",
            vec![
                (
                    false,
                    "layout-line",
                    "横排单行".to_owned(),
                    !settings.compact,
                ),
                (true, "layout-thin", "窄窗双行".to_owned(), settings.compact),
            ],
            |this, compact, cx| this.app.update(cx, |app, cx| app.set_compact(compact, cx)),
            cx,
        );
        let description = match settings.display_style {
            DisplayStyle::Standard => "价格和涨跌幅着色",
            DisplayStyle::Discreet => "仅涨跌幅着色",
            DisplayStyle::Minimal => "仅用正负号表示方向",
        };
        // A fixed example shows all three colour choices even before a watchlist exists.
        let sample = QuoteRow {
            name: "贵州茅台".into(),
            price: crate::format::price(1467.59),
            change: crate::format::percent(-0.78),
            direction: Direction::Down,
            delayed: false,
        };
        let preview = div()
            .flex()
            .items_center()
            .h(px(40.))
            .gap(px(18.))
            .child(theme::caption(cx.theme().muted_foreground, "配色预览").text_size(px(10.5)))
            .child(div().flex_1().child(sample.render(
                "600519",
                MainLayout::STANDARD,
                settings.display_style,
                cx,
            )));
        Self::page()
            .child(Self::group(
                cx,
                [
                    preview.into_any_element(),
                    Self::row("自选布局", layout),
                    Self::row("报价配色", style_chips),
                ],
            ))
            .child(Self::group(
                cx,
                [
                    Self::slider(cx, "悬浮窗不透明度", settings.opacity, &self.opacity),
                    Self::slider(cx, "详情窗不透明度", detail_opacity, &self.detail_opacity),
                ],
            ))
            .child(Self::footer(
                cx.theme().muted_foreground,
                description,
                Self::reset_button(cx).on_click(cx.listener(|this, _, window, cx| {
                    this.app
                        .update(cx, |app, cx| app.reset_appearance_settings(cx));
                    this.opacity
                        .update(cx, |state, cx| state.set_value(1., window, cx));
                    this.detail_opacity
                        .update(cx, |state, cx| state.set_value(1., window, cx));
                })),
            ))
            .into_any_element()
    }

    fn feed_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let data_source = app.data_source;
        let mock_mode = app.is_mock();
        let error = app
            .connection_error
            .clone()
            .or_else(|| app.source_error.clone());
        let status = app.feed_summary();
        let refreshed = format!("{} · {}", status, app.last_update_label);
        let refresh_chips = self.chips(
            "refresh-options",
            REFRESH_CHOICES
                .into_iter()
                .map(|secs| {
                    let id: &'static str = match secs {
                        3 => "refresh-3",
                        5 => "refresh-5",
                        10 => "refresh-10",
                        _ => "refresh-30",
                    };
                    (
                        secs,
                        id,
                        format!("{secs} 秒"),
                        secs == settings.refresh_secs,
                    )
                })
                .collect(),
            |this, secs, cx| {
                this.app
                    .update(cx, |app, cx| app.set_refresh_secs(secs, cx));
            },
            cx,
        );

        let muted = cx.theme().muted_foreground;
        let providers = [DataSource::Sina, DataSource::Eastmoney].map(|source| {
            let current = data_source == source;
            Button::new(source.id())
                .ghost()
                .w_full()
                .h(px(48.))
                .p_0()
                .selected(current)
                .toggled(current)
                .bg(transparent_black())
                .accessibility_label(source.label())
                .disabled(mock_mode)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app
                        .update(cx, |app, cx| app.set_data_source(source, cx))
                }))
                .child(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(
                                    theme::text(source.label())
                                        .text_size(px(12.))
                                        .line_height(px(16.)),
                                )
                                .child(
                                    theme::caption(muted, source.note())
                                        .text_size(px(10.5))
                                        .line_height(px(15.)),
                                ),
                        )
                        .child(
                            theme::caption(
                                cx.theme().primary,
                                if current { "✓ 当前" } else { "选用" },
                            )
                            .text_size(px(11.)),
                        ),
                )
                .into_any_element()
        });
        Self::page()
            .child(Self::group(cx, [Self::row("刷新频率", refresh_chips)]))
            .child(Self::group(cx, providers))
            .child(Self::footer(
                muted,
                refreshed,
                Button::new("refresh-now")
                    .small()
                    .compact()
                    .label("重新获取")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.update(cx, |app, cx| app.retry_quotes(cx))
                    })),
            ))
            .when_some(error, |this, error| {
                this.child(theme::caption(cx.theme().warning_foreground, error).text_size(px(10.5)))
            })
            .child(
                theme::caption(
                    muted,
                    "收起后刷新间隔至少 15 秒。数据源和频率与命令行共用。",
                )
                .text_size(px(10.5))
                .line_height(px(15.)),
            )
            .into_any_element()
    }

    fn cli_details(&self, cx: &mut Context<Self>) -> Div {
        let app = self.app.read(cx);
        let cli_registration = app.cli_registration.clone();
        let cli_message = app.cli_message.clone();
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
            _ => "随桌面版更新，共用本地自选".to_string(),
        };

        let cli_row = theme::setting_row(
            cx,
            "panban CLI",
            cli_description,
            Button::new("settings-cli")
                .label(cli_action)
                .small()
                .compact()
                .text_size(px(11.))
                .disabled(cli_registration.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |app, cx| {
                        if app.cli_registration.as_ref().is_some_and(|registration| {
                            registration.state == CliRegistrationState::Current
                        }) {
                            app.remove_cli(cx);
                        } else {
                            app.install_cli(cx);
                        }
                    });
                })),
        )
        .into_any_element();

        div()
            .child(cli_row)
            .when_some(cli_message, |this, message| {
                this.child(theme::caption(cx.theme().muted_foreground, message).text_size(px(11.)))
            })
    }

    fn about_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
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
            panban_state::UpdateStatus::Idle => ("检查可用版本".into(), cx.theme().foreground),
            panban_state::UpdateStatus::Checking => ("检查中…".into(), cx.theme().muted_foreground),
            panban_state::UpdateStatus::UpToDate => ("已是最新".into(), cx.theme().foreground),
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
        let muted = cx.theme().muted_foreground;
        let link = |id, label, url: &'static str| {
            Button::new(id)
                .small()
                .compact()
                .ghost()
                .text_size(px(11.))
                .text_color(cx.theme().primary)
                .label(label)
                .on_click(move |_, _, cx| cx.open_url(url))
        };
        let brand = theme::setting_row(
            cx,
            "盘伴 PanBan",
            "轻量桌面盯盘",
            theme::caption(muted, format!("v{} · MIT", env!("CARGO_PKG_VERSION")))
                .text_size(px(10.5)),
        );
        let help = Self::row(
            "帮助与反馈",
            div()
                .flex()
                .gap_1()
                .child(link(
                    "project",
                    "项目主页 ↗",
                    "https://github.com/feng-jin/panban",
                ))
                .child(link(
                    "feedback",
                    "反馈问题 ↗",
                    "https://github.com/feng-jin/panban/issues",
                )),
        );
        let update_row = theme::setting_row(
            cx,
            "应用更新",
            update_text,
            Button::new("check-updates")
                .label(update_action)
                .small()
                .compact()
                .text_size(px(11.))
                .disabled(update_busy)
                .text_color(update_color)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |app, cx| match &app.update {
                        panban_state::UpdateStatus::Available { .. }
                            if PanBanApp::can_self_update() =>
                        {
                            app.download_and_apply(cx)
                        }
                        panban_state::UpdateStatus::ReadyToRestart { .. } => {
                            app.relaunch_after_update(cx)
                        }
                        _ => app.check_updates(cx),
                    });
                })),
        )
        .into_any_element();
        let advanced = Button::new("toggle-cli")
            .ghost()
            .small()
            .compact()
            .toggled(self.cli_expanded)
            .text_color(cx.theme().primary)
            .label(if self.cli_expanded {
                "收起命令行工具 ⌃"
            } else {
                "命令行工具 ›"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.cli_expanded = !this.cli_expanded;
                cx.notify();
            }));
        let privacy = theme::caption(
            muted,
            concat!(
                "自选和设置保存在本机。查询时会向所选数据源发送股票代码或搜索词。",
                "行情可能延迟或缺失。"
            ),
        )
        .text_size(px(10.5))
        .line_height(px(15.));
        Self::page()
            .child(Self::group(
                cx,
                [brand.into_any_element(), update_row, help],
            ))
            .child(Self::footer(muted, "高级", advanced))
            .when(self.cli_expanded, |this| {
                let details = self.cli_details(cx);
                this.child(Self::group(cx, [details.into_any_element()]))
            })
            .child(privacy)
            .into_any_element()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let storage_error = self.app.read(cx).storage_error.clone();
        let content = match self.tab {
            SettingsTab::General => self.general_tab(cx),
            SettingsTab::Appearance => self.appearance_tab(cx),
            SettingsTab::Feed => self.feed_tab(cx),
            SettingsTab::About => self.about_tab(cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(cx.theme().radius_lg)
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(self.header(cx))
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(15.))
                    .pt(px(15.))
                    .pb(px(12.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .when_some(storage_error, |this, error| {
                                this.child(
                                    div()
                                        .mb_3()
                                        .p_2p5()
                                        .rounded(cx.theme().radius)
                                        .bg(cx.theme().warning)
                                        .child(
                                            theme::caption(
                                                cx.theme().warning_foreground,
                                                format!(
                                                    "本地存储异常：{error}；部分更改可能未保存"
                                                ),
                                            )
                                            .text_xs(),
                                        ),
                                )
                            })
                            .child(content),
                    ),
            )
    }
}

pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::General, cx);
}

pub fn show_feed(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::Feed, cx);
}

pub fn show_about(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::About, cx);
}

fn show_tab(app: Entity<PanBanApp>, tab: SettingsTab, cx: &mut App) {
    let available = cx
        .active_display()
        .or_else(|| cx.primary_display())
        .map(|d| f32::from(d.visible_bounds().size.height) - 56.);
    let state = app.read(cx);
    let bounds = crate::window_shell::beside_main(
        state,
        size(px(WIDTH), px(fitted_height(HEIGHT, available))),
        cx,
    );
    let options = WindowOptions {
        is_resizable: true,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..crate::window_shell::panel_options("盘伴 设置", bounds, state.settings.always_on_top)
    };
    crate::window_shell::open_panel(
        app,
        panban_state::PanelKind::Settings,
        options,
        cx,
        move |app, window, cx| SettingsWindow::new(app, window, cx, tab),
    );
}

#[cfg(test)]
mod tests {
    use super::{HEIGHT, MIN_HEIGHT, SettingsTab, fitted_height, key_caps};
    use gpui_kit::AssetSource;

    #[test]
    fn settings_toolbar_icons_are_bundled() {
        for tab in SettingsTab::ALL {
            let path = tab.icon().path();
            assert!(
                crate::DesktopAssets.load(&path).unwrap().is_some(),
                "{path}"
            );
        }
    }

    #[test]
    fn hotkey_labels_keep_each_key_intact() {
        assert_eq!(key_caps("⌥⇧Space").collect::<Vec<_>>(), ["⌥", "⇧", "Space"]);
        assert_eq!(
            key_caps("Ctrl+Shift+Space").collect::<Vec<_>>(),
            ["Ctrl", "Shift", "Space"]
        );
        assert_eq!(key_caps("不可用").collect::<Vec<_>>(), ["不可用"]);
    }

    #[test]
    fn settings_tabs_have_stable_indices() {
        for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
            assert_eq!(tab.index(), index);
        }
        assert_eq!(fitted_height(HEIGHT, None), 320.0);
    }

    #[test]
    fn natural_height_respects_the_available_display() {
        assert_eq!(fitted_height(488.0, Some(360.0)), 360.0);
        assert_eq!(fitted_height(488.0, Some(200.0)), MIN_HEIGHT);
        assert_eq!(fitted_height(400.0, None), 400.0);
    }
}
