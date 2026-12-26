use crate::{
    Amount, Bbo, Bridge, Event, Instrument, Market, Side, Venue, journal::Journal, stream::fresh,
};
use anyhow::{Context, Result, bail, ensure};
use bigdecimal::BigDecimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum TimeInForce {
    Gtc,
    Ioc,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(flatten)]
    pub instrument: Instrument,
    pub side: Side,
    pub price: Amount,
    pub quantity: Amount,
    pub time_in_force: TimeInForce,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub dry_run: bool,
    pub order: Order,
    pub notional_usd: String,
    pub order_id: Option<String>,
}

impl Order {
    fn guard(&self, event: &Event) -> Result<u64> {
        let Event::Bbo {
            instrument,
            ts,
            book,
        } = event
        else {
            bail!("BBO required")
        };
        ensure!(instrument == &self.instrument, "instrument mismatch");
        fresh(*ts)?;
        self.check_book(book)?;
        ensure!(
            &self.price.0 * &self.quantity.0 <= 100,
            "order exceeds $100"
        );
        Ok(*ts)
    }
    fn check_book(&self, book: &Bbo) -> Result<()> {
        ensure!(book.within_spread(25), "crossed or wide spread");
        // Worst permitted execution price relative to the opposite touch.
        let (reference, adverse) = match self.side {
            Side::Buy => (&book.ask_price.0, &self.price.0 - &book.ask_price.0),
            Side::Sell => (&book.bid_price.0, &book.bid_price.0 - &self.price.0),
        };
        ensure!(adverse * 10000 <= reference * 20, "slippage over 20 bps");
        Ok(())
    }
    fn verify_ioc(&self, p: &Value) -> Result<()> {
        use Venue::*;
        let spot = self.instrument.market == Market::Spot;
        let supported = match self.instrument.exchange {
            Gateio if spot => p["time_in_force"] == "ioc",
            Gateio => p["tif"] == "ioc",
            Coinbase if spot => p["order_configuration"]["sor_limit_ioc"].is_object(),
            Coinbase => p["time_in_force"] == "immediate_or_cancel",
            Kraken if spot => p["timeinforce"] == "IOC",
            Kraken => p["orderType"] == "ioc",
            Htx if spot => {
                p["type"]
                    == if self.side == Side::Buy {
                        "buy-ioc"
                    } else {
                        "sell-ioc"
                    }
            }
            Htx => p["order_price_type"] == "ioc",
            Okx => p["ordType"] == "ioc",
            Bitget => p["force"] == "ioc",
            Binance | Bybit | Kucoin | Hyperliquid => p["timeInForce"] == "IOC",
        };
        ensure!(supported, "IOC not supported by bridge mapping");
        Ok(())
    }
    fn checked_preview(&self, event: &Event, v: &Value) -> Result<Receipt> {
        ensure!(
            v["valid"] == true && v["risk"]["withinCap"] == true,
            "bridge refused risk"
        );
        let rounded: Order = serde_json::from_value(v["rounded"].clone())?;
        ensure!(
            rounded.instrument == self.instrument
                && rounded.side == self.side
                && rounded.time_in_force == self.time_in_force
                && rounded.quantity <= self.quantity
                && match self.side {
                    Side::Buy => rounded.price <= self.price,
                    Side::Sell => rounded.price >= self.price,
                },
            "unsafe rounding or order mismatch"
        );
        rounded.guard(event)?;
        if self.time_in_force == TimeInForce::Ioc {
            self.verify_ioc(&v["mapped"]["payload"])?;
        }
        let risk: Amount = serde_json::from_value(v["risk"]["notionalUsd"].clone())?;
        ensure!(
            risk.0 >= &rounded.price.0 * &rounded.quantity.0 && risk.0 <= 100,
            "invalid preview risk"
        );
        Ok(Receipt {
            dry_run: true,
            order: rounded,
            notional_usd: risk.to_string(),
            order_id: None,
        })
    }
}

