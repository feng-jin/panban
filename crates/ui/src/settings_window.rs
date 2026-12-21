//! Tabbed settings: general behavior, appearance, advanced integrations and About.

use std::{rc::Rc, time::Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon, IconName, Selectable as _, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{DataSource, Direction};
use panban_platform::cli_install::CliRegistrationState;
use tracing::{error, info};

use crate::{rows, theme};
use panban_state::{DisplayStyle, PanBanApp, REFRESH_CHOICES};

const WIDTH: f32 = 400.0;
const MIN_WIDTH: f32 = 360.0;
const MIN_HEIGHT: f32 = 240.0;
const RESIZE_SECONDS: f32 = 0.16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Advanced,
    About,
}

impl SettingsTab {
    const ALL: [Self; 4] = [Self::General, Self::Appearance, Self::Advanced, Self::About];

    fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Appearance => "外观",
            Self::Advanced => "高级",
            Self::About => "关于",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::General => "修改立即生效，并自动保存到本机",
            Self::Appearance => "显示密度、报价样式与透明度",
            Self::Advanced => "行情数据源与命令行工具",
            Self::About => "版本、更新与隐私",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Appearance => IconName::Palette,
            Self::Advanced => IconName::SquareTerminal,
            Self::About => IconName::Info,
        }
    }

    fn preferred_height(self) -> f32 {
        match self {
            Self::General => 340.0,
            Self::Appearance => 440.0,
            Self::Advanced => 256.0,
            Self::About => 296.0,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::Appearance => 1,
            Self::Advanced => 2,
            Self::About => 3,
        }
    }
}

fn fitted_height(preferred: f32, available: Option<f32>) -> f32 {
    preferred.min(available.unwrap_or(preferred).max(MIN_HEIGHT))
}

#[derive(Clone, Copy)]
struct ResizeAnimation {
    generation: u64,
    started: Instant,
    from: f32,
    to: f32,
}

