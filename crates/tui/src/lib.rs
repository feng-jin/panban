#![forbid(unsafe_code)]

use std::{collections::HashMap, time::Duration};

use crossterm::{
    event::{self, Event, KeyCode, KeyEvent},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use panban_chart::{Adjustment, IntradayData, KlineData};
use panban_client::{Client, ClientError, Subscription};
use panban_core::{DataSource, Quote, SearchHit, clock};
use panban_protocol::{ErrorCode, EventKind, QuoteBatch, SharedSettings, WatchlistSnapshot};
use panban_watchlist::{Symbol, WatchItem};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell, Paragraph, Row, Sparkline, Table},
};

struct TerminalRestore;

impl Drop for TerminalRestore {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    Search,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Intraday,
    Kline,
}

struct DetailState {
    symbol: Symbol,
    tab: DetailTab,
    intraday: Result<IntradayData, String>,
    kline: Result<KlineData, String>,
}

struct App {
    client: Client,
    items: Vec<WatchItem>,
    revision: u64,
    selected: usize,
    quotes: HashMap<Symbol, Quote>,
    settings: SharedSettings,
    mode: Mode,
    query: String,
    hits: Vec<SearchHit>,
    search_selected: usize,
    detail: Option<DetailState>,
    status: String,
}

impl App {
    fn new(client: Client, snapshot: WatchlistSnapshot, settings: SharedSettings) -> Self {
        Self {
            client,
            items: snapshot.items,
            revision: snapshot.revision,
            selected: 0,
            quotes: HashMap::new(),
            settings,
            mode: Mode::List,
            query: String::new(),
            hits: Vec::new(),
            search_selected: 0,
            detail: None,
            status: "已连接 daemon".into(),
        }
    }

    fn symbols(&self) -> Vec<Symbol> {
        self.items.iter().map(|item| item.symbol.clone()).collect()
    }

    fn selected_symbol(&self) -> Option<Symbol> {
        self.items
            .get(self.selected)
            .map(|item| item.symbol.clone())
    }

