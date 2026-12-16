//! AppKit carries distinct finger and momentum phases; winit combines them.
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSEvent, NSEventPhase, NSEventType};
use winit::event::MouseScrollDelta;
use winit::window::Window;

use crate::system::{WheelInput, WheelPhase, wheel_flags};

#[derive(Default)]
pub(super) struct WheelEventSource {
    last_event: Option<Retained<NSEvent>>,
    // winit sends CursorMoved and MouseWheel for one scrollWheel:.
    pending: Option<(Retained<NSEvent>, WheelLocation)>,
    sequence: Sequence,
}

/// What the matched events told of the sequence under way: enough to flag an
/// event whose NSEvent is gone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sequence {
    /// A momentum sequence began and has not ended.
    momentum: bool,
    /// The device's direction is inverted: a setting, so the same for every
    /// event of a sequence.
    inverted: bool,
}

impl Sequence {
    fn matched(&mut self, phase: WheelPhase, flags: u32) {
        self.momentum = flags & wheel_flags::MOMENTUM != 0
            && !matches!(phase, WheelPhase::Ended | WheelPhase::Cancelled);
        self.inverted = flags & wheel_flags::INVERTED != 0;
    }

    /// The flags of an event known only by winit's phase, which merges the
    /// finger's and the momentum's.
    fn unmatched(&mut self, phase: WheelPhase) -> u32 {
        // No sequence begins twice: the momentum's end went unseen, and this
        // is the finger again.
        if phase == WheelPhase::Began {
            self.momentum = false;
        }
        let mut flags = 0;
        if self.inverted {
            flags |= wheel_flags::INVERTED;
        }
        if self.momentum {
            flags |= wheel_flags::MOMENTUM;
        }
        if matches!(phase, WheelPhase::Ended | WheelPhase::Cancelled) {
            self.momentum = false;
        }
        flags
    }
}

struct WheelMetadata {
    phase: WheelPhase,
    flags: u32,
    position: Option<(f64, f64)>,
}

impl WheelEventSource {
    pub(super) fn input(
        &mut self,
        window: &Window,
        delta: MouseScrollDelta,
        input: WheelInput,
    ) -> WheelInput {
        // Normally winit calls us inside scrollWheel:. When it defers a
        // reentrant callback, AppKit may already be handling another event,
        // and the NSEvent behind this one is gone: keep winit's phase, which
        // merges the finger's and the momentum's, and what the sequence
        // under way said of momentum and direction.
        let metadata = self.metadata(window, delta);
        self.route(input, metadata)
    }

    fn route(&mut self, mut input: WheelInput, metadata: Option<WheelMetadata>) -> WheelInput {
        match metadata {
            Some(WheelMetadata {
                phase,
                flags,
                position,
            }) => {
                if let Some((x, y)) = position {
                    input.x = x;
                    input.y = y;
                }
                self.sequence.matched(phase, flags);
                input.phase = phase;
                input.flags = flags;
            }
            None => {
                input.flags |= self.sequence.unmatched(input.phase);
                crate::host::log(|| {
                    format!(
                        "AppKit wheel event unmatched: phase={:?} flags={:#x}",
                        input.phase, input.flags
                    )
                });
            }
        }
        input
    }

    // Only consume the location of the current, unconsumed wheel event.
    // Deferred callbacks, other windows and ordinary mouse moves (even at
    // identical coordinates) must keep their normal pointer semantics.
    pub(super) fn is_wheel_location(&mut self, window: &Window, position: (f64, f64)) -> bool {
        self.pending = None;
        let Some(event) = self.current_wheel() else {
            return false;
        };
        let Some(location) = WheelLocation::read(window, &event) else {
            return false;
        };
        if location.position != Some(position) {
            return false;
        }
        self.pending = Some((event, location));
        true
    }