pub struct SettingsWindow {
    app: Entity<PanBanApp>,
    tab: SettingsTab,
    opacity: Entity<SliderState>,
    detail_opacity: Entity<SliderState>,
    scroll: ScrollHandle,
    resize_generation: u64,
    floating: bool,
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
                    "3" => Some(SettingsTab::Advanced),
                    "4" => Some(SettingsTab::About),
                    _ => None,
                };
                if let Some(tab) = tab {
                    let _ = settings_view.update(cx, |this, cx| this.select_tab(tab, window, cx));
                    cx.stop_propagation();
                }
            }
        });

        info!("opening the settings window");
        let floating = app.read(cx).settings.always_on_top;
        if let Some(native) = crate::window_shell::adopt(window, "settings") {
            let handle = window.window_handle();
            app.update(cx, |app, _| app.attach_settings_window(native, handle));
        }
        let observe = cx.observe(&app, move |this, app, cx| {
            let floating = app.read(cx).settings.always_on_top;
            if floating != this.floating {
                this.floating = floating;
                app.update(cx, |app, _| app.apply_settings_window_level());
            }
            cx.notify();
        });
        Self {
            app,
            tab: initial_tab,
            opacity,
            detail_opacity,
            scroll: ScrollHandle::new(),
            resize_generation: 0,
            floating,
            _observe: observe,
            _subscriptions: vec![subscription, detail_subscription, keys],
        }
    }

    fn select_tab(&mut self, tab: SettingsTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.scroll.scroll_to_top_of_item(0);
        self.resize_generation = self.resize_generation.wrapping_add(1);
        let available = window
            .display(cx)
            .map(|display| f32::from(display.visible_bounds().size.height) - 56.0);
        let to = fitted_height(tab.preferred_height(), available);
        let from = f32::from(window.bounds().size.height);
        if (from - to).abs() >= 0.5 {
            Self::animate_resize(
                cx.weak_entity(),
                ResizeAnimation {
                    generation: self.resize_generation,
                    started: Instant::now(),
                    from,
                    to,
                },
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn animate_resize(
        view: WeakEntity<Self>,
        animation: ResizeAnimation,
        window: &mut Window,
        _cx: &mut App,
    ) {
        window.on_next_frame(move |window, cx| {
            let current = view
                .update(cx, |this, _| this.resize_generation == animation.generation)
                .unwrap_or(false);
            if !current {
                return;
            }
            let progress =
                (animation.started.elapsed().as_secs_f32() / RESIZE_SECONDS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            let height = animation.from + (animation.to - animation.from) * eased;
            let width = window.bounds().size.width;
            window.resize(size(width, px(height)));
            if progress < 1.0 {
                window.refresh();
                Self::animate_resize(view, animation, window, cx);
            } else {
                window.on_next_frame(|window, _| window.refresh());
            }
        });
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let close_app = self.app.clone();
        div()
            .h(px(52.0))
            .pl_4()
            .pr_2p5()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("settings-titlebar")
                    .w(px(40.0))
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
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(self.tabs(cx))
            .child(div().w(px(40.0)).flex().justify_end().child(
                theme::close_button("settings-close").on_click(move |_, window, cx| {
                    crate::window_shell::close_later_and_refocus(window, close_app.clone(), cx)
                }),
            ))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .children(SettingsTab::ALL.map(|tab| {
                let selected = self.tab == tab;
                let color = if selected {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                };
                Button::new(SharedString::from(format!("settings-tab-{}", tab.index())))
                    .ghost()
                    .small()
                    .w(px(56.0))
                    .h(px(36.0))
                    .p_0()
                    .rounded(cx.theme().radius)
                    .selected(selected)
                    .accessibility_label(tab.label())
                    .text_color(color)
                    .bg(if selected {
                        cx.theme().accent
                    } else {
                        transparent_black()
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select_tab(tab, window, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_0p5()
                            .child(Icon::new(tab.icon()).size_3p5())
                            .child(theme::caption(color, tab.label()).text_xs()),
                    )
            }))
    }

    fn page_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let reset = match self.tab {
            SettingsTab::General => Some(
                Button::new("settings-reset-general")
                    .ghost()
                    .xsmall()
                    .label("恢复默认")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.reset_general_settings(cx));
                    })),
            ),
            SettingsTab::Appearance => Some(
                Button::new("settings-reset-appearance")
                    .ghost()
                    .xsmall()
                    .label("恢复默认")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.app
                            .update(cx, |app, cx| app.reset_appearance_settings(cx));
                        this.opacity
                            .update(cx, |state, cx| state.set_value(1.0, window, cx));
                        this.detail_opacity
                            .update(cx, |state, cx| state.set_value(1.0, window, cx));
                    })),
            ),
            SettingsTab::Advanced => Some(
                Button::new("settings-reset-source")
                    .ghost()
                    .xsmall()
                    .label("默认数据源")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.set_data_source(DataSource::Sina, cx));
                    })),
            ),
            SettingsTab::About => None,
        };
        div()
            .h(px(32.0))
            .px_4()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div().flex_1().min_w(px(0.0)).child(
                    theme::caption(cx.theme().muted_foreground, self.tab.description())
                        .text_xs()
                        .truncate(),
                ),
            )
            .when_some(reset, |this, button| this.child(button))
    }

    fn card(cx: &App, children: Vec<AnyElement>) -> Div {
        let border = cx.theme().border;
        div()
            .w_full()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(border)
            .bg(cx.theme().muted)
            .px_3p5()
            .children(children.into_iter().enumerate().map(|(index, child)| {
                div()
                    .w_full()
                    .when(index > 0, |this| this.border_t_1().border_color(border))
                    .child(child)
            }))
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
            .gap_1p5()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::text(label).text_sm())
                    .child(theme::mono(percent, cx.theme().muted_foreground).text_xs()),
            )
            .child(Slider::new(state).accessibility_label(label).w_full())
    }

    fn chips<T: Copy + 'static>(
        &self,
        id: &'static str,
        choices: Vec<(T, &'static str, String, bool)>,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> ButtonGroup {
        let pick = Rc::new(pick);
        let selected_bg = cx.theme().primary;
        let selected_fg = cx.theme().primary_foreground;
        let normal_fg = cx.theme().muted_foreground;
        let buttons = choices
            .into_iter()
            .map(|(value, id, label, selected)| {
                let pick = pick.clone();
                Button::new(id)
                    .label(label)
                    .selected(selected)
                    .bg(if selected {
                        selected_bg
                    } else {
                        transparent_black()
                    })
                    .text_color(if selected { selected_fg } else { normal_fg })
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, value, cx)))
            })
            .collect::<Vec<_>>();
        ButtonGroup::new(id)
            .ghost()
            .small()
            .compact()
            .p_0p5()
            .rounded(cx.theme().radius)
            .bg(cx.theme().secondary)
            .children(buttons)
    }

    fn general_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let autostart_error = app.autostart_error.clone();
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
        let window_card = Self::card(
            cx,
            vec![
                theme::setting_row(
                    cx,
                    "始终置顶",
                    "浮在其他窗口之上",
                    Switch::new("settings-top")
                        .accessibility_label("始终置顶")
                        .checked(settings.always_on_top)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.app
                                .update(cx, |app, cx| app.set_always_on_top(*checked, cx));
                        })),
                )
                .into_any_element(),
                theme::setting_row(
                    cx,
                    "点击穿透",
                    "鼠标点击落到下层应用",
                    Switch::new("settings-passthrough")
                        .accessibility_label("点击穿透")
                        .checked(settings.passthrough)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.app
                                .update(cx, |app, cx| app.set_passthrough(*checked, cx));
                        })),
                )
                .into_any_element(),
                theme::setting_row(
                    cx,
                    "开机自动启动",
                    "登录后自动打开盘伴",
                    Switch::new("settings-autostart")
                        .accessibility_label("开机自动启动")
                        .checked(settings.launch_at_login)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.app
                                .update(cx, |app, cx| app.set_launch_at_login(*checked, cx));
                        })),
                )
                .into_any_element(),
            ],
        );
        let refresh_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .py_2p5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(theme::text("刷新频率").text_sm())
                    .child(
                        theme::caption(cx.theme().muted_foreground, "隐藏时降到 15 秒").text_xs(),
                    ),
            )
            .child(refresh_chips)
            .into_any_element();
        let hotkey_row = theme::setting_row(
            cx,
            "显示 / 隐藏悬浮窗",
            hotkey_error
                .clone()
                .unwrap_or_else(|| "也可用于恢复穿透后的交互".into()),
            Kbd::label(hotkey),
        )
        .into_any_element();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(window_card)
                    .when_some(autostart_error, |this, error| {
                        this.child(theme::caption(cx.theme().warning_foreground, error).text_xs())
                    }),
            )
            .child(Self::card(cx, vec![refresh_row, hotkey_row]))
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
        let preview_text = rows::RowText::from_layout(&crate::metrics::MainLayout::STANDARD);
        let preview = div()
            .id("settings-style-preview")
            .p_2p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_between()
            .child(rows::identity(
                cx,
                "贵州茅台",
                "600519",
                Some("沪A"),
                preview_text,
            ))
            .child(rows::values(
                cx,
                "1494.26",
                "+1.03%",
                Direction::Up,
                settings.display_style,
                preview_text,
            ));
        let style_card = div()
            .w_full()
            .p_3()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .flex()
            .flex_col()
            .gap_3()
            .child(preview)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::text("显示风格").text_sm())
                    .child(style_chips),
            )
            .child(
                theme::caption(
                    cx.theme().muted_foreground,
                    "低调：价格不染色；极简：报价只靠正负号",
                )
                .text_xs(),
            );
        let behavior_card = Self::card(
            cx,
            vec![
                theme::setting_row(
                    cx,
                    "紧凑悬浮窗",
                    "更小的窗口与行高，隐藏板块标签",
                    Switch::new("settings-compact")
                        .accessibility_label("紧凑悬浮窗")
                        .checked(settings.compact)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.app.update(cx, |app, cx| app.set_compact(*checked, cx));
                        })),
                )
                .into_any_element(),
                theme::setting_row(
                    cx,
                    "锁定位置",
                    "拖动悬浮窗顶部不再移动窗口",
                    Switch::new("settings-locked")
                        .accessibility_label("锁定位置")
                        .checked(settings.locked)
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.app.update(cx, |app, cx| app.set_locked(*checked, cx));
                        })),
                )
                .into_any_element(),
            ],
        );
        let opacity_card = Self::card(
            cx,
            vec![
                self.slider_row(
                    cx,
                    "悬浮窗不透明度",
                    format!("{:.0}%", settings.opacity * 100.0),
                    &self.opacity,
                )
                .into_any_element(),
                self.slider_row(
                    cx,
                    "详情窗不透明度",
                    format!("{:.0}%", detail_opacity * 100.0),
                    &self.detail_opacity,
                )
                .into_any_element(),
            ],
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(style_card)
            .child(behavior_card)
            .child(opacity_card)
            .into_any_element()
    }

    fn advanced_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let cli_registration = app.cli_registration.clone();
        let cli_message = app.cli_message.clone();
        let data_source = app.data_source;
        let source_error = app.source_error.clone();
        let mock_mode = app.is_mock();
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
        let source_card = div()
            .w_full()
            .p_3()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(theme::text("行情数据源").text_sm())
                    .child(source_chips),
            )
            .child(theme::caption(cx.theme().muted_foreground, data_source.note()).text_xs())
            .when_some(source_error, |this, error| {
                this.child(theme::caption(cx.theme().warning_foreground, error).text_xs())
            });
        let cli_row = theme::setting_row(
            cx,
            "panban CLI",
            cli_description,
            Button::new("settings-cli")
                .label(cli_action)
                .xsmall()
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
            .flex()
            .flex_col()
            .gap_3()
            .child(source_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Self::card(cx, vec![cli_row]))
                    .when_some(cli_message, |this, message| {
                        this.child(theme::caption(cx.theme().muted_foreground, message).text_xs())
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(theme::text("本地数据").text_xs())
                    .child(
                        theme::caption(
                            cx.theme().muted_foreground,
                            "无需账号；自选股和设置只保存在本机，Desktop 与 CLI 使用同一份数据。",
                        )
                        .text_xs(),
                    ),
            )
            .into_any_element()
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
            panban_state::UpdateStatus::Idle => (
                "下载验签后在应用内完成更新".into(),
                cx.theme().muted_foreground,
            ),
            panban_state::UpdateStatus::Checking => ("检查中…".into(), cx.theme().muted_foreground),
            panban_state::UpdateStatus::UpToDate => {
                ("已是最新".into(), cx.theme().muted_foreground)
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
        let brand = div()
            .w_full()
            .p_3p5()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        theme::text("盘伴 PanBan")
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        theme::caption(
                            cx.theme().muted_foreground,
                            "给 A 股上班族的桌面悬浮盯盘工具",
                        )
                        .text_xs(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        theme::mono(
                            format!("v{} · MIT", env!("CARGO_PKG_VERSION")),
                            cx.theme().muted_foreground,
                        )
                        .text_xs(),
                    )
                    .child(
                        Button::new("settings-feedback")
                            .ghost()
                            .xsmall()
                            .label("反馈问题")
                            .on_click(|_, _, cx| {
                                cx.open_url("https://github.com/feng-jin/panban/issues")
                            }),
                    ),
            );
        let update_row = theme::setting_row(
            cx,
            "应用更新",
            update_text,
            Button::new("check-updates")
                .label(update_action)
                .xsmall()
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
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(brand)
            .child(Self::card(cx, vec![update_row]))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(theme::text("隐私与行情").text_xs())
                    .child(
                        theme::caption(
                            cx.theme().muted_foreground,
                            "自选股与设置仅保存在本机。查询行情时，会向所选数据源发送相关股票代码或搜索词。行情可能存在延迟、缺失或错误，实际交易请以券商为准。",
                        )
                        .text_xs(),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let storage_error = self.app.read(cx).storage_error.clone();
        let content = match self.tab {
            SettingsTab::General => self.general_tab(cx),
            SettingsTab::Appearance => self.appearance_tab(cx),
            SettingsTab::Advanced => self.advanced_tab(cx),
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
            .child(self.page_header(cx))
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_4()
                    .pb_3()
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
            .with_animation(
                "settings-panel-enter",
                Animation::new(crate::window_shell::PANEL_ENTER).with_easing(ease_out_quint()),
                |panel, delta| panel.opacity(delta),
            )
    }
}

pub fn show(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::General, cx);
}

/// Used by the floating window's "行情设置" action: the data source lives on
/// the Advanced page.
pub fn show_advanced(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::Advanced, cx);
}

/// Used by the tray's "检查更新…" action: update progress renders on About.
pub fn show_about(app: Entity<PanBanApp>, cx: &mut App) {
    show_tab(app, SettingsTab::About, cx);
}

fn show_tab(app: Entity<PanBanApp>, tab: SettingsTab, cx: &mut App) {
    if let Some(handle) = app.read(cx).settings_window() {
        if let Some(typed) = handle.downcast::<SettingsWindow>()
            && typed
                .update(cx, |this, window, cx| {
                    this.select_tab(tab, window, cx);
                    crate::window_shell::present(window, cx);
                })
                .is_ok()
        {
            return;
        }
        if handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
        {
            return;
        }
        app.update(cx, |app, _| app.release_closed_window(handle.window_id()));
    }

    let available_height = cx
        .primary_display()
        .map(|display| f32::from(display.visible_bounds().size.height) - 56.0);
    let height = fitted_height(tab.preferred_height(), available_height);
    let bounds = Bounds::centered(None, size(px(WIDTH), px(height)), cx);
    let floating = app.read(cx).settings.always_on_top;
    let options = WindowOptions {
        is_resizable: true,
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        ..crate::window_shell::panel_options("盘伴 设置", bounds, floating)
    };

    cx.activate(true);
    let app_for_window = app.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SettingsWindow::new(app_for_window, window, cx, tab))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok((handle, _view)) => {
            let _ = handle.update(cx, |_, window, cx| crate::window_shell::present(window, cx));
        }
        Err(error) => error!(%error, "failed to open the settings window"),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{MIN_HEIGHT, SettingsTab, fitted_height};

    #[test]
    fn settings_tabs_have_stable_indices_and_natural_heights() {
        for (index, tab) in SettingsTab::ALL.into_iter().enumerate() {
            assert_eq!(tab.index(), index);
            assert!(tab.preferred_height() >= MIN_HEIGHT);
        }
    }

    #[test]
    fn natural_height_respects_the_available_display() {
        assert_eq!(fitted_height(488.0, Some(360.0)), 360.0);
        assert_eq!(fitted_height(488.0, Some(200.0)), MIN_HEIGHT);
        assert_eq!(fitted_height(400.0, None), 400.0);
    }
}
