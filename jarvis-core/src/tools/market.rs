//! Prices of currencies like Bitcoin (CoinGecko) and of shares (Yahoo Finance), without
//! keys; also what the `coin` and `stock` watches read.

use std::time::Duration;

use serde_json::{json, Value};

use super::{arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

const COINS: &[(&str, &str)] = &[
    ("btc", "bitcoin"), ("eth", "ethereum"), ("sol", "solana"), ("xrp", "ripple"), ("bnb", "binancecoin"), ("ada", "cardano"),
    ("doge", "dogecoin"), ("ton", "the-open-network"), ("trx", "tron"), ("ltc", "litecoin"), ("dot", "polkadot"), ("usdt", "tether"),
    ("بيتكوين", "bitcoin"), ("بتكوين", "bitcoin"), ("إيثيريوم", "ethereum"), ("ايثيريوم", "ethereum"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub name: String,
    pub price: f64,
    pub currency: String,
    /// Percent since yesterday.
    pub change: Option<f64>,
}

impl Quote {
    pub fn line(&self) -> String {
        let change = self.change.map(|c| format!(" ({c:+.1}% in a day)")).unwrap_or_default();
        format!("{}: {} {}{change}", self.name, amount(self.price), self.currency)
    }
}

/// Cents matter for small prices, not for large ones.
pub fn amount(price: f64) -> String {
    if price >= 1.0 { format!("{price:.2}") } else { format!("{price:.6}") }
}

async fn get(url: reqwest::Url) -> Result<Value, String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("Mozilla/5.0").build().map_err(|e| e.to_string())?;
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    response.json().await.map_err(|e| e.to_string())
}

pub fn valid_symbol(symbol: &str) -> bool {
    let ok = |c: char| c.is_alphanumeric() || "-._^=".contains(c);
    !symbol.is_empty() && symbol.chars().count() <= 40 && symbol.chars().all(ok) && symbol.chars().any(char::is_alphanumeric)
}

fn coin_id(raw: &str) -> String {
    let name = raw.trim().to_lowercase();
    COINS.iter().find(|(short, _)| *short == name).map_or(name.clone(), |(_, id)| id.to_string())
}

pub async fn coin(symbol: &str) -> Result<Quote, String> {
    let id = coin_id(symbol);
    let url = reqwest::Url::parse_with_params("https://api.coingecko.com/api/v3/simple/price",
        [("ids", id.as_str()), ("vs_currencies", "usd"), ("include_24hr_change", "true")]).map_err(|e| e.to_string())?;
    let data = get(url).await?;
    let price = data[&id]["usd"].as_f64().ok_or_else(|| format!("no coin called {symbol:?} (use its CoinGecko name, e.g. bitcoin)"))?;
    Ok(Quote { name: id.clone(), price, currency: "USD".into(), change: data[&id]["usd_24h_change"].as_f64() })
}

pub async fn stock(symbol: &str) -> Result<Quote, String> {
    let mut url = reqwest::Url::parse("https://query1.finance.yahoo.com/v8/finance/chart/").map_err(|e| e.to_string())?;
    url.path_segments_mut().map_err(|()| "bad address")?.pop_if_empty().push(&symbol.trim().to_uppercase());
    url.set_query(Some("range=1d&interval=1d"));
    read_stock(&get(url).await.map_err(|e| format!("{symbol}: {e} (use the Yahoo symbol, e.g. AAPL or 2222.SR)"))?)
}

fn read_stock(data: &Value) -> Result<Quote, String> {
    let meta = &data["chart"]["result"][0]["meta"];
    let price = meta["regularMarketPrice"].as_f64().ok_or("no price for this symbol")?;
    let text = |key: &str| meta[key].as_str().unwrap_or("").to_string();
    let before = meta["chartPreviousClose"].as_f64().filter(|p| *p > 0.0);
    let name = match text("longName") { n if n.is_empty() => text("symbol"), n => format!("{n} ({})", text("symbol")) };
    Ok(Quote { name, price, currency: text("currency"), change: before.map(|b| (price - b) / b * 100.0) })
}

async fn price(args: Value) -> Result<String, String> {
    let symbol = arg_str(&args, "symbol").trim().to_string();
    if !valid_symbol(&symbol) {
        return Err("symbol must be one name, like bitcoin or AAPL".into());
    }
    let quote = if arg_str(&args, "kind") == "stock" { stock(&symbol).await } else { coin(&symbol).await }?;
    Ok(quote.line())
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new("market_price", "The price now of a cryptocurrency (kind=coin: bitcoin, eth…) or a share or index (kind=stock, the Yahoo \
            symbol: AAPL, 2222.SR). To hear when it moves, use watch_add.",
            schema(json!({"kind": {"type": "string", "enum": ["coin", "stock"]}, "symbol": {"type": "string"}}), &["kind", "symbol"]),
            Risk::Read, price)
            .tags(&["web"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_lines() {
        assert_eq!(coin_id("BTC"), "bitcoin");
        assert_eq!(coin_id("بيتكوين"), "bitcoin");
        assert_eq!(coin_id("Monero"), "monero");
        assert!(valid_symbol("2222.SR") && valid_symbol("^GSPC") && !valid_symbol("a/b") && !valid_symbol(".."));
        let data = json!({"chart": {"result": [{"meta": {"symbol": "AAPL", "longName": "Apple Inc.", "currency": "USD",
            "regularMarketPrice": 110.0, "chartPreviousClose": 100.0}}]}});
        assert_eq!(read_stock(&data).unwrap().line(), "Apple Inc. (AAPL): 110.00 USD (+10.0% in a day)");
        assert!(read_stock(&json!({})).is_err());
        assert_eq!(amount(0.0000123), "0.000012");
    }
}
