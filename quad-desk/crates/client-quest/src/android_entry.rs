//! Native Android `cdylib` entry point (`android_main`) powered by `android-activity` and `ndk`.
//!
//! Zero Unity/Unreal overhead: initializes Android logcat tracing, bootstraps `QuestXrInstance`
//! with all Section 4A required & optional OpenXR extensions, and drives the Android NativeActivity
//! lifecycle event loop.

use std::time::Duration;

use android_activity::{AndroidApp, MainEvent, PollEvent};
use tracing::{error, info, warn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::xr::{QuestXrConfig, QuestXrInstance};

/// Tracks Android NativeActivity lifecycle readiness alongside the OpenXR instance.
#[derive(Default)]
struct ActivityState {
    resumed: bool,
    has_window: bool,
    should_exit: bool,
}

#[no_mangle]
pub fn android_main(app: AndroidApp) {
    init_android_tracing();
    info!("QuadDesk native Quest 3 OpenXR client starting (android_main)");

    let xr_instance = match QuestXrInstance::create(QuestXrConfig::default()) {
        Ok(inst) => inst,
        Err(err) => {
            error!(error = %err, "Failed to initialize Quest 3 OpenXR instance");
            return;
        }
    };

    let caps = xr_instance.capabilities();
    info!(
        runtime = %caps.runtime_name,
        system = %caps.system_name,
        graphics = ?caps.negotiated_extensions.graphics_backend,
        passthrough_color = caps.supports_color_passthrough,
        cylinder_layer = caps.negotiated_extensions.composition_layer_cylinder,
        hand_tracking = caps.supports_hand_tracking,
        "OpenXR extensions verified; entering Android NativeActivity loop"
    );

    let mut state = ActivityState::default();

    while !state.should_exit {
        let timeout = if state.resumed && state.has_window {
            Some(Duration::from_millis(8))
        } else {
            Some(Duration::from_millis(50))
        };

        app.poll_events(timeout, |event| match event {
            PollEvent::Main(main_event) => match main_event {
                MainEvent::Resume { .. } => {
                    state.resumed = true;
                    info!("Android NativeActivity resumed");
                }
                MainEvent::Pause => {
                    state.resumed = false;
                    info!("Android NativeActivity paused");
                }
                MainEvent::InitWindow { .. } => {
                    state.has_window = app.native_window().is_some();
                    info!(has_window = state.has_window, "ANativeWindow initialized");
                }
                MainEvent::TerminateWindow { .. } => {
                    state.has_window = false;
                    info!("ANativeWindow terminated");
                }
                MainEvent::LowMemory => {
                    warn!("Android signaled LowMemory");
                }
                MainEvent::Destroy => {
                    info!("Android NativeActivity destroying; shutting down OpenXR client");
                    state.should_exit = true;
                }
                _ => {}
            },
            PollEvent::Wake | PollEvent::Timeout => {}
            _ => {}
        });
    }

    drop(xr_instance);
    info!("QuadDesk Quest 3 OpenXR client exited cleanly");
}

fn init_android_tracing() {
    let _ = tracing_subscriber::registry()
        .with(tracing_android::layer("QuadDeskQuest").ok())
        .try_init();
}
