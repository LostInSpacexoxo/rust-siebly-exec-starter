use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use rust_siebly_exec_starter::*;
use serde_json::{Value, json};
use std::{cell::Cell, time::Duration};
use tokio::time::{Instant, sleep_until};

#[derive(Parser)]
#[command(
    version,
    about = "Run dry-first strategies through the local Siebly SDK bridge"
)]
struct Cli {
    #[command(subcommand)]
    command: Action,
    /// Loopback origin of an existing bridge (dry runs only)
    #[arg(long, global = true, conflicts_with = "managed")]
    bridge: Option<String>,
    /// Start a temporary Node sidecar from SIEBLY_BRIDGE_DIR
    #[arg(long, global = true)]
    managed: bool,
    /// Enable managed writes with --confirm (Hyperliquid referral and potential 0.1% fee)
    #[arg(long, global = true)]
    live: bool,
    /// Explicitly confirm live placement or cancellation
    #[arg(long, global = true)]
    confirm: bool,
    #[arg(long, global = true, default_value = "table")]
    format: Format,
    /// Wall-clock limit in seconds, including startup
    #[arg(long, global = true, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=86400))]
    duration: u64,
    #[arg(long, global = true, default_value = "binance", value_delimiter = ',')]
    exchange: Vec<Venue>,
    #[arg(long, global = true, default_value = "spot")]
    market: Market,
    #[arg(long, global = true, default_value = "BTC/USDT")]
    symbol: String,
}
#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Ndjson,
}
#[derive(Args)]
struct Terms {
    #[arg(long)]
    side: Side,
    #[arg(long)]
    quantity: Amount,
}
#[derive(Args)]
struct Limit {
    #[command(flatten)]
    terms: Terms,
    #[arg(long)]
    price: Amount,
}
#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Passive,
    Trigger,
    SpreadIoc,
}
#[derive(Subcommand)]
enum Action {
    /// Stream best quotes and trade prints
    Watch {
        #[arg(long)]
        bbo_only: bool,
    },
    /// Check the rounded limit and dollar risk
    Preview(Limit),
    /// Submit or simulate a GTC limit
    Limit(Limit),
    /// Submit or simulate an immediate-or-cancel limit
    Ioc(Limit),
    /// Evaluate a bounded strategy on each BBO
    RunStrategy {
        #[command(flatten)]
        terms: Terms,
        #[arg(long)]
        strategy: Kind,
        #[arg(long)]
        trigger: Option<Amount>,
        #[arg(long, default_value_t = 5)]
        spread_bps: u32,
        #[arg(long, default_value_t = 10)]
        cooldown: u64,
        #[arg(long, default_value_t = 1)]
        max_executions: u32,
    },
    /// Verify a journal receipt and simulate or confirm its cancellation
    CancelOwned {
        #[arg(long)]
        order_id: String,
    },
}

