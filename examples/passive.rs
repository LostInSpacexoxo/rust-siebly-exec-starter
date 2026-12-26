//! Run a single passive decision against a temporary dry-run bridge.
use rust_siebly_exec_starter::{Bridge, Instrument, Market, Plan, Side, Starter, Strategy, Venue};
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let bridge = Bridge::managed(None, None).await?;
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        let mut feed = bridge.subscribe(
            vec![Instrument::new(Venue::Binance, Market::Spot, "BTC/USDT")?],
            false,
        )?;
        let mut starter = Starter::new(
            Plan::Passive,
            Side::Buy,
            "0.0002".parse()?,
            Duration::from_secs(10),
            1,
        )?;
        while let Some(event) = feed.recv().await {
            if let Some(order) = starter.on_event(&event) {
                let receipt = bridge.place(&order, &event).await?;
                println!("{}", serde_json::to_string(&receipt)?);
                return Ok(());
            }
        }
        anyhow::bail!("stream ended")
    })
    .await;
    bridge.shutdown().await?;
    result?
}
