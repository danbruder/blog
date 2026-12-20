//! The Sea easter egg's server side (port of `BlogWeb.SeaWorld`,
//! `BlogWeb.SeaChannel` and `Blog.SeaBottles`). Everything here is
//! ephemeral; nothing is stored.
//!
//! - `GET /sea/islands.json`: one island per public page, placed by a
//!   stable hash of its path inside its section's sector, the 3 most-read
//!   pages of the last 24 hours marked `trending`.
//! - `GET /ws/sea?sid=<sailor id>`: JSON text frames shaped
//!   `{"event": "...", "payload": {...}}`, the same events and payloads as
//!   the old Phoenix channel: server -> `roster`, `bottles`, `pos`,
//!   `arrived`, `gone`, `emote`, `bottle_dropped`, `bottle_expired`;
//!   client -> `pos {x,z,h}`, `emote {}`, `drop_bottle {x,z,text}`.
//!   The roster is everyone reading the site now (presence.rs).

use crate::{analytics::StatsOpts, app::App, content, games::{Budget, MAX_MSG_BYTES}, presence::Presence};
use axum::{
    extract::{ws::{Message, WebSocket, WebSocketUpgrade}, Query, State},
    response::{IntoResponse, Json, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

const SECTIONS: [(&str, &str, &str); 6] = [
    ("harbor", "/", "Harbor"),
    ("writing", "/writing", "Writing"),
    ("notes", "/notes", "Notes"),
    ("podcasts", "/podcasts", "Podcasts"),
    ("projects", "/projects", "Projects"),
    ("games", "/games", "Games"),
];
const EXTRA: [(&str, &str, &str); 2] = [("games", "/games/snake", "Snake"), ("games", "/games/sand", "Falling Sand")];
const TRENDING_COUNT: i64 = 3;
const TRENDING_HOURS: i64 = 24;

const BOTTLE_MAX_CHARS: usize = 80;
const BOTTLE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_BOTTLES: usize = 30;
const WHITE_FLAG: &str = "🏳️";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Island {
    pub path: String,
    pub title: String,
    pub section: String,
    pub x: f64,
    pub z: f64,
    pub color: String,
    pub trending: bool,
}

/// FNV-1a: stable across builds and machines (unlike std's hasher).
fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

pub fn position(section: &str, path: &str) -> (f64, f64) {
    if section == "harbor" && path == "/" {
        return (0.0, 0.0);
    }
    let n = SECTIONS.len() as f64;
    let idx = SECTIONS.iter().position(|(s, _, _)| *s == section).unwrap_or(0) as f64;
    let sector = idx * 2.0 * PI / n;
    let width = 2.0 * PI / n;
    let h = stable_hash(path);
    let jitter = ((h % 1000) as f64 / 1000.0 - 0.5) * width * 0.8;
    let angle = sector + jitter;
    let radius = 55.0 + ((h / 1000) % 1000) as f64 / 1000.0 * 250.0;
    (round2(radius * angle.cos()), round2(radius * angle.sin()))
}

/// Category, else first tag, else the section: the client hashes it into
/// a colour so posts on one topic look alike.
fn color_key(p: &content::Post, fallback: &str) -> String {
    if let Some(c) = p.category.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        return c.to_string();
    }
    if let Some(t) = p.tags.as_deref().and_then(|t| t.split(',').map(str::trim).find(|t| !t.is_empty())) {
        return t.to_string();
    }
    fallback.to_string()
}

pub fn build_islands(posts: &[content::Post], notes: &[content::Post], trending: &[String]) -> Vec<Island> {
    let mut rows: Vec<(String, String, String, String)> = SECTIONS
        .iter()
        .chain(EXTRA.iter())
        .map(|(s, p, t)| (s.to_string(), p.to_string(), t.to_string(), s.to_string()))
        .collect();
    rows.extend(posts.iter().map(|p| ("writing".into(), format!("/blog/{}", p.slug), p.title.clone(), color_key(p, "writing"))));
    rows.extend(notes.iter().map(|p| ("notes".into(), format!("/notes/{}", p.slug), p.title.clone(), color_key(p, "notes"))));
    rows.into_iter()
        .map(|(section, path, title, color)| {
            let (x, z) = position(&section, &path);
            Island { trending: trending.contains(&path), path, title, section, x, z, color }
        })
        .collect()
}

pub async fn islands(State(app): State<App>) -> Response {
    let (posts, notes) = {
        let conn = app.db.read();
        (content::list_published(&conn, "post").unwrap_or_default(), content::list_published(&conn, "note").unwrap_or_default())
    };
    // Best-effort: if analytics fails, nothing is trending.
    let to = crate::analytics::now_us();
    let from = to - TRENDING_HOURS * 3_600 * 1_000_000;
    let trending: Vec<String> = app
        .analytics
        .stats(from, to, StatsOpts { limit: Some(TRENDING_COUNT), ..Default::default() })
        .await
        .map(|r| r.top_paths.into_iter().filter_map(|p| p.path).collect())
        .unwrap_or_default();
    Json(json!({ "islands": build_islands(&posts, &notes, &trending) })).into_response()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Bottle {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub text: String,
    pub flag: String,
}

/// One message on the sea bus: `from` is skipped when relaying (Phoenix's
/// `broadcast_from!`).
#[derive(Clone)]
struct Out {
    from: Option<String>,
    json: Arc<str>,
}

fn frame(event: &str, payload: Value) -> Arc<str> {
    json!({ "event": event, "payload": payload }).to_string().into()
}

#[derive(Default)]
struct Bottles {
    next_id: u64,
    live: BTreeMap<u64, Bottle>,
}

#[derive(Clone)]
pub struct Sea {
    presence: Presence,
    bottles: Arc<Mutex<Bottles>>,
    tx: broadcast::Sender<Out>,
}

impl Sea {
    pub fn new(presence: Presence) -> Sea {
        Sea { presence, bottles: Arc::default(), tx: broadcast::channel(256).0 }
    }

    fn send(&self, from: Option<&str>, event: &str, payload: Value) {
        let _ = self.tx.send(Out { from: from.map(Into::into), json: frame(event, payload) });
    }

    pub fn bottles(&self) -> Vec<Bottle> {
        self.bottles.lock().unwrap().live.values().cloned().collect()
    }

    /// Drop a bottle (trimmed, capped at 80 chars; blank is ignored),
    /// evicting the oldest when 30 are afloat. Expires after `ttl`.
    pub fn drop_bottle(&self, x: f64, z: f64, text: &str, flag: &str, ttl: Duration) -> Option<Bottle> {
        let text: String = text.trim().chars().take(BOTTLE_MAX_CHARS).collect();
        let text = text.trim_end().to_string();
        if text.is_empty() || !x.is_finite() || !z.is_finite() {
            return None;
        }
        let (bottle, evicted) = {
            let mut b = self.bottles.lock().unwrap();
            b.next_id += 1;
            let evicted = if b.live.len() >= MAX_BOTTLES { b.live.pop_first().map(|(id, _)| id) } else { None };
            let bottle = Bottle { id: b.next_id, x, z, text, flag: flag.to_string() };
            b.live.insert(bottle.id, bottle.clone());
            (bottle, evicted)
        };
        if let Some(id) = evicted {
            self.send(None, "bottle_expired", json!({ "id": id }));
        }
        self.send(None, "bottle_dropped", serde_json::to_value(&bottle).unwrap());
        let sea = self.clone();
        let id = bottle.id;
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if sea.bottles.lock().unwrap().live.remove(&id).is_some() {
                sea.send(None, "bottle_expired", json!({ "id": id }));
            }
        });
        Some(bottle)
    }
}

