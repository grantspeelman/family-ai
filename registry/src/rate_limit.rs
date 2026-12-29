//! A per-client limit on `createAccount` calls, so one caller cannot make many
//! attempts in a short time, for example to learn which emails have accounts.
//!
//! Each client may make [`RateLimiter::max_calls`] calls in a fixed window
//! that starts with its first call. Every call counts, whatever its outcome.
//! The state is in memory only: it is not shared between registry instances
//! and a restart clears it.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::http::HeaderMap;

/// The most `createAccount` calls one client may make in a window.
pub const DEFAULT_MAX_CALLS: u32 = 10;
/// How long a client's window lasts, from its first call in it.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(15 * 60);
/// The most clients tracked at once. While this many have open windows, a
/// new client is refused until a window ends, so the state stays bounded.
pub const MAX_TRACKED_CLIENTS: usize = 10_000;
/// The header Fly's proxy sets to the caller's IP address.
pub const FLY_CLIENT_IP: &str = "fly-client-ip";

/// Where the limiter reads the time, so tests can move it without sleeping.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Who a call is counted against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Client {
    /// A caller identified by its IP address.
    Ip(IpAddr),
    /// A caller with no known address. All such calls share one count, so
    /// a missing address never escapes the limit.
    Unknown,
}

impl Client {
    /// Identifies the caller by IP. Behind Fly's proxy the connection's peer
    /// is the proxy, so the `Fly-Client-IP` header, which the proxy sets to
    /// the real caller's address, comes first. Without that header, or when
    /// it is not an IP address, the connection's peer address is used.
    ///
    /// The header is only trustworthy behind Fly's proxy: a caller that
    /// reaches the registry directly can set it to anything, and so choose
    /// its own count. IPv4-mapped IPv6 addresses count as their IPv4 form.
    pub fn from_request(headers: &HeaderMap, peer: Option<SocketAddr>) -> Self {
        let from_header = headers
            .get(FLY_CLIENT_IP)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<IpAddr>().ok());
        match from_header.or(peer.map(|peer| peer.ip())) {
            Some(ip) => Self::Ip(ip.to_canonical()),
            None => Self::Unknown,
        }
    }
}

/// Counts calls per [`Client`]. Clones share the same counts.
#[derive(Clone)]
pub struct RateLimiter {
    max_calls: u32,
    window: Duration,
    max_clients: usize,
    clock: Clock,
    state: Arc<Mutex<State>>,
}

struct State {
    windows: HashMap<Client, Window>,
    last_sweep: Option<Instant>,
}

struct Window {
    started: Instant,
    calls: u32,
}

impl Default for RateLimiter {
    /// [`DEFAULT_MAX_CALLS`] per [`DEFAULT_WINDOW`], on the system clock.
    fn default() -> Self {
        Self::new(DEFAULT_MAX_CALLS, DEFAULT_WINDOW)
    }
}

impl RateLimiter {
    /// Allows `max_calls` calls per client in each `window`, on the system
    /// clock.
    pub fn new(max_calls: u32, window: Duration) -> Self {
        Self {
            max_calls,
            window,
            max_clients: MAX_TRACKED_CLIENTS,
            clock: Arc::new(Instant::now),
            state: Arc::new(Mutex::new(State {
                windows: HashMap::new(),
                last_sweep: None,
            })),
        }
    }

    /// Replaces the clock, for example with one a test controls.
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// Counts a call from `client`. `true` if it is within the limit, and
    /// `false` if the client has used up its window, or if it is new and
    /// [`MAX_TRACKED_CLIENTS`] clients already have open windows.
    pub fn check(&self, client: Client) -> bool {
        let now = (self.clock)();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // At most one sweep per window keeps each call cheap on average.
        if state
            .last_sweep
            .is_none_or(|last| now.saturating_duration_since(last) >= self.window)
        {
            self.sweep(&mut state, now);
        }
        if !state.windows.contains_key(&client) && state.windows.len() >= self.max_clients {
            self.sweep(&mut state, now);
            if state.windows.len() >= self.max_clients {
                return false;
            }
        }
        let window = state.windows.entry(client).or_insert(Window {
            started: now,
            calls: 0,
        });
        if now.saturating_duration_since(window.started) >= self.window {
            *window = Window {
                started: now,
                calls: 0,
            };
        }
        if window.calls >= self.max_calls {
            return false;
        }
        window.calls += 1;
        true
    }

    /// Drops every window that has ended.
    fn sweep(&self, state: &mut State, now: Instant) {
        state
            .windows
            .retain(|_, window| now.saturating_duration_since(window.started) < self.window);
        state.last_sweep = Some(now);
    }

