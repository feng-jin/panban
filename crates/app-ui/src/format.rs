//! Number and time formatting shared by the watchlist and the charts.

/// Prices keep two decimals; A-share quotes are quoted in cents.
pub fn price(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "--".to_string();
    }
    format!("{value:.2}")
}

/// Percentage with an explicit sign, two decimals.
pub fn percent(value: f64) -> String {
    if !value.is_finite() {
        return "--".to_string();
    }
    if value > 0.0 {
        format!("+{value:.2}%")
    } else {
        format!("{value:.2}%")
    }
}

/// Change amount with an explicit sign.
pub fn change(value: f64) -> String {
    if !value.is_finite() {
        return "--".to_string();
    }
    if value > 0.0 {
        format!("+{value:.2}")
    } else {
        format!("{value:.2}")
    }
}

/// Volume is stored in lots (手); large numbers read better in 万手/亿手.
pub fn volume(lots: f64) -> String {
    if !lots.is_finite() || lots <= 0.0 {
        return "--".to_string();
    }
    if lots >= 100_000_000.0 {
        format!("{:.2}亿手", lots / 100_000_000.0)
    } else if lots >= 10_000.0 {
        format!("{:.2}万手", lots / 10_000.0)
    } else {
        format!("{lots:.0}手")
    }
}

/// Amount is in yuan.
pub fn amount(yuan: f64) -> String {
    if !yuan.is_finite() || yuan <= 0.0 {
        return "--".to_string();
    }
    if yuan >= 100_000_000.0 {
        format!("{:.2}亿", yuan / 100_000_000.0)
    } else if yuan >= 10_000.0 {
        format!("{:.2}万", yuan / 10_000.0)
    } else {
        format!("{yuan:.0}")
    }
}

/// `09:30` for intraday axes, `12-02` for daily axes.
pub fn intraday_time(timestamp_ms: i64) -> String {
    use chrono::{FixedOffset, TimeZone};
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return "--:--".to_string();
    };
    offset
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".to_string())
}

pub fn day_label(timestamp_ms: i64) -> String {
    use chrono::{FixedOffset, TimeZone};
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return "--".to_string();
    };
    offset
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|time| time.format("%m-%d").to_string())
        .unwrap_or_else(|| "--".to_string())
}

pub fn full_datetime(timestamp_ms: i64) -> String {
    use chrono::{FixedOffset, TimeZone};
    let Some(offset) = FixedOffset::east_opt(8 * 3600) else {
        return "--".to_string();
    };
    offset
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|time| time.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "--".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_never_print_zero_for_missing_data() {
        assert_eq!(price(0.0), "--");
        assert_eq!(price(f64::NAN), "--");
        assert_eq!(price(1481.7), "1481.70");
    }

    #[test]
    fn percentages_and_changes_carry_a_sign() {
        assert_eq!(percent(2.31), "+2.31%");
        assert_eq!(percent(-0.82), "-0.82%");
        assert_eq!(percent(0.0), "0.00%");
        assert_eq!(change(0.72), "+0.72");
        assert_eq!(change(-1.2), "-1.20");
    }

    #[test]
    fn volumes_and_amounts_use_chinese_units() {
        assert_eq!(volume(39828.0), "3.98万手");
        assert_eq!(volume(120.0), "120手");
        assert_eq!(amount(5_897_556_354.0), "58.98亿");
        assert_eq!(amount(12_345.0), "1.23万");
        assert_eq!(volume(0.0), "--");
    }

    #[test]
    fn timestamps_are_rendered_in_market_time() {
        // 2026-12-02T09:30:00+08:00
        let ms = 1_796_175_000_000;
        assert_eq!(intraday_time(ms), "09:30");
        assert_eq!(day_label(ms), "12-02");
        assert_eq!(full_datetime(ms), "2026-12-02 09:30");
    }
}
