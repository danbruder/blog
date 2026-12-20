//! One global multiplayer snake board for everyone on `/games/snake`: the
//! same rules as the Elixir `Blog.SnakeGame` (40x28, 300 ms ticks, five
//! fruit, crash and you respawn). Each websocket is a player; closing the
//! tab removes the snake.
//!
//! Protocol (JSON text frames):
//! - server -> `{"t":"hello","you":"p3"}` once, then
//!   `{"t":"state","cols","rows","players":[{id,name,color,score,body:[[x,y]..]}],"foods":[[x,y]..]}`
//!   every tick (players sorted by score).
//! - client -> `{"t":"dir","dir":"up|down|left|right"}`, `{"t":"rename","name":"..."}`.

use super::{Budget, Rng, MAX_MSG_BYTES};
use crate::app::App;
use axum::{
    extract::{ws::{Message, WebSocket, WebSocketUpgrade}, State},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

pub const COLS: i32 = 40;
pub const ROWS: i32 = 28;
const TICK: Duration = Duration::from_millis(300);
const START_LEN: i32 = 3;
const FOOD_COUNT: usize = 5;
const MAX_PLAYERS: usize = 60;

const COLORS: [&str; 10] = ["#f87171", "#facc15", "#4ade80", "#38bdf8", "#a78bfa", "#fb923c", "#f472b6", "#2dd4bf", "#a3e635", "#e879f9"];
const ADJECTIVES: [&str; 10] = ["swift", "sneaky", "brave", "sleepy", "witty", "jazzy", "mellow", "zippy", "plucky", "cosmic"];
const ANIMALS: [&str; 10] = ["otter", "fox", "lynx", "heron", "gecko", "koala", "raven", "moth", "ferret", "tapir"];

type Cell = (i32, i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    fn opposite(self, other: Dir) -> bool {
        matches!((self, other), (Dir::Up, Dir::Down) | (Dir::Down, Dir::Up) | (Dir::Left, Dir::Right) | (Dir::Right, Dir::Left))
    }
    fn step(self, (x, y): Cell) -> Cell {
        match self {
            Dir::Up => (x, y - 1),
            Dir::Down => (x, y + 1),
            Dir::Left => (x - 1, y),
            Dir::Right => (x + 1, y),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Player {
    pub id: String,
    pub name: String,
    pub color: &'static str,
    pub score: i64,
    pub dir: Dir,
    pub pending: Dir,
    pub body: Vec<Cell>,
}

pub struct Board {
    pub players: BTreeMap<String, Player>,
    pub foods: Vec<Cell>,
    next_id: u64,
    rng: Rng,
}

fn out_of_bounds((x, y): Cell) -> bool {
    x < 0 || y < 0 || x >= COLS || y >= ROWS
}

impl Board {
    pub fn new(rng: Rng) -> Board {
        let mut b = Board { players: BTreeMap::new(), foods: Vec::new(), next_id: 1, rng };
        b.foods = b.replenish(Vec::new(), &HashSet::new());
        b
    }

    fn random_cells(&mut self) -> Vec<Cell> {
        let mut cells: Vec<Cell> = (0..COLS).flat_map(|x| (0..ROWS).map(move |y| (x, y))).collect();
        self.rng.shuffle(&mut cells);
        cells
    }

    fn occupied(players: &BTreeMap<String, Player>) -> HashSet<Cell> {
        players.values().flat_map(|p| p.body.iter().copied()).collect()
    }

    fn spawn_body(&mut self, occupied: &HashSet<Cell>) -> Vec<Cell> {
        let cells = self.random_cells();
        let (hx, hy) = cells
            .into_iter()
            .find(|&(x, y)| x >= START_LEN && (0..START_LEN).all(|i| !occupied.contains(&(x - i, y))))
            .unwrap_or((START_LEN, ROWS / 2));
        (0..START_LEN).map(|i| (hx - i, hy)).collect()
    }

    fn replenish(&mut self, mut foods: Vec<Cell>, occupied: &HashSet<Cell>) -> Vec<Cell> {
        let mut taken: HashSet<Cell> = occupied.union(&foods.iter().copied().collect()).copied().collect();
        for cell in self.random_cells() {
            if foods.len() >= FOOD_COUNT {
                break;
            }
            if taken.insert(cell) {
                foods.push(cell);
            }
        }
        foods
    }

    pub fn join(&mut self) -> Option<String> {
        if self.players.len() >= MAX_PLAYERS {
            return None;
        }
        let id = format!("p{}", self.next_id);
        self.next_id += 1;
        let used: HashSet<&str> = self.players.values().map(|p| p.color).collect();
        let mut colors = COLORS.to_vec();
        self.rng.shuffle(&mut colors);
        let color = colors.iter().copied().find(|c| !used.contains(c)).unwrap_or(COLORS[0]);
        let name = format!("{}-{}", ADJECTIVES[self.rng.below(10)], ANIMALS[self.rng.below(10)]);
        let occupied = Self::occupied(&self.players);
        let body = self.spawn_body(&occupied);
        self.players.insert(id.clone(), Player { id: id.clone(), name, color, score: 0, dir: Dir::Right, pending: Dir::Right, body });
        Some(id)
    }

    pub fn leave(&mut self, id: &str) {
        self.players.remove(id);
    }

    pub fn set_dir(&mut self, id: &str, dir: Dir) {
        if let Some(p) = self.players.get_mut(id) {
            if !dir.opposite(p.dir) {
                p.pending = dir;
            }
        }
    }

    pub fn rename(&mut self, id: &str, name: &str) {
        if let Some(p) = self.players.get_mut(id) {
            p.name = clean_name(name, &p.name);
        }
    }

    /// One tick: everyone moves at once; a head that leaves the board,
    /// hits a body (tails that move away this tick don't count) or meets
    /// another head dies and respawns with score 0.
    pub fn step(&mut self) {
        if self.players.is_empty() {
            return;
        }
        for p in self.players.values_mut() {
            p.dir = p.pending;
        }
        let all_bodies = Self::occupied(&self.players);
        let heads: HashMap<String, Cell> = self.players.iter().map(|(id, p)| (id.clone(), p.dir.step(p.body[0]))).collect();
        let foods: HashSet<Cell> = self.foods.iter().copied().collect();
        let eating: HashSet<&String> = heads.iter().filter(|(_, h)| foods.contains(h)).map(|(id, _)| id).collect();
        let vacating: HashSet<Cell> =
            self.players.iter().filter(|(id, _)| !eating.contains(id)).filter_map(|(_, p)| p.body.last().copied()).collect();
        let blockers: HashSet<Cell> = all_bodies.difference(&vacating).copied().collect();
        let mut head_counts: HashMap<Cell, usize> = HashMap::new();
        for h in heads.values() {
            *head_counts.entry(*h).or_default() += 1;
        }

        let old = std::mem::take(&mut self.players);
        let mut eaten = Vec::new();
        let mut next: BTreeMap<String, Player> = BTreeMap::new();
        for (id, mut p) in old {
            let head = heads[&id];
            let dead = out_of_bounds(head) || blockers.contains(&head) || head_counts[&head] > 1;
            if dead {
                let occupied = Self::occupied(&next);
                p.body = self.spawn_body(&occupied);
                p.score = 0;
                p.dir = Dir::Right;
                p.pending = Dir::Right;
            } else if eating.contains(&id) {
                p.body.insert(0, head);
                p.score += 1;
                eaten.push(head);
            } else {
                p.body.pop();
                p.body.insert(0, head);
            }
            next.insert(id, p);
        }
        self.players = next;
        let remaining: Vec<Cell> = self.foods.iter().copied().filter(|f| !eaten.contains(f)).collect();
        let occupied = Self::occupied(&self.players);
        self.foods = self.replenish(remaining, &occupied);
    }

    pub fn public(&self) -> PublicState {
        let mut players: Vec<PublicPlayer> = self
            .players
            .values()
            .map(|p| PublicPlayer { id: p.id.clone(), name: p.name.clone(), color: p.color, score: p.score, body: p.body.clone() })
            .collect();
        players.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
        PublicState { t: "state", cols: COLS, rows: ROWS, players, foods: self.foods.clone() }
    }
}

#[derive(Serialize)]
pub struct PublicPlayer {
    id: String,
    name: String,
    color: &'static str,
    score: i64,
    body: Vec<Cell>,
}

#[derive(Serialize)]
pub struct PublicState {
    t: &'static str,
    cols: i32,
    rows: i32,
    players: Vec<PublicPlayer>,
    foods: Vec<Cell>,
}

const LEET: [(char, char); 12] =
    [('0', 'o'), ('1', 'i'), ('3', 'e'), ('4', 'a'), ('5', 's'), ('7', 't'), ('8', 'b'), ('@', 'a'), ('$', 's'), ('!', 'i'), ('|', 'i'), ('+', 't')];
const BANNED: &[&str] = &[
    "fuck", "shit", "bitch", "biatch", "cunt", "asshole", "dumbass", "jackass", "dick", "pussy", "twat", "wank", "whore", "slut", "skank",
    "thot", "prick", "bollock", "arse", "bugger", "minge", "gash", "cum", "jizz", "dildo", "blowjob", "handjob", "boner", "horny",
    "masturbat", "orgasm", "penis", "vagina", "scrotum", "ballsack", "nutsack", "clit", "anus", "cocksuck", "douche", "fondle", "smut",
    "bastard", "nigger", "nigga", "fag", "retard", "spastic", "spaz", "trann", "shemale", "dyke", "kike", "chink", "gook", "wetback",
    "beaner", "paki", "wop", "dago", "negro", "raghead", "towelhead", "chinaman", "redskin", "coolie", "sambo", "jigaboo", "mongoloid",
    "cripple", "midget", "rape", "molest", "pedo", "incest", "bestial", "nazi", "hitler", "heil", "klux", "whitepower",
];

fn profane(name: &str) -> bool {
    let norm: String = name
        .to_lowercase()
        .chars()
        .map(|c| LEET.iter().find(|(from, _)| *from == c).map(|(_, to)| *to).unwrap_or(c))
        .filter(|c| c.is_ascii_lowercase())
        .collect();
    BANNED.iter().any(|b| norm.contains(b))
}

/// Collapse whitespace, trim, cap at 20; blank or rude names keep the old one.
pub fn clean_name(name: &str, fallback: &str) -> String {
    let cleaned: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(20).collect();
    if cleaned.is_empty() || profane(&cleaned) {
        fallback.to_string()
    } else {
        cleaned
    }
}

#[derive(Clone)]
pub struct Snake {
    board: Arc<Mutex<Board>>,
    tx: broadcast::Sender<Arc<str>>,
}

impl Snake {
    pub fn start() -> Snake {
        let (tx, _) = broadcast::channel(16);
        let s = Snake { board: Arc::new(Mutex::new(Board::new(Rng::new()))), tx };
        let ticker = s.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(TICK);
            loop {
                every.tick().await;
                if ticker.tx.receiver_count() == 0 {
                    continue;
                }
                let msg = {
                    let mut b = ticker.board.lock().unwrap();
                    b.step();
                    serde_json::to_string(&b.public()).unwrap()
                };
                let _ = ticker.tx.send(msg.into());
            }
        });
        s
    }

    fn broadcast_now(&self) {
        let msg = serde_json::to_string(&self.board.lock().unwrap().public()).unwrap();
        let _ = self.tx.send(msg.into());
    }
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum In {
    Dir { dir: Dir },
    Rename { name: String },
}

pub async fn ws(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.max_message_size(MAX_MSG_BYTES).on_upgrade(move |socket| play(app.snake, socket))
}

async fn play(game: Snake, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut rx = game.tx.subscribe();
    let Some(id) = game.board.lock().unwrap().join() else {
        let _ = sink.send(Message::Text(r#"{"t":"full"}"#.into())).await;
        return;
    };
    let hello = serde_json::json!({"t": "hello", "you": id}).to_string();
    if sink.send(Message::Text(hello.into())).await.is_ok() {
        game.broadcast_now();
        let mut budget = Budget::default();
        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Ok(m) => if sink.send(Message::Text(m.to_string().into())).await.is_err() { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                incoming = stream.next() => match incoming {
                    Some(Ok(Message::Text(t))) => {
                        if !budget.spend() { break }
                        match serde_json::from_str::<In>(&t) {
                            Ok(In::Dir { dir }) => game.board.lock().unwrap().set_dir(&id, dir),
                            Ok(In::Rename { name }) => {
                                game.board.lock().unwrap().rename(&id, &name);
                                game.broadcast_now();
                            }
                            Err(_) => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
            }
        }
    }
    game.board.lock().unwrap().leave(&id);
    game.broadcast_now();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board::new(Rng::seeded(42))
    }

    #[test]
    fn players_move_eat_and_respawn() {
        let mut b = board();
        let id = b.join().unwrap();
        assert_eq!(b.players[&id].body.len(), 3);
        assert_eq!(b.foods.len(), FOOD_COUNT);
        // Put the snake at a known spot heading right with fruit ahead.
        let p = b.players.get_mut(&id).unwrap();
        p.body = vec![(5, 5), (4, 5), (3, 5)];
        b.foods = vec![(6, 5)];
        b.step();
        assert_eq!(b.players[&id].body, vec![(6, 5), (5, 5), (4, 5), (3, 5)]);
        assert_eq!(b.players[&id].score, 1);
        assert_eq!(b.foods.len(), FOOD_COUNT, "fruit is replenished");
        // Can't reverse into yourself.
        b.set_dir(&id, Dir::Left);
        assert_eq!(b.players[&id].pending, Dir::Right);
        // Off the edge: respawn with score 0.
        let p = b.players.get_mut(&id).unwrap();
        p.body = vec![(COLS - 1, 0), (COLS - 2, 0), (COLS - 3, 0)];
        b.foods = vec![];
        b.step();
        assert_eq!(b.players[&id].score, 0);
        assert_eq!(b.players[&id].body.len(), 3);
    }

    #[test]
    fn heads_that_meet_both_die_and_tails_move_away() {
        let mut b = board();
        let a = b.join().unwrap();
        let c = b.join().unwrap();
        b.foods = vec![];
        b.players.get_mut(&a).unwrap().body = vec![(10, 10), (9, 10), (8, 10)];
        let pc = b.players.get_mut(&c).unwrap();
        pc.body = vec![(12, 10), (13, 10), (14, 10)];
        pc.dir = Dir::Left;
        pc.pending = Dir::Left;
        b.step();
        assert_ne!(b.players[&a].body[0], (11, 10));
        assert_ne!(b.players[&c].body[0], (11, 10));

        // Chasing your own tail is fine: the tail moves out of the way.
        let mut b = board();
        let id = b.join().unwrap();
        b.foods = vec![];
        let p = b.players.get_mut(&id).unwrap();
        p.body = vec![(5, 5), (5, 6), (6, 6), (6, 5)];
        p.dir = Dir::Up;
        p.pending = Dir::Right; // into (6,5): the tail, which vacates
        b.step();
        assert_eq!(b.players[&id].body[0], (6, 5));
    }

    #[test]
    fn names() {
        assert_eq!(clean_name("  Slow   Turtle ", "old"), "Slow Turtle");
        assert_eq!(clean_name("", "old"), "old");
        assert_eq!(clean_name("sh1t", "old"), "old");
        assert_eq!(clean_name("a".repeat(30).as_str(), "old").len(), 20);
    }
}
