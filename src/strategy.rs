use crate::{Amount, Event, Order, Side, TimeInForce, stream::fresh};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

pub trait Strategy {
    fn on_event(&mut self, event: &Event) -> Option<Order>;
}

pub enum Plan {
    Passive,
    Trigger(Amount),
    SpreadIoc { bps: u32 },
}

/// Counts emitted intents, including ones later rejected by the guard.
pub struct Starter {
    plan: Plan,
    side: Side,
    quantity: Amount,
    cooldown: Duration,
    last: Option<Instant>,
    remaining: u32,
}
impl Starter {
    pub fn new(
        plan: Plan,
        side: Side,
        quantity: Amount,
        cooldown: Duration,
        maximum: u32,
    ) -> Result<Self> {
        ensure!(
            maximum > 0 && !cooldown.is_zero(),
            "positive count and cooldown required"
        );
        if let Plan::SpreadIoc { bps } = plan {
            ensure!(
                (1..=25).contains(&bps),
                "spread threshold must be 1..25 bps"
            );
        }
        Ok(Self {
            plan,
            side,
            quantity,
            cooldown,
            last: None,
            remaining: maximum,
        })
    }
    pub fn finished(&self) -> bool {
        self.remaining == 0
    }
}
impl Strategy for Starter {
    fn on_event(&mut self, event: &Event) -> Option<Order> {
        let Event::Bbo {
            instrument,
            ts,
            book,
        } = event
        else {
            return None;
        };
        if self.finished()
            || self.last.is_some_and(|t| t.elapsed() < self.cooldown)
            || fresh(*ts).is_err()
            || !book.within_spread(25)
        {
            return None;
        }
        let (same, opposite) = match self.side {
            Side::Buy => (&book.bid_price, &book.ask_price),
            Side::Sell => (&book.ask_price, &book.bid_price),
        };
        let (price, time_in_force) = match &self.plan {
            Plan::Passive => (same, TimeInForce::Gtc),
            Plan::Trigger(target)
                if match self.side {
                    Side::Buy => opposite <= target,
                    Side::Sell => opposite >= target,
                } =>
            {
                (opposite, TimeInForce::Gtc)
            }
            Plan::SpreadIoc { bps } if book.within_spread(*bps) => (opposite, TimeInForce::Ioc),
            _ => return None,
        };
        self.remaining -= 1;
        self.last = Some(Instant::now());
        Some(Order {
            instrument: instrument.clone(),
            price: price.clone(),
            side: self.side,
            quantity: self.quantity.clone(),
            time_in_force,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bbo, Instrument, Market, Venue, now};
    #[test]
    fn decisions_and_limits() {
        let e = Event::Bbo {
            instrument: Instrument::new(Venue::Bybit, Market::Spot, "BTC/USDT").unwrap(),
            ts: now().unwrap(),
            book: Bbo {
                bid_price: "100".parse().unwrap(),
                ask_price: "100.02".parse().unwrap(),
                bid_size: "1".parse().unwrap(),
                ask_size: "1".parse().unwrap(),
            },
        };
        let strategy = |plan| {
            Starter::new(
                plan,
                Side::Buy,
                "0.1".parse().unwrap(),
                Duration::from_secs(60),
                2,
            )
            .unwrap()
        };
        let mut s = strategy(Plan::Passive);
        assert_eq!(s.on_event(&e).unwrap().price.to_string(), "100");
        assert!(s.on_event(&e).is_none());
        s.last = None;
        s.on_event(&e);
        s.last = None;
        assert!(s.finished() && s.on_event(&e).is_none());
        assert!(
            strategy(Plan::Trigger("100".parse().unwrap()))
                .on_event(&e)
                .is_none()
        );
        assert_eq!(
            strategy(Plan::Trigger("101".parse().unwrap()))
                .on_event(&e)
                .unwrap()
                .price
                .to_string(),
            "100.02"
        );
        assert!(strategy(Plan::SpreadIoc { bps: 1 }).on_event(&e).is_none());
        assert_eq!(
            strategy(Plan::SpreadIoc { bps: 2 })
                .on_event(&e)
                .unwrap()
                .time_in_force,
            TimeInForce::Ioc
        );
    }
}
