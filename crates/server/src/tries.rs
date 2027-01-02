//! Slowing people down. Kept in memory: a restart forgives everyone, and nobody outside can cause one.
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::error::{Error, Result};

/// Lets so many through at once, and then so many a second.
#[derive(Default)]
pub struct Buckets(Mutex<HashMap<String, (f64, Instant, f64, f64)>>);

impl Buckets {
    pub fn take(&self, key: String, limit: (f64, f64)) -> Result<()> {
        self.take_many(key, limit, 1.0)
    }

    /// For things that don't all cost the same, such as bytes.
    pub fn take_many(&self, key: String, (rate, most): (f64, f64), cost: f64) -> Result<()> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if all.len() > 10_000 {
            // Whoever would be full again by now is as good as unknown.
            all.retain(|_, (left, then, rate, most)| *left + then.elapsed().as_secs_f64() * *rate < *most);
        }
        let (left, then, ..) = all.entry(key).or_insert((most, now, rate, most));
        let cost = cost.min(most);
        *left = (*left + then.elapsed().as_secs_f64() * rate).min(most);
        *then = now;
        if *left < cost {
            return Err(Error::wait(((cost - *left) / rate * 1000.0).ceil() as u64));
        }
        *left -= cost;
        Ok(())
    }

    pub fn give_back(&self, key: &str) {
        if let Some((left, ..)) = self.0.lock().unwrap_or_else(PoisonError::into_inner).get_mut(key) {
            *left += 1.0;
        }
    }
}

/// Five wrong guesses in a row are free. Then each one costs a wait: 30 seconds, doubling to an hour.
#[derive(Default)]
pub struct Guesses(Mutex<HashMap<String, (u32, Instant)>>);

const FREE: u32 = 5;
const HOUR: Duration = Duration::from_secs(60 * 60);

impl Guesses {
    /// Counts a guess as wrong before looking at it, so that a hundred at the same moment don't all count
    /// as the first. Say `right` if it wasn't.
    pub fn guess(&self, key: &str) -> Result<()> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if all.len() > 10_000 {
            all.retain(|_, (_, until)| now < *until + HOUR);
        }
        let (count, until) = all.entry(key.into()).or_insert((0, now));
        if *until > now {
            return Err(Error::wait((*until - now).as_millis() as u64));
        }
        *count += 1;
        if *count >= FREE {
            *until = now + HOUR.min(Duration::from_secs(30 << (*count - FREE).min(10)));
        } else {
            *until = now;
        }
        Ok(())
    }

    pub fn right(&self, key: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_guesses_get_slower_and_a_right_one_clears_them() {
        let guesses = Guesses::default();
        for _ in 0..FREE {
            assert!(guesses.guess("mochi").is_ok());
        }
        let wait = guesses.guess("mochi").expect_err("the sixth waits").0.wait;
        assert!(wait.is_some_and(|ms| (29_000..=30_000).contains(&ms)), "{wait:?}");
        assert!(guesses.guess("luna").is_ok(), "others don't");
        guesses.right("mochi");
        assert!(guesses.guess("mochi").is_ok());
    }

    #[test]
    fn a_bucket_empties_and_fills() {
        let buckets = Buckets::default();
        let limit = (1000.0, 2.0);
        assert!(buckets.take("a".into(), limit).is_ok() && buckets.take("a".into(), limit).is_ok());
        assert_eq!(buckets.take("a".into(), limit).expect_err("empty").0.wait, Some(1));
        assert!(buckets.take("b".into(), limit).is_ok());
        std::thread::sleep(Duration::from_millis(3));
        assert!(buckets.take("a".into(), limit).is_ok());
    }
}