    fn apply_snapshot(&mut self, snapshot: WatchlistSnapshot) {
        self.items = snapshot.items;
        self.revision = snapshot.revision;
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    fn apply_quotes(&mut self, quotes: Vec<Quote>) {
        for quote in quotes {
            self.quotes.insert(quote.symbol.clone(), quote);
        }
    }

    fn apply_quote_batch(&mut self, batch: QuoteBatch) {
        self.apply_quotes(batch.quotes);
        self.status = format!(
            "{} · {}",
            batch.source.label(),
            if batch.mock {
                "模拟数据"
            } else {
                "共享行情"
            }
        );
    }

    async fn handle_key(&mut self, key: KeyEvent) -> KeyOutcome {
        if key.kind == event::KeyEventKind::Release {
            return KeyOutcome::None;
        }
        match self.mode {
            Mode::Search => return self.handle_search_key(key).await,
            Mode::Detail => {
                return match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::List;
                        KeyOutcome::None
                    }
                    KeyCode::Tab | KeyCode::Left | KeyCode::Right => {
                        if let Some(detail) = &mut self.detail {
                            detail.tab = match detail.tab {
                                DetailTab::Intraday => DetailTab::Kline,
                                DetailTab::Kline => DetailTab::Intraday,
                            };
                        }
                        KeyOutcome::None
                    }
                    KeyCode::Char('q') => KeyOutcome::Quit,
                    _ => KeyOutcome::None,
                };
            }
            Mode::List => {}
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => KeyOutcome::Quit,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                KeyOutcome::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1));
                KeyOutcome::None
            }
            KeyCode::Char('/') | KeyCode::Char('a') => {
                self.mode = Mode::Search;
                self.query.clear();
                self.hits.clear();
                KeyOutcome::None
            }
            KeyCode::Enter => {
                let Some(symbol) = self.selected_symbol() else {
                    return KeyOutcome::None;
                };
                self.open_detail(symbol).await;
                KeyOutcome::None
            }
            KeyCode::Char('d') => self.remove_selected().await,
            KeyCode::Char('[') => self.move_selected(-1).await,
            KeyCode::Char(']') => self.move_selected(1).await,
            KeyCode::Char('s') => self.switch_source().await,
            KeyCode::Char('+') | KeyCode::Char('=') => self.change_refresh(1).await,
            KeyCode::Char('-') => self.change_refresh(-1).await,
            KeyCode::Char('r') => self.refresh_now().await,
            _ => KeyOutcome::None,
        }
    }

    async fn handle_search_key(&mut self, key: KeyEvent) -> KeyOutcome {
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::List;
            }
            KeyCode::Backspace => {
                self.query.pop();
            }
            KeyCode::Up | KeyCode::Char('k')
                if key.modifiers.contains(event::KeyModifiers::CONTROL) =>
            {
                self.search_selected = self.search_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j')
                if key.modifiers.contains(event::KeyModifiers::CONTROL) =>
            {
                self.search_selected =
                    (self.search_selected + 1).min(self.hits.len().saturating_sub(1));
            }
            KeyCode::Up => self.search_selected = self.search_selected.saturating_sub(1),
            KeyCode::Down => {
                self.search_selected =
                    (self.search_selected + 1).min(self.hits.len().saturating_sub(1));
            }
            KeyCode::Enter => match self.client.search(self.query.clone(), None).await {
                Ok(hits) => {
                    self.hits = hits;
                    self.search_selected = 0;
                    self.status = format!("找到 {} 个结果", self.hits.len());
                }
                Err(error) => self.status = error.message,
            },
            KeyCode::Char('a') if !self.hits.is_empty() => {
                if let Some(hit) = self.hits.get(self.search_selected).cloned() {
                    match self
                        .client
                        .add_watchlist(WatchItem::new(hit.symbol, hit.name, clock::now_ms() / 1000))
                        .await
                    {
                        Ok(snapshot) => {
                            self.apply_snapshot(snapshot);
                            self.mode = Mode::List;
                            return KeyOutcome::Resubscribe;
                        }
                        Err(error) => self.status = error.message,
                    }
                }
            }
            KeyCode::Char(character) if !key.modifiers.contains(event::KeyModifiers::CONTROL) => {
                self.query.push(character);
            }
            _ => {}
        }
        KeyOutcome::None
    }

    async fn open_detail(&mut self, symbol: Symbol) {
        let adjustment = if self.settings.source == DataSource::Sina {
            Adjustment::None
        } else {
            Adjustment::Forward
        };
        let intraday = self.client.intraday(symbol.clone(), None);
        let kline = self.client.kline(symbol.clone(), 240, adjustment, None);
        let (intraday, kline) = tokio::join!(intraday, kline);
        self.detail = Some(DetailState {
            symbol,
            tab: DetailTab::Intraday,
            intraday: intraday.map_err(|error| error.message),
            kline: kline.map_err(|error| error.message),
        });
        self.mode = Mode::Detail;
    }

    async fn remove_selected(&mut self) -> KeyOutcome {
        let Some(symbol) = self.selected_symbol() else {
            return KeyOutcome::None;
        };
        match self.client.remove_watchlist(symbol).await {
            Ok(snapshot) => {
                self.apply_snapshot(snapshot);
                KeyOutcome::Resubscribe
            }
            Err(error) => {
                self.status = error.message;
                KeyOutcome::None
            }
        }
    }

    async fn move_selected(&mut self, direction: i32) -> KeyOutcome {
        let Some(from) = self.items.iter().position(|item| {
            Some(&item.symbol) == self.items.get(self.selected).map(|item| &item.symbol)
        }) else {
            return KeyOutcome::None;
        };
        let to =
            (from as i32 + direction).clamp(0, self.items.len().saturating_sub(1) as i32) as usize;
        if from == to {
            return KeyOutcome::None;
        }
        let mut symbols = self.symbols();
        let symbol = symbols.remove(from);
        symbols.insert(to, symbol);
        match self.client.reorder_watchlist(symbols, self.revision).await {
            Ok(snapshot) => {
                self.apply_snapshot(snapshot);
                self.selected = to;
                KeyOutcome::Resubscribe
            }
            Err(error) => {
                self.status = error.message;
                KeyOutcome::None
            }
        }
    }

    async fn switch_source(&mut self) -> KeyOutcome {
        let source = match self.settings.source {
            DataSource::Sina => DataSource::Eastmoney,
            DataSource::Eastmoney => DataSource::Sina,
        };
        match self.client.set_source(source).await {
            Ok(settings) => {
                self.settings = settings;
                self.quotes.clear();
                self.status = format!("数据源：{}", source.label());
                KeyOutcome::Resubscribe
            }
            Err(error) => {
                self.status = error.message;
                KeyOutcome::None
            }
        }
    }

    async fn change_refresh(&mut self, direction: i64) -> KeyOutcome {
        let seconds = (self.settings.refresh_secs as i64 + direction).clamp(1, 60) as u64;
        match self.client.set_refresh_secs(seconds).await {
            Ok(settings) => {
                self.settings = settings;
                KeyOutcome::Resubscribe
            }
            Err(error) => {
                self.status = error.message;
                KeyOutcome::None
            }
        }
    }

    async fn refresh_now(&mut self) -> KeyOutcome {
        match self.client.quotes(self.symbols(), None, None, true).await {
            Ok(batch) => {
                self.apply_quotes(batch.quotes);
                self.status = "已刷新".into();
            }
            Err(error) => self.status = error.message,
        }
        KeyOutcome::None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyOutcome {
    None,
    Quit,
    Resubscribe,
}

pub async fn run(client: Client) -> Result<(), ClientError> {
    enable_raw_mode().map_err(io_error)?;
    execute!(std::io::stdout(), EnterAlternateScreen).map_err(io_error)?;
    let _restore = TerminalRestore;
    let backend = CrosstermBackend::new(std::io::stdout());
    let mut terminal = Terminal::new(backend).map_err(io_error)?;
    let snapshot = client.watchlist().await?;
    let settings = client.settings().await?;
    let mut app = App::new(client, snapshot, settings);
    let mut subscription = subscribe(&mut app).await?;
    loop {
        terminal.draw(|frame| draw(frame, &app)).map_err(io_error)?;
        tokio::select! {
            event = subscription.next_event() => {
                match event {
                    Ok(event) => {
                        let mut resubscribe = false;
                        match event.kind {
                            EventKind::Quotes(batch) => app.apply_quote_batch(batch),
                            EventKind::Watchlist(snapshot) => {
                                app.apply_snapshot(snapshot);
                                resubscribe = true;
                            }
                            EventKind::Settings(settings) => {
                                app.settings = settings;
                                resubscribe = true;
                            }
                            EventKind::Health(health) => {
                                app.status = format!("FeedHealth: failures={}", health.consecutive_failures);
                            }
                            EventKind::Reset => resubscribe = true,
                        }
                        if resubscribe {
                            subscription = subscribe(&mut app).await?;
                        }
                    }
                    Err(error) => app.status = error.message,
                }
            }
            input = tokio::task::spawn_blocking(|| event::poll(Duration::from_millis(100))) => {
                let available = input
                    .map_err(|error| ClientError::new(ErrorCode::Closed, error.to_string()))?
                    .map_err(io_error)?;
                if available {
                    let Event::Key(key) = event::read().map_err(io_error)? else { continue; };
                    match app.handle_key(key).await {
                        KeyOutcome::None => {}
                        KeyOutcome::Quit => break,
                        KeyOutcome::Resubscribe => subscription = subscribe(&mut app).await?,
                    }
                }
            }
        }
    }
    Ok(())
}

async fn subscribe(app: &mut App) -> Result<Subscription, ClientError> {
    let mut subscription = app
        .client
        .subscribe_quotes(app.symbols(), None, app.settings.refresh_secs * 1000)
        .await?;
    if let Some(initial) = subscription.initial() {
        app.apply_quote_batch(initial);
    }
    Ok(subscription)
}

fn draw(frame: &mut ratatui::Frame, app: &App) {
    let [body, footer] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).areas(frame.area());
    match app.mode {
        Mode::List => draw_list(frame, app, body),
        Mode::Search => draw_search(frame, app, body),
        Mode::Detail => draw_detail(frame, app, body),
    }
    let help = match app.mode {
        Mode::List => {
            "↑↓/jk 移动 · Enter 详情 · / 搜索 · d 删除 · [/] 排序 · s 数据源 · +/- 周期 · r 刷新 · q 退出"
        }
        Mode::Search => "输入关键词 · Enter 搜索 · ↑↓ 选择 · a 添加 · Esc 返回",
        Mode::Detail => "Tab/←/→ 分时与日 K · Esc 返回 · q 退出",
    };
    frame.render_widget(Paragraph::new(format!("{}\n{}", app.status, help)), footer);
}

