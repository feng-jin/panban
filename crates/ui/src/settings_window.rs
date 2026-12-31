//! Tabbed settings: general behavior, appearance, quotes and About.

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{DataSource, Direction};
use panban_platform::cli_install::CliRegistrationState;

use crate::{metrics::MainLayout, rows::QuoteRow, theme};
use panban_state::{AppSettings, DisplayStyle, Frame, PanBanApp, REFRESH_CHOICES};

const WIDTH: f32 = 400.0;
const MIN_WIDTH: f32 = 360.0;
const MIN_HEIGHT: f32 = 240.0;
const HEIGHT: f32 = 320.0;
const CLI_EXPANDED_HEIGHT: f32 = 380.0;
const SCREEN_MARGIN: f32 = 12.0;
const SIZE_EPSILON: f32 = 2.0;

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

    fn page(self) -> panban_state::SettingsPage {
        match self {
            Self::General => panban_state::SettingsPage::General,
            Self::Appearance => panban_state::SettingsPage::Appearance,
            Self::Feed => panban_state::SettingsPage::Feed,
            Self::About => panban_state::SettingsPage::About,
        }
    }

    fn from_page(page: panban_state::SettingsPage) -> Self {
        match page {
            panban_state::SettingsPage::General => Self::General,
            panban_state::SettingsPage::Appearance => Self::Appearance,
            panban_state::SettingsPage::Feed => Self::Feed,
            panban_state::SettingsPage::About => Self::About,
        }
    }
}

fn fitted_height(preferred: f32, available: Option<f32>) -> f32 {
    preferred.min(available.unwrap_or(preferred).max(MIN_HEIGHT))
}

fn remaining_display_height(frame: Bounds<Pixels>, displays: &[Bounds<Pixels>]) -> Option<f32> {
    let center = frame.center();
    let display = displays
        .iter()
        .find(|display| display.contains(&center))
        .or_else(|| displays.first())?;
    Some(f32::from(display.bottom() - frame.origin.y) - SCREEN_MARGIN)
}

fn cli_expansion_height(current: f32, available: Option<f32>) -> f32 {
    fitted_height(CLI_EXPANDED_HEIGHT, available).max(current)
}

