use std::sync::Arc;

use super::{DetailState, Frame, PanBanApp, ProviderFactory};
use gpui_kit::{AppContext as _, Bounds, Entity, TestAppContext, point, px, size};
use panban_core::{DataSource, MarketData, SearchHit};
use panban_storage::{Store, StoredSettings};
use panban_watchlist::{Symbol, WatchItem};

/// A factory that fails for every source, so the app falls back to the
/// deterministic mock and a test never touches the network.
fn offline_factory() -> ProviderFactory {
    Arc::new(|_| None)
}

fn memory_store() -> Store {
    Store::open_in_memory().expect("in-memory store")
}

/// Builds the state the way the app does, minus the tray, the hotkey and the
/// poll loops. No native API is touched.
fn headless(cx: &mut TestAppContext, store: Option<Store>) -> Entity<PanBanApp> {
    let factory = offline_factory();
    cx.new(|cx| PanBanApp::assemble(factory, store, cx))
}

#[test]
fn the_state_builds_without_a_native_platform() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, None);
    assert!(app.update(&mut cx, |app, _| app.is_mock()));
}

#[test]
fn a_new_profile_starts_with_an_empty_watchlist() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    assert!(app.update(&mut cx, |app, _| app.symbols().is_empty()));
    assert!(app.update(&mut cx, |app, _| {
        app.store
            .as_ref()
            .expect("store")
            .load_settings()
            .expect("settings")
            .profile_initialized
    }));
}

#[test]
fn a_persisted_watchlist_is_restored() {
    let mut store = memory_store();
    let saved = WatchItem::new(
        Symbol::new("000001", panban_watchlist::Market::Shenzhen),
        "平安银行",
        0,
    );
    store
        .save_watchlist(std::slice::from_ref(&saved))
        .expect("save");

    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(store));
    let symbols = app.update(&mut cx, |app, _| app.symbols());
    assert_eq!(symbols, vec![saved.symbol.clone()]);
}

#[test]
fn click_through_is_scrubbed_from_the_file_on_load() {
    let mut store = memory_store();
    let settings = StoredSettings {
        passthrough: true,
        ..Default::default()
    };
    store.save_settings(&settings).expect("save");

    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(store));
    assert!(!app.update(&mut cx, |app, _| app.settings.passthrough));
    // The stale flag is rewritten, not merely ignored at runtime.
    let on_disk = app.update(&mut cx, |app, _| {
        app.store
            .as_ref()
            .expect("store")
            .load_settings()
            .expect("reload")
            .passthrough
    });
    assert!(!on_disk);
}

#[test]
fn refresh_interval_clamps_the_stored_cadence() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, None);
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
    let app = headless(&mut cx, Some(memory_store()));
    let selected = app.update(&mut cx, |app, cx| {
        app.detail = DetailState::default();
        app.ensure_selection(cx);
        app.detail.symbol.clone()
    });
    let first = app.update(&mut cx, |app, _| app.symbols().first().cloned());
    assert_eq!(selected, first);
}

#[test]
fn removing_the_last_row_clears_the_selection() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    for symbol in app.update(&mut cx, |app, _| app.symbols()) {
        app.update(&mut cx, |app, cx| app.remove_symbol(&symbol, cx));
    }
    assert!(
        app.update(&mut cx, |app, _| app.detail.symbol.clone())
            .is_none()
    );
}

#[test]
fn a_failing_source_swap_keeps_the_current_provider() {
    let mut cx = TestAppContext::single();
    let factory: ProviderFactory = Arc::new(|source| match source {
        DataSource::Sina => {
            Some(Arc::new(panban_core::mock::MockMarketData::new()) as Arc<dyn MarketData>)
        }
        DataSource::Eastmoney => None,
    });
    let app = cx.new(|cx| PanBanApp::assemble(factory, None, cx));
    let (source, error) = app.update(&mut cx, |app, cx| {
        app.set_data_source(DataSource::Eastmoney, cx);
        (app.data_source, app.source_error.clone())
    });
    assert_eq!(source, DataSource::Sina, "the working source stays active");
    assert!(error.is_some(), "the failure is surfaced in settings");
}

#[test]
fn frame_rounds_gpui_bounds_to_logical_points() {
    let frame = Frame::from_bounds(Bounds::new(
        point(px(-12.4), px(18.6)),
        size(px(248.2), px(0.0)),
    ));
    assert_eq!(
        frame,
        Frame {
            x: -12,
            y: 19,
            width: 248,
            height: 1,
        }
    );
}
#[test]
fn main_window_records_the_latest_restore_checkpoint() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    app.update(&mut cx, |app, cx| {
        app.record_frame(
            Bounds::new(point(px(40.0), px(60.0)), size(px(150.0), px(84.0))),
            cx,
        );
    });
    assert_eq!(
        app.update(&mut cx, |app, _| app.stored_main_window),
        Some(panban_storage::StoredWindow {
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
    let app = headless(&mut cx, Some(memory_store()));

    let moved = Frame {
        x: 40,
        y: 60,
        width: 320,
        height: 240,
    };
    app.update(&mut cx, |app, _| app.remember_detail_frame(moved));

    // Reopening the window for another stock reads this value, not the one
    // loaded at startup: a drag has to survive the next click.
    let stored = app.update(&mut cx, |app, _| app.stored_detail_window);
    assert_eq!(
        stored,
        Some(panban_storage::StoredWindow {
            x: 40,
            y: 60,
            width: 320,
            height: 240,
        })
    );

    // Closing writes it immediately instead of waiting for the debounce task.
    app.update(&mut cx, |app, _| app.persist_detail_frame(moved));
}
#[test]
fn global_hotkey_toggles_visibility_and_restores_passthrough() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    app.update(&mut cx, |app, cx| {
        app.handle_platform_event(
            panban_platform::events::PlatformEvent::RestoreInteraction,
            cx,
        );
        assert!(app.is_hidden());
        app.handle_platform_event(
            panban_platform::events::PlatformEvent::RestoreInteraction,
            cx,
        );
        assert!(!app.is_hidden());
        app.settings.passthrough = true;
        app.handle_platform_event(
            panban_platform::events::PlatformEvent::RestoreInteraction,
            cx,
        );
        assert!(!app.is_hidden());
        assert!(!app.settings.passthrough);
    });
}

#[test]
fn search_command_reveals_a_hidden_main_window() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    app.update(&mut cx, |app, cx| {
        app.hide_main_window(cx);
        app.open_search_from_command(cx);
        assert!(!app.is_hidden());
        assert_eq!(app.take_ui_request(), Some(super::UiRequest::OpenSearch));
    });
}