    fn current_wheel(&self) -> Option<Retained<NSEvent>> {
        let mtm = MainThreadMarker::new()?;
        let event = NSApplication::sharedApplication(mtm).currentEvent()?;
        if event.r#type() != NSEventType::ScrollWheel
            || self
                .last_event
                .as_ref()
                .is_some_and(|previous| Retained::as_ptr(previous) == Retained::as_ptr(&event))
        {
            return None;
        }
        Some(event)
    }

    // Take the point only once, even if a reentrant callback intervened.
    // Retaining the event prevents its address from being reused.
    fn take_location(&mut self, current: Option<&NSEvent>) -> Option<WheelLocation> {
        let (pending, location) = self.pending.take()?;
        std::ptr::eq(&*pending, current?).then_some(location)
    }

    fn metadata(&mut self, window: &Window, delta: MouseScrollDelta) -> Option<WheelMetadata> {
        let current = self.current_wheel();
        let cached = self.take_location(current.as_deref());
        let event = current?;
        let location = cached.or_else(|| WheelLocation::read(window, &event))?;
        if !matches_delta(&event, delta, location.scale) {
            return None;
        }
        let (phase, flags) = wheel_metadata(
            event.phase(),
            event.momentumPhase(),
            event.isDirectionInvertedFromDevice(),
        );
        self.last_event = Some(event);
        Some(WheelMetadata {
            phase,
            flags,
            position: location.position,
        })
    }
}

struct WheelLocation {
    scale: f64,
    position: Option<(f64, f64)>,
}

impl WheelLocation {
    fn read(window: &Window, event: &NSEvent) -> Option<Self> {
        let native = super::appkit_window(window)?;
        if native.windowNumber() != event.windowNumber() {
            return None;
        }
        // Use the flipped view coordinates and physical pixels of winit's mouse_motion.
        let scale = window.scale_factor();
        let position = native.contentView().map(|view| {
            let point = view.convertPoint_fromView(event.locationInWindow(), None);
            (point.x * scale, point.y * scale)
        });
        Some(Self { scale, position })
    }
}

fn matches_delta(event: &NSEvent, delta: MouseScrollDelta, scale: f64) -> bool {
    let (x, y) = (event.scrollingDeltaX(), event.scrollingDeltaY());
    match delta {
        MouseScrollDelta::PixelDelta(delta) => {
            event.hasPreciseScrollingDeltas() && (delta.x, delta.y) == (x * scale, y * scale)
        }
        MouseScrollDelta::LineDelta(dx, dy) => {
            !event.hasPreciseScrollingDeltas() && (dx, dy) == (x as f32, y as f32)
        }
    }
}

