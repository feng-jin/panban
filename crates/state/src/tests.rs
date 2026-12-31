use super::watchlist::WatchlistWriteOutcome;
use super::{
    DesktopSettings, DesktopStore, DetailState, Frame, LoadState, PanBanApp, StoredWindow,
    frame_is_reachable,
};
use gpui_kit::{AppContext as _, Bounds, Entity, TestAppContext, point, px, size};
use panban_core::SearchHit;
use panban_protocol::WatchlistSnapshot;
use panban_watchlist::{Market, Symbol, WatchItem};

fn headless(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<PanBanApp>) {
    headless_with(cx, |_| {})
}

fn headless_with(
    cx: &mut TestAppContext,
    configure: impl FnOnce(&mut DesktopStore),
) -> (tempfile::TempDir, Entity<PanBanApp>) {
    let directory = tempfile::tempdir().expect("profile directory");
    let profile = panban_ipc::Profile::new(directory.path()).expect("profile");
    let mut desktop = DesktopStore::open(directory.path()).expect("desktop store");
    configure(&mut desktop);
    let client = panban_client::Client::new(profile);
    let app = cx.new(|cx| PanBanApp::assemble(client, Some(desktop), cx));
    (directory, app)
}

fn item(code: &str, name: &str) -> WatchItem {
    WatchItem::new(
        Symbol::new(
            code,
            Market::infer_from_code(code).expect("valid test symbol"),
        ),
        name,
        0,
    )
}

fn snapshot(revision: u64, items: Vec<WatchItem>) -> WatchlistSnapshot {
    WatchlistSnapshot { revision, items }
}

fn seed_watchlist(app: &Entity<PanBanApp>, cx: &mut TestAppContext, items: Vec<WatchItem>) {
    app.update(cx, |app, cx| {
        app.apply_watchlist_snapshot(snapshot(1, items), cx)
    });
}

#[test]
fn a_restored_frame_needs_a_grabbable_title_strip_on_a_display() {
    let display = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    let inside = StoredWindow {
        x: 100,
        y: 100,
        width: 192,
        height: 96,
    };
    assert!(frame_is_reachable(&inside, &[display], 140, 52));

    // One pixel of overlap is not a usable window.
    let sliver = StoredWindow {
        x: 1919,
        y: 100,
        width: 192,
        height: 96,
    };
    assert!(!frame_is_reachable(&sliver, &[display], 140, 52));

    // The top drag strip off-screen means the user cannot move it back.
    let above = StoredWindow {
        x: 100,
        y: -30,
        width: 192,
        height: 96,
    };
    assert!(!frame_is_reachable(&above, &[display], 140, 52));
}

#[test]
fn the_state_builds_without_a_native_platform() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    assert!(!app.update(&mut cx, |app, _| app.is_mock()));
    assert!(app.update(&mut cx, |app, _| app.storage_error.is_none()));
}

#[test]
fn a_new_profile_starts_with_an_empty_watchlist() {
    let mut cx = TestAppContext::single();
    let (directory, app) = headless(&mut cx);
    assert!(app.update(&mut cx, |app, _| app.symbols().is_empty()));
    assert!(directory.path().join("desktop.json").is_file());
}

#[test]
fn a_daemon_watchlist_snapshot_is_applied() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let saved = item("000001", "平安银行");
    seed_watchlist(&app, &mut cx, vec![saved.clone()]);
    assert_eq!(
        app.update(&mut cx, |app, _| app.symbols()),
        vec![saved.symbol]
    );
}

#[test]
fn an_older_watchlist_snapshot_cannot_replace_a_newer_one() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let current = item("600519", "贵州茅台");
    app.update(&mut cx, |app, cx| {
        app.apply_watchlist_snapshot(snapshot(2, vec![current.clone()]), cx)
    });
    app.update(&mut cx, |app, cx| {
        app.apply_watchlist_snapshot(snapshot(1, vec![item("000001", "平安银行")]), cx)
    });
    assert_eq!(
        app.update(&mut cx, |app, _| app.symbols()),
        vec![current.symbol]
    );
    assert_eq!(app.update(&mut cx, |app, _| app.watchlist_revision), 2);
}

