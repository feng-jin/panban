//! Watchlist model: symbols, market identity and the ordering rules.
//!
//! The unique key of a stock is [`Symbol`] (code + market), never the display
//! name: A-share names change and are not unique across boards.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The exchange a security is listed on.
///
/// ChiNext (创业板) and STAR (科创板) are *boards*, not markets: they belong to
/// Shenzhen and Shanghai respectively and share the same Eastmoney `secid`
/// prefix. [`Board`] carries that distinction for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Market {
    Shanghai,
    Shenzhen,
    Beijing,
}

impl Market {
    /// Eastmoney's `secid` market prefix. Beijing shares Shenzhen's `0`.
    pub fn secid_prefix(self) -> u8 {
        match self {
            Market::Shanghai => 1,
            Market::Shenzhen | Market::Beijing => 0,
        }
    }

    pub fn from_secid_prefix(prefix: u8) -> Option<Self> {
        match prefix {
            1 => Some(Market::Shanghai),
            0 => Some(Market::Shenzhen),
            _ => None,
        }
    }

    /// Best-effort classification of a bare code, used when a source only
    /// returns the number (for example a pasted code in search).
    pub fn infer_from_code(code: &str) -> Option<Self> {
        let code = code.trim();
        if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        match &code[..3] {
            "600" | "601" | "603" | "605" | "688" | "689" => Some(Market::Shanghai),
            "000" | "001" | "002" | "003" | "300" | "301" | "399" => Some(Market::Shenzhen),
            "899" | "920" | "430" | "830" | "831" | "832" | "833" | "834" | "835" | "836"
            | "837" | "838" | "839" | "870" | "871" | "872" | "873" | "874" | "875" => {
                Some(Market::Beijing)
            }
            _ => None,
        }
    }
}

impl fmt::Display for Market {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Market::Shanghai => "SH",
            Market::Shenzhen => "SZ",
            Market::Beijing => "BJ",
        })
    }
}

/// The board a stock trades on. Display only; it never changes routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Board {
    ShanghaiMain,
    Star,
    ShenzhenMain,
    ChiNext,
    Beijing,
}

impl Board {
    pub fn from_code(code: &str) -> Option<Self> {
        if code.len() != 6 {
            return None;
        }
        match &code[..3] {
            "688" | "689" => Some(Board::Star),
            "600" | "601" | "603" | "605" => Some(Board::ShanghaiMain),
            "300" | "301" => Some(Board::ChiNext),
            "000" | "001" | "002" | "003" => Some(Board::ShenzhenMain),
            "899" => None,
            _ if Market::infer_from_code(code) == Some(Market::Beijing) => Some(Board::Beijing),
            _ => None,
        }
    }

    /// Short Chinese label used next to a stock code.
    pub fn label(self) -> &'static str {
        match self {
            Board::ShanghaiMain => "沪A",
            Board::Star => "科创",
            Board::ShenzhenMain => "深A",
            Board::ChiNext => "创业",
            Board::Beijing => "北交",
        }
    }
}

/// Unique identity of a watched stock.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Symbol {
    pub code: String,
    pub market: Market,
}

impl Symbol {
    pub fn new(code: impl Into<String>, market: Market) -> Self {
        Self {
            code: code.into(),
            market,
        }
    }

    /// Parses `1.600519` (Eastmoney `secid`) or a bare six-digit code.
    ///
    /// Beijing shares the `0.` prefix with Shenzhen, so the code range decides
    /// between them; trusting the prefix would relabel `0.920799` as 深A.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if let Some((prefix, code)) = value.split_once('.') {
            let prefix: u8 = prefix.parse().ok()?;
            let quoted_market = Market::from_secid_prefix(prefix)?;
            let quoted = Self::new(code.to_owned(), quoted_market);
            if quoted.is_index() {
                return Some(quoted);
            }
            let market = Market::infer_from_code(code)?;
            return (market.secid_prefix() == prefix).then(|| Self::new(code.to_owned(), market));
        }
        Some(Self::new(value.to_owned(), Market::infer_from_code(value)?))
    }

    /// Eastmoney request identifier, e.g. `1.600519`.
    pub fn secid(&self) -> String {
        format!("{}.{}", self.market.secid_prefix(), self.code)
    }

    pub fn is_index(&self) -> bool {
        if self.code.len() != 6 || !self.code.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        match self.market {
            Market::Shanghai => self.code.starts_with("000"),
            Market::Shenzhen => self.code.starts_with("399"),
            Market::Beijing => self.code.starts_with("899"),
        }
    }

    pub fn board(&self) -> Option<Board> {
        (!self.is_index())
            .then(|| Board::from_code(&self.code))
            .flatten()
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.code)
    }
}

