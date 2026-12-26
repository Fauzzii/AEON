use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(5),
        }
    }
}

impl RetryPolicy {
    /// Computes exponential backoff with deterministic bounded jitter (up to 25%).
    pub fn delay_for_attempt(&self, attempt: u32, jitter_seed: u64) -> Duration {
        let factor = 1_u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX);
        let raw = self.base_delay.saturating_mul(factor).min(self.max_delay);
        let jitter_range_ms = (raw.as_millis() as u64) / 4;
        let jitter_ms = if jitter_range_ms == 0 {
            0
        } else {
            jitter_seed % (jitter_range_ms + 1)
        };
        raw.saturating_add(Duration::from_millis(jitter_ms))
            .min(self.max_delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_exponentially_and_caps_at_max_delay() {
        let policy = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(500),
        };

        assert_eq!(policy.delay_for_attempt(0, 0), Duration::from_millis(100));
        assert_eq!(policy.delay_for_attempt(1, 0), Duration::from_millis(200));
        assert_eq!(policy.delay_for_attempt(2, 0), Duration::from_millis(400));
        assert_eq!(policy.delay_for_attempt(3, 0), Duration::from_millis(500));
        assert_eq!(policy.delay_for_attempt(10, 99), Duration::from_millis(500));
    }
}
