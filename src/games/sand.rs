//! One shared falling-sand box for everyone on `/games/sand`, ported from
//! the Elixir `Blog.SandGame` + `Blog.SandGame.Sim`: a 120x80 grid of one
//! byte per cell, stepped every 66 ms while anyone is watching.
//!
//! Element codes: 0 empty, 1 sand, 2 water, 3 stone, 4 wood, 5 fire.
//!
//! Protocol:
//! - server -> binary frame: the whole grid (WIDTH*HEIGHT bytes), on join
//!   and whenever a tick changes it.
//! - client -> `{"t":"paint","cells":[i..],"element":n}`, `{"t":"clear"}`.

use super::{Budget, MAX_MSG_BYTES};
use crate::app::App;
use axum::{
    extract::{ws::{Message, WebSocket, WebSocketUpgrade}, State},
    response::Response,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

pub const WIDTH: usize = 120;
pub const HEIGHT: usize = 80;
const CELLS: usize = WIDTH * HEIGHT;
const TICK: Duration = Duration::from_millis(66);
/// A brush stamp is at most a radius-2 disc (13 cells); allow some slack.
const MAX_PAINT_CELLS: usize = 64;

const EMPTY: u8 = 0;
const SAND: u8 = 1;
const WATER: u8 = 2;
const WOOD: u8 = 4;
const FIRE: u8 = 5;

const P_IGNITE: f64 = 0.4;
const P_BURNOUT: f64 = 0.12;

/// Advance the grid one step. Deterministic for a given `seed`.
pub fn step(grid: &[u8], w: usize, h: usize, seed: u64) -> Vec<u8> {
    let mut s = Sim { cur: grid.to_vec(), moved: vec![false; w * h], w: w as i64, h: h as i64, seed };
    // Bottom row upward, so a falling particle isn't reprocessed after it
    // lands in a row already scanned.
    for y in (0..s.h).rev() {
        for x in 0..s.w {
            let i = s.idx(x, y);
            if s.moved[i] {
                continue;
            }
            match s.cur[i] {
                SAND => s.sand(x, y),
                WATER => s.water(x, y),
                FIRE => s.fire(x, y),
                _ => {}
            }
        }
    }
    s.cur
}

struct Sim {
    cur: Vec<u8>,
    moved: Vec<bool>,
    w: i64,
    h: i64,
    seed: u64,
}

impl Sim {
    fn idx(&self, x: i64, y: i64) -> usize {
        (y * self.w + x) as usize
    }

    fn sand(&mut self, x: i64, y: i64) {
        if y + 1 < self.h && matches!(self.cur[self.idx(x, y + 1)], EMPTY | WATER) {
            self.swap(self.idx(x, y), self.idx(x, y + 1));
        } else {
            self.diagonal(x, y);
        }
    }

    fn water(&mut self, x: i64, y: i64) {
        if y + 1 < self.h && self.cur[self.idx(x, y + 1)] == EMPTY {
            self.swap(self.idx(x, y), self.idx(x, y + 1));
        } else if !self.diagonal(x, y) {
            let from = self.idx(x, y);
            let (d1, d2) = self.dirs(from);
            self.move_to(from, x + d1, y);
            self.move_to(from, x + d2, y);
        }
    }

    fn fire(&mut self, x: i64, y: i64) {
        let i = self.idx(x, y);
        let neighbors: Vec<usize> = [(0, -1), (0, 1), (-1, 0), (1, 0)]
            .iter()
            .map(|(dx, dy)| (x + dx, y + dy))
            .filter(|&(nx, ny)| nx >= 0 && nx < self.w && ny >= 0 && ny < self.h)
            .map(|(nx, ny)| self.idx(nx, ny))
            .collect();
        if neighbors.iter().any(|&j| self.cur[j] == WATER) {
            self.cur[i] = EMPTY;
            // Settle it so a neighbour can't flow in this same tick.
            self.moved[i] = true;
            return;
        }
        for j in neighbors {
            if self.cur[j] == WOOD && self.rand(i, j) < P_IGNITE {
                self.cur[j] = FIRE;
                // Freshly lit wood doesn't also act as fire this tick.
                self.moved[j] = true;
            }
        }
        if self.rand(i, i) < P_BURNOUT {
            self.cur[i] = EMPTY;
        }
    }

    /// Try down-left/down-right (into empty only), order by coin flip.
    fn diagonal(&mut self, x: i64, y: i64) -> bool {
        if y + 1 >= self.h {
            return false;
        }
        let from = self.idx(x, y);
        let (d1, d2) = self.dirs(from);
        self.move_to(from, x + d1, y + 1) || self.move_to(from, x + d2, y + 1)
    }

    fn move_to(&mut self, from: usize, nx: i64, ny: i64) -> bool {
        if nx < 0 || nx >= self.w || ny < 0 || ny >= self.h {
            return false;
        }
        let to = self.idx(nx, ny);
        if !self.moved[to] && self.cur[to] == EMPTY {
            self.swap(from, to);
            true
        } else {
            false
        }
    }

    /// Swap two cells and mark the destination settled.
    fn swap(&mut self, a: usize, b: usize) {
        self.cur.swap(a, b);
        self.moved[b] = true;
    }

    fn rand(&self, a: usize, b: usize) -> f64 {
        (mix(self.seed, a as u64, b as u64) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn dirs(&self, i: usize) -> (i64, i64) {
        if mix(self.seed, i as u64, u64::MAX) & 1 == 0 { (-1, 1) } else { (1, -1) }
    }
}

/// A stable 64-bit hash of three numbers (splitmix64 finaliser).
fn mix(a: u64, b: u64, c: u64) -> u64 {
    let mut z = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(21) ^ c.rotate_left(42);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

struct Board {
    grid: Vec<u8>,
    tick: u64,
}

#[derive(Clone)]
pub struct Sand {
    board: Arc<Mutex<Board>>,
    tx: broadcast::Sender<Arc<[u8]>>,
}

impl Sand {
    pub fn start() -> Sand {
        let (tx, _) = broadcast::channel(8);
        let s = Sand { board: Arc::new(Mutex::new(Board { grid: vec![EMPTY; CELLS], tick: 0 })), tx };
        let ticker = s.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(TICK);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                every.tick().await;
                if ticker.tx.receiver_count() == 0 {
                    continue;
                }
                let changed = {
                    let mut b = ticker.board.lock().unwrap();
                    b.tick += 1;
                    let next = step(&b.grid, WIDTH, HEIGHT, b.tick);
                    let changed = next != b.grid;
                    b.grid = next;
                    changed.then(|| Arc::<[u8]>::from(b.grid.as_slice()))
                };
                if let Some(frame) = changed {
                    let _ = ticker.tx.send(frame);
                }
            }
        });
        s
    }

    pub fn grid(&self) -> Vec<u8> {
        self.board.lock().unwrap().grid.clone()
    }

    pub fn paint(&self, cells: &[usize], code: u8) {
        if code > 5 {
            return;
        }
        let mut b = self.board.lock().unwrap();
        for &i in cells.iter().take(MAX_PAINT_CELLS) {
            if i < CELLS {
                b.grid[i] = code;
            }
        }
    }

    pub fn clear(&self) {
        let frame = {
            let mut b = self.board.lock().unwrap();
            b.grid = vec![EMPTY; CELLS];
            Arc::<[u8]>::from(b.grid.as_slice())
        };
        let _ = self.tx.send(frame);
    }
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum In {
    Paint { cells: Vec<usize>, element: u8 },
    Clear,
}

pub async fn ws(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.max_message_size(MAX_MSG_BYTES).on_upgrade(move |socket| play(app.sand, socket))
}

async fn play(game: Sand, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut rx = game.tx.subscribe();
    if sink.send(Message::Binary(game.grid().into())).await.is_err() {
        return;
    }
    let mut budget = Budget::default();
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(frame) => if sink.send(Message::Binary(frame.to_vec().into())).await.is_err() { break },
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(t))) => {
                    if !budget.spend() { break }
                    match serde_json::from_str::<In>(&t) {
                        Ok(In::Paint { cells, element }) => game.paint(&cells, element),
                        Ok(In::Clear) => game.clear(),
                        Err(_) => {}
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(w: usize, h: usize, cells: &[(usize, usize, u8)]) -> Vec<u8> {
        let mut g = vec![EMPTY; w * h];
        for &(x, y, c) in cells {
            g[y * w + x] = c;
        }
        g
    }

    #[test]
    fn sand_falls_and_sinks_through_water() {
        let g = grid(3, 3, &[(1, 0, SAND)]);
        let g = step(&g, 3, 3, 1);
        assert_eq!(g[3 + 1], SAND);
        let g = step(&g, 3, 3, 2);
        assert_eq!(g[6 + 1], SAND);
        // Resting on the floor it stays put.
        assert_eq!(step(&g, 3, 3, 3), g);

        let g = grid(1, 2, &[(0, 0, SAND), (0, 1, WATER)]);
        assert_eq!(step(&g, 1, 2, 1), vec![WATER, SAND]);
    }

    #[test]
    fn sand_piles_diagonally_and_water_spreads() {
        // Sand on sand slides to a free diagonal.
        let g = grid(3, 2, &[(1, 0, SAND), (1, 1, SAND)]);
        let n = step(&g, 3, 2, 7);
        assert_eq!(n.iter().filter(|&&c| c == SAND).count(), 2);
        assert_eq!(n[1], EMPTY);
        assert!(n[3] == SAND || n[5] == SAND);

        // Water on a full floor moves sideways.
        let g = grid(3, 1, &[(1, 0, WATER)]);
        let n = step(&g, 3, 1, 3);
        assert_eq!(n[1], EMPTY);
        assert_eq!(n.iter().filter(|&&c| c == WATER).count(), 1);
    }

    #[test]
    fn fire_is_doused_by_water_and_spreads_to_wood() {
        let g = grid(2, 1, &[(0, 0, FIRE), (1, 0, WATER)]);
        assert_eq!(step(&g, 2, 1, 1)[0], EMPTY);

        // Fire next to a row of wood lights it (in some runs all the way
        // along) and always burns itself out.
        let mut reached_end = 0;
        for run in 0..50u64 {
            let mut g = grid(3, 1, &[(0, 0, FIRE), (1, 0, WOOD), (2, 0, WOOD)]);
            let mut lit = false;
            for t in 0..200 {
                g = step(&g, 3, 1, run * 1_000 + t);
                lit |= g[2] == FIRE;
            }
            reached_end += lit as i32;
            assert!(!g.contains(&FIRE));
        }
        assert!(reached_end > 5 && reached_end < 50, "{reached_end}");
    }

    #[test]
    fn stone_never_moves_and_steps_are_deterministic() {
        let g = grid(3, 3, &[(1, 0, 3), (0, 0, SAND), (2, 1, WATER)]);
        assert_eq!(step(&g, 3, 3, 9)[1], 3);
        assert_eq!(step(&g, 3, 3, 9), step(&g, 3, 3, 9));
    }
}
