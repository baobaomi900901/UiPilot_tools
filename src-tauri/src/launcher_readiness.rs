// Windows launcher startup. Only an explicit tray action can restart the hidden
// WebView. A ready document owns its invocation and must never be reloaded here.
use std::time::{Duration, Instant};

const STARTUP_GRACE: Duration = Duration::from_secs(8);

#[derive(Debug, Default, PartialEq, Eq)]
enum TrayRetry {
    #[default]
    Idle,
    Requested,
    Scheduled(Instant),
}

#[derive(Debug)]
pub(crate) struct LauncherReadiness<Request> {
    pub(crate) setup_ready: bool,
    pub(crate) frontend_ready: bool,
    pub(crate) pending_target: Option<Request>,
    tray_retry: TrayRetry,
    retry_after: Option<Instant>,
    bootstrap_generation: u64,
}

impl<Request> Default for LauncherReadiness<Request> {
    fn default() -> Self {
        Self {
            setup_ready: false,
            frontend_ready: false,
            pending_target: None,
            tray_retry: TrayRetry::Idle,
            retry_after: None,
            bootstrap_generation: 0,
        }
    }
}

impl<Request> LauncherReadiness<Request> {
    pub(crate) fn setup_completed(&mut self, now: Instant) {
        self.setup_ready = true;
        self.retry_after.get_or_insert(now + STARTUP_GRACE);
    }

    pub(crate) fn accept_frontend(&mut self, generation: Option<&str>) -> bool {
        let matches = match generation {
            None => self.bootstrap_generation == 0,
            Some(value) => {
                self.bootstrap_generation != 0 && value == self.bootstrap_generation.to_string()
            }
        };
        if matches {
            self.frontend_ready = true;
            self.tray_retry = TrayRetry::Idle;
        }
        matches
    }

    pub(crate) fn request_or_queue(
        &mut self,
        request: Request,
        from_tray: bool,
    ) -> Option<Request> {
        if self.setup_ready && self.frontend_ready {
            return Some(request);
        }
        self.pending_target = Some(request);
        if !from_tray {
            self.tray_retry = TrayRetry::Idle;
        } else if !self.frontend_ready && self.tray_retry == TrayRetry::Idle {
            self.tray_retry = TrayRetry::Requested;
        }
        None
    }

    pub(crate) fn cancel_pending(&mut self) {
        self.pending_target = None;
        self.tray_retry = TrayRetry::Idle;
    }

    pub(crate) fn take_request_if_ready(&mut self) -> Option<Request> {
        if self.setup_ready && self.frontend_ready {
            self.pending_target.take()
        } else {
            None
        }
    }

    pub(crate) fn schedule_tray_retry(&mut self, now: Instant) -> Option<Instant> {
        if !self.setup_ready || self.frontend_ready || self.tray_retry != TrayRetry::Requested {
            return None;
        }
        let deadline = self.retry_after?.max(now);
        self.tray_retry = TrayRetry::Scheduled(deadline);
        Some(deadline)
    }

    pub(crate) fn cancel_retry(&mut self, deadline: Instant) {
        if self.tray_retry == TrayRetry::Scheduled(deadline) {
            self.tray_retry = TrayRetry::Idle;
        }
    }

