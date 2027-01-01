//! Count deltas from monotonic session counters. Call payloads are already included in P2P.
use super::*;
use chrono::{Days, Local, NaiveDate};
use std::collections::BTreeMap;
type Counters = [u64; 8];
const KEY: &str = "native-traffic-v1";
#[derive(Default)]
pub(crate) struct Traffic {
    daily: BTreeMap<NaiveDate, Counters>,
    last: Counters,
    last_save: Option<Instant>,
    dirty: bool,
    unreadable: bool,
}
impl Traffic {
    pub fn load(n: &Node) -> Self {
        let mut traffic = Self::default();
        if let Some(b) = n.local_get(KEY) {
            match serde_json::from_slice(&b) {
                Ok(v) => traffic.daily = v,
                Err(_) => traffic.unreadable = true,
            }
        }
        traffic
    }
    fn count(&mut self, day: NaiveDate, now: Counters) {
        let first = day.checked_sub_days(Days::new(29)).unwrap_or(day);
        self.daily.retain(|d, _| *d >= first);
        let totals = self.daily.entry(day).or_default();
        for (i, c) in now.into_iter().enumerate() {
            let change = c.saturating_sub(self.last[i]);
            self.dirty |= change != 0;
            totals[i] = totals[i].saturating_add(change);
        }
        self.last = now;
    }
    pub fn sample(&mut self, n: &Node, finish: bool) -> String {
        let info = n.net_info();
        let [ar, at, vr, vt] = info.call_bytes;
        let today = Local::now().date_naive();
        self.count(
            today,
            [
                info.received_bytes,
                info.sent_bytes,
                info.mailbox_received_bytes,
                info.mailbox_sent_bytes,
                ar,
                at,
                vr,
                vt,
            ],
        );
        if !self.unreadable
            && self.dirty
            && (finish
                || self
                    .last_save
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(60)))
        {
            self.last_save = Some(Instant::now());
            if let Ok(bytes) = serde_json::to_vec(&self.daily)
                && n.local_set(KEY, &bytes).is_ok()
            {
                self.dirty = false;
            }
        }
        if finish {
            return String::new();
        }
        let mut month = Counters::default();
        for (_, v) in self.daily.range(..=today) {
            for (sum, count) in month.iter_mut().zip(v) {
                *sum = sum.saturating_add(*count);
            }
        }
        let mut out = format!(
            "Напрямую  {}    Через реле  {}\n{}\nСинхронизация · попытки отправки  {}",
            info.direct,
            info.relayed,
            format_usage(&self.last),
            bytes(n.bytes_sent())
        );
        if self.unreadable {
            out.push_str("\nИсторию трафика прочитать не удалось.");
        } else {
            out.push_str(&format!(
                "\n\nСегодня\n{}\n\nЗа последние 30 дней\n{}",
                format_usage(&self.daily[&today]),
                format_usage(&month)
            ));
        }
        out
    }
}
pub(crate) fn bytes(x: u64) -> String {
    if x >= 1_000_000_000 {
        format!("{:.2} ГБ", x as f64 / 1e9)
    } else if x >= 1_000_000 {
        format!("{:.2} МБ", x as f64 / 1e6)
    } else {
        format!("{:.1} КБ", x as f64 / 1e3)
    }
}
fn format_usage(v: &Counters) -> String {
    let pair = |i: usize| format!("↓ {}   ↑ {}", bytes(v[i]), bytes(v[i + 1]));
    format!(
        "P2P   {}\n   Из них голос   {}\n   Из них видео   {}\nПочта HTTP   {}",
        pair(0),
        pair(4),
        pair(6),
        pair(2)
    )
}

#[cfg(windows)]
#[test]
#[ignore = "Reads only aggregate traffic counters of remembered local spaces"]
fn inspect_daily_usage() -> anyhow::Result<()> {
    let root = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("org.mycel.app");
    let today = Local::now().date_naive();
    let mut total = Counters::default();
    let mut count = 0;
    for space in list(&root)?.spaces {
        if space.archive_only {
            continue;
        }
        let Some(pw) = crate::vault::load(&root, &space.id) else {
            continue;
        };
        let db = mycel_store::Store::open_read_only(
            &crate::spaces::dir(&root, &space.id),
            &zeroize::Zeroizing::new(pw),
        )?;
        let Some(bytes) = db.meta(&format!("local:{KEY}"))? else {
            continue;
        };
        let days: BTreeMap<NaiveDate, Counters> = serde_json::from_slice(&bytes)?;
        if let Some(values) = days.get(&today) {
            count += 1;
            for (sum, v) in total.iter_mut().zip(values) {
                *sum += v;
            }
        }
    }
    eprintln!("{today} spaces={count} bytes={total:?}");
    Ok(())
}

#[test]
fn only_new_bytes_are_accumulated_across_days_and_sessions() {
    let mut counter = Traffic::default();
    let today = Local::now().date_naive();
    counter.count(today, [5; 8]);
    counter.count(today, [5; 8]);
    counter.count(today, [11; 8]);
    let raw = serde_json::to_vec(&counter.daily).unwrap();
    let mut fresh = Traffic {
        daily: serde_json::from_slice(&raw).unwrap(),
        ..Default::default()
    };
    fresh.count(today, [3; 8]);
    assert_eq!(fresh.daily[&today], [14; 8]);
    fresh.count(today + Days::new(1), [13; 8]);
    assert_eq!(fresh.daily[&(today + Days::new(1))], [10; 8]);
    fresh.count(today + Days::new(30), [14; 8]);
    assert!(!fresh.daily.contains_key(&today));
}
