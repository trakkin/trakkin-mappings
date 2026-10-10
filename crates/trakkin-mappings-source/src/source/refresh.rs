use std::num::NonZeroU32;

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RefreshPolicy {
    #[default]
    OnChange,
    Rolling {
        interval_seconds: NonZeroU32,
    },
}

impl RefreshPolicy {
    pub fn deadline(self, key: &str, observed_at: i64) -> Option<i64> {
        let Self::Rolling { interval_seconds } = self else {
            return None;
        };
        let interval = i64::from(interval_seconds.get());
        let digest = Sha256::digest(key.as_bytes());
        let phase = (u64::from_be_bytes(digest[..8].try_into().unwrap()) % interval as u64) as i64;
        let wait = (phase - observed_at.rem_euclid(interval) - 1).rem_euclid(interval) + 1;
        Some(observed_at.saturating_add(wait))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_deadlines_are_staggered_and_strictly_after_observation() {
        let policy = RefreshPolicy::Rolling {
            interval_seconds: NonZeroU32::new(3600).unwrap(),
        };
        let deadline = policy.deadline("media:1", 100).unwrap();
        assert!((101..=3700).contains(&deadline));
        assert_eq!(policy.deadline("media:1", deadline - 1), Some(deadline));
        assert_eq!(policy.deadline("media:1", deadline), Some(deadline + 3600));
        assert_eq!(policy.deadline("media:1", 3700), Some(deadline + 3600));
        assert_eq!(RefreshPolicy::OnChange.deadline("media:1", 100), None);
    }
}
