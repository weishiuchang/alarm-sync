//! The shared core of alarm-sync: the rules in [`node`], the shared alarms and what Clock should
//! hold in [`items`], the shared timers in [`timers`], the wire format in [`msg`], the sockets in
//! [`runtime`], the Android app's bindings in [`ffi`], the app's updates from kaylee in [`update`]
//! with its files in [`apk`], and the time zone of a machine without Android in [`tzif`].
//! DESIGN.md explains the whole; LESSONS.md holds the facts the rules rest on.

uniffi::setup_scaffolding!();

pub mod apk;
pub mod ffi;
pub mod hlc;
pub mod items;
pub mod msg;
pub mod node;
pub mod runtime;
pub mod timers;
pub mod tzif;
pub mod update;