#[test]
fn click_through_is_scrubbed_from_the_file_on_load() {
    let mut cx = TestAppContext::single();
    let (directory, app) = headless_with(&mut cx, |desktop| {
        desktop
            .save_settings(&DesktopSettings {
                passthrough: true,
                ..Default::default()
            })
            .expect("save");
    });
    assert!(!app.update(&mut cx, |app, _| app.settings.passthrough));
    let stored = DesktopStore::open(directory.path()).expect("reload");
    assert!(!stored.settings().passthrough);
}

#[test]
fn older_shared_settings_cannot_replace_a_newer_revision() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        assert!(app.apply_shared_settings(
            panban_protocol::SharedSettings {
                source: panban_core::DataSource::Eastmoney,
                refresh_secs: 10,
                revision: 2,
            },
            cx,
        ));
        assert!(!app.apply_shared_settings(
            panban_protocol::SharedSettings {
                source: panban_core::DataSource::Sina,
                refresh_secs: 30,
                revision: 1,
            },
            cx,
        ));
    });
    app.update(&mut cx, |app, _| {
        assert_eq!(app.shared.source, panban_core::DataSource::Eastmoney);
        assert_eq!(app.settings.refresh_secs, 10);
        assert_eq!(app.shared.revision, 2);
    });
}

#[test]
fn switching_source_keeps_the_selected_detail_stock_and_tab() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let symbol = Symbol::new("600519", Market::Shanghai);
    let source = app.update(&mut cx, |app, _| {
        app.detail.symbol = Some(symbol.clone());
        app.detail.tab = super::DetailTab::Kline;
        app.detail.adjustment = panban_chart::Adjustment::Backward;
        app.detail.generation = 7;
        app.detail.kline = LoadState::Failed("old source".into());
        app.shared.source
    });
    let other = if source == panban_core::DataSource::Eastmoney {
        panban_core::DataSource::Sina
    } else {
        panban_core::DataSource::Eastmoney
    };
    app.update(&mut cx, |app, cx| {
        assert!(app.apply_shared_settings(
            panban_protocol::SharedSettings {
                source: other,
                refresh_secs: app.settings.refresh_secs,
                revision: app.shared.revision + 1,
            },
            cx,
        ));
    });
    app.update(&mut cx, |app, _| {
        assert_eq!(app.detail.symbol, Some(symbol));
        assert_eq!(app.detail.tab, super::DetailTab::Kline);
        assert_eq!(app.detail.adjustment, panban_chart::Adjustment::Backward);
        assert_eq!(app.detail.generation, 8);
        assert!(matches!(app.detail.kline, LoadState::Idle));
        assert!(matches!(app.detail.intraday, LoadState::Idle));
    });
}

#[test]
fn stale_quote_metadata_is_visible_in_feed_status() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, _| {
        app.quote.health = panban_core::FeedHealth {
            last_success_ms: Some(panban_core::clock::now_ms()),
            market_open: true,
            ..Default::default()
        };
        app.quote.stale = true;
        assert_eq!(app.feed_status(), panban_core::FeedStatus::Stale);
    });
}

#[test]
fn refresh_interval_clamps_the_stored_cadence() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let cadence = |cx: &mut TestAppContext, app: &Entity<PanBanApp>, secs: u64| {
        app.update(cx, |app, _| {
            app.settings.refresh_secs = secs;
            app.refresh_interval().as_secs()
        })
    };
    assert_eq!(cadence(&mut cx, &app, 0), 1, "a zero cadence cannot spin");
    assert_eq!(cadence(&mut cx, &app, 5), 5);
    assert_eq!(
        cadence(&mut cx, &app, 3_600),
        60,
        "a huge cadence is clamped"
    );
}

#[test]
fn selection_falls_back_to_the_first_row() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    seed_watchlist(&app, &mut cx, vec![item("600519", "贵州茅台")]);
    let selected = app.update(&mut cx, |app, cx| {
        app.detail = DetailState::default();
        app.ensure_selection(cx);
        app.detail.symbol.clone()
    });
    let first = app.update(&mut cx, |app, _| app.symbols().first().cloned());
    assert_eq!(selected, first);
}

#[test]
fn an_empty_snapshot_clears_the_selection() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    seed_watchlist(&app, &mut cx, vec![item("600519", "贵州茅台")]);
    app.update(&mut cx, |app, cx| {
        app.apply_watchlist_snapshot(snapshot(2, vec![]), cx)
    });
    assert!(
        app.update(&mut cx, |app, _| app.detail.symbol.clone())
            .is_none()
    );
}

