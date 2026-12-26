//! Watch two subscriptions on an existing bridge for up to ten seconds.
use rust_siebly_exec_starter::{Bridge, Instrument, Market, Venue};
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let bridge = Bridge::connect("http://127.0.0.1:8765")?;
    let mut feed = bridge.subscribe(
        vec![
            Instrument::new(Venue::Binance, Market::Spot, "BTC/USDT")?,
            Instrument::new(Venue::Kraken, Market::Spot, "BTC/USD")?,
        ],
        true,
    )?;
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = feed.recv().await {
            println!("{event:?}");
        }
    })
    .await;
    Ok(())
}
