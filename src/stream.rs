use crate::{Amount, Bridge, Instrument, Market, Side, bridge::Http, now};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    time::Duration,
};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, timeout_at},
};

const STALE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bbo {
    pub bid_price: Amount,
    pub bid_size: Amount,
    pub ask_price: Amount,
    pub ask_size: Amount,
}
impl Bbo {
    pub fn within_spread(&self, bps: u32) -> bool {
        let (a, b) = (&self.ask_price.0, &self.bid_price.0);
        a >= b && (a - b) * 20000 <= (a + b) * bps
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trade {
    pub trade_id: String,
    pub side: Side,
    pub price: Amount,
    pub quantity: Amount,
    pub timestamp: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "channel", content = "data", rename_all = "lowercase")]
enum Payload {
    Bbo(Bbo),
    Trades(Trade),
}

#[derive(Deserialize)]
struct Message {
    exchange: crate::Venue,
    symbol: String,
    market: String,
    ts: u64,
    #[serde(flatten)]
    payload: Payload,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Bbo {
        instrument: Instrument,
        ts: u64,
        book: Bbo,
    },
    Trade {
        instrument: Instrument,
        ts: u64,
        trade: Trade,
    },
    Unavailable {
        instrument: Instrument,
    },
    Reconnecting {
        instrument: Instrument,
        stale: bool,
    },
}

pub(crate) fn fresh(ts: u64) -> Result<()> {
    ensure!(
        now()?
            .checked_sub(ts)
            .is_some_and(|age| age <= STALE.as_millis() as u64),
        "stale or future BBO"
    );
    Ok(())
}

#[derive(Default)]
struct Prints {
    ids: HashSet<String>,
    queue: VecDeque<String>,
}
impl Prints {
    fn insert(&mut self, id: &str) -> bool {
        if !self.ids.insert(id.into()) {
            return false;
        }
        self.queue.push_back(id.into());
        if self.queue.len() > 4096 {
            self.ids.remove(&self.queue.pop_front().unwrap());
        }
        true
    }
}

// Decode bytes before UTF-8 conversion so chunk boundaries can split code points.
#[derive(Default)]
struct Parser {
    line: Vec<u8>,
    event: String,
    data: String,
    unavailable: bool,
}
impl Parser {
    fn byte(&mut self, b: u8) -> Result<Option<Message>> {
        if b != b'\n' {
            ensure!(
                self.line.len() + self.data.len() < 65536,
                "SSE frame too large"
            );
            self.line.push(b);
            return Ok(None);
        }
        let bytes = std::mem::take(&mut self.line);
        let line = std::str::from_utf8(&bytes)?.trim_end_matches('\r');
        if line.is_empty() {
            let event = std::mem::take(&mut self.event);
            let data = std::mem::take(&mut self.data);
            match event.as_str() {
                "error" => self.unavailable = true,
                "market" => return Ok(Some(serde_json::from_str(&data)?)),
                _ => {}
            }
        } else if let Some(value) = line.strip_prefix("event:") {
            self.event = value.trim().into()
        } else if let Some(value) = line.strip_prefix("data:") {
            self.data.push_str(value.trim_start());
            self.data.push('\n')
        }
        Ok(None)
    }
}

struct Feed {
    instrument: Instrument,
    trades: bool,
    prints: Prints,
    tx: mpsc::Sender<Event>,
    failures: u32,
    last_bbo: Option<u64>,
}
impl Feed {
    async fn read(&mut self, http: &Http) -> Result<()> {
        let mut deadline = Instant::now() + STALE;
        let i = &self.instrument;
        let market = match i.market {
            Market::Spot => "spot",
            Market::Perp => "linear",
        };
        let channels = if self.trades { "bbo,trades" } else { "bbo" };
        let query = serde_json::json!({"exchange":i.exchange,"market":market,"symbol":i.symbol,"channels":channels,"intervalMs":1000});
        let mut response = timeout_at(
            deadline,
            http.request(reqwest::Method::GET, "/v1/stream/market")
                .query(&query)
                .send(),
        )
        .await??
        .error_for_status()?;
        let mut parser = Parser::default();
        while let Some(bytes) = timeout_at(deadline, response.chunk()).await?? {
            for b in bytes {
                let Some(msg) = parser.byte(b)? else {
                    // The bridge can switch a failed WebSocket to polling on this SSE connection.
                    if std::mem::take(&mut parser.unavailable) {
                        self.tx
                            .send(Event::Unavailable {
                                instrument: i.clone(),
                            })
                            .await?;
                    }
                    continue;
                };
                ensure!(
                    msg.exchange == i.exchange && msg.symbol == i.symbol && msg.market == market,
                    "unexpected instrument"
                );
                let ts = msg.ts;
                fresh(ts)?;
                let instrument = i.clone();
                let event = match msg.payload {
                    Payload::Bbo(book) => {
                        ensure!(book.bid_price <= book.ask_price, "crossed book");
                        if self.last_bbo.is_some_and(|prev| ts <= prev) {
                            continue;
                        }
                        self.last_bbo = Some(ts);
                        deadline = Instant::now() + STALE;
                        self.failures = 0;
                        Event::Bbo {
                            instrument,
                            ts,
                            book,
                        }
                    }
                    Payload::Trades(trade) => {
                        ensure!(
                            self.trades
                                && !trade.trade_id.is_empty()
                                && trade.trade_id.len() <= 256
                                && trade.timestamp.parse::<u64>()? > 0,
                            "invalid print"
                        );
                        if !self.prints.insert(&trade.trade_id) {
                            continue;
                        }
                        Event::Trade {
                            instrument,
                            ts,
                            trade,
                        }
                    }
                };
                self.tx.send(event).await?;
            }
            ensure!(Instant::now() < deadline, "no fresh BBO");
        }
        Ok(())
    }
    async fn run(mut self, http: Http) {
        loop {
            let tx = self.tx.clone();
            tokio::select! {
                _=tx.closed()=>return,
                _=self.read(&http)=>{}
            }
            let stale = self.last_bbo.is_none_or(|ts| fresh(ts).is_err());
            if tx
                .send(Event::Reconnecting {
                    instrument: self.instrument.clone(),
                    stale,
                })
                .await
                .is_err()
            {
                return;
            }
            let cap = 250u64 << self.failures.min(6);
            self.failures = self.failures.saturating_add(1);
            tokio::select! {_=tx.closed()=>return,_=sleep(Duration::from_millis(fastrand::u64(cap/2..=cap)))=>{}}
        }
    }
}

impl Bridge {
    /// One reconnect loop per instrument. Dropping the receiver stops all of them.
    pub fn subscribe(
        &self,
        instruments: Vec<Instrument>,
        trades: bool,
    ) -> Result<mpsc::Receiver<Event>> {
        ensure!(
            (1..=32).contains(&instruments.len()),
            "expected 1 to 32 subscriptions"
        );
        let (tx, rx) = mpsc::channel(128);
        for (index, i) in instruments.iter().enumerate() {
            ensure!(!instruments[..index].contains(i), "duplicate subscription");
            let feed = Feed {
                instrument: i.clone(),
                trades,
                prints: Prints::default(),
                tx: tx.clone(),
                failures: 0,
                last_bbo: None,
            };
            tokio::spawn(feed.run(self.http.clone()));
        }
        Ok(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_and_replay() {
        let mut parser = Parser::default();
        let data = ": keepalive\r\n\r\nevent: ready\ndata: {}\n\nevent: market\r\ndata: {\"exchange\":\"okx\",\"market\":\"spot\",\"symbol\":\"BTC/USDT\",\r\ndata: \"ts\":1,\"channel\":\"trades\",\"data\":{\"tradeId\":\"42\",\"side\":\"sell\",\"price\":\"12\",\"quantity\":\"1\",\"timestamp\":\"123\"}}\r\n\r\n";
        let messages: Vec<_> = data
            .bytes()
            .filter_map(|b| parser.byte(b).unwrap())
            .collect();
        assert_eq!(messages.len(), 1);
        let Payload::Trades(t) = &messages[0].payload else {
            panic!()
        };
        let mut seen = Prints::default();
        assert!(seen.insert(&t.trade_id));
        assert!(!seen.insert("42"));
        for k in 100..4300 {
            seen.insert(&k.to_string());
        }
        assert!(seen.insert("42"));
        assert!(fresh(1).is_err() && fresh(u64::MAX).is_err());
    }
}