fn cli_collapse_height(
    current: f32,
    restore: Option<f32>,
    applied: Option<f32>,
    available: Option<f32>,
) -> Option<f32> {
    let (restore, applied) = (restore?, applied?);
    ((current - applied).abs() <= SIZE_EPSILON).then(|| fitted_height(restore, available))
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
    cli_restore_height: Option<Pixels>,
    cli_applied_height: Option<Pixels>,
    stamp: SettingsStamp,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

#[derive(PartialEq)]
struct SettingsStamp {
    settings: AppSettings,
    detail_opacity: f32,
    hotkey_label: String,
    hotkey_error: Option<String>,
    autostart_error: Option<String>,
    tray_error: Option<String>,
    storage_error: Option<String>,
}

impl SettingsStamp {
    fn from_app(app: &PanBanApp) -> Self {
        Self {
            settings: app.settings.clone(),
            detail_opacity: app.detail_opacity,
            hotkey_label: app.hotkey_label.clone(),
            hotkey_error: app.hotkey_error.clone(),
            autostart_error: app.autostart_error.clone(),
            tray_error: app.tray_error.clone(),
            storage_error: app.storage_error.clone(),
        }
    }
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
                close_app.update(cx, |app, _| {
                    app.persist_settings_frame(Frame::from_bounds(window.bounds()))
                });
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

        let observe = cx.observe(&app, |this, app, cx| {
            let state = app.read(cx);
            let requested = SettingsTab::from_page(state.settings_page);
            let mut changed = false;
            if this.tab != requested {
                this.tab = requested;
                this.scroll.set_offset(point(px(0.), px(0.)));
                changed = true;
            }
            let stamp = SettingsStamp::from_app(state);
            if this.tab == SettingsTab::Feed
                || this.tab == SettingsTab::About
                || stamp != this.stamp
            {
                this.stamp = stamp;
                changed = true;
            }
            if changed {
                cx.notify();
            }
        });
        let stamp = SettingsStamp::from_app(app.read(cx));
        let bounds_app = app.clone();
        let observe_bounds = cx.observe_window_bounds(window, move |_this, window, cx| {
            let frame = Frame::from_bounds(window.bounds());
            bounds_app.update(cx, |app, cx| app.record_settings_frame(frame, cx));
        });
        Self {
            app,
            tab: initial_tab,
            opacity,
            detail_opacity,
            scroll: ScrollHandle::new(),
            cli_expanded: false,
            cli_restore_height: None,
            cli_applied_height: None,
            stamp,
            _observe: observe,
            _subscriptions: vec![subscription, detail_subscription, keys, observe_bounds],
        }
    }

    fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.app.update(cx, |app, _| app.settings_page = tab.page());
        // Reset the viewport including the top inset, even on short displays.
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn available_height(window: &Window, cx: &App) -> Option<f32> {
        let displays = cx
            .displays()
            .iter()
            .map(|display| display.visible_bounds())
            .collect::<Vec<_>>();
        remaining_display_height(window.bounds(), &displays)
    }

    fn resize_to_height(window: &mut Window, height: f32) {
        if (f32::from(window.viewport_size().height) - height).abs() > 0.5 {
            window.resize(size(window.viewport_size().width, px(height)));
        }
    }

    fn toggle_cli(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cli_expanded = !self.cli_expanded;
        let current = f32::from(window.viewport_size().height);
        let available = Self::available_height(window, cx);
        if self.cli_expanded {
            self.cli_restore_height = Some(px(current));
            let target = cli_expansion_height(current, available);
            self.cli_applied_height = Some(px(target));
            Self::resize_to_height(window, target);
        } else {
            let restore = self.cli_restore_height.take().map(f32::from);
            let applied = self.cli_applied_height.take().map(f32::from);
            if let Some(target) = cli_collapse_height(current, restore, applied, available) {
                Self::resize_to_height(window, target);
            }
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = SettingsTab::ALL.map(|tab| {
            let color = if self.tab == tab {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground
            };
            Tab::new()
                .aria_label(tab.label())
                .w(px(58.))
                .h(px(32.))
                .rounded(cx.theme().radius)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .child(Icon::new(tab.icon()).size(px(14.)).text_color(color))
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
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                TabBar::new("settings-tabs")
                    .segmented()
                    .rounded(cx.theme().radius)
                    .selected_index(self.tab.index())
                    .on_click(cx.listener(|this, index, _, cx| {
                        this.select_tab(SettingsTab::ALL[*index], cx)
                    }))
                    .children(tabs),
            )
            .child(div().flex_1().flex().justify_end().child(
                theme::close_button("settings-close").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.app.update(cx, |app, _| {
                            app.persist_settings_frame(Frame::from_bounds(window.bounds()))
                        });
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
            .child(theme::text(label).text_size(px(13.)))
            .child(control)
            .into_any_element()
    }

    fn toggle(
        label: &'static str,
        checked: bool,
        disabled: bool,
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
                .disabled(disabled)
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
                        .text_size(px(11.))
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
            .label("恢复本页默认")
            .text_color(cx.theme().primary)
    }

    fn slider(
        cx: &App,
        label: &'static str,
        value: f32,
        state: &Entity<SliderState>,
        disabled: bool,
    ) -> AnyElement {
        Self::row(
            label,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Slider::new(state)
                        .accessibility_label(label)
                        .disabled(disabled)
                        .w(px(137.)),
                )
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
        disabled: bool,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> TabBar {
        let values = choices
            .iter()
            .map(|(value, _, _, _)| *value)
            .collect::<Vec<_>>();
        let selected = choices
            .iter()
            .position(|(_, _, _, selected)| *selected)
            .unwrap_or(0);
        TabBar::new(id)
            .segmented()
            .small()
            .selected_index(selected)
            .on_click(cx.listener(move |this, index, _, cx| {
                if !disabled && let Some(value) = values.get(*index) {
                    pick(this, *value, cx);
                }
            }))
            .children(
                choices
                    .into_iter()
                    .map(|(_, _, label, _)| Tab::new().label(label)),
            )
    }

    fn general_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let read_only = app.desktop_read_only();
        let settings = app.settings.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let autostart_error = app.autostart_error.clone();
        let tray_error = app.tray_error.clone();
        let hotkey = if hotkey_error.is_some() {
            "不可用".to_owned()
        } else {
            hotkey
        };
        let (color, note) = if let Some(error) = autostart_error.or(hotkey_error).or(tray_error) {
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
                read_only,
                PanBanApp::set_always_on_top,
                cx,
            ),
            Self::toggle(
                "锁定位置",
                settings.locked,
                read_only,
                PanBanApp::set_locked,
                cx,
            ),
            Self::toggle(
                "鼠标穿透",
                settings.passthrough,
                read_only,
                PanBanApp::set_passthrough,
                cx,
            ),
        ];
        let startup = [
            Self::toggle(
                "登录后启动",
                settings.launch_at_login,
                read_only,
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
                Self::reset_button(cx)
                    .disabled(read_only)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app
                            .update(cx, |app, cx| app.reset_general_settings(cx))
                    })),
            ))
            .into_any_element()
    }

    fn appearance_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let read_only = app.desktop_read_only();
        let settings = app.settings.clone();
        let detail_opacity = app.detail_opacity;
        let preview_layout = MainLayout::for_compact(settings.compact);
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
            read_only,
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
            read_only,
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
            .child(theme::caption(cx.theme().muted_foreground, "样式预览").text_size(px(11.)))
            .child(
                div()
                    .w(px(preview_layout.width - 2. * preview_layout.body_side))
                    .child(sample.render("600519", preview_layout, settings.display_style, cx)),
            );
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
                    Self::slider(
                        cx,
                        "悬浮窗不透明度",
                        settings.opacity,
                        &self.opacity,
                        read_only,
                    ),
                    Self::slider(
                        cx,
                        "详情窗不透明度",
                        detail_opacity,
                        &self.detail_opacity,
                        read_only,
                    ),
                ],
            ))
            .child(Self::footer(
                cx.theme().muted_foreground,
                description,
                Self::reset_button(cx)
                    .disabled(read_only)
                    .on_click(cx.listener(|this, _, window, cx| {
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
        let data_source = app.data_source();
        let mock_mode = app.is_mock();
        let error = app
            .connection_error()
            .map(str::to_owned)
            .or_else(|| app.source_error.clone());
        let status = app.feed_summary();
        let refreshed = format!("{} · {}", status, app.last_update_label());
        let mut refresh_choices: Vec<(u64, &'static str, String, bool)> = REFRESH_CHOICES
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
            .collect();
        if !REFRESH_CHOICES.contains(&settings.refresh_secs) {
            refresh_choices.push((
                settings.refresh_secs,
                "refresh-current",
                format!("{} 秒", settings.refresh_secs),
                true,
            ));
        }
        let refresh_chips = self.chips(
            "refresh-options",
            refresh_choices,
            false,
            |this, secs, cx| {
                this.app
                    .update(cx, |app, cx| app.set_refresh_secs(secs, cx));
            },
            cx,
        );

        let muted = cx.theme().muted_foreground;
        let sources = [DataSource::Sina, DataSource::Eastmoney];
        let providers = RadioGroup::vertical("data-source")
            .w_full()
            .gap_2()
            .selected_index(Some(
                sources
                    .iter()
                    .position(|source| *source == data_source)
                    .unwrap_or(0),
            ))
            .disabled(mock_mode)
            .on_change(cx.listener(move |this, index, _, cx| {
                this.app
                    .update(cx, |app, cx| app.set_data_source(sources[*index], cx));
            }))
            .children(sources.map(|source| {
                let current = data_source == source;
                Radio::new(source.id())
                    .small()
                    .w_full()
                    .min_h(px(56.))
                    .px(px(10.))
                    .py_2()
                    .items_center()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(if current {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .bg(if current {
                        cx.theme().accent
                    } else {
                        cx.theme().muted
                    })
                    .accessibility_label(source.label())
                    .child(theme::text(source.label()).text_size(px(13.)).text_color(
                        if mock_mode {
                            muted
                        } else {
                            cx.theme().foreground
                        },
                    ))
                    .child(
                        theme::caption(muted, source.note())
                            .text_size(px(11.))
                            .line_height(px(15.)),
                    )
            }));
        let feed_note = if mock_mode {
            "模拟模式下数据源不可切换 · 收起后刷新至少 15 秒"
        } else {
            "收起后刷新间隔至少 15 秒。数据源和频率与命令行共用。"
        };
        Self::page()
            .child(Self::group(cx, [Self::row("刷新频率", refresh_chips)]))
            .child(providers)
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
                this.child(theme::caption(cx.theme().warning_foreground, error).text_size(px(11.)))
            })
            .child(
                theme::caption(muted, feed_note)
                    .text_size(px(11.))
                    .line_height(px(15.)),
            )
            .into_any_element()
    }

    fn cli_details(&self, cx: &mut Context<Self>) -> Div {
        let app = self.app.read(cx);
        let cli_registration = app.cli_registration.clone();
        let cli_message = app.cli_message.clone();
        let cli_error = app.cli_error.clone();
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
            .when_some(cli_error, |this, error| {
                this.child(theme::caption(cx.theme().warning_foreground, error).text_size(px(11.)))
            })
    }

    fn about_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let update_busy = app.update.is_busy();
        let update_action = match &app.update {
            panban_state::UpdateStatus::Available { .. } => "下载并更新",
            panban_state::UpdateStatus::ReadyToRestart { .. } => "重启并更新",
            panban_state::UpdateStatus::Blocked { .. } => "重试更新",
            panban_state::UpdateStatus::Checking => "检查中…",
            panban_state::UpdateStatus::Downloading { .. } => "下载中…",
            panban_state::UpdateStatus::Restarting { .. } => "正在重启…",
            _ => "检查更新",
        };
        let (update_text, update_color) = match &app.update {
            panban_state::UpdateStatus::Idle => ("检查可用版本".into(), cx.theme().foreground),
            panban_state::UpdateStatus::Checking => ("检查中…".into(), cx.theme().muted_foreground),
            panban_state::UpdateStatus::UpToDate => ("已是最新".into(), cx.theme().foreground),
            panban_state::UpdateStatus::Available { version, .. } => {
                (format!("{version} 可用"), cx.theme().primary)
            }
            panban_state::UpdateStatus::Downloading { version } => {
                (format!("正在准备 {version}…"), cx.theme().muted_foreground)
            }
            panban_state::UpdateStatus::ReadyToRestart { version } => (
                format!("{version} 已就绪，重启完成更新"),
                cx.theme().primary,
            ),
            panban_state::UpdateStatus::Blocked { message, .. } => {
                (message.clone(), cx.theme().warning_foreground)
            }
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
        let brand = div()
            .id("brand")
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(48.))
            .child(img("panban-icon.png").size(px(30.)).rounded(px(7.)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(theme::text("盘伴 PanBan").text_size(px(13.)))
                    .child(
                        theme::caption(muted, "轻量桌面盯盘")
                            .text_size(px(11.))
                            .truncate(),
                    ),
            )
            .child(
                theme::caption(muted, format!("v{} · MIT", env!("CARGO_PKG_VERSION")))
                    .text_size(px(11.)),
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
                .loading(update_busy)
                .text_color(update_color)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, |app, cx| match &app.update {
                        panban_state::UpdateStatus::Available { .. } => app.download_and_stage(cx),
                        panban_state::UpdateStatus::ReadyToRestart { .. }
                        | panban_state::UpdateStatus::Blocked { .. } => {
                            app.relaunch_after_update(cx)
                        }
                        _ => app.check_updates(cx),
                    });
                })),
        )
        .into_any_element();
        // The signed manifest carries release notes; show them so an update is
        // a choice with context instead of a bare version number.
        let update_notes = match &app.update {
            panban_state::UpdateStatus::Available { notes, .. } if !notes.trim().is_empty() => {
                Some(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .child(
                            theme::caption(muted, notes.trim().to_owned())
                                .text_size(px(11.))
                                .line_height(px(16.)),
                        )
                        .into_any_element(),
                )
            }
            _ => None,
        };
        let advanced = Button::new("toggle-cli")
            .ghost()
            .small()
            .compact()
            .toggled(self.cli_expanded)
            .text_color(cx.theme().primary)
            .icon(if self.cli_expanded {
                IconName::ChevronUp
            } else {
                IconName::ChevronDown
            })
            .label(if self.cli_expanded {
                "收起命令行工具"
            } else {
                "命令行工具"
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_cli(window, cx);
            }));
        let privacy = theme::caption(
            muted,
            concat!(
                "自选和设置保存在本机。查询时会向所选数据源发送股票代码或搜索词。",
                "行情可能延迟或缺失。"
            ),
        )
        .text_size(px(11.))
        .line_height(px(15.));
        let details = self.cli_details(cx);
        let mut about_rows = vec![brand.into_any_element(), update_row];
        if let Some(notes) = update_notes {
            about_rows.push(notes);
        }
        about_rows.push(help);
        Self::page()
            .child(Self::group(cx, about_rows))
            .child(
                Collapsible::new()
                    .motion_id("settings-cli-details")
                    .open(self.cli_expanded)
                    .gap(px(12.))
                    .child(Self::footer(muted, "高级", advanced))
                    .content(Self::group(cx, [details.into_any_element()])),
            )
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
            .rounded(cx.theme().window_radius)
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(self.header(cx))
            .border_1()
            .border_color(cx.theme().border)
            .when_some(storage_error, |this, error| {
                this.child(
                    div().flex_shrink_0().px(px(15.)).pt(px(12.)).child(
                        div()
                            .p_2p5()
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().warning)
                            .child(
                                theme::caption(
                                    cx.theme().warning_foreground,
                                    format!("本地存储异常：{error}；部分更改可能未保存"),
                                )
                                .text_size(px(11.)),
                            ),
                    ),
                )
            })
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
                    .child(div().w_full().flex().flex_col().child(
                        div().w_full().child(content).with_animation(
                            ("settings-page", self.tab.index()),
                            Animation::new(cx.theme().motion_tokens().duration_fast),
                            |page, progress| page.opacity(progress),
                        ),
                    )),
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
    app.update(cx, |app, cx| {
        app.settings_page = tab.page();
        cx.notify();
    });
    if let Some(handle) = app.read(cx).settings_window()
        && handle
            .update(cx, |_, window, cx| crate::window_shell::present(window, cx))
            .is_ok()
    {
        return;
    }
    let available = cx
        .active_display()
        .or_else(|| cx.primary_display())
        .map(|d| f32::from(d.visible_bounds().size.height) - 56.);
    let state = app.read(cx);
    let requested = state
        .stored_settings_window
        .map(|frame| size(px(frame.width as f32), px(frame.height as f32)))
        .filter(|size| size.width >= px(MIN_WIDTH) && size.height >= px(MIN_HEIGHT))
        .unwrap_or_else(|| size(px(WIDTH), px(fitted_height(HEIGHT, available))));
    let desired = crate::window_shell::fit_panel_size(state, requested, cx);
    let displays: Vec<_> = cx
        .displays()
        .iter()
        .map(|display| display.visible_bounds())
        .collect();
    let bounds = state
        .stored_settings_window
        .filter(|frame| {
            panban_state::frame_is_reachable(frame, &displays, MIN_WIDTH as u32, MIN_HEIGHT as u32)
        })
        .map(|frame| Bounds::new(point(px(frame.x as f32), px(frame.y as f32)), desired))
        .unwrap_or_else(|| crate::window_shell::beside_main(state, desired, cx));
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
    use super::{
        HEIGHT, MIN_HEIGHT, SettingsTab, cli_collapse_height, cli_expansion_height, fitted_height,
        key_caps, remaining_display_height,
    };
    use gpui_kit::{AssetSource, Bounds, point, px, size};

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
    fn about_brand_icon_is_bundled() {
        assert!(
            crate::DesktopAssets
                .load("panban-icon.png")
                .unwrap()
                .is_some()
        );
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

    #[test]
    fn cli_growth_is_bounded_and_never_shrinks_a_larger_user_window() {
        assert_eq!(cli_expansion_height(320.0, None), 380.0);
        assert_eq!(cli_expansion_height(420.0, None), 420.0);
        assert_eq!(cli_expansion_height(240.0, Some(300.0)), 300.0);
        assert_eq!(cli_expansion_height(320.0, Some(300.0)), 320.0);
    }

    #[test]
    fn cli_collapse_only_restores_an_automatically_resized_window() {
        assert_eq!(
            cli_collapse_height(380.0, Some(320.0), Some(380.0), None),
            Some(320.0)
        );
        assert_eq!(
            cli_collapse_height(440.0, Some(320.0), Some(380.0), None),
            None
        );
        assert_eq!(
            cli_collapse_height(380.0, Some(320.0), Some(380.0), Some(300.0)),
            Some(300.0)
        );
    }

    #[test]
    fn display_space_is_measured_from_the_current_window_origin() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
        let frame = Bounds::new(point(px(100.), px(700.)), size(px(400.), px(320.)));
        assert_eq!(remaining_display_height(frame, &[display]), Some(188.0));
    }
}
