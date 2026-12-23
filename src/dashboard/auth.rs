//! Sign-in for a dashboard that others can reach.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::time::Instant;

const FREE_TRIES: u32 = 5;
const FIRST_LOCK: Duration = Duration::from_secs(30);
const LONGEST_LOCK: Duration = Duration::from_secs(15 * 60);

type Hash = [u8; 32];

fn hash(text: &str) -> Hash {
    Sha256::digest(text.as_bytes()).into()
}

/// Takes the same time wherever the first difference is.
fn same(a: &Hash, b: &Hash) -> bool {
    a.iter().zip(b).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

#[derive(Default)]
struct Failures {
    count: u32,
    locked_until: Option<Instant>,
}

pub enum SignIn {
    /// The token to give to the browser.
    Accepted(String),
    Wrong,
    Locked {
        wait: Duration,
        /// Whether this attempt caused it.
        is_new: bool,
    },
}

/// Open sessions. They live in memory, so a restart signs everyone out.
pub struct Sessions {
    password: Option<Hash>,
    lasts: Duration,
    /// Hashes of the tokens, and when each one stops working.
    open: Mutex<HashMap<Hash, Instant>>,
    failures: Mutex<Failures>,
}

impl Sessions {
    pub fn new(password: Option<&str>, lasts: Duration) -> Self {
        Self {
            password: password.map(hash),
            lasts,
            open: Mutex::default(),
            failures: Mutex::default(),
        }
    }

    pub fn are_needed(&self) -> bool {
        self.password.is_some()
    }

    pub fn sign_in(&self, password: &str) -> SignIn {
        let mut failures = self.failures.lock().unwrap();
        let now = Instant::now();
        if let Some(until) = failures.locked_until.filter(|until| *until > now) {
            return SignIn::Locked {
                wait: until - now,
                is_new: false,
            };
        }
        if !self.password.is_some_and(|p| same(&p, &hash(password))) {
            failures.count += 1;
            let Some(extra) = failures.count.checked_sub(FREE_TRIES) else {
                return SignIn::Wrong;
            };
            let wait = (FIRST_LOCK * 2_u32.pow(extra.min(10))).min(LONGEST_LOCK);
            failures.locked_until = Some(now + wait);
            return SignIn::Locked { wait, is_new: true };
        }
        *failures = Failures::default();
        let mut bytes = [0; 32];
        if getrandom::fill(&mut bytes).is_err() {
            tracing::error!("no randomness for a session");
            return SignIn::Wrong;
        }
        let token = hex::encode(bytes);
        let mut open = self.open.lock().unwrap();
        open.retain(|_, until| *until > now);
        open.insert(hash(&token), now + self.lasts);
        SignIn::Accepted(token)
    }

    /// Whether the token opens the dashboard.
    pub fn is_open(&self, token: Option<&str>) -> bool {
        if !self.are_needed() {
            return true;
        }
        let Some(token) = token else { return false };
        let now = Instant::now();
        let open = self.open.lock().unwrap();
        open.get(&hash(token)).is_some_and(|until| *until > now)
    }

    pub fn close(&self, token: &str) {
        self.open.lock().unwrap().remove(&hash(token));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "correct horse battery";

    fn sessions() -> Sessions {
        Sessions::new(Some(PASSWORD), Duration::from_secs(60))
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_ends_when_it_is_closed_or_its_time_is_up() {
        let sessions = sessions();
        let SignIn::Accepted(token) = sessions.sign_in(PASSWORD) else {
            panic!("the password is right")
        };
        assert!(!sessions.is_open(None) && !sessions.is_open(Some("other")));
        tokio::time::advance(Duration::from_secs(50)).await;
        assert!(sessions.is_open(Some(&token)));
        tokio::time::advance(Duration::from_secs(10)).await;
        assert!(!sessions.is_open(Some(&token)));

        let SignIn::Accepted(token) = sessions.sign_in(PASSWORD) else {
            panic!("the password is right")
        };
        sessions.close(&token);
        assert!(!sessions.is_open(Some(&token)));
    }

    #[tokio::test(start_paused = true)]
    async fn guessing_is_slowed_down_more_each_time() {
        let sessions = sessions();
        for _ in 1..FREE_TRIES {
            assert!(matches!(sessions.sign_in("no"), SignIn::Wrong));
        }
        for expected in [30, 60, 120] {
            let SignIn::Locked { wait, .. } = sessions.sign_in("no") else {
                panic!("it should be locked")
            };
            assert_eq!(wait.as_secs(), expected);
            assert!(
                matches!(
                    sessions.sign_in(PASSWORD),
                    SignIn::Locked { is_new: false, .. }
                ),
                "the right password waits too"
            );
            tokio::time::advance(wait).await;
        }
        assert!(matches!(sessions.sign_in(PASSWORD), SignIn::Accepted(_)));
    }
}