/// One row of the watchlist. Order is the row order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchItem {
    pub symbol: Symbol,
    pub name: String,
    /// Unix seconds at which the user added the stock.
    pub added_at: i64,
}

impl WatchItem {
    pub fn new(symbol: Symbol, name: impl Into<String>, added_at: i64) -> Self {
        Self {
            symbol,
            name: name.into(),
            added_at,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WatchlistError {
    #[error("{0} is already in the watchlist")]
    AlreadyWatched(String),
    #[error("{0} is not in the watchlist")]
    NotWatched(String),
}

/// Ordered collection of watched stocks with uniqueness on [`Symbol`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watchlist {
    items: Vec<WatchItem>,
}

impl Watchlist {
    pub fn new(items: impl IntoIterator<Item = WatchItem>) -> Result<Self, WatchlistError> {
        let mut list = Self::default();
        for item in items {
            list.add(item)?;
        }
        Ok(list)
    }

    pub fn items(&self) -> &[WatchItem] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn contains(&self, symbol: &Symbol) -> bool {
        self.items.iter().any(|item| &item.symbol == symbol)
    }

    pub fn get(&self, symbol: &Symbol) -> Option<&WatchItem> {
        self.items.iter().find(|item| &item.symbol == symbol)
    }

    pub fn add(&mut self, item: WatchItem) -> Result<(), WatchlistError> {
        if self.contains(&item.symbol) {
            return Err(WatchlistError::AlreadyWatched(item.symbol.to_string()));
        }
        self.items.push(item);
        Ok(())
    }

    pub fn remove(&mut self, symbol: &Symbol) -> Result<WatchItem, WatchlistError> {
        let index = self
            .items
            .iter()
            .position(|item| &item.symbol == symbol)
            .ok_or_else(|| WatchlistError::NotWatched(symbol.to_string()))?;
        Ok(self.items.remove(index))
    }

    pub fn restore(&mut self, item: WatchItem, position: usize) -> Result<(), WatchlistError> {
        if self.contains(&item.symbol) {
            return Err(WatchlistError::AlreadyWatched(item.symbol.to_string()));
        }
        let position = position.min(self.items.len());
        self.items.insert(position, item);
        Ok(())
    }

    /// Moves the row at `from` to `to`, clamping both into range.
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || from == to {
            return false;
        }
        let clamped_to = to.min(self.items.len().saturating_sub(1));
        let item = self.items.remove(from);
        self.items.insert(clamped_to, item);
        true
    }

    /// Names captured at add time can go stale; accept fresher ones from the
    /// quote feed without changing order.
    pub fn update_name(&mut self, symbol: &Symbol, name: &str) {
        if let Some(item) = self.items.iter_mut().find(|item| &item.symbol == symbol)
            && item.name != name
        {
            item.name = name.to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(code: &str, market: Market, name: &str) -> WatchItem {
        WatchItem::new(Symbol::new(code, market), name, 0)
    }

    #[test]
    fn symbol_round_trips_secid() {
        let symbol = Symbol::new("600519", Market::Shanghai);
        assert_eq!(symbol.secid(), "1.600519");
        assert_eq!(Symbol::parse("1.600519"), Some(symbol));

        let beijing = Symbol::new("920799", Market::Beijing);
        assert_eq!(beijing.secid(), "0.920799");
        // The shared `0.` prefix must not turn a Beijing code into 深A.
        assert_eq!(Symbol::parse("0.920799"), Some(beijing));
        assert_eq!(
            Symbol::parse("0.300750").map(|symbol| symbol.market),
            Some(Market::Shenzhen)
        );
        assert_eq!(Symbol::parse("1.not-a-stock"), None);
        assert_eq!(Symbol::parse("1."), None);
        assert_eq!(
            Symbol::parse("1.000001"),
            Some(Symbol::new("000001", Market::Shanghai))
        );
        assert_eq!(
            Symbol::parse("399006"),
            Some(Symbol::new("399006", Market::Shenzhen))
        );
        assert_eq!(
            Symbol::parse("0.899050"),
            Some(Symbol::new("899050", Market::Beijing))
        );
    }

    #[test]
    fn market_inference_covers_supported_stocks_and_indices() {
        assert_eq!(Market::infer_from_code("600519"), Some(Market::Shanghai));
        assert_eq!(Market::infer_from_code("688981"), Some(Market::Shanghai));
        assert_eq!(Market::infer_from_code("300750"), Some(Market::Shenzhen));
        assert_eq!(Market::infer_from_code("000001"), Some(Market::Shenzhen));
        assert_eq!(Market::infer_from_code("920799"), Some(Market::Beijing));
        assert_eq!(Market::infer_from_code("399006"), Some(Market::Shenzhen));
        assert_eq!(Market::infer_from_code("899050"), Some(Market::Beijing));
        assert_eq!(Market::infer_from_code("00700"), None);
        assert_eq!(Market::infer_from_code("60051"), None);
    }

    #[test]
    fn boards_are_display_only() {
        assert_eq!(Board::from_code("688981"), Some(Board::Star));
        assert_eq!(Board::from_code("300750"), Some(Board::ChiNext));
        assert_eq!(Board::from_code("600519"), Some(Board::ShanghaiMain));
        assert_eq!(Board::from_code("920799"), Some(Board::Beijing));

        let shanghai_index = Symbol::new("000001", Market::Shanghai);
        let shenzhen_stock = Symbol::new("000001", Market::Shenzhen);
        assert!(shanghai_index.is_index());
        assert_eq!(shanghai_index.board(), None);
        assert!(!shenzhen_stock.is_index());
        assert_eq!(shenzhen_stock.board(), Some(Board::ShenzhenMain));
        assert_eq!(Symbol::new("399006", Market::Shenzhen).board(), None);
        assert_eq!(Symbol::new("899050", Market::Beijing).board(), None);
    }

    #[test]
    fn duplicate_symbols_are_rejected() {
        let mut list = Watchlist::default();
        list.add(item("600519", Market::Shanghai, "贵州茅台"))
            .unwrap();
        let error = list
            .add(item("600519", Market::Shanghai, "贵州茅台"))
            .unwrap_err();
        assert_eq!(error, WatchlistError::AlreadyWatched("600519".into()));
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn same_code_on_different_markets_is_a_different_stock() {
        let mut list = Watchlist::default();
        list.add(item("000001", Market::Shenzhen, "平安银行"))
            .unwrap();
        list.add(item("000001", Market::Beijing, "另一只")).unwrap();
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn reorder_moves_rows_and_clamps() {
        let mut list = Watchlist::new([
            item("600519", Market::Shanghai, "a"),
            item("300750", Market::Shenzhen, "b"),
            item("000001", Market::Shenzhen, "c"),
        ])
        .unwrap();
        assert!(list.reorder(2, 0));
        assert_eq!(
            list.items()
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["c", "a", "b"]
        );
        assert!(list.reorder(0, 99));
        assert_eq!(list.items()[2].name, "c");
        assert!(!list.reorder(9, 1), "out-of-range source is a no-op");
        assert!(!list.reorder(1, 1), "same index is a no-op");
    }

    #[test]
    fn constructor_rejects_duplicate_rows() {
        let result = Watchlist::new([
            item("600519", Market::Shanghai, "a"),
            item("600519", Market::Shanghai, "b"),
        ]);
        assert_eq!(
            result.unwrap_err(),
            WatchlistError::AlreadyWatched("600519".into())
        );
    }

    #[test]
    fn restore_reinserts_at_the_original_position() {
        let mut list = Watchlist::new([
            item("600519", Market::Shanghai, "a"),
            item("300750", Market::Shenzhen, "b"),
            item("000001", Market::Shenzhen, "c"),
        ])
        .unwrap();
        let removed = list
            .remove(&Symbol::new("300750", Market::Shenzhen))
            .unwrap();
        list.restore(removed, 1).unwrap();
        assert_eq!(
            list.items()
                .iter()
                .map(|item| item.symbol.code.as_str())
                .collect::<Vec<_>>(),
            vec!["600519", "300750", "000001"]
        );
        assert_eq!(
            list.restore(item("300750", Market::Shenzhen, "duplicate"), 0),
            Err(WatchlistError::AlreadyWatched("300750".into()))
        );
    }

    #[test]
    fn remove_reports_missing_symbol() {
        let mut list = Watchlist::default();
        let symbol = Symbol::new("600519", Market::Shanghai);
        assert_eq!(
            list.remove(&symbol),
            Err(WatchlistError::NotWatched("600519".into()))
        );
    }
}