#[derive(Deserialize)]
pub struct Join {
    #[serde(default)]
    sid: String,
}

#[derive(Deserialize)]
#[serde(tag = "event", content = "payload", rename_all = "snake_case")]
enum In {
    Pos { x: f64, z: f64, h: f64 },
    Emote {},
    DropBottle { x: f64, z: f64, text: String },
}

pub async fn ws(State(app): State<App>, Query(join): Query<Join>, upgrade: WebSocketUpgrade) -> Response {
    let sid: String = join.sid.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    if sid.is_empty() {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    }
    upgrade.max_message_size(MAX_MSG_BYTES).on_upgrade(move |socket| sail(app.sea, sid, socket))
}

async fn sail(sea: Sea, sid: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut rx = sea.tx.subscribe();
    let mut roster_changed = sea.presence.subscribe();
    let flag = {
        let f = sea.presence.flag_of(&sid);
        if f.is_empty() { WHITE_FLAG.to_string() } else { f }
    };
    let hello = [
        frame("roster", json!({ "sailors": sea.presence.roster() })),
        frame("bottles", json!({ "bottles": sea.bottles() })),
    ];
    for f in hello {
        if sink.send(Message::Text(f.to_string().into())).await.is_err() {
            return;
        }
    }
    sea.send(Some(&sid), "arrived", json!({ "id": sid, "flag": flag }));
    let mut budget = Budget::default();
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(out) => {
                    if out.from.as_deref() == Some(sid.as_str()) { continue }
                    if sink.send(Message::Text(out.json.to_string().into())).await.is_err() { break }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
            changed = roster_changed.changed() => {
                if changed.is_err() { break }
                let f = frame("roster", json!({ "sailors": sea.presence.roster() }));
                if sink.send(Message::Text(f.to_string().into())).await.is_err() { break }
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(t))) => {
                    if !budget.spend() { break }
                    match serde_json::from_str::<In>(&t) {
                        Ok(In::Pos { x, z, h }) if x.is_finite() && z.is_finite() && h.is_finite() => {
                            sea.send(Some(&sid), "pos", json!({ "id": sid, "x": x, "z": z, "h": h }));
                        }
                        Ok(In::Emote {}) => sea.send(Some(&sid), "emote", json!({ "id": sid })),
                        Ok(In::DropBottle { x, z, text }) => { sea.drop_bottle(x, z, &text, &flag, BOTTLE_TTL); }
                        _ => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    sea.send(None, "gone", json!({ "id": sid, "flag": flag }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn islands_are_placed_stably_inside_their_sector() {
        assert_eq!(position("harbor", "/"), (0.0, 0.0));
        let a = position("writing", "/blog/hello");
        assert_eq!(a, position("writing", "/blog/hello"));
        let (x, z) = a;
        let r = (x * x + z * z).sqrt();
        assert!((54.9..=305.1).contains(&r), "radius {r}");
        // Writing's sector is centred at 60°, ±24°.
        let deg = z.atan2(x).to_degrees();
        assert!((35.0..=85.0).contains(&deg), "angle {deg}");
    }

    #[test]
    fn island_list_and_colours() {
        let mut p = content::Post {
            id: 1,
            title: "Hi".into(),
            slug: "hi".into(),
            body: String::new(),
            kind: "post".into(),
            published: true,
            category: None,
            tags: Some(" , rust, elm".into()),
            published_at: None,
            inserted_at: String::new(),
            updated_at: String::new(),
        };
        let list = build_islands(std::slice::from_ref(&p), &[], &["/blog/hi".to_string()]);
        assert_eq!(list.len(), SECTIONS.len() + EXTRA.len() + 1);
        let hi = list.iter().find(|i| i.path == "/blog/hi").unwrap();
        assert_eq!(hi.color, "rust");
        assert!(hi.trending);
        p.category = Some("Life".into());
        assert_eq!(color_key(&p, "writing"), "Life");
        p.category = None;
        p.tags = None;
        assert_eq!(color_key(&p, "writing"), "writing");
    }

    #[tokio::test]
    async fn bottles_are_capped_trimmed_and_expire() {
        let sea = Sea::new(Presence::default());
        let mut rx = sea.tx.subscribe();
        assert!(sea.drop_bottle(0.0, 0.0, "   ", WHITE_FLAG, BOTTLE_TTL).is_none());
        let b = sea.drop_bottle(1.0, 2.0, &format!("  {}", "x".repeat(100)), WHITE_FLAG, Duration::from_millis(20)).unwrap();
        assert_eq!(b.text.chars().count(), 80);
        assert!(rx.recv().await.unwrap().json.contains("bottle_dropped"));
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(rx.recv().await.unwrap().json.contains("bottle_expired"));
        assert!(sea.bottles().is_empty());
        for i in 0..(MAX_BOTTLES + 5) {
            sea.drop_bottle(0.0, 0.0, &format!("b{i}"), WHITE_FLAG, BOTTLE_TTL);
        }
        let live = sea.bottles();
        assert_eq!(live.len(), MAX_BOTTLES);
        assert_eq!(live[0].text, "b5", "oldest are evicted first");
    }
}