#[test]
fn frame_rounds_gpui_bounds_to_logical_points() {
    let frame = Frame::from_bounds(Bounds::new(
        point(px(-12.4), px(13.5)),
        size(px(248.2), px(0.0)),
    ));
    assert_eq!(
        frame,
        Frame {
            x: -12,
            y: 14,
            width: 248,
            height: 1,
        }
    );
}

#[test]
fn main_window_records_the_latest_restore_checkpoint() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.record_frame(
            Bounds::new(point(px(40.0), px(60.0)), size(px(150.0), px(84.0))),
            cx,
        );
    });
    assert_eq!(
        app.update(&mut cx, |app, _| app.stored_main_window),
        Some(StoredWindow {
            x: 40,
            y: 60,
            width: 150,
            height: 84,
        })
    );
}

#[test]
fn the_detail_window_remembers_where_it_was_left() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let moved = Frame {
        x: 40,
        y: 60,
        width: 320,
        height: 240,
    };
    app.update(&mut cx, |app, _| app.remember_detail_frame(moved));
    let stored = app.update(&mut cx, |app, _| app.stored_detail_window);
    assert_eq!(
        stored,
        Some(StoredWindow {
            x: 40,
            y: 60,
            width: 320,
            height: 240,
        })
    );
    app.update(&mut cx, |app, _| app.persist_detail_frame(moved));
}

#[test]
fn global_hotkey_toggles_visibility_and_restores_passthrough() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.handle_platform_event(panban_platform::events::PlatformEvent::ToggleMainWindow, cx);
        assert!(app.is_hidden());
        app.handle_platform_event(panban_platform::events::PlatformEvent::ToggleMainWindow, cx);
        assert!(!app.is_hidden());
        app.settings.passthrough = true;
        app.handle_platform_event(panban_platform::events::PlatformEvent::ToggleMainWindow, cx);
        assert!(app.is_hidden());
        app.handle_platform_event(panban_platform::events::PlatformEvent::ToggleMainWindow, cx);
        assert!(!app.is_hidden());
        assert!(!app.settings.passthrough);
    });
}

#[test]
fn search_command_reveals_a_hidden_main_window() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.hide_main_window(cx);
        app.open_search_from_command(cx);
        assert!(!app.is_hidden());
        assert_eq!(app.take_ui_request(), Some(super::UiRequest::OpenSearch));
    });
}

#[test]
fn appearance_reset_restores_default_density_palette_and_opacity() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.settings.compact = true;
        app.settings.locked = true;
        app.settings.opacity = 0.7;
        app.settings.display_style = super::DisplayStyle::Standard;
        app.detail_opacity = 0.6;
        app.reset_appearance_settings(cx);
    });
    app.update(&mut cx, |app, _| {
        assert!(!app.settings.compact);
        assert!(app.settings.locked);
        assert_eq!(app.settings.opacity, 1.0);
        assert_eq!(app.detail_opacity, 1.0);
        assert_eq!(app.settings.display_style, super::DisplayStyle::Discreet);
    });
}

#[test]
fn general_reset_only_restores_window_behavior() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.settings.always_on_top = false;
        app.settings.passthrough = true;
        app.settings.refresh_secs = 30;
        app.settings.locked = true;
        app.reset_general_settings(cx);
    });
    app.update(&mut cx, |app, _| {
        assert!(app.settings.always_on_top);
        assert!(!app.settings.passthrough);
        assert_eq!(app.settings.refresh_secs, 30);
        assert!(!app.settings.locked);
    });
}

#[test]
fn hiding_invalidates_pending_panels_and_never_revives_them_on_restore() {
    use super::PanelKind;
    use panban_platform::events::PlatformEvent;
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        let search = app.begin_panel(PanelKind::Search, cx);
        let detail = app.begin_panel(PanelKind::Detail, cx);
        assert!(!app.panel_is_current(search));
        app.open_search(cx);
        app.handle_platform_event(PlatformEvent::ToggleMainWindow, cx);
        assert!(app.is_hidden());
        assert!(app.take_ui_request().is_none());
        assert!(!app.panel_is_current(detail));
        let settings = app.begin_panel(PanelKind::Settings, cx);
        assert!(app.is_hidden());
        app.handle_platform_event(PlatformEvent::ToggleMainWindow, cx);
        assert!(app.is_hidden());
        app.handle_platform_event(PlatformEvent::ToggleMainWindow, cx);
        assert!(!app.is_hidden());
        assert!(!app.panel_is_current(settings));
        assert_eq!(app.panel_kind(), None);
    });
}