fn draw_list(frame: &mut ratatui::Frame, app: &App, area: Rect) {
    let rows = app.items.iter().enumerate().map(|(index, item)| {
        let quote = app.quotes.get(&item.symbol);
        let change = quote.map(|quote| quote.change_pct());
        let cells = [
            Cell::from(item.symbol.code.clone()),
            Cell::from(item.name.clone()),
            Cell::from(
                quote
                    .map(|quote| format!("{:.2}", quote.last))
                    .unwrap_or_else(|| "--".into()),
            ),
            Cell::from(
                change
                    .map(|value| format!("{value:+.2}%"))
                    .unwrap_or_else(|| "--".into()),
            ),
        ];
        let mut style = Style::default();
        if let Some(quote) = quote {
            style = style.fg(if quote.change() > 0.005 {
                Color::Red
            } else if quote.change() < -0.005 {
                Color::Green
            } else {
                Color::Gray
            });
        }
        if index == app.selected {
            style = style.add_modifier(Modifier::REVERSED);
        }
        Row::new(cells).style(style)
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Min(12),
            Constraint::Length(12),
            Constraint::Length(12),
        ],
    )
    .header(Row::new(["代码", "名称", "最新", "涨跌幅"]).style(Style::default().fg(Color::Cyan)))
    .block(
        Block::default()
            .title(format!(
                "PanBan · {} · {}s",
                app.settings.source.label(),
                app.settings.refresh_secs
            ))
            .borders(Borders::ALL),
    );
    frame.render_widget(table, area);
}