#[test]
fn appearance_reset_restores_the_default_density_palette_and_opacity() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    app.update(&mut cx, |app, cx| {
        app.settings.compact = false;
        app.settings.locked = true;
        app.settings.opacity = 0.7;
        app.settings.display_style = super::DisplayStyle::Standard;
        app.detail_opacity = 0.6;
        app.reset_appearance_settings(cx);
    });
    app.update(&mut cx, |app, _| {
        assert!(app.settings.compact);
        assert!(!app.settings.locked);
        assert_eq!(app.settings.opacity, 1.0);
        assert_eq!(app.detail_opacity, 1.0);
        assert_eq!(app.settings.display_style, super::DisplayStyle::Discreet);
    });
}

#[test]
fn general_reset_restores_window_behavior_and_refresh_cadence() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    app.update(&mut cx, |app, cx| {
        app.settings.always_on_top = false;
        app.settings.passthrough = true;
        app.settings.refresh_secs = 30;
        app.reset_general_settings(cx);
    });
    app.update(&mut cx, |app, _| {
        assert!(app.settings.always_on_top);
        assert!(!app.settings.passthrough);
        assert_eq!(app.settings.refresh_secs, 3);
    });
}

#[test]
fn switching_symbols_preserves_the_chart_tab_and_adjustment() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, None);
    let first = Symbol::new("600519", panban_watchlist::Market::Shanghai);
    let second = Symbol::new("300750", panban_watchlist::Market::Shenzhen);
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
    let app = headless(&mut cx, Some(memory_store()));

    let hit = panban_core::SearchHit {
        symbol: Symbol::new("600519", panban_watchlist::Market::Shanghai),
        name: "贵州茅台".to_string(),
        board: None,
    };
    app.update(&mut cx, |app, cx| app.add_symbol(&hit, cx));

    // You add a stock because you want to look at it: the new row is selected,
    // which is also what makes the list scroll it into view.
    let selected = app.update(&mut cx, |app, _| app.detail.symbol.clone());
    assert_eq!(selected, Some(hit.symbol.clone()));
    let found = app.update(&mut cx, |app, _| {
        app.symbols().into_iter().any(|symbol| symbol == hit.symbol)
    });
    assert!(found);
}

#[test]
fn confirming_a_search_hit_adds_once_then_opens_the_existing_stock() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, None);
    let first = SearchHit {
        symbol: Symbol::new("000001", panban_watchlist::Market::Shenzhen),
        name: "平安银行".to_string(),
        board: None,
    };
    let second = SearchHit {
        symbol: Symbol::new("600519", panban_watchlist::Market::Shanghai),
        name: "贵州茅台".to_string(),
        board: None,
    };
    app.update(&mut cx, |app, cx| {
        for symbol in app.symbols() {
            app.remove_symbol(&symbol, cx);
        }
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
    let app = headless(&mut cx, Some(memory_store()));
    let hits = [
        SearchHit {
            symbol: Symbol::new("600519", panban_watchlist::Market::Shanghai),
            name: "贵州茅台".into(),
            board: None,
        },
        SearchHit {
            symbol: Symbol::new("300750", panban_watchlist::Market::Shenzhen),
            name: "宁德时代".into(),
            board: None,
        },
        SearchHit {
            symbol: Symbol::new("000001", panban_watchlist::Market::Shenzhen),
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
    assert!(app.update(&mut cx, |app, _| app.undo_label()).is_some());
    app.update(&mut cx, |app, cx| app.undo_remove(cx));
    assert_eq!(app.update(&mut cx, |app, _| app.symbols()), expected);
    assert_eq!(
        app.update(&mut cx, |app, _| app.detail.symbol.clone()),
        Some(expected[1].clone())
    );
    assert!(app.update(&mut cx, |app, _| app.undo_label()).is_none());
}

#[test]
fn an_intentionally_empty_profile_is_not_seeded_again() {
    let mut store = memory_store();
    store
        .save_settings(&StoredSettings {
            profile_initialized: true,
            ..StoredSettings::default()
        })
        .expect("initialized profile");

    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(store));
    assert!(app.update(&mut cx, |app, _| app.symbols()).is_empty());
}

#[test]
fn unavailable_storage_is_visible_to_the_settings_view() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, None);
    assert!(app.update(&mut cx, |app, _| app.storage_error.is_some()));
}
