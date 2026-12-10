//! What the dashboard learns by watching payloads over time, kept in memory
//! while it runs: recent context percentages.
//!
//! Something is learned each time a session's status line payload changes,
//! that is, each time its capture time moves. Nothing is written to disk,
//! so all of it starts empty on every run.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::model::Usage;

/// The most context values kept per session; older ones drop off the front.
pub const HISTORY_LEN: usize = 120;

#[derive(Debug, Clone, Default)]
struct Series {
    /// The capture time of the payload last looked at.
    captured_at: Option<u64>,
    values: VecDeque<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    by_session: HashMap<String, Series>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look at a session's current payload. A context value is added only
    /// when the capture time differs from the last one seen and the payload
    /// has a context percentage.
    pub fn observe(&mut self, session_id: &str, usage: &Usage) {
        let Some(captured_at) = usage.captured_at else {
            return;
        };
        let series = self.by_session.entry(session_id.to_string()).or_default();
        if series.captured_at == Some(captured_at) {
            return;
        }
        series.captured_at = Some(captured_at);
        if let Some(pct) = usage.context_pct {
            if series.values.len() == HISTORY_LEN {
                series.values.pop_front();
            }
            series.values.push_back(pct as f32);
        }
    }

    /// Take a payload already present as the starting point: its capture
    /// time is remembered, but no context value is added.
    pub fn start_from(&mut self, session_id: &str, usage: &Usage) {
        let series = self.by_session.entry(session_id.to_string()).or_default();
        series.captured_at = usage.captured_at;
    }

    /// Forget every session not in `live`.
    pub fn retain(&mut self, live: &HashSet<String>) {
        self.by_session.retain(|id, _| live.contains(id));
    }

    /// A session's context values, oldest first.
    pub fn values(&self, session_id: &str) -> Vec<f32> {
        self.by_session
            .get(session_id)
            .map(|series| series.values.iter().copied().collect())
            .unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.by_session.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_session.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    fn payload(captured_at: Option<u64>, pct: Option<f64>) -> Usage {
        Usage {
            captured_at,
            context_pct: pct,
            ..Usage::default()
        }
    }

    #[test]
    fn a_value_is_added_only_when_the_capture_time_moves() {
        let mut history = History::new();
        history.observe(ID, &payload(Some(100), Some(10.0)));
        history.observe(ID, &payload(Some(100), Some(11.0)));
        assert_eq!(history.values(ID), vec![10.0], "same payload, no new value");

        history.observe(ID, &payload(Some(105), Some(12.5)));
        assert_eq!(history.values(ID), vec![10.0, 12.5]);

        history.observe(ID, &payload(None, Some(13.0)));
        history.observe(ID, &payload(Some(110), None));
        assert_eq!(
            history.values(ID),
            vec![10.0, 12.5],
            "no capture time, or no percentage, adds nothing"
        );
        history.observe(ID, &payload(Some(110), Some(14.0)));
        assert_eq!(history.values(ID), vec![10.0, 12.5], "110 was already seen");
    }

    #[test]
    fn a_payload_present_at_the_start_adds_no_value() {
        let mut history = History::new();
        history.start_from(ID, &payload(Some(100), Some(9.0)));
        history.observe(ID, &payload(Some(100), Some(10.0)));
        assert!(history.values(ID).is_empty());
        history.observe(ID, &payload(Some(101), Some(11.0)));
        assert_eq!(history.values(ID), vec![11.0]);
    }

    #[test]
    fn history_is_capped() {
        let mut history = History::new();
        for i in 0..(HISTORY_LEN as u64 + 30) {
            history.observe(ID, &payload(Some(i), Some(i as f64)));
        }
        let values = history.values(ID);
        assert_eq!(values.len(), HISTORY_LEN);
        assert_eq!(values.first(), Some(&30.0), "the oldest dropped off");
        assert_eq!(values.last(), Some(&(HISTORY_LEN as f32 + 29.0)));
    }

    #[test]
    fn ended_sessions_are_dropped() {
        let other = "00000000-0000-4000-8000-000000000002";
        let mut history = History::new();
        history.observe(ID, &payload(Some(1), Some(5.0)));
        history.observe(other, &payload(Some(1), Some(7.0)));
        history.retain(&HashSet::from([other.to_string()]));
        assert!(history.values(ID).is_empty());
        assert_eq!(history.values(other), vec![7.0]);
        assert_eq!(history.len(), 1);
    }
}