impl Bridge {
    pub async fn preview(&self, o: &Order, event: &Event) -> Result<Receipt> {
        o.guard(event)?;
        let result = self
            .http
            .post("/v1/orders/preview", &serde_json::to_value(o)?)
            .await?;
        o.checked_preview(event, &result)
    }
    /// Simulate by default. A confirmed managed bridge reserves before a single send.
    pub async fn place(&self, o: &Order, event: &Event) -> Result<Receipt> {
        let receipt = self.preview(o, event).await?;
        if !self.live {
            return Ok(receipt);
        }
        let order = &receipt.order;
        let binding = self.identity(&order.instrument)?;
        let journal = Journal::local()?;
        // Sell risk is recomputed from a potentially higher bid at placement.
        let risk = if order.side == Side::Sell {
            BigDecimal::from(100)
        } else {
            receipt.notional_usd.parse()?
        };
        let mut body = serde_json::to_value(order)?;
        body["confirmLive"] = true.into();
        let index = journal.reserve(order, binding, risk)?;
        if let Err(e) = order.guard(event) {
            journal.submitted(index, None)?;
            return Err(e);
        }
        let v = self
            .http
            .post("/v1/orders/place", &body)
            .await
            .context("placement unconfirmed, reconcile before retry")?;
        if v["submitted"] == false {
            journal.submitted(index, None)?;
            bail!("bridge declined placement before submission")
        }
        ensure!(
            v["submitted"] == true && v["dryRun"] == false,
            "placement unconfirmed, reconcile before retry"
        );
        let id = v["orderId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("no receipt, reconcile before retry")?
            .to_owned();
        let placed: Order = serde_json::from_value(v["rounded"].clone())?;
        let risk: Amount = serde_json::from_value(v["risk"]["notionalUsd"].clone())?;
        ensure!(
            &placed == order && risk.0 <= 100,
            "unexpected receipt, reconcile before retry"
        );
        journal
            .submitted(index, Some(id.clone()))
            .context("journal update failed, reconcile before retry")?;
        Ok(Receipt {
            dry_run: false,
            order_id: Some(id),
            notional_usd: risk.to_string(),
            ..receipt
        })
    }

    pub async fn cancel_owned(&self, i: &Instrument, id: &str) -> Result<bool> {
        let binding = self.identity(i)?;
        let journal = Journal::local()?;
        let index = journal.cancel(i, id, binding, self.live)?;
        let mut body = serde_json::to_value(i)?;
        body["orderId"] = json!(id);
        body["confirmLive"] = json!(self.live);
        let v = self
            .http
            .post("/v1/orders/cancel", &body)
            .await
            .context("cancel unconfirmed, reconcile before retry")?;
        ensure!(
            v["orderId"] == id && v["dryRun"] == !self.live && v["cancelled"] == self.live,
            "unconfirmed cancellation"
        );
        if self.live {
            journal.cancelled(index)?;
        }
        Ok(self.live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fail_closed() {
        let mut o = Order {
            instrument: Instrument::new(Venue::Binance, Market::Spot, "BTC/USDT").unwrap(),
            side: Side::Buy,
            price: "100".parse().unwrap(),
            quantity: "1".parse().unwrap(),
            time_in_force: TimeInForce::Ioc,
        };
        let mut b = Bbo {
            bid_price: "99.99".parse().unwrap(),
            ask_price: o.price.clone(),
            bid_size: o.quantity.clone(),
            ask_size: o.quantity.clone(),
        };
        assert!(o.check_book(&b).is_ok());
        assert!(o.verify_ioc(&json!({"timeInForce":"GTC"})).is_err());
        assert!(o.verify_ioc(&json!({"timeInForce":"IOC"})).is_ok());
        o.price = "100.200000000000000000001".parse().unwrap();
        assert!(o.check_book(&b).is_err());
        o.side = Side::Sell;
        o.price = "99".parse().unwrap();
        assert!(o.check_book(&b).is_err());
        b.bid_price = "90".parse().unwrap();
        assert!(o.check_book(&b).is_err());
    }
}