    pub(crate) fn claim_tray_retry(&mut self, deadline: Instant, now: Instant) -> Option<u64> {
        if self.tray_retry != TrayRetry::Scheduled(deadline) || now < deadline {
            return None;
        }
        self.tray_retry = TrayRetry::Idle;
        if self.frontend_ready || self.pending_target.is_none() {
            return None;
        }
        self.bootstrap_generation = self.bootstrap_generation.checked_add(1)?;
        self.retry_after = Some(now + STARTUP_GRACE);
        Some(self.bootstrap_generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_tray_clicks_recover_the_latest_target_and_ignore_old_document_acks() {
        let start = Instant::now();
        let mut state = LauncherReadiness::default();
        state.request_or_queue("launcher", true);
        assert_eq!(state.schedule_tray_retry(start), None);
        state.setup_completed(start);
        let deadline = state.schedule_tray_retry(start).unwrap();
        assert_eq!(deadline, start + STARTUP_GRACE);
        state.request_or_queue("settings", true);
        assert_eq!(state.schedule_tray_retry(start), None);
        assert_eq!(state.claim_tray_retry(deadline, start), None);
        assert_eq!(state.claim_tray_retry(deadline, deadline), Some(1));
        assert!(!state.accept_frontend(None));
        assert_eq!(state.take_request_if_ready(), None);
        assert_eq!(state.claim_tray_retry(deadline, deadline), None);
        // No timer loop. A new click can recover a second failed document.
        assert_eq!(state.schedule_tray_retry(deadline), None);
        state.request_or_queue("settings", true);
        let second = state.schedule_tray_retry(deadline).unwrap();
        assert_eq!(second, deadline + STARTUP_GRACE);
        assert_eq!(state.claim_tray_retry(second, second), Some(2));
        assert!(!state.accept_frontend(Some("1")));
        assert!(state.accept_frontend(Some("2")));
        assert_eq!(state.take_request_if_ready(), Some("settings"));
        assert_eq!(state.take_request_if_ready(), None);
        assert_eq!(state.request_or_queue("launcher", true), Some("launcher"));
        assert_eq!(state.schedule_tray_retry(second), None);
    }

    #[test]
    fn completed_startup_cancels_the_timer_and_late_first_click_needs_no_additional_delay() {
        let start = Instant::now();
        let mut state = LauncherReadiness::default();
        state.setup_completed(start);
        let late_click = start + Duration::from_secs(30);
        state.request_or_queue("launcher", true);
        let deadline = state.schedule_tray_retry(late_click).unwrap();
        assert_eq!(deadline, late_click);
        assert!(state.accept_frontend(None));
        assert_eq!(state.take_request_if_ready(), Some("launcher"));
        assert_eq!(state.claim_tray_retry(deadline, late_click), None);
        assert!(!state.accept_frontend(Some("1")));
    }

    #[test]
    fn failed_dispatch_rearms_only_after_the_next_tray_action() {
        let mut state = LauncherReadiness::default();
        let now = Instant::now();
        state.setup_completed(now);
        state.request_or_queue("launcher", true);
        let first = state.schedule_tray_retry(now).unwrap();
        state.cancel_retry(first);
        assert_eq!(state.schedule_tray_retry(first), None);
        let next_click = first + Duration::from_secs(1);
        state.request_or_queue("settings", true);
        let second = state.schedule_tray_retry(next_click).unwrap();
        state.cancel_retry(first);
        assert_eq!(state.claim_tray_retry(first, next_click), None);
        assert_eq!(state.claim_tray_retry(second, next_click), Some(1));
        assert!(state.accept_frontend(Some("1")));
        assert_eq!(state.take_request_if_ready(), Some("settings"));
    }

    #[test]
    fn screenshot_and_superseding_non_tray_requests_disarm_pending_recovery() {
        let start = Instant::now();
        let mut state = LauncherReadiness::default();
        state.setup_completed(start);
        state.request_or_queue("hotkey", false);
        assert_eq!(state.schedule_tray_retry(start), None);
        state.request_or_queue("launcher", true);
        let deadline = state.schedule_tray_retry(start).unwrap();
        state.request_or_queue("hotkey", false);
        assert_eq!(state.claim_tray_retry(deadline, deadline), None);
        state.request_or_queue("settings", true);
        let deadline = state.schedule_tray_retry(start).unwrap();
        state.cancel_pending();
        assert_eq!(state.claim_tray_retry(deadline, deadline), None);
        assert!(state.accept_frontend(None));
        assert_eq!(state.take_request_if_ready(), None);
    }
}
