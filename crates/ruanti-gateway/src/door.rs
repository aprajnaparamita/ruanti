//! Keeps visitors from joining a game server again too soon after they left it.
//!
//! A page that is reloaded comes back at once. The server gets a moment to finish with the earlier
//! player first.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::{Instant, sleep_until};

/// One visitor's way into one game server.
#[derive(Debug)]
pub struct Door {
    pause: Duration,
    shut_until: Mutex<Instant>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Door {
    pub async fn wait(&self) {
        loop {
            let until = *lock(&self.shut_until);
            if Instant::now() >= until {
                return;
            }
            sleep_until(until).await;
        }
    }

    /// Lets `send` through, or nothing if the door is shut.
    pub fn enter<T>(&self, send: impl FnOnce() -> T) -> Option<T> {
        // Sending under the lock means that nothing can overtake a goodbye.
        let until = lock(&self.shut_until);
        (Instant::now() >= *until).then(send)
    }

    /// Sends a goodbye with `send` and stays shut for a while.
    pub fn leave<T>(&self, send: impl FnOnce() -> T) -> T {
        let mut until = lock(&self.shut_until);
        *until = Instant::now() + self.pause;
        send()
    }
}

#[derive(Debug)]
pub struct Doors {
    pause: Duration,
    /// Before the start another gateway may have been here, and its players have just left.
    first_opening: Instant,
    doors: Mutex<HashMap<(IpAddr, SocketAddr), Arc<Door>>>,
}

impl Doors {
    pub fn new(pause: Duration) -> Self {
        Self {
            pause,
            first_opening: Instant::now() + pause,
            doors: Mutex::default(),
        }
    }

    /// All connections of a visitor to the same server share a door. `visitor` stands for a whole
    /// home with IPv6.
    pub fn door(&self, visitor: IpAddr, server: SocketAddr) -> Arc<Door> {
        let now = Instant::now();
        let mut doors = lock(&self.doors);
        // So there are never more than the open connections and those of the last moments.
        doors.retain(|_, door| Arc::strong_count(door) > 1 || *lock(&door.shut_until) > now);
        let door = doors.entry((visitor, server)).or_insert_with(|| {
            Arc::new(Door {
                pause: self.pause,
                shut_until: Mutex::new(self.first_opening),
            })
        });
        Arc::clone(door)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAUSE: Duration = Duration::from_secs(2);

    fn ip(last: u32) -> IpAddr {
        std::net::Ipv4Addr::from_bits(0x0808_0000 + last).into()
    }

    #[tokio::test(start_paused = true)]
    async fn is_shut_for_a_while_after_a_goodbye() {
        let doors = Doors::new(PAUSE);
        let server = SocketAddr::from(([127, 0, 0, 1], 30000));
        let other_server = SocketAddr::from(([127, 0, 0, 1], 30001));
        let start = Instant::now();
        let door = doors.door(ip(1), server);
        assert_eq!(door.enter(|| ()), None, "just started");
        door.wait().await;
        assert_eq!(start.elapsed().as_secs(), 2);
        assert_eq!(door.enter(|| 7), Some(7));

        assert_eq!(door.leave(|| 8), 8);
        drop(door);
        let same = doors.door(ip(1), server);
        assert_eq!(same.enter(|| ()), None);
        assert!(doors.door(ip(2), server).enter(|| ()).is_some());
        assert!(doors.door(ip(1), other_server).enter(|| ()).is_some());
        // A goodbye in the meantime makes it longer.
        let left = Instant::now();
        let (_, ()) = tokio::join!(same.wait(), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            doors.door(ip(1), server).leave(|| ());
        });
        assert_eq!(left.elapsed().as_secs(), 3);
        assert!(same.enter(|| ()).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn forgets_visitors() {
        let doors = Doors::new(PAUSE);
        let server = SocketAddr::from(([127, 0, 0, 1], 30000));
        let count = || lock(&doors.doors).len();
        for i in 0..500 {
            doors.door(ip(i), server).leave(|| ());
        }
        assert_eq!(count(), 500);
        tokio::time::sleep(PAUSE).await;
        let _playing = doors.door(ip(1000), server);
        assert_eq!(count(), 1);
        tokio::time::sleep(PAUSE * 2).await;
        doors.door(ip(1001), server);
        assert_eq!(count(), 2);
    }
}