    #[cfg(test)]
    fn tracked(&self) -> usize {
        self.state.lock().unwrap().windows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const WINDOW: Duration = Duration::from_secs(60);

    /// A clock that moves only when the test moves it.
    #[derive(Clone)]
    struct TestClock(Arc<Mutex<Instant>>);

    impl TestClock {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Instant::now())))
        }

        fn advance(&self, by: Duration) {
            *self.0.lock().unwrap() += by;
        }

        fn clock(&self) -> Clock {
            let now = self.0.clone();
            Arc::new(move || *now.lock().unwrap())
        }
    }

    fn limiter(max_calls: u32, clock: &TestClock) -> RateLimiter {
        RateLimiter::new(max_calls, WINDOW).with_clock(clock.clock())
    }

    fn ip(n: u8) -> Client {
        Client::Ip(IpAddr::from([192, 0, 2, n]))
    }

    #[test]
    fn calls_up_to_the_limit_pass_and_the_next_is_refused() {
        let clock = TestClock::new();
        let limiter = limiter(3, &clock);
        assert!((0..3).all(|_| limiter.check(ip(1))));
        assert!(!limiter.check(ip(1)));
        assert!(!limiter.check(ip(1)));
    }

    #[test]
    fn clients_are_counted_separately() {
        let clock = TestClock::new();
        let limiter = limiter(1, &clock);
        assert!(limiter.check(ip(1)));
        assert!(!limiter.check(ip(1)));
        assert!(limiter.check(ip(2)));
        assert!(limiter.check(Client::Unknown));
        assert!(!limiter.check(Client::Unknown));
    }

    #[test]
    fn a_new_window_starts_once_the_old_one_ends() {
        let clock = TestClock::new();
        let limiter = limiter(2, &clock);
        assert!(limiter.check(ip(1)));
        clock.advance(WINDOW / 2);
        assert!(limiter.check(ip(1)));
        assert!(!limiter.check(ip(1)));
        clock.advance(WINDOW / 2 - Duration::from_millis(1));
        assert!(
            !limiter.check(ip(1)),
            "the window lasts from the first call"
        );
        clock.advance(Duration::from_millis(1));
        assert!(limiter.check(ip(1)));
        assert!(limiter.check(ip(1)));
        assert!(!limiter.check(ip(1)));
    }

    #[test]
    fn a_window_that_ends_between_sweeps_starts_again() {
        let clock = TestClock::new();
        let limiter = limiter(1, &clock);
        // The first call sweeps; the next sweep is due a window later.
        assert!(limiter.check(ip(1)));
        clock.advance(WINDOW / 6);
        assert!(limiter.check(ip(2)));
        // This sweep drops ip(1)'s window but keeps ip(2)'s.
        clock.advance(WINDOW - WINDOW / 6);
        assert!(limiter.check(ip(1)));
        assert!(!limiter.check(ip(2)));
        // ip(2)'s window has ended, and no sweep is due, so the call itself
        // starts a new window.
        clock.advance(WINDOW / 6);
        assert!(limiter.check(ip(2)));
        assert!(!limiter.check(ip(2)));
    }

    #[test]
    fn refused_calls_do_not_extend_the_window() {
        let clock = TestClock::new();
        let limiter = limiter(1, &clock);
        assert!(limiter.check(ip(1)));
        for _ in 0..5 {
            clock.advance(WINDOW / 10);
            assert!(!limiter.check(ip(1)));
        }
        clock.advance(WINDOW / 2);
        assert!(limiter.check(ip(1)));
    }

    #[test]
    fn a_zero_limit_refuses_every_call() {
        let clock = TestClock::new();
        assert!(!limiter(0, &clock).check(ip(1)));
    }

    #[test]
    fn ended_windows_are_dropped() {
        let clock = TestClock::new();
        let limiter = limiter(1, &clock);
        for n in 0..50 {
            assert!(limiter.check(ip(n)));
        }
        assert_eq!(limiter.tracked(), 50);
        clock.advance(WINDOW);
        assert!(limiter.check(ip(200)));
        assert_eq!(limiter.tracked(), 1);
    }

    #[test]
    fn at_the_client_cap_new_clients_are_refused_until_a_window_ends() {
        let clock = TestClock::new();
        let mut limiter = limiter(5, &clock);
        limiter.max_clients = 2;
        assert!(limiter.check(ip(1)));
        clock.advance(WINDOW / 2);
        assert!(limiter.check(ip(2)));
        assert!(!limiter.check(ip(3)));
        assert!(limiter.check(ip(1)), "tracked clients still count as usual");
        assert_eq!(limiter.tracked(), 2);
        clock.advance(WINDOW / 2);
        assert!(
            limiter.check(ip(3)),
            "ip 1's window ended, so it was dropped"
        );
        assert_eq!(limiter.tracked(), 2);
    }

    fn headers(fly_client_ip: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(FLY_CLIENT_IP, HeaderValue::from_str(fly_client_ip).unwrap());
        headers
    }

    #[test]
    fn the_fly_client_ip_header_comes_before_the_peer() {
        let peer = Some(SocketAddr::from(([127, 0, 0, 1], 5000)));
        assert_eq!(
            Client::from_request(&headers(" 203.0.113.9 "), peer),
            Client::Ip(IpAddr::from([203, 0, 113, 9]))
        );
        assert_eq!(
            Client::from_request(&headers("2001:db8::1"), peer),
            Client::Ip("2001:db8::1".parse().unwrap())
        );
    }

    #[test]
    fn without_a_usable_header_the_peer_is_used() {
        let peer = Some(SocketAddr::from(([198, 51, 100, 4], 5000)));
        let expected = Client::Ip(IpAddr::from([198, 51, 100, 4]));
        assert_eq!(Client::from_request(&HeaderMap::new(), peer), expected);
        assert_eq!(Client::from_request(&headers("not-an-ip"), peer), expected);
        assert_eq!(Client::from_request(&headers(""), peer), expected);
    }

    #[test]
    fn ipv4_mapped_addresses_count_as_ipv4() {
        let peer: SocketAddr = "[::ffff:198.51.100.4]:5000".parse().unwrap();
        assert_eq!(
            Client::from_request(&HeaderMap::new(), Some(peer)),
            Client::Ip(IpAddr::from([198, 51, 100, 4]))
        );
    }

    #[test]
    fn with_no_header_and_no_peer_the_client_is_unknown() {
        assert_eq!(
            Client::from_request(&HeaderMap::new(), None),
            Client::Unknown
        );
        assert_eq!(Client::from_request(&headers("bad"), None), Client::Unknown);
    }
}
