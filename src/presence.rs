//! Who's reading right now, without a websocket on content pages: every
//! page sends a heartbeat (`POST /e/ping`) every 20 seconds with the
//! browser tab's `sailor_id` and path; a tab is "here" until 45 seconds
//! pass without one. Feeds the sidebar's "N reading now", the admin
//! viewers page, and the Sea's roster of anchored reader-boats.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const EXPIRE: Duration = Duration::from_secs(45);
const MAX_VIEWERS: usize = 5_000;

#[derive(Debug, Clone)]
struct Viewer {
    path: String,
    country: Option<String>,
    seen: Instant,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Sailor {
    pub id: String,
    pub path: String,
    pub flag: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PageViewers {
    pub path: String,
    pub count: usize,
    /// (country, count), most first.
    pub countries: Vec<(String, usize)>,
}

#[derive(Clone)]
pub struct Presence {
    inner: Arc<Mutex<HashMap<String, Viewer>>>,
    /// Bumped whenever the set of viewers or their paths changes.
    changed: watch::Sender<u64>,
}

impl Default for Presence {
    fn default() -> Self {
        Presence { inner: Arc::default(), changed: watch::channel(0).0 }
    }
}

impl Presence {
    /// Records a heartbeat; returns how many are reading now.
    pub fn beat(&self, id: &str, path: &str, country: Option<String>) -> usize {
        let id: String = id.chars().take(64).collect();
        let path: String = path.chars().take(300).collect();
        let mut m = self.inner.lock().unwrap();
        let changed = match m.get(&id) {
            Some(v) => v.path != path,
            None => true,
        };
        if changed && !m.contains_key(&id) && m.len() >= MAX_VIEWERS {
            return m.len();
        }
        m.insert(id, Viewer { path, country, seen: Instant::now() });
        let n = m.len();
        drop(m);
        if changed {
            self.changed.send_modify(|v| *v += 1);
        }
        n
    }

    pub fn leave(&self, id: &str) {
        if self.inner.lock().unwrap().remove(id).is_some() {
            self.changed.send_modify(|v| *v += 1);
        }
    }

    pub fn sweep(&self) {
        let mut m = self.inner.lock().unwrap();
        let before = m.len();
        m.retain(|_, v| v.seen.elapsed() < EXPIRE);
        let removed = before != m.len();
        drop(m);
        if removed {
            self.changed.send_modify(|v| *v += 1);
        }
    }

    pub fn count(&self) -> usize {
        self.inner.lock().unwrap().values().filter(|v| v.seen.elapsed() < EXPIRE).count()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn flag_of(&self, id: &str) -> String {
        crate::util::flag(self.inner.lock().unwrap().get(id).and_then(|v| v.country.as_deref()))
    }

    pub fn roster(&self) -> Vec<Sailor> {
        let m = self.inner.lock().unwrap();
        let mut out: Vec<Sailor> = m
            .iter()
            .filter(|(_, v)| v.seen.elapsed() < EXPIRE)
            .map(|(id, v)| Sailor { id: id.clone(), path: v.path.clone(), flag: crate::util::flag(v.country.as_deref()) })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Viewers grouped by page, then by country; both by headcount.
    pub fn pages(&self) -> Vec<PageViewers> {
        let m = self.inner.lock().unwrap();
        let mut by_page: HashMap<String, HashMap<String, usize>> = HashMap::new();
        for v in m.values().filter(|v| v.seen.elapsed() < EXPIRE) {
            *by_page.entry(v.path.clone()).or_default().entry(v.country.clone().unwrap_or_else(|| "Unknown".into())).or_default() += 1;
        }
        let mut pages: Vec<PageViewers> = by_page
            .into_iter()
            .map(|(path, countries)| {
                let mut countries: Vec<(String, usize)> = countries.into_iter().collect();
                countries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                PageViewers { count: countries.iter().map(|c| c.1).sum(), path, countries }
            })
            .collect();
        pages.sort_by(|a, b| b.count.cmp(&a.count).then(a.path.cmp(&b.path)));
        pages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beats_group_and_leave() {
        let p = Presence::default();
        let mut rx = p.subscribe();
        assert_eq!(p.beat("a", "/blog/x", Some("US".into())), 1);
        assert!(rx.has_changed().unwrap());
        rx.mark_unchanged();
        p.beat("a", "/blog/x", Some("US".into()));
        assert!(!rx.has_changed().unwrap(), "same page is not a change");
        p.beat("b", "/blog/x", None);
        p.beat("c", "/", Some("DE".into()));
        let pages = p.pages();
        assert_eq!(pages[0].path, "/blog/x");
        assert_eq!(pages[0].count, 2);
        assert_eq!(pages[0].countries, vec![("US".into(), 1), ("Unknown".into(), 1)]);
        assert_eq!(p.roster().len(), 3);
        assert_eq!(p.flag_of("a"), "🇺🇸");
        p.leave("a");
        assert_eq!(p.count(), 2);
    }
}