#[test]
fn switching_symbols_preserves_the_chart_tab_and_adjustment() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let first = Symbol::new("600519", Market::Shanghai);
    let second = Symbol::new("300750", Market::Shenzhen);
    app.update(&mut cx, |app, cx| {
        app.open_detail(first, cx);
        app.select_detail_tab(super::DetailTab::Kline, cx);
        app.detail.adjustment = panban_chart::Adjustment::Backward;
        app.open_detail(second, cx);
    });
    assert_eq!(
        app.update(&mut cx, |app, _| app.detail.tab),
        super::DetailTab::Kline
    );
    assert_eq!(
        app.update(&mut cx, |app, _| app.detail.adjustment),
        panban_chart::Adjustment::Backward
    );
}

#[test]
fn a_stock_that_was_just_added_is_the_selected_one() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let hit = SearchHit {
        symbol: Symbol::new("600519", Market::Shanghai),
        name: "贵州茅台".into(),
        board: None,
    };
    app.update(&mut cx, |app, cx| app.add_symbol(&hit, cx));
    let selected = app.update(&mut cx, |app, _| app.detail.symbol.clone());
    assert_eq!(selected, Some(hit.symbol.clone()));
    let found = app.update(&mut cx, |app, _| {
        app.symbols().iter().any(|symbol| symbol == &hit.symbol)
    });
    assert!(found);
}

#[test]
fn confirming_a_search_hit_adds_once_then_opens_the_existing_stock() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let first = SearchHit {
        symbol: Symbol::new("000001", Market::Shenzhen),
        name: "平安银行".into(),
        board: None,
    };
    let second = SearchHit {
        symbol: Symbol::new("600519", Market::Shanghai),
        name: "贵州茅台".into(),
        board: None,
    };
    app.update(&mut cx, |app, _cx| {
        app.search.hits = vec![first, second.clone()]
    });

    assert!(!app.update(&mut cx, |app, cx| app.confirm_search_hit(1, cx)));
    assert_eq!(
        app.update(&mut cx, |app, _| app.symbols()),
        vec![second.symbol.clone()]
    );

    assert!(app.update(&mut cx, |app, cx| app.confirm_search_hit(1, cx)));
    assert_eq!(app.update(&mut cx, |app, _| app.symbols().len()), 1);
    assert_eq!(
        app.update(&mut cx, |app, _| app.detail.symbol.clone()),
        Some(second.symbol)
    );

    assert!(!app.update(&mut cx, |app, cx| app.confirm_search_hit(99, cx)));
    assert_eq!(app.update(&mut cx, |app, _| app.symbols().len()), 1);
}

#[test]
fn undo_restores_the_original_row_and_selection() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let hits = [
        SearchHit {
            symbol: Symbol::new("600519", Market::Shanghai),
            name: "贵州茅台".into(),
            board: None,
        },
        SearchHit {
            symbol: Symbol::new("300750", Market::Shenzhen),
            name: "宁德时代".into(),
            board: None,
        },
        SearchHit {
            symbol: Symbol::new("000001", Market::Shenzhen),
            name: "平安银行".into(),
            board: None,
        },
    ];
    app.update(&mut cx, |app, cx| {
        for hit in &hits {
            app.add_symbol(hit, cx);
        }
    });
    let expected = app.update(&mut cx, |app, _| app.symbols());
    app.update(&mut cx, |app, cx| app.remove_symbol(&expected[1], cx));
    assert!(app.update(&mut cx, |app, _| app.undo_label().is_some()));
    app.update(&mut cx, |app, cx| app.undo_remove(cx));
    assert_eq!(app.update(&mut cx, |app, _| app.symbols()), expected);
    assert_eq!(
        app.update(&mut cx, |app, _| app.detail.symbol.clone()),
        Some(expected[1].clone())
    );
    assert!(app.update(&mut cx, |app, _| app.undo_label().is_none()));
}

