use crate::{Instrument, Order, now};
use anyhow::{Context, Result, ensure};
use bigdecimal::BigDecimal;
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
use tempfile::NamedTempFile;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
enum State {
    Pending,
    Open,
    Cancelling,
    Cancelled,
    Rejected,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    binding: String,
    order: Order,
    ts: u64,
    reserved: BigDecimal,
    id: Option<String>,
    state: State,
}

#[derive(Default, Serialize, Deserialize)]
struct Ledger {
    entries: Vec<Entry>,
}

impl Ledger {
    fn reserve(
        &mut self,
        order: &Order,
        binding: &str,
        risk: BigDecimal,
        ts: u64,
    ) -> Result<usize> {
        ensure!(risk > 0 && risk <= 100, "invalid reservation");
        let (mut hour, mut day, mut slots) = (risk.clone(), risk.clone(), 0);
        for e in &self.entries {
            ensure!(
                e.ts <= ts && e.reserved > 0 && e.reserved <= 100,
                "invalid journal or clock rollback"
            );
            if e.state == State::Rejected {
                continue;
            }
            if e.state != State::Cancelled {
                slots += 1;
            }
            if ts - e.ts < 3_600_000 {
                hour += &e.reserved;
            }
            if ts / 86_400_000 == e.ts / 86_400_000 {
                day += &e.reserved;
            }
        }
        ensure!(hour <= 250 && day <= 500, "cumulative notional limit");
        ensure!(slots < 3, "open or pending order limit");
        let index = self.entries.len();
        self.entries.push(Entry {
            order: order.clone(),
            binding: binding.into(),
            reserved: risk,
            ts,
            state: State::Pending,
            id: None,
        });
        Ok(index)
    }
    fn owned(&mut self, i: &Instrument, id: &str, binding: &str) -> Result<(usize, &mut Entry)> {
        let mut matches = self.entries.iter_mut().enumerate().filter(|(_, e)| {
            e.binding == binding && e.order.instrument == *i && e.id.as_deref() == Some(id)
        });
        let found = matches.next().context("no owned order")?;
        ensure!(
            matches.next().is_none() && found.1.state == State::Open,
            "ambiguous or inactive order"
        );
        Ok(found)
    }
}

pub(crate) struct Journal(PathBuf);

impl Journal {
    pub fn local() -> Result<Self> {
        let home = env::var_os("HOME").context("HOME required for local journal")?;
        let dir = PathBuf::from(home).join(".siebly-exec");
        ensure!(dir.is_absolute(), "absolute home required");
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&dir)?;
        Ok(Self(dir))
    }

    // The lock file is stable across atomic replacements of the data file.
    fn update<T>(&self, change: impl FnOnce(&mut Ledger) -> Result<T>) -> Result<T> {
        let lock = File::options()
            .create(true)
            .append(true)
            .open(self.0.join("lock"))?;
        lock.try_lock().context("journal busy")?;
        let path = self.0.join("orders.json");
        let mut ledger = match File::open(&path) {
            Ok(f) => serde_json::from_reader(f)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(e) => return Err(e.into()),
        };
        let result = change(&mut ledger)?;
        let mut file = NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut file, &ledger)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        File::open(&self.0)?.sync_all()?;
        Ok(result)
    }
    pub fn reserve(&self, o: &Order, binding: &str, risk: BigDecimal) -> Result<usize> {
        self.update(|j| j.reserve(o, binding, risk, now()?))
    }
    pub fn submitted(&self, index: usize, id: Option<String>) -> Result<()> {
        self.update(|j| {
            let e = j.entries.get_mut(index).context("missing reservation")?;
            ensure!(e.state == State::Pending, "unexpected state");
            e.state = if id.is_some() {
                State::Open
            } else {
                State::Rejected
            };
            e.id = id;
            Ok(())
        })
    }
    pub fn cancel(&self, i: &Instrument, id: &str, binding: &str, live: bool) -> Result<usize> {
        self.update(|j| {
            let (index, e) = j.owned(i, id, binding)?;
            if live {
                e.state = State::Cancelling;
            }
            Ok(index)
        })
    }
    pub fn cancelled(&self, index: usize) -> Result<()> {
        self.update(|j| {
            let e = j.entries.get_mut(index).context("missing cancellation")?;
            ensure!(e.state == State::Cancelling, "unexpected state");
            e.state = State::Cancelled;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Market, Side, TimeInForce, Venue};
    fn order() -> Order {
        Order {
            instrument: Instrument::new(Venue::Binance, Market::Spot, "BTC/USDT").unwrap(),
            price: "100".parse().unwrap(),
            quantity: "1".parse().unwrap(),
            side: Side::Buy,
            time_in_force: TimeInForce::Gtc,
        }
    }
    #[test]
    fn lock_persistence_ownership_and_ambiguity() {
        let dir = tempfile::tempdir().unwrap();
        let j = Journal(dir.path().into());
        let o = order();
        let index = j.reserve(&o, "a", 10.into()).unwrap();
        assert!(j.cancel(&o.instrument, "42", "a", true).is_err());
        j.submitted(index, Some("42".into())).unwrap();
        assert!(j.cancel(&o.instrument, "42", "b", true).is_err());
        j.cancel(&o.instrument, "42", "a", true).unwrap();
        assert!(j.cancel(&o.instrument, "42", "a", true).is_err());
        for _ in 0..2 {
            j.reserve(&o, "a", 10.into()).unwrap();
        }
        assert!(j.reserve(&o, "a", 1.into()).is_err());
        j.cancelled(index).unwrap();
        j.update(|_| {
            assert!(j.reserve(&o, "a", 1.into()).is_err());
            Ok(())
        })
        .unwrap();
        j.reserve(&o, "a", 1.into()).unwrap();
        fs::write(dir.path().join("orders.json"), "{").unwrap();
        assert!(j.reserve(&o, "a", 1.into()).is_err());
    }
    #[test]
    fn full_charge_after_cancel() {
        let mut ledger = Ledger::default();
        for n in 0..5 {
            let i = ledger
                .reserve(&order(), "a", 100.into(), n * 2_000_000)
                .unwrap();
            ledger.entries[i].state = State::Cancelled;
            if n == 1 {
                assert!(ledger.reserve(&order(), "a", 51.into(), 2_100_000).is_err());
            }
        }
        assert!(ledger.reserve(&order(), "a", 1.into(), 20_000_000).is_err());
        assert!(
            ledger
                .reserve(&order(), "a", 101.into(), 86_400_000)
                .is_err()
        );
        ledger
            .reserve(&order(), "a", 100.into(), 86_400_000)
            .unwrap();
    }
}
