//! Native Android `cdylib` entry point (`android_main`) powered by `android-activity` and `ndk`.
//!
//! Zero Unity/Unreal overhead: initializes Android logcat tracing, waits for `ANativeWindow`,
//! bootstraps `QuestXrInstance` with all Section 4A required & optional OpenXR extensions, and
//! runs the Milestone 2 Multi-Monitor Zero-Copy Arc Runtime (`MultiMonitorQuestRuntime`, which
//! scales seamlessly from 1 monitor to 3–4 independent MttVDD virtual displays in passthrough).

use std::time::Duration;

use android_activity::{AndroidApp, MainEvent, PollEvent};
use tracing::{error, info};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::runtime::MultiMonitorQuestRuntime;
use crate::xr::{QuestXrConfig, QuestXrInstance};

#[no_mangle]
pub fn android_main(app: AndroidApp) {
    init_android_tracing();
    info!("QuadDesk native Quest 3 OpenXR client starting (android_main)");
    crate::update::spawn_android_update_check(&app);

    // Wait briefly until Android provides the NativeActivity window before creating OpenXR session
    let mut ready = app.native_window().is_some();
    let mut aborted = false;
    while !ready && !aborted {
        app.poll_events(Some(Duration::from_millis(25)), |event| {
            if let PollEvent::Main(main_event) = event {
                match main_event {
                    MainEvent::InitWindow { .. } | MainEvent::Resume { .. } => {
                        ready = app.native_window().is_some();
                    }
                    MainEvent::Destroy => aborted = true,
                    _ => {}
                }
            }
        });
    }
    if aborted {
        return;
    }

    let xr_instance = match QuestXrInstance::create(QuestXrConfig::default()) {
        Ok(inst) => inst,
        Err(err) => {
            error!(error = %err, "Failed to initialize Quest 3 OpenXR instance");
            return;
        }
    };

    if let Err(err) = MultiMonitorQuestRuntime::run(&app, &xr_instance) {
        error!(error = %err, "MultiMonitorQuestRuntime exited with error");
    }

    drop(xr_instance);
    info!("QuadDesk Quest 3 OpenXR client exited cleanly");
}

fn init_android_tracing() {
    let _ = tracing_subscriber::registry()
        .with(tracing_android::layer("QuadDeskQuest").ok())
        .try_init();
}
