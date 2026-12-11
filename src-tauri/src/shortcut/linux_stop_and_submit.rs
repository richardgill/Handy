use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use handy_keys::linux_input_time;

use crate::settings::{AppSettings, KeyboardImplementation, STOP_AND_SUBMIT_BINDING_ID};

// Never held across calls to the keyboard backend.
static CAPTURE: Mutex<Capture> = Mutex::new(Capture {
    generation: None,
    arm: Arm::Off,
    switching_backend: false,
});

#[derive(Debug, PartialEq, Eq)]
enum Arm {
    Off,
    WaitingForCancel,
    Armed(Duration),
}

struct Capture {
    generation: Option<u64>,
    arm: Arm,
    switching_backend: bool,
}

impl Capture {
    fn start(&mut self, generation: u64) {
        self.generation = Some(generation);
        self.arm = if self.switching_backend {
            Arm::Off
        } else {
            Arm::WaitingForCancel
        };
    }

    fn stop(&mut self) {
        self.generation = None;
        self.arm = Arm::Off;
    }

    fn set_backend_switching(&mut self, switching: bool) {
        self.switching_backend = switching;
        if switching {
            self.arm = Arm::Off;
        }
    }

    fn arm(
        &mut self,
        generation: u64,
        registered: Option<KeyboardImplementation>,
        since: Duration,
    ) {
        if registered == Some(KeyboardImplementation::HandyKeys)
            && self.generation == Some(generation)
            && self.arm == Arm::WaitingForCancel
        {
            self.arm = Arm::Armed(since);
        }
    }

    fn intercept(&mut self, at: Duration) -> Option<u64> {
        let Arm::Armed(since) = self.arm else {
            return None;
        };
        // A press queued before arming belongs to the focused app, not this take.
        if at <= since {
            return None;
        }
        self.arm = Arm::Off;
        self.generation
    }
}

fn capture() -> MutexGuard<'static, Capture> {
    CAPTURE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn cancel_session() -> Option<u64> {
    capture().generation
}

pub(super) fn begin(generation: u64) {
    capture().start(generation);
}

pub(super) fn end() {
    capture().stop();
}

pub(super) fn set_backend_switching(switching: bool) {
    capture().set_backend_switching(switching);
}

pub(super) fn cancel_registration_removed() {
    let mut state = capture();
    if matches!(state.arm, Arm::Armed(_)) {
        state.arm = Arm::Off;
    }
}

pub(super) fn arm(
    settings: &AppSettings,
    generation: u64,
    registered: Option<KeyboardImplementation>,
) {
    if !settings.stop_and_submit_enabled
        || settings.keyboard_implementation != KeyboardImplementation::HandyKeys
        || registered != Some(KeyboardImplementation::HandyKeys)
    {
        return;
    }
    let configured = settings.bindings.get(STOP_AND_SUBMIT_BINDING_ID);
    if !configured.is_some_and(|b| {
        matches!(
            b.current_binding.trim().parse(),
            Ok(handy_keys::Key::Return)
        )
    }) {
        log::warn!(
            "Stop & Submit is disabled: only an unmodified 'enter' or 'return' is supported"
        );
        return;
    }
    if let (mut state, Some(since)) = (capture(), linux_input_time()) {
        state.arm(generation, registered, since);
    }
}

pub(super) fn intercept(at: Duration) -> Option<u64> {
    capture().intercept(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyboardImplementation::{HandyKeys, Tauri};

    fn capture_state() -> Capture {
        Capture {
            generation: None,
            arm: Arm::Off,
            switching_backend: false,
        }
    }

    #[test]
    fn waits_for_matching_cancel_registration_and_only_claims_one_fresh_press() {
        let mut state = capture_state();
        let since = Duration::from_secs(2);
        let after = since + Duration::from_secs(1);
        state.start(42);
        for (generation, backend) in [(42, None), (42, Some(Tauri)), (41, Some(HandyKeys))] {
            state.arm(generation, backend, since);
            assert_eq!(state.intercept(after), None);
        }

        state.arm(42, Some(HandyKeys), since);
        assert_eq!(state.intercept(since - Duration::from_secs(1)), None);
        assert_eq!(state.intercept(since), None);
        assert_eq!(state.intercept(after), Some(42));
        state.arm(42, Some(HandyKeys), since);
        assert_eq!(state.intercept(after), None);
    }

    #[test]
    fn a_switch_disables_existing_and_concurrent_takes_but_not_the_next_one() {
        let mut state = capture_state();
        let since = Duration::ZERO;
        let after = Duration::from_secs(1);
        state.start(42);
        state.arm(42, Some(HandyKeys), since);
        state.set_backend_switching(true);
        assert_eq!(state.intercept(after), None);

        state.start(43);
        state.set_backend_switching(false);
        state.arm(43, Some(HandyKeys), since);
        assert_eq!(state.intercept(after), None);
        state.stop();
        state.arm(43, Some(HandyKeys), since);
        assert_eq!(state.intercept(after), None);

        state.start(44);
        state.arm(44, Some(HandyKeys), since);
        assert_eq!(state.intercept(after), Some(44));
    }
}