#[test]
fn a_failed_watchlist_add_is_visible_without_touching_search_error() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let hit = SearchHit {
        symbol: Symbol::new("600519", Market::Shanghai),
        name: "贵州茅台".into(),
        board: None,
    };
    seed_watchlist(&app, &mut cx, vec![item("600519", "贵州茅台")]);
    app.update(&mut cx, |app, _| {
        app.search.error = Some("搜索服务暂不可用".into());
    });

    // The local list already holds this symbol, so the add fails before any
    // daemon request. The message must still reach the floating window's own
    // error state, not only the palette's `search.error`.
    app.update(&mut cx, |app, cx| app.add_symbol(&hit, cx));

    app.update(&mut cx, |app, _| {
        let message = app.watchlist_error.as_deref().expect("visible error");
        assert!(message.contains("贵州茅台"), "{message}");
        assert_eq!(
            app.search.error.as_deref(),
            Some("搜索服务暂不可用"),
            "a write failure must not overwrite the search error"
        );
    });
}

#[test]
fn a_watchlist_reload_keeps_the_failure_until_the_next_write() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    let stock = item("600519", "贵州茅台");
    seed_watchlist(&app, &mut cx, vec![stock.clone()]);
    app.update(&mut cx, |app, _| {
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed(
            "数据已在其他客户端变化，请重新加载后重试".into(),
        ));
    });

    // The snapshot after a conflict is a successful reload, not a successful
    // write. It must not erase the message that explains the change.
    seed_watchlist(&app, &mut cx, vec![stock.clone()]);
    assert_eq!(
        app.update(&mut cx, |app, _| app.watchlist_error.clone()),
        Some("数据已在其他客户端变化，请重新加载后重试".into())
    );

    // Starting the next write is what makes the old failure stale.
    app.update(&mut cx, |app, cx| app.remove_symbol(&stock.symbol, cx));
    assert!(app.update(&mut cx, |app, _| app.watchlist_error.is_none()));
}

#[test]
fn watchlist_error_transitions_cover_start_success_and_dismiss() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, _| {
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed("写入失败".into()));
    });
    assert_eq!(
        app.update(&mut cx, |app, _| app.watchlist_error.clone()),
        Some("写入失败".into())
    );

    app.update(&mut cx, |app, _| {
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Started);
    });
    assert!(app.update(&mut cx, |app, _| app.watchlist_error.is_none()));

    app.update(&mut cx, |app, _| {
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed("写入失败".into()));
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Succeeded);
    });
    assert!(app.update(&mut cx, |app, _| app.watchlist_error.is_none()));

    app.update(&mut cx, |app, cx| {
        app.apply_watchlist_write_outcome(WatchlistWriteOutcome::Failed("写入失败".into()));
        app.dismiss_watchlist_error(cx);
    });
    assert!(app.update(&mut cx, |app, _| app.watchlist_error.is_none()));
}

#[test]
fn unavailable_desktop_storage_is_visible_to_the_settings_view() {
    let mut cx = TestAppContext::single();
    let directory = tempfile::tempdir().expect("profile directory");
    let profile = panban_ipc::Profile::new(directory.path()).expect("profile");
    let app = cx.new(|cx| PanBanApp::assemble(panban_client::Client::new(profile), None, cx));
    assert!(app.update(&mut cx, |app, _| app.storage_error.is_some()));
}

#[test]
fn both_layouts_keep_their_own_width_and_old_profiles_stay_narrow() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless_with(&mut cx, |store| {
        assert!(!store.settings().compact);
        assert_eq!(store.settings().standard_width, 192.0);
        store
            .save_settings(&DesktopSettings {
                compact: true,
                compact_width: 147.0,
                standard_width: 248.0,
                ..Default::default()
            })
            .unwrap();
    });
    app.update(&mut cx, |app, cx| {
        assert_eq!(app.remembered_width(), 147.);
        app.set_compact(false, cx);
        assert_eq!(app.remembered_width(), 248.);
        assert_eq!(
            app.take_ui_request(),
            Some(super::UiRequest::RecreateMainWindow)
        );
        app.set_compact(true, cx);
        assert_eq!(app.remembered_width(), 147.);
    });
}

