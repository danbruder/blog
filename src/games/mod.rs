//! The arcade: one shared, in-memory game each, a websocket per player,
//! the server authoritative and ticking. Nothing here is ever stored.

pub mod sand;
pub mod snake;

/// A small, fast PRNG (xorshift64*), seeded from the OS.
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Rng {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).expect("random seed");
        Rng(u64::from_le_bytes(b) | 1)
    }

    #[cfg(test)]
    pub fn seeded(seed: u64) -> Rng {
        Rng(seed | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// Limits for every game socket: messages bigger than this are dropped,
/// and a socket sending more than `MAX_MSGS_PER_SEC` is closed.
pub const MAX_MSG_BYTES: usize = 4 * 1024;
pub const MAX_MSGS_PER_SEC: u32 = 60;

/// Counts messages per second for one socket.
pub struct Budget {
    window: std::time::Instant,
    count: u32,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { window: std::time::Instant::now(), count: 0 }
    }
}

impl Budget {
    /// False once the socket is over budget.
    pub fn spend(&mut self) -> bool {
        if self.window.elapsed() >= std::time::Duration::from_secs(1) {
            self.window = std::time::Instant::now();
            self.count = 0;
        }
        self.count += 1;
        self.count <= MAX_MSGS_PER_SEC
    }
}
