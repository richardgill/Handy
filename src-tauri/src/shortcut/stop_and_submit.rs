//! Recording-scoped capture of a physical macOS key.
//!
//! Handy Keys 0.3.5 matches injected keys too. A separate tap can tell a real
//! Return press from our pasted text's synthetic Return, even if a new take
//! starts while the previous paste is settling.

use crate::settings::{AppSettings, KeyboardImplementation, STOP_AND_SUBMIT_BINDING_ID};

fn configured_key(settings: &AppSettings) -> Option<&str> {
    if !settings.stop_and_submit_enabled
        || settings.keyboard_implementation != KeyboardImplementation::HandyKeys
    {
        return None;
    }
    settings
        .bindings
        .get(STOP_AND_SUBMIT_BINDING_ID)
        .map(|binding| binding.current_binding.as_str())
}

fn is_return_key(key: &str) -> bool {
    let key = key.trim();
    key.eq_ignore_ascii_case("enter") || key.eq_ignore_ascii_case("return")
}

#[derive(Default)]
struct Capture {
    armed: Option<u64>,
    swallowed_press: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum KeyEdge {
    Down,
    Repeat,
    Up,
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Forward,
    Swallow,
    Submit(u64),
}

impl Capture {
    fn key(&mut self, edge: KeyEdge, matches: bool, injected: bool) -> Decision {
        if injected {
            return Decision::Forward;
        }
        match edge {
            KeyEdge::Down => {
                let take = if matches { self.armed.take() } else { None };
                self.swallowed_press = take.is_some();
                take.map_or(Decision::Forward, Decision::Submit)
            }
            KeyEdge::Repeat if self.swallowed_press => Decision::Swallow,
            KeyEdge::Up if std::mem::take(&mut self.swallowed_press) => Decision::Swallow,
            _ => Decision::Forward,
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::StopAndSubmit;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use core_foundation::runloop::CFRunLoop;
    use core_graphics::event::{
        CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
        CGEventType, CallbackResult, EventField,
    };
    use log::warn;
    use std::sync::{mpsc, Arc, Mutex};
    use tauri::{AppHandle, Manager};

    use crate::managers::audio::AudioRecordingManager;
    use crate::settings::get_settings;
    use crate::transcription_coordinator::TranscriptionCoordinator;

    const RETURN_KEYCODE: i64 = 0x24;

    pub(crate) struct StopAndSubmit(Arc<Mutex<Capture>>);

    impl StopAndSubmit {
        pub(crate) fn prepare(app: &AppHandle) {
            if app.try_state::<Self>().is_some() {
                return;
            }
            let settings = get_settings(app);
            let Some(key) = configured_key(&settings) else {
                return;
            };
            if !is_return_key(key) {
                warn!("Stop & Submit is disabled: only an unmodified 'enter' or 'return' is supported");
                return;
            }
            let app_for_tap = app.clone();
            if let Some(key) = Self::start(move |take| {
                app_for_tap
                    .state::<TranscriptionCoordinator>()
                    .send_stop_and_submit(take);
            }) {
                app.manage(key);
            }
        }

        pub(crate) fn arm(app: &AppHandle, take: u64) {
            if let Some(key) = app.try_state::<Self>() {
                if !configured_key(&get_settings(app)).is_some_and(is_return_key) {
                    return;
                }
                if let Ok(mut capture) = key.0.lock() {
                    if app.state::<Arc<AudioRecordingManager>>().is_recording() {
                        capture.armed = Some(take);
                    }
                }
            }
        }

        pub(crate) fn disarm(app: &AppHandle) {
            if let Some(key) = app.try_state::<Self>() {
                if let Ok(mut capture) = key.0.lock() {
                    capture.armed = None;
                }
            }
        }

        fn start(submit: impl Fn(u64) + Send + 'static) -> Option<Self> {
            let capture = Arc::new(Mutex::new(Capture::default()));
            let tap_capture = Arc::clone(&capture);
            let (ready, installed) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("stop-and-submit-key".into())
                .spawn(move || run_tap(tap_capture, submit, ready))
                .ok()?;
            installed.recv().ok()?;
            Some(Self(capture))
        }
    }

    fn run_tap(capture: Arc<Mutex<Capture>>, submit: impl Fn(u64), ready: mpsc::SyncSender<()>) {
        let modifiers = CGEventFlags::CGEventFlagCommand
            | CGEventFlags::CGEventFlagShift
            | CGEventFlags::CGEventFlagAlternate
            | CGEventFlags::CGEventFlagControl
            | CGEventFlags::CGEventFlagSecondaryFn;
        let callback = |_, event_type, event: &core_graphics::event::CGEvent| {
            let edge = match event_type {
                CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
                    CFRunLoop::get_current().stop();
                    return CallbackResult::Keep;
                }
                CGEventType::KeyDown
                    if event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT)
                        != 0 =>
                {
                    KeyEdge::Repeat
                }
                CGEventType::KeyDown => KeyEdge::Down,
                CGEventType::KeyUp => KeyEdge::Up,
                _ => return CallbackResult::Keep,
            };
            if event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) != RETURN_KEYCODE {
                return CallbackResult::Keep;
            }

            let injected = event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID)
                == i64::from(std::process::id())
                || event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA)
                    == i64::from(enigo::EVENT_MARKER);
            let decision = capture.lock().map_or(Decision::Forward, |mut state| {
                state.key(edge, !event.get_flags().intersects(modifiers), injected)
            });
            match decision {
                Decision::Forward => CallbackResult::Keep,
                Decision::Swallow => CallbackResult::Drop,
                Decision::Submit(take) => {
                    submit(take);
                    CallbackResult::Drop
                }
            }
        };

        let mut ready = Some(ready);
        // macOS can disable the tap; reinstall it without forgetting a
        // swallowed key-down whose physical key-up may still arrive.
        loop {
            if CGEventTap::with_enabled(
                CGEventTapLocation::Session,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                vec![CGEventType::KeyDown, CGEventType::KeyUp],
                callback,
                || {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                    CFRunLoop::run_current();
                },
            )
            .is_err()
            {
                warn!("Could not install Stop & Submit key tap");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_requires_opt_in_handy_keys_and_unmodified_return() {
        let mut settings = crate::settings::get_default_settings();
        for (enabled, backend, key, captures) in [
            (false, KeyboardImplementation::HandyKeys, "enter", false),
            (true, KeyboardImplementation::Tauri, "enter", false),
            (true, KeyboardImplementation::HandyKeys, "enter", true),
            (true, KeyboardImplementation::HandyKeys, "Return", true),
            (
                true,
                KeyboardImplementation::HandyKeys,
                "shift+enter",
                false,
            ),
            (true, KeyboardImplementation::HandyKeys, "36", false),
        ] {
            settings.stop_and_submit_enabled = enabled;
            settings.keyboard_implementation = backend;
            settings
                .bindings
                .get_mut(STOP_AND_SUBMIT_BINDING_ID)
                .unwrap()
                .current_binding = key.to_string();
            assert_eq!(
                configured_key(&settings).is_some_and(is_return_key),
                captures,
                "{enabled} / {backend:?} / {key}"
            );
        }
    }

    #[test]
    fn only_a_fresh_matching_physical_press_claims_the_recording() {
        use Decision::*;
        use KeyEdge::*;
        let mut capture = Capture::default();
        assert_eq!(capture.key(Down, true, false), Forward);
        capture.armed = Some(7);
        assert_eq!(capture.key(Repeat, true, false), Forward);
        assert_eq!(capture.key(Up, true, false), Forward);
        assert_eq!(capture.key(Down, false, false), Forward);
        assert_eq!(capture.key(Down, true, true), Forward);
        assert_eq!(capture.key(Down, true, false), Submit(7));
        assert_eq!(capture.armed, None);
        assert_eq!(capture.key(Down, true, false), Forward);
    }

    #[test]
    fn disarming_for_paste_preserves_the_physical_press_but_not_the_binding() {
        use Decision::*;
        use KeyEdge::*;
        let mut capture = Capture {
            armed: Some(7),
            ..Capture::default()
        };
        assert_eq!(capture.key(Down, true, false), Submit(7));
        capture.armed = None;

        assert_eq!(capture.key(Down, true, true), Forward);
        assert_eq!(capture.key(Up, true, true), Forward);
        assert_eq!(capture.key(Repeat, false, false), Swallow);
        assert_eq!(capture.key(Up, false, false), Swallow);
        assert_eq!(capture.key(Down, true, false), Forward);

        capture.armed = Some(8);
        assert_eq!(capture.key(Down, true, true), Forward);
        assert_eq!(capture.key(Down, true, false), Submit(8));
    }
}
