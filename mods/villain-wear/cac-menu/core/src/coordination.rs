//! The contract between the two restorers: the appearance side (`Studio` / `TryOn`: what the character wears) and
//! the world side (`StudioWorld`: where they stand, the clock, the camera). They are COORDINATED but independently
//! recoverable:
//! - a failed clothing operation cannot stop the world from being restored, and a failed teleport or camera write
//!   cannot touch the committed appearance: neither machine ever calls the other;
//! - the only things that cross are plain notifications, mapped here, so the mapping itself is host-tested;
//! - a change of model or protagonist invalidates the appearance state built for the old one: the appearance side
//!   is told (`ModelChanged`), and the host re-sanitises the committed look for the new body
//!   (`Appearance::wearable`) before anything is applied again.
//! A fault on one side switches that side off; it does not switch the other off.

use crate::tryon::{Input as TryOnInput, Interrupt as AppearanceInterrupt};
use crate::world_machine::{Interrupt as WorldInterrupt, StudioEvent};

/// What the appearance side must be told when the world side reports `event`.
pub fn appearance_input_for(event: &StudioEvent) -> Option<TryOnInput> {
    match event {
        // the model or protagonist changed under the studio: drop any trial and revalidate
        StudioEvent::SubjectChanged => Some(TryOnInput::Interrupt(AppearanceInterrupt::ModelChanged)),
        // everything else (entering, restored, refused, yielded, drift, off) is about the world only
        _ => None,
    }
}

/// What the world side must be told when the appearance side meets `interrupt`.
pub fn world_interrupt_for(interrupt: AppearanceInterrupt) -> Option<WorldInterrupt> {
    match interrupt {
        AppearanceInterrupt::Loading => Some(WorldInterrupt::LoadingScreen),
        AppearanceInterrupt::ModelChanged => Some(WorldInterrupt::ModelChanged),
        AppearanceInterrupt::Saving => Some(WorldInterrupt::SaveStarting),
        AppearanceInterrupt::MenuClosed => Some(WorldInterrupt::MenuShutdown),
        // an appearance fault is the appearance side's own: nothing is sent to the world side (None); the world side
        // keeps running and is neither faulted nor restored because of it
        AppearanceInterrupt::Fault => None,
    }
}
