//! Shared pull-to-refresh threshold and re-arming for scrollable pages.

/// A gesture crosses the threshold once and re-arms only back at the top.
pub(super) fn pulled(offset: f32, armed: &mut bool) -> bool {
    const PULL: f32 = 64.0;
    if offset >= 0.0 {
        *armed = true;
    } else if *armed && offset <= -PULL {
        *armed = false;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::pulled;

    #[test]
    fn one_trigger_per_threshold_crossing_until_back_at_top() {
        let mut armed = true;
        assert!(!pulled(-63.9, &mut armed));
        assert!(pulled(-64.0, &mut armed));
        assert!(!pulled(-100.0, &mut armed));
        assert!(!pulled(-1.0, &mut armed));
        assert!(!pulled(0.0, &mut armed));
        assert!(pulled(-64.0, &mut armed));
    }
}
