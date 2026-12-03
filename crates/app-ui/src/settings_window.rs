//! Settings window: the few global switches PanBan exposes.

use gpui_kit::component::Sizable;
use gpui_kit::component::button::Button;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::*;
use gpui_kit::*;
use panban_core::{DataSource, FeedStatus};
use panban_platform::{NativeWindow, WindowController};

use crate::app::PanBanApp;
use crate::theme;

const WIDTH: f32 = 340.0;
const HEIGHT: f32 = 506.0;

pub struct SettingsWindow {
    /// True while the header is being dragged.
    title_drag: bool,
    app: Entity<PanBanApp>,
    opacity: Entity<SliderState>,
    detail_opacity: Entity<SliderState>,
    _observe: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(app: Entity<PanBanApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (opacity_value, detail_opacity_value) = {
            let state = app.read(cx);
            (state.settings.opacity, state.detail_opacity)
        };
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(0.6)
                .max(1.0)
                .step(0.01)
                .default_value(opacity_value)
        });
        let subscription = cx.subscribe(&opacity, |this, _state, event: &SliderEvent, cx| {
            let value = match event {
                SliderEvent::Change(value) | SliderEvent::Release(value) => value.start(),
            };
            this.app.update(cx, |app, cx| app.set_opacity(value, cx));
        });

        let detail_opacity = cx.new(|_| {
            SliderState::new()
                .min(0.3)
                .max(1.0)
                .step(0.01)
                .default_value(detail_opacity_value)
        });
        let detail_subscription =
            cx.subscribe(&detail_opacity, |this, _state, event: &SliderEvent, cx| {
                let value = match event {
                    SliderEvent::Change(value) | SliderEvent::Release(value) => value.start(),
                };
                this.app
                    .update(cx, |app, cx| app.set_detail_opacity(value, cx));
            });

        if let Ok(native) = NativeWindow::new(&*window) {
            let _ = native.make_frameless();
            let _ = native.set_corner_radius(f64::from(theme::RADIUS_PANEL));
        }

        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            title_drag: false,
            opacity,
            detail_opacity,
            _observe: observe,
            _subscriptions: vec![subscription, detail_subscription],
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = cx;
        div()
            .h(px(40.0))
            .pl(px(14.0))
            .pr(px(8.0))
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
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            // macOS has a native window drag; the manual path is
                            // only needed where GPUI has no implementation.
                            #[cfg(target_os = "macos")]
                            {
                                let _ = (this, cx);
                                window.start_window_move();
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                this.title_drag = true;
                                if let Ok(native) = NativeWindow::new(&*window) {
                                    let _ = native.begin_drag();
                                }
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        theme::text(13.0)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设置"),
                    ),
            )
            .child(
                theme::glyph_button("settings-close", "×")
                    .on_click(|_, window, _| window.remove_window()),
            )
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let settings = app.settings.clone();
        let status = app.feed_status();
        let last_update = app.last_update_label.clone();
        let hotkey = app.hotkey_label.clone();
        let hotkey_error = app.hotkey_error.clone();
        let frame = app.frame_summary();
        let count = app.watchlist.len();
        let provider = app.provider_label();
        let data_source = app.data_source;
        let source_error = app.source_error.clone();
        let mock_mode = app.is_mock();

        let status_color = match status {
            FeedStatus::Live => theme::DOWN,
            FeedStatus::Closed => theme::TEXT_FAINT,
            FeedStatus::Delayed => theme::WARN,
            FeedStatus::Stale | FeedStatus::Offline => theme::UP,
        };

        let always_on_top = settings.always_on_top;
        let passthrough = settings.passthrough;
        let opacity_percent = format!("{:.0}%", settings.opacity * 100.0);
        let detail_opacity = app.detail_opacity;
        let update_action = match &app.update {
            crate::app::UpdateStatus::Available { .. } => "下载并更新",
            crate::app::UpdateStatus::Installed { .. } => "重启以更新",
            crate::app::UpdateStatus::Downloading { .. } => "下载中…",
            _ => "检查更新",
        };
        let (update_text, update_color) = match &app.update {
            crate::app::UpdateStatus::Idle => (String::new(), theme::TEXT_FAINT),
            crate::app::UpdateStatus::Checking => ("检查中…".to_string(), theme::TEXT_MUTED),
            crate::app::UpdateStatus::UpToDate => ("已是最新".to_string(), theme::TEXT_MUTED),
            crate::app::UpdateStatus::Available { version, .. } => {
                (format!("{version} 可用"), theme::ACCENT)
            }
            crate::app::UpdateStatus::Downloading { version } => {
                (format!("正在下载 {version}…"), theme::TEXT_MUTED)
            }
            crate::app::UpdateStatus::Ready { version } => {
                (format!("{version} 已就绪"), theme::ACCENT)
            }
            crate::app::UpdateStatus::Installed { version } => {
                (format!("{version} 已安装，重启生效"), theme::ACCENT)
            }
            crate::app::UpdateStatus::Failed(error) => (error.clone(), theme::WARN),
        };
        let detail_opacity_percent = format!("{:.0}%", detail_opacity * 100.0);

        div()
            .size_full()
            .on_mouse_move(cx.listener(|this, _, window, cx| {
                if this.title_drag {
                    if let Ok(native) = NativeWindow::new(&*window) {
                        let _ = native.drag_to_cursor();
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    if this.title_drag {
                        this.title_drag = false;
                        if let Ok(native) = NativeWindow::new(&*window) {
                            native.end_drag();
                        }
                    }
                }),
            )
            .flex()
            .flex_col()
            .rounded(px(theme::RADIUS_PANEL))
            .bg(rgba(theme::PANEL))
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .px(px(16.0))
                    .pb(px(14.0))
                    .child(theme::caption(10.0).child("窗口"))
                    .child(div().h(px(4.0)))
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
                        "鼠标穿透",
                        "点击穿透到下层应用",
                        Switch::new("settings-passthrough")
                            .checked(passthrough)
                            .small()
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.set_passthrough(*checked, cx));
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
                                    .child(theme::mono(opacity_percent, 11.0, theme::TEXT_MUTED)),
                            )
                            .child(Slider::new(&self.opacity).w_full()),
                    )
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
                                    .child(theme::text(12.5).child("弹窗透明度"))
                                    .child(theme::mono(
                                        detail_opacity_percent,
                                        11.0,
                                        theme::TEXT_MUTED,
                                    )),
                            )
                            .child(Slider::new(&self.detail_opacity).w_full()),
                    )
                    .child(div().h(px(10.0)))
                    .child(theme::caption(10.0).child("行情"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .py(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(theme::text(12.5).child("行情数据源"))
                                    .child(div().flex().items_center().gap(px(4.0)).children(
                                        DataSource::ALL.into_iter().map(|source| {
                                            let selected = source == data_source && !mock_mode;
                                            div()
                                                .id(match source {
                                                    DataSource::Eastmoney => "source-eastmoney",
                                                    DataSource::Sina => "source-sina",
                                                })
                                                .px(px(9.0))
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .text_size(px(10.5))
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
                                                    this.app.update(cx, |app, cx| {
                                                        app.set_data_source(source, cx)
                                                    });
                                                }))
                                        }),
                                    )),
                            )
                            .child(theme::caption(10.0).child(data_source.note()))
                            .when_some(source_error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(rgba(theme::WARN))
                                        .child(error),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py(px(8.0))
                            .child(theme::caption(10.0).child("恢复鼠标交互快捷键"))
                            .child(theme::mono(
                                hotkey,
                                10.5,
                                if hotkey_error.is_some() {
                                    theme::WARN
                                } else {
                                    theme::TEXT
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .py(px(4.0))
                            .child(theme::caption(10.0).child("窗口位置"))
                            .child(theme::mono(frame, 10.0, theme::TEXT_FAINT)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .p(px(10.0))
                            .rounded(px(10.0))
                            .bg(rgba(theme::SURFACE))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .size(px(5.0))
                                                    .rounded_full()
                                                    .bg(rgba(status_color)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(rgba(theme::TEXT_MUTED))
                                                    .child(format!(
                                                        "行情 · {} · 自选 {count} 只",
                                                        status.label()
                                                    )),
                                            ),
                                    )
                                    .child(theme::mono(last_update, 10.0, theme::TEXT_FAINT)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(format!(
                                        "数据来源 {provider} · 仅供个人参考，不构成投资建议"
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(10.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("check-updates")
                                            .label(update_action)
                                            .small()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.app.update(cx, |app, cx| match &app.update {
                                                    crate::app::UpdateStatus::Available {
                                                        ..
                                                    } => app.download_and_apply(cx),
                                                    crate::app::UpdateStatus::Installed {
                                                        ..
                                                    } => app.relaunch_after_update(cx),
                                                    _ => app.check_updates(cx),
                                                });
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .text_color(rgba(update_color))
                                            .child(update_text),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(rgba(theme::TEXT_FAINT))
                                    .child(format!("盘伴 v{}", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(
                                Button::new("settings-ok")
                                    .label("完成")
                                    .small()
                                    .on_click(|_, window, _| window.remove_window()),
                            ),
                    ),
            )
    }
}

/// Focuses the settings window or creates it.
pub fn show(app: Entity<PanBanApp>, cx: &mut App) -> anyhow::Result<()> {
    if let Some(handle) = app.read(cx).settings_window {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return Ok(());
        }
        app.update(cx, |app, _| app.settings_window = None);
    }

    let window_size = size(px(WIDTH), px(HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("盘伴 设置".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_resizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let app_for_window = app.clone();
    let (handle, _view) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| SettingsWindow::new(app_for_window, window, cx))
    })
    .map_err(|error| anyhow::anyhow!("open_window failed: {error}"))?;
    app.update(cx, |app, _| app.settings_window = Some(handle));
    Ok(())
}
