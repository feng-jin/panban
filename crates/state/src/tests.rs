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
fn a_new_profile_seeds_a_demo_watchlist() {
    let mut cx = TestAppContext::single();
    let app = headless(&mut cx, Some(memory_store()));
    assert_eq!(app.update(&mut cx, |app, _| app.symbols().len()), 4);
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
fn a_persisted_watchlist_is_not_replaced_by_the_demo_one() {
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
fn confirming_a_search_hit_toggles_that_exact_symbol() {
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

    app.update(&mut cx, |app, cx| app.toggle_search_hit(1, cx));
    assert_eq!(
        app.update(&mut cx, |app, _| app.symbols()),
        vec![second.symbol]
    );

    app.update(&mut cx, |app, cx| app.toggle_search_hit(1, cx));
    assert!(app.update(&mut cx, |app, _| app.symbols()).is_empty());

    app.update(&mut cx, |app, cx| app.toggle_search_hit(99, cx));
    assert!(app.update(&mut cx, |app, _| app.symbols()).is_empty());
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