fn draw_search(frame: &mut ratatui::Frame, app: &App, area: Rect) {
    let [input, results] =
        Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(area);
    frame.render_widget(
        Paragraph::new(app.query.as_str())
            .block(Block::default().title("搜索 A 股").borders(Borders::ALL)),
        input,
    );
    let rows = app.hits.iter().enumerate().map(|(index, hit)| {
        let row = Row::new(vec![
            hit.symbol.code.clone(),
            hit.symbol.market.to_string(),
            hit.name.clone(),
        ]);
        if index == app.search_selected {
            row.style(Style::default().add_modifier(Modifier::REVERSED))
        } else {
            row
        }
    });
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(10),
                Constraint::Length(8),
                Constraint::Min(10),
            ],
        )
        .block(
            Block::default()
                .title("搜索结果 · a 添加")
                .borders(Borders::ALL),
        ),
        results,
    );
}

fn draw_detail(frame: &mut ratatui::Frame, app: &App, area: Rect) {
    let Some(detail) = &app.detail else {
        return;
    };
    let title = format!(
        "{} · {}",
        detail.symbol,
        match detail.tab {
            DetailTab::Intraday => "分时",
            DetailTab::Kline => "日 K",
        }
    );
    let (values, summary) = match detail.tab {
        DetailTab::Intraday => match &detail.intraday {
            Ok(data) => (
                spark_values(data.points.iter().map(|point| point.price)),
                format!("{} 个分钟点", data.points.len()),
            ),
            Err(error) => (Vec::new(), error.clone()),
        },
        DetailTab::Kline => match &detail.kline {
            Ok(data) => (
                spark_values(data.bars.iter().map(|bar| bar.close)),
                format!("{} 根 · {}", data.bars.len(), data.adjustment.label()),
            ),
            Err(error) => (Vec::new(), error.clone()),
        },
    };
    if values.is_empty() {
        frame.render_widget(
            Paragraph::new(summary).block(Block::default().title(title).borders(Borders::ALL)),
            area,
        );
    } else {
        frame.render_widget(
            Sparkline::default()
                .block(
                    Block::default()
                        .title(format!("{title} · {summary}"))
                        .borders(Borders::ALL),
                )
                .data(&values)
                .max(100),
            area,
        );
    }
}