fn wheel_metadata(
    finger: NSEventPhase,
    momentum: NSEventPhase,
    inverted: bool,
) -> (WheelPhase, u32) {
    let mut flags = if inverted { wheel_flags::INVERTED } else { 0 };
    let phase = if momentum == NSEventPhase::None {
        finger
    } else {
        flags |= wheel_flags::MOMENTUM;
        momentum
    };
    let phase = match phase {
        NSEventPhase::Began => WheelPhase::Began,
        NSEventPhase::Changed => WheelPhase::Changed,
        NSEventPhase::Ended => WheelPhase::Ended,
        NSEventPhase::Cancelled => WheelPhase::Cancelled,
        NSEventPhase::MayBegin => {
            flags |= wheel_flags::MAY_BEGIN;
            WheelPhase::None
        }
        NSEventPhase::Stationary => {
            flags |= wheel_flags::STATIONARY;
            WheelPhase::None
        }
        _ => WheelPhase::None,
    };
    (phase, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_event_can_reuse_a_wheel_location_once() {
        let event = NSEvent::new();
        let other = NSEvent::new();
        let mut source = WheelEventSource::default();
        let pending = || {
            Some((
                event.clone(),
                WheelLocation {
                    scale: 2.0,
                    position: Some((5.5, 4.0)),
                },
            ))
        };
        source.pending = pending();
        let location = source.take_location(Some(&event)).unwrap();
        assert_eq!(location.position, Some((5.5, 4.0)));
        assert_eq!(location.scale, 2.0);
        assert!(source.take_location(Some(&event)).is_none());
        for current in [Some(&*other), None] {
            source.pending = pending();
            assert!(source.take_location(current).is_none());
            assert!(source.take_location(Some(&event)).is_none());
        }
    }

    #[test]
    fn momentum_has_its_own_location_and_does_not_move_the_next_fallback() {
        let mut source = WheelEventSource::default();
        let cursor = (24.0, 19.0);
        let wheel = || {
            super::super::convert::wheel(
                MouseScrollDelta::LineDelta(0.0, -1.0),
                winit::event::TouchPhase::Moved,
                cursor,
            )
        };
        let at = (512.5, 749.25);
        let input = source.route(
            wheel(),
            Some(WheelMetadata {
                phase: WheelPhase::Began,
                flags: wheel_flags::MOMENTUM,
                position: Some(at),
            }),
        );
        assert_eq!((input.x, input.y), at);
        assert_eq!(input.delta_y, 1.0);
        let deferred = source.route(wheel(), None);
        assert_eq!((deferred.x, deferred.y), cursor);
        assert_eq!(deferred.flags, wheel_flags::MOMENTUM);
        let no_view = source.route(
            wheel(),
            Some(WheelMetadata {
                phase: WheelPhase::Ended,
                flags: wheel_flags::MOMENTUM,
                position: None,
            }),
        );
        assert_eq!((no_view.x, no_view.y), cursor);
    }

    #[test]
    fn transports_finger_and_momentum_phases() {
        for (appkit, gui, gesture_flag) in [
            (NSEventPhase::Began, WheelPhase::Began, 0),
            (NSEventPhase::Changed, WheelPhase::Changed, 0),
            (NSEventPhase::Ended, WheelPhase::Ended, 0),
            (NSEventPhase::Cancelled, WheelPhase::Cancelled, 0),
            (
                NSEventPhase::MayBegin,
                WheelPhase::None,
                wheel_flags::MAY_BEGIN,
            ),
            (
                NSEventPhase::Stationary,
                WheelPhase::None,
                wheel_flags::STATIONARY,
            ),
        ] {
            assert_eq!(
                wheel_metadata(appkit, NSEventPhase::None, false),
                (gui, gesture_flag)
            );
            assert_eq!(
                wheel_metadata(NSEventPhase::None, appkit, true),
                (
                    gui,
                    gesture_flag | wheel_flags::MOMENTUM | wheel_flags::INVERTED
                ),
            );
        }
        assert_eq!(
            wheel_metadata(NSEventPhase::None, NSEventPhase::None, false),
            (WheelPhase::None, 0)
        );
    }

    #[test]
    fn an_unmatched_event_keeps_what_its_sequence_said() {
        let mut sequence = Sequence::default();
        // The finger, on a device whose direction is inverted.
        sequence.matched(WheelPhase::Began, wheel_flags::INVERTED);
        assert_eq!(
            sequence.unmatched(WheelPhase::Changed),
            wheel_flags::INVERTED
        );
        sequence.matched(WheelPhase::Ended, wheel_flags::INVERTED);

        // Its momentum, to an end that went unmatched: the last of it.
        let coasting = wheel_flags::INVERTED | wheel_flags::MOMENTUM;
        sequence.matched(WheelPhase::Began, coasting);
        assert_eq!(sequence.unmatched(WheelPhase::Changed), coasting);
        assert_eq!(sequence.unmatched(WheelPhase::Ended), coasting);
        assert_eq!(
            sequence.unmatched(WheelPhase::Changed),
            wheel_flags::INVERTED
        );

        // The finger coming back ends a momentum whose end went unseen.
        sequence.matched(WheelPhase::Changed, coasting);
        assert_eq!(sequence.unmatched(WheelPhase::Began), wheel_flags::INVERTED);

        // A matched end.
        sequence.matched(WheelPhase::Began, coasting);
        sequence.matched(WheelPhase::Ended, coasting);
        assert_eq!(
            sequence.unmatched(WheelPhase::Changed),
            wheel_flags::INVERTED
        );
    }
}