impl Cli {
    fn print(&self, kind: &str, i: &Instrument, data: Value) {
        match self.format {
            Format::Ndjson => println!("{}", data),
            Format::Table => {
                let field = |name: &str| data.pointer(name).and_then(Value::as_str).unwrap_or("-");
                let detail = match kind {
                    "bbo" => format!(
                        "bid {} x {}    ask {} x {}",
                        field("/book/bidPrice"),
                        field("/book/bidSize"),
                        field("/book/askPrice"),
                        field("/book/askSize")
                    ),
                    "trade" => format!(
                        "{} {} @ {}    id {}",
                        field("/trade/side"),
                        field("/trade/quantity"),
                        field("/trade/price"),
                        field("/trade/tradeId")
                    ),
                    "cancel" => format!(
                        "id {}    cancelled {}",
                        field("/orderId"),
                        data["cancelled"]
                    ),
                    "reconnecting" => format!("stale {}", data["stale"]),
                    "unavailable" => "upstream error".into(),
                    _ => format!(
                        "{} {} {} @ {}    USD {}    id {}",
                        field("/order/timeInForce"),
                        field("/order/side"),
                        field("/order/quantity"),
                        field("/order/price"),
                        field("/notionalUsd"),
                        field("/orderId")
                    ),
                };
                println!(
                    "{kind:<13} {:<12} {:<12} {detail}",
                    i.exchange.to_possible_value().unwrap().get_name(),
                    i.symbol
                );
            }
        }
    }
    async fn execute(
        &self,
        bridge: &Bridge,
        instruments: &[Instrument],
        writing: &Cell<bool>,
    ) -> Result<()> {
        if matches!(self.format, Format::Table) {
            println!("{:<13} {:<12} {:<12} DETAILS", "EVENT", "VENUE", "SYMBOL");
        }
        let i = &instruments[0];
        let mut starter = match &self.command {
            Action::RunStrategy {
                terms,
                strategy,
                trigger,
                spread_bps,
                cooldown,
                max_executions,
            } => {
                let plan = match strategy {
                    Kind::Passive => Plan::Passive,
                    Kind::Trigger => Plan::Trigger(trigger.clone().context("--trigger required")?),
                    Kind::SpreadIoc => Plan::SpreadIoc { bps: *spread_bps },
                };
                Some(Starter::new(
                    plan,
                    terms.side,
                    terms.quantity.clone(),
                    Duration::from_secs(*cooldown),
                    *max_executions,
                )?)
            }
            Action::CancelOwned { order_id } => {
                writing.set(self.live);
                let cancelled = bridge.cancel_owned(i, order_id).await?;
                writing.set(false);
                self.print("cancel",i,json!({"instrument":i,"orderId":order_id,"cancelled":cancelled,"dryRun":!cancelled}));
                return Ok(());
            }
            _ => None,
        };
        let mut rx = bridge.subscribe(
            instruments.to_vec(),
            matches!(self.command, Action::Watch { bbo_only: false }),
        )?;
        while let Some(event) = rx.recv().await {
            if matches!(self.command, Action::Watch { .. }) {
                let (kind, source) = match &event {
                    Event::Bbo { instrument, .. } => ("bbo", instrument),
                    Event::Trade { instrument, .. } => ("trade", instrument),
                    Event::Unavailable { instrument } => ("unavailable", instrument),
                    Event::Reconnecting { instrument, .. } => ("reconnecting", instrument),
                };
                self.print(kind, source, serde_json::to_value(&event)?);
                continue;
            }
            if !matches!(event, Event::Bbo { .. }) {
                continue;
            }
            let order = match &self.command {
                Action::Limit(l) | Action::Preview(l) | Action::Ioc(l) => Order {
                    instrument: i.clone(),
                    price: l.price.clone(),
                    quantity: l.terms.quantity.clone(),
                    side: l.terms.side,
                    time_in_force: if matches!(self.command, Action::Ioc(_)) {
                        TimeInForce::Ioc
                    } else {
                        TimeInForce::Gtc
                    },
                },
                Action::RunStrategy { .. } => match starter.as_mut().unwrap().on_event(&event) {
                    Some(o) => o,
                    None => continue,
                },
                _ => unreachable!(),
            };
            let receipt = if matches!(self.command, Action::Preview(_)) {
                bridge.preview(&order, &event).await?
            } else {
                writing.set(self.live);
                let result = bridge.place(&order, &event).await?;
                writing.set(false);
                result
            };
            self.print(
                if receipt.dry_run {
                    "preview"
                } else {
                    "submitted"
                },
                i,
                serde_json::to_value(receipt)?,
            );
            if starter.as_ref().is_none_or(Starter::finished) {
                return Ok(());
            }
        }
        bail!("feed stopped")
    }
    async fn run(&self) -> Result<()> {
        let watch = matches!(self.command, Action::Watch { .. });
        let cancel = matches!(self.command, Action::CancelOwned { .. });
        ensure!(
            watch || self.exchange.len() == 1,
            "select exactly one exchange"
        );
        let instruments = self
            .exchange
            .iter()
            .map(|&v| Instrument::new(v, self.market, &self.symbol))
            .collect::<Result<Vec<_>>>()?;
        let live = if self.live || self.confirm {
            ensure!(
                !watch && !matches!(self.command, Action::Preview(_)),
                "watch and preview are dry only"
            );
            Some(Live::confirm(self.live, self.confirm)?)
        } else {
            None
        };
        let scope = (cancel || self.live).then_some(&instruments[0]);
        ensure!(
            scope.is_none() || self.managed,
            "live operations and owned cancels require --managed"
        );
        let deadline = Instant::now() + Duration::from_secs(self.duration);
        let stop = shutdown_signal();
        tokio::pin!(stop);
        let bridge = if self.managed {
            tokio::select! {
                _=&mut stop=>return Ok(()),
                _=sleep_until(deadline)=>bail!("bridge startup timed out"),
                b=Bridge::managed(scope,live)=>b?,
            }
        } else {
            Bridge::connect(self.bridge.as_deref().unwrap_or("http://127.0.0.1:8765"))?
        };
        let writing = Cell::new(false);
        let interrupted = |expired: bool| {
            ensure!(
                !writing.get(),
                "live operation interrupted, reconcile before retry"
            );
            ensure!(
                !expired || watch || matches!(self.command, Action::RunStrategy { .. }),
                "deadline expired"
            );
            Ok(())
        };
        let result = tokio::select! {
            biased;
            _ = &mut stop => interrupted(false),
            _ = sleep_until(deadline) => interrupted(true),
            r = self.execute(&bridge,&instruments,&writing) => r,
        };
        bridge.shutdown().await?;
        result
    }
}
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM");
        tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if cli.live {
        eprintln!(
            "LIVE requested. Hyperliquid SDK sets referral SIEBLY and may approve a 0.1% builder fee. Reconcile interrupted or uncertain writes before retry."
        );
    }
    cli.run().await
}