fn spark_values(values: impl Iterator<Item = f64>) -> Vec<u64> {
    let values: Vec<f64> = values.filter(|value| value.is_finite()).collect();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).max(1e-9);
    values
        .into_iter()
        .map(|value| ((value - min) / span * 100.0).round() as u64)
        .collect()
}

fn io_error(error: std::io::Error) -> ClientError {
    ClientError::new(ErrorCode::Closed, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use panban_watchlist::Market;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn list_renders_chinese_names_and_quotes_without_panicking() {
        let directory = tempfile::tempdir().unwrap();
        let profile = panban_ipc::Profile::new(directory.path()).unwrap();
        let client = Client::new(profile);
        let symbol = Symbol::new("600519", Market::Shanghai);
        let app = App {
            client,
            items: vec![WatchItem::new(symbol.clone(), "贵州茅台", 0)],
            revision: 0,
            selected: 0,
            quotes: HashMap::from([(
                symbol,
                Quote {
                    symbol: Symbol::new("600519", Market::Shanghai),
                    name: "贵州茅台".into(),
                    last: 1480.0,
                    prev_close: 1470.0,
                    open: 1470.0,
                    high: 1481.0,
                    low: 1469.0,
                    volume: 100.0,
                    amount: 1_000_000.0,
                    turnover: None,
                    updated_at: 1,
                },
            )]),
            settings: SharedSettings {
                source: DataSource::Sina,
                refresh_secs: 3,
                revision: 0,
            },
            mode: Mode::List,
            query: String::new(),
            hits: Vec::new(),
            search_selected: 0,
            detail: None,
            status: "测试".into(),
        };
        let backend = TestBackend::new(100, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let content = format!("{:?}", terminal.backend().buffer());
        assert!(content.contains("贵州茅台"));
        assert!(content.contains("1480.00"));
    }

    #[test]
    fn sparkline_normalizes_flat_and_invalid_series() {
        assert_eq!(spark_values([10.0, 10.0].into_iter()), vec![0, 0]);
        assert_eq!(spark_values([f64::NAN].into_iter()), Vec::<u64>::new());
    }

    #[tokio::test]
    async fn key_releases_never_run_actions() {
        let directory = tempfile::tempdir().unwrap();
        let profile = panban_ipc::Profile::new(directory.path()).unwrap();
        let client = Client::new(profile);
        let mut app = App {
            client,
            items: vec![WatchItem::new(
                Symbol::new("600519", Market::Shanghai),
                "贵州茅台",
                0,
            )],
            revision: 0,
            selected: 0,
            quotes: HashMap::new(),
            settings: SharedSettings {
                source: DataSource::Sina,
                refresh_secs: 3,
                revision: 0,
            },
            mode: Mode::Detail,
            query: String::new(),
            hits: Vec::new(),
            search_selected: 0,
            detail: None,
            status: String::new(),
        };
        let release = |code| KeyEvent {
            code,
            modifiers: event::KeyModifiers::empty(),
            kind: event::KeyEventKind::Release,
            state: event::KeyEventState::empty(),
        };
        assert_eq!(
            app.handle_key(release(KeyCode::Esc)).await,
            KeyOutcome::None
        );
        assert_eq!(app.mode, Mode::Detail);
        app.mode = Mode::List;
        assert_eq!(
            app.handle_key(release(KeyCode::Esc)).await,
            KeyOutcome::None
        );
        app.mode = Mode::Search;
        assert_eq!(
            app.handle_key(release(KeyCode::Char('x'))).await,
            KeyOutcome::None
        );
        assert!(app.query.is_empty());
    }

    #[test]
    fn initial_quote_snapshot_marks_mock_data() {
        let directory = tempfile::tempdir().unwrap();
        let profile = panban_ipc::Profile::new(directory.path()).unwrap();
        let mut app = App::new(
            Client::new(profile),
            WatchlistSnapshot {
                revision: 0,
                items: Vec::new(),
            },
            SharedSettings {
                source: DataSource::Sina,
                refresh_secs: 3,
                revision: 0,
            },
        );
        app.apply_quote_batch(QuoteBatch {
            source: DataSource::Sina,
            quotes: Vec::new(),
            as_of: None,
            fetched_at: 0,
            cached: false,
            stale: false,
            mock: true,
        });
        assert_eq!(app.status, "新浪财经 · 模拟数据");
    }
}