#[test]
fn partial_refresh_keeps_only_the_missing_symbol_dimmed_until_a_real_update() {
    use panban_core::{Quote, clock::now_ms};
    let mut cx = TestAppContext::single();
    let (_dir, app) = headless(&mut cx);
    let first = item("600519", "贵州茅台");
    let second = item("300750", "宁德时代");
    seed_watchlist(&app, &mut cx, vec![first.clone(), second.clone()]);
    let now = now_ms();
    let quote = |item: &WatchItem, last| Quote {
        symbol: item.symbol.clone(),
        name: item.name.clone(),
        last,
        prev_close: 40.,
        open: 39.,
        high: 42.,
        low: 37.,
        volume: 100.,
        amount: 1000.,
        turnover: None,
        updated_at: now,
    };
    let batch = |quotes, cached| panban_protocol::QuoteBatch {
        quotes,
        source: Default::default(),
        cached,
        as_of: Some(now),
        fetched_at: now,
        mock: true,
        stale: false,
    };
    app.update(&mut cx, |app, cx| {
        assert!(app.connection.watchlist_loaded);
        app.quote.health = panban_core::FeedHealth {
            last_success_ms: Some(now),
            market_open: true,
            ..Default::default()
        };
        app.apply_quote_batch(
            batch(vec![quote(&first, 41.), quote(&second, 39.)], false),
            cx,
        );
        app.apply_quote_batch(batch(vec![quote(&first, 42.)], false), cx);
        assert_eq!(app.quote_warning(&first.symbol), None);
        assert_eq!(app.quote_warning(&second.symbol), Some("无报价"));
        assert_eq!(app.feed_summary(), "1 只未更新");
        assert_eq!(app.quote.book.get(&second.symbol).unwrap().last, 39.);
        app.apply_quote_batch(
            batch(vec![quote(&first, 42.), quote(&second, 39.)], true),
            cx,
        );
        assert_eq!(app.quote_warning(&second.symbol), Some("无报价"));
        app.apply_quote_batch(
            batch(vec![quote(&first, 42.), quote(&second, 40.)], false),
            cx,
        );
        assert_eq!(app.quote_warning(&second.symbol), None);
        app.connection.error = Some("离线".into());
        assert_eq!(app.quote_warning(&first.symbol), Some("旧价"));
        assert_eq!(app.quote.book.get(&second.symbol).unwrap().last, 40.);
    });
}

#[test]
fn restoration_from_tray_always_turns_off_click_through() {
    use panban_platform::events::PlatformEvent;
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        app.set_passthrough(true, cx);
        assert!(
            !app.settings.passthrough,
            "no tray or hotkey in a headless app"
        );
        app.settings.passthrough = true;
        app.handle_platform_event(PlatformEvent::RestoreInteraction, cx);
        assert!(!app.is_hidden());
        assert!(!app.settings.passthrough);
    });
}

#[test]
fn a_failed_first_snapshot_shows_retry_and_cannot_open_an_empty_palette() {
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        assert_eq!(app.feed_summary(), "读取自选…");
        app.connection.error = Some("离线".into());
        assert_eq!(app.feed_summary(), "自选加载失败");
        assert!(!app.can_open_search());
        app.open_search_from_command(cx);
        assert!(app.take_ui_request().is_none());
        app.connection.error = None;
        app.apply_watchlist_snapshot(snapshot(1, vec![]), cx);
        assert_eq!(app.feed_summary(), "暂无自选");
        assert!(app.can_open_search());
    });
}

#[test]
fn global_hide_cancels_drag_and_every_kind_of_pending_panel() {
    use super::PanelKind;
    use panban_platform::events::PlatformEvent;
    let mut cx = TestAppContext::single();
    let (_directory, app) = headless(&mut cx);
    app.update(&mut cx, |app, cx| {
        for kind in [
            PanelKind::Detail,
            PanelKind::Search,
            PanelKind::Menu,
            PanelKind::Status,
            PanelKind::Settings,
        ] {
            let ticket = app.begin_panel(kind, cx);
            let previous_cancel = app.drag_cancel;
            app.drag_active = true;
            app.settings.passthrough = true;
            app.handle_platform_event(PlatformEvent::ToggleMainWindow, cx);
            assert!(app.is_hidden());
            assert!(!app.drag_active);
            assert_ne!(app.drag_cancel, previous_cancel);
            assert!(!app.panel_is_current(ticket));
            app.handle_platform_event(PlatformEvent::ToggleMainWindow, cx);
            assert!(!app.is_hidden());
            assert!(!app.settings.passthrough);
            assert_eq!(app.panel_kind(), None);
            assert!(app.take_ui_request().is_none());
        }
    });
}
