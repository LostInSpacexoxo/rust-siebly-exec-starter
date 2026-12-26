//! Bounded market subscriptions and guarded limit execution via a local SDK bridge.
mod bridge;
mod execution;
mod journal;
mod strategy;
mod stream;

pub use bridge::{Bridge, Live};
pub use execution::{Order, Receipt, TimeInForce};
pub use strategy::{Plan, Starter, Strategy};
pub use stream::{Bbo, Event, Trade};

use anyhow::{Result, ensure};
use bigdecimal::BigDecimal;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Venue {
    Gateio,
    Kucoin,
    Coinbase,
    Hyperliquid,
    Kraken,
    Htx,
    Binance,
    Bybit,
    Okx,
    Bitget,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Market {
    Spot,
    Perp,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Instrument {
    pub exchange: Venue,
    pub market: Market,
    pub symbol: String,
}

impl Instrument {
    pub fn new(exchange: Venue, market: Market, symbol: &str) -> Result<Self> {
        let symbol = symbol.to_ascii_uppercase();
        ensure!(
            symbol.len() <= 80
                && symbol.split_once('/').is_some_and(|(a, b)| [a, b]
                    .iter()
                    .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric()))),
            "expected BASE/QUOTE"
        );
        Ok(Self {
            exchange,
            market,
            symbol,
        })
    }
}

/// Positive plain decimal, bounded before parsing to avoid extreme exponents.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Amount(BigDecimal);
impl FromStr for Amount {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        ensure!(
            s.len() <= 80
                && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && !s.ends_with('.'),
            "expected positive decimal"
        );
        let n = BigDecimal::from_str(s)?;
        ensure!(n > 0, "expected positive decimal");
        Ok(Self(n.normalized()))
    }
}
impl TryFrom<String> for Amount {
    type Error = anyhow::Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}
impl From<Amount> for String {
    fn from(a: Amount) -> String {
        a.to_string()
    }
}
impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.to_plain_string())
    }
}

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_boundary() {
        for value in ["-1", "0", "NaN", "inf", "1e9999", "2..3", ""] {
            assert!(value.parse::<Amount>().is_err());
        }
        let price: Amount = "0.00000000000000000000123".parse().unwrap();
        assert_eq!(price.to_string(), "0.00000000000000000000123");
    }
}
