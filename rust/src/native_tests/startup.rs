//! Load the production Main.qml, Player and video item using validated hardware.
use super::bridge::ffi;
use crate::startup_test_server::{LIBRARY_RECORDINGS, Server};
use crate::{features, playback, settings};
use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};
use gstreamer::glib;
use std::{
    net::TcpListener,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

pub(super) type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
static UI_WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
const SAVED_WINDOW_WIDTH: i32 = 850;
const SAVED_WINDOW_HEIGHT: i32 = 610;
const FIND: &str = r#"
    function find(item, name) {
        if (!item) return null;
        if (item.objectName === name) return item;
        for (const child of item.data || item.contentData || item.children || []) { const found = find(child, name); if (found) return found; }
        if (item.contentItem) return find(item.contentItem, name);
        return null;
    }
"#;

pub(super) fn record_phase(started: &mut Instant, phase: &str) {
    let now = Instant::now();
    tracing::info!(
        phase,
        elapsed_ms = now.duration_since(*started).as_millis() as u64,
        "Startup test phase"
    );
    *started = now;
}

fn record_qt(level: u8, category: &str, message: &str) {
    if level >= 2 {
        eprintln!("Qt [{category}]: {message}");
    }
    if level >= 2 && (message.contains("qrc:/") || category.starts_with("qt.qml")) {
        UI_WARNINGS.lock().unwrap().push(message.into());
    }
}

pub(super) fn evaluate(
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    source: &str,
) -> TestResult<bool> {
    ffi::evaluate_root(engine.pin_mut(), &QString::from(source))?
        .value::<bool>()
        .ok_or_else(|| format!("Expected a boolean: {source}").into())
}

pub(super) fn wait_for(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    source: &str,
) -> TestResult {
    wait_for_timeout(app, engine, source, Duration::from_secs(5))
}

pub(super) fn wait_for_timeout(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    source: &str,
    timeout: Duration,
) -> TestResult {
    let deadline = Instant::now() + timeout;
    loop {
        app.process_events();
        if evaluate(engine, source)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let state = ffi::evaluate_root(engine.pin_mut(), &QString::from(
                "JSON.stringify({screen: player.screen, back: player.back_screen, home: root.homeScreen, mode: modeNavigation.mode, guide: root.showGuide, library: root.libraryVisible, bml: {requested: player.data_broadcast_requested, showing: root.showDataBroadcast, keys: (dataBroadcast.view ? dataBroadcast.view.usedKeyGroups : []), focused: (dataBroadcast.view !== null && dataBroadcast.view.activeFocus), presentation: dataBroadcast.view ? dataBroadcast.view.presentation : null}, focus: root.activeFocusItem ? root.activeFocusItem.objectName : null, playing: player.playing, loading: player.recording_loading, fileError: player.file_error, playbackError: player.playback_error, duration: player.duration_ms, position: player.position_ms, seekable: player.seekable, subtitles: player.subtitles_active, program: player.current_program_data, video: JSON.parse(player.video_stats()), epgstation: {busy: player.epgstation_busy, loaded: player.epgstation_loaded, count: player.recordings.count, error: player.epgstation_error}})",
            ))?.value::<QString>().ok_or("missing timeout snapshot")?;
            return Err(format!("Timed out: {source}; playback: {state}").into());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_epgstation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    // A failed request is complete too. Report its error immediately rather than
    // waiting for a successful catalogue that can no longer arrive.
    wait_for(app, engine, "!player.epgstation_busy")?;
    let error = ffi::evaluate_root(engine.pin_mut(), &QString::from("player.epgstation_error"))?
        .value::<QString>()
        .ok_or("missing EPGStation error property")?;
    if !error.is_empty() {
        return Err(format!("EPGStation catalogue failed: {error}").into());
    }
    if !evaluate(
        engine,
        &format!("player.epgstation_loaded && player.recordings.count === {LIBRARY_RECORDINGS}"),
    )? {
        return Err("EPGStation request finished without the expected catalogue".into());
    }
    Ok(())
}

fn enter_watching(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    if !evaluate(engine, "player.watching_available")? {
        // Watching needs an accepted session even when first-run setup has no channels.
        // A failed local inspection keeps that session without an external broadcaster.
        let directory = tempfile::tempdir()?;
        let url = url::Url::from_file_path(directory.path().join("missing.ts"))
            .map_err(|_| "missing recording fixture URL")?;
        assert!(evaluate(
            engine,
            &format!(
                "player.open_recording({})",
                serde_json::to_string(url.as_str())?
            ),
        )?);
        wait_for(
            app,
            engine,
            "!player.recording_loading && player.file_error.length > 0",
        )?;
        wait_for(
            app,
            engine,
            "Array.from(recordingInput.data).some(item => item.objectName === 'recordingOpenError' && item.opened)",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
        wait_for(
            app,
            engine,
            "!inputContext.popupOpen && !Array.from(recordingInput.data).some(item => item.objectName === 'recordingOpenError' && item.visible)",
        )?;
    }
    assert!(evaluate(
        engine,
        "player.open_screen(ViewerActions.WatchingScreen)"
    )?);
    wait_for(
        app,
        engine,
        "player.watching_available && player.screen === ViewerActions.WatchingScreen && modeNavigation.mode === ModeNavigation.None && !inputContext.popupOpen",
    )?;
    Ok(())
}

fn check_home_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    let watching = evaluate(engine, "player.watching_available")?;
    evaluate(
        engine,
        "root.requestActivate(); player.open_screen(ViewerActions.HomeScreen); true",
    )?;
    wait_for(
        app,
        engine,
        "root.active && root.homeScreen && homeLoader.item !== null && homeLoader.item.stops[1].activeFocus",
    )?;
    assert!(evaluate(
        engine,
        &format!(
            "modeNavigation.mode === ModeNavigation.Home && player.watching_available === {watching} && homeLoader.item.stops[3].visible === {watching} && !bottomPanel.enabled && !sidebar.visible && homeLoader.item.stops[1].currentItem.channelIndex === (player.viewing_channel >= 0 ? player.viewing_channel : player.selected)"
        )
    )?);
    capture_navigation(app, engine, "dpad-home.png")?;
    let band = "root.activeFocusItem && root.activeFocusItem.objectName.startsWith('band-')";
    let grid = "homeLoader.item.stops[1].activeFocus";
    for _ in 0..4 {
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
        app.process_events();
        if evaluate(engine, band)? {
            break;
        }
    }
    wait_for(app, engine, band)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    wait_for(
        app,
        engine,
        "modeNavigation.navigating && root.activeFocusItem.objectName === 'homeModeButton'",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(app, engine, band)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(app, engine, grid)?;
    // Reach the last channel row, then check the next usable row in visual order.
    for _ in 0..4 {
        if evaluate(
            engine,
            "const grid = homeLoader.item.stops[1]; Math.floor(grid.currentIndex / grid.columns) === Math.floor((grid.count - 1) / grid.columns)",
        )? {
            break;
        }
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
        app.process_events();
    }
    let continued = evaluate(
        engine,
        "homeLoader.item.stops[2].visible && homeLoader.item.stops[2].count > 0",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    if continued {
        wait_for(app, engine, "homeLoader.item.stops[2].activeFocus")?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    }
    if watching {
        wait_for(
            app,
            engine,
            "root.activeFocusItem.objectName === 'homeReturn'",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
        wait_for(
            app,
            engine,
            if continued {
                "homeLoader.item.stops[2].activeFocus"
            } else {
                grid
            },
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
        wait_for(
            app,
            engine,
            "root.activeFocusItem.objectName === 'homeReturn'",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    } else {
        // A stopped Home has no playback bar and cannot enter hidden video controls.
        assert!(evaluate(
            engine,
            "!homeLoader.item.stops[3].visible && !playerControls.navigating"
        )?);
        if continued {
            wait_for(app, engine, "homeLoader.item.stops[2].activeFocus")?;
            ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
        }
        wait_for(app, engine, grid)?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    }
    wait_for(
        app,
        engine,
        "player.screen === ViewerActions.WatchingScreen && player.watching_available && modeNavigation.mode === ModeNavigation.None",
    )?;
    wait_for(
        app,
        engine,
        "!player.connecting && player.playback_error.length > 0",
    )?;
    println!(
        "Home navigation: selected channel focus, mode/band/channel/continue/bar order, stopped and active session paths passed"
    );
    Ok(())
}

fn check_danmaku_layout(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    enter_watching(app, engine)?;
    // Use the production overlay and layout with synthetic comments, without
    // needing a successful broadcast stream from the HTTP failure fixture.
    evaluate(
        engine,
        "root.showProgram = false; root.width = 1280; root.height = 720; commentBounds.aspectRatio = 16/9; danmaku.active = true; true",
    )?;
    wait_for(app, engine, "danmaku.item !== null")?;
    assert!(evaluate(
        engine,
        r#"
        player.configure_danmaku(true, 36, player.comment_opacity, player.comment_speed);
        danmaku.item.replayReady = false;
        danmaku.item.playbackClock = null;
        danmaku.item.paused = true;
        danmaku.item.controller.load_timeline(JSON.stringify([
            {time: 0, text: "resize flow"}, {time: 0.5, text: "resize fixed", type: "top"}
        ]));
        danmaku.item.controller.seek(1);
        danmaku.item.activeCount === 2
    "#
    )?);
    // Base size is 36 px at a 720 px picture height. Sidebars, black bars and
    // aspect ratios must use the fitted picture, not the enclosing window.
    for (open, width, height, aspect, expected_font_size) in [
        (false, 1280, 720, 16. / 9., 36),
        (true, 1280, 720, 16. / 9., 25),
        (false, 1280, 900, 16. / 9., 36),
        (false, 1280, 720, 4. / 3., 36),
        (false, 1280, 720, 2.4, 27),
        (false, 1920, 1080, 16. / 9., 54),
        (false, 1920, 1080, 4. / 3., 54),
        // Below the reference size the viewport uses logical UI pixels; its
        // parent scales the fitted picture, captions and comments together.
        (false, 640, 360, 16. / 9., 36),
        (true, 1100, 720, 16. / 9., 25),
        (false, 1200, 720, 16. / 9., 36),
    ] {
        assert!(evaluate(
            engine,
            &format!(
                r#"
            (function() {{
                const before = Array.from(danmaku.item.visuals.values());
                root.showProgram = {open}; root.width = {width}; root.height = {height};
                commentBounds.aspectRatio = {aspect};
                const after = Array.from(danmaku.item.visuals.values());
                return after.length === 2 && before.every((entry, i) => entry === after[i])
                    && after[1].x === (danmaku.width - after[1].width) / 2;
            }})()
        "#
            )
        )?);
        // QQuickWindow can publish its new size before resizing its content.
        wait_for(
            app,
            engine,
            &format!(
                r#"
                danmaku.item.activeCount === 2 && danmaku.item.visualCount === 2
                    && Array.from(danmaku.item.visuals.values()).every(entry =>
                        entry.font.pixelSize === {expected_font_size}
                        && (entry.placement !== DanmakuOverlay.Top
                            || entry.x === (danmaku.width - entry.width) / 2))
                "#
            ),
        )?;
    }
    for size in [72, 14, 36] {
        assert!(evaluate(
            engine,
            &format!(
                r#"
            (function() {{
                const before = Array.from(danmaku.item.visuals.values());
                const oldWidth = before[1].width;
                player.configure_danmaku(true, {size}, player.comment_opacity, player.comment_speed);
                const after = Array.from(danmaku.item.visuals.values());
                return after.length === 2 && before.every((entry, i) => entry === after[i])
                    && after[1].font.pixelSize === Math.round({size} * danmaku.height / 720)
                    && after[1].width !== oldWidth;
            }})()
        "#
            )
        )?);
    }
    assert!(evaluate(
        engine,
        r#"
        player.configure_comment_presentation("pop", "random");
        root.showProgram = true; root.sidebarPage = ProgramSidebar.Playback;
        commentBounds.aspectRatio = 4/3;
        danmaku.item.controller.seek(2);
        danmaku.width === Math.floor(Math.min(video.width, video.height * 4/3))
            && danmaku.x === Math.floor((video.width - danmaku.width)/2)
            && danmaku.item.activeCount === 2
            && Array.from(danmaku.item.visuals.values()).every(e => Math.abs(e.rotation) <= 20)
    "#
    )?);
    wait_for(
        app,
        engine,
        "sidebar.item !== null && sidebar.item.page === ProgramSidebar.Playback",
    )?;
    // The distribution UI must keep controls when comments are turned off too;
    // exercise the real Player binding, not only a standalone sidebar fixture.
    assert!(evaluate(
        engine,
        r#"
        sidebar.item.densityRequested("all");
        player.comment_density === "all" && sidebar.item.densityMode === "all"
            && danmaku.item.densityMode === "all"
    "#
    )?);
    assert!(evaluate(
        engine,
        r#"
        player.configure_comment_density("normal");
        sidebar.item.densityMode === "normal" && danmaku.item.densityMode === "normal"
    "#
    )?);
    assert!(evaluate(
        engine,
        "player.configure_danmaku(false, player.comment_font_size, player.comment_opacity, player.comment_speed); sidebar.item.page === ProgramSidebar.Playback && !sidebar.item.danmakuEnabled",
    )?);
    assert!(evaluate(
        engine,
        "sidebar.item.statsRequested(true); root.showStats && sidebar.item.statsVisible",
    )?);
    assert!(evaluate(
        engine,
        "sidebar.item.statsRequested(false); !root.showStats && !sidebar.item.statsVisible",
    )?);
    assert!(evaluate(
        engine,
        "sidebar.item.pageRequested(ProgramSidebar.Program); sidebar.item.commentProgramTitle === player.comment_program_title && sidebar.item.commentStatus === player.comment_status",
    )?);
    assert!(evaluate(
        engine,
        "viewerActions.toggleSettings.trigger(); root.showProgram && root.sidebarPage === ProgramSidebar.Playback",
    )?);
    evaluate(
        engine,
        "player.configure_comment_presentation('scroll','sequential'); danmaku.active = false; commentBounds.aspectRatio = Qt.binding(() => player.video_aspect_ratio); true",
    )?;
    Ok(())
}

fn resize_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    width: i32,
    height: i32,
) -> TestResult {
    ffi::resizeRoot(engine.pin_mut(), width, height)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // Let the resized viewport finish QML layout before callers scroll
        // to a field. Native geometry alone does not guarantee polished items.
        wait_navigation_frames(app, engine)?;
        let image = ffi::grabRoot(engine.pin_mut())?;
        if (image.width(), image.height()) == (width, height)
            && evaluate(
                engine,
                &format!("root.width === {width} && root.height === {height}"),
            )?
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("navigation review surface did not reach the requested size".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_navigation_frames(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    // QML geometry can settle before the platform surface and render target
    // are resized. Wait for two presented frames before grabbing pixels.
    let frames = ffi::watchFrames(engine)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while frames.samples().to_string() == "[]" {
        if Instant::now() >= deadline {
            return Err("navigation review frame was not presented".into());
        }
        evaluate(engine, "root.update(); true")?;
        app.process_events();
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

pub(super) fn capture_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    name: &str,
) -> TestResult {
    let review =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/navigation-review");
    capture_review(app, engine, &review, name)
}

fn capture_review(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    review: &std::path::Path,
    name: &str,
) -> TestResult {
    std::fs::create_dir_all(review)?;
    wait_navigation_frames(app, engine)?;
    let image = ffi::grabRoot(engine.pin_mut())?;
    let default_quality = -1;
    let png_compression_percent = 60;
    if !crate::qt::ffi::save_screenshot_image(
        &image,
        &QString::from(review.join(name).to_string_lossy().as_ref()),
        &QString::from("png"),
        default_quality,
        png_compression_percent,
    ) {
        return Err("could not save navigation review image".into());
    }
    Ok(())
}

fn check_screen_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    enter_watching(app, engine)?;
    let capture = |engine: &mut cxx::UniquePtr<QQmlApplicationEngine>, name: &str| {
        capture_navigation(app, engine, name)
    };
    for (width, height) in [(640, 360), (960, 540), (1280, 720), (1440, 810)] {
        evaluate(
            engine,
            &format!(
                "root.width = {width}; root.height = {height}; root.showProgram = true; root.sidebarPage = ProgramSidebar.Playback; true"
            ),
        )?;
        wait_for(
            app,
            engine,
            "sidebar.open && sidebar.reveal === 1 && surface.width === root.viewport.width - sidebar.width",
        )?;
        capture(engine, &format!("viewing-{width}.png"))?;
        evaluate(
            engine,
            "modeNavigation.modeRequested(ModeNavigation.Guide); true",
        )?;
        wait_for(
            app,
            engine,
            "guideLoader.item !== null && guideLoader.opacity === 1 && guideLoader.item.width === root.viewport.width && !sidebar.visible && !sidebar.enabled",
        )?;
        capture(engine, &format!("guide-{width}.png"))?;
        evaluate(
            engine,
            "guideLoader.item.modeRequested(ModeNavigation.Settings); true",
        )?;
        wait_for(app, engine, "settings.opened")?;
        capture(engine, &format!("settings-{width}.png"))?;
        evaluate(engine, "settings.page = SettingsPanel.Watching; true")?;
        wait_for(app, engine, "settings.pageReveal === 1")?;
        assert!(evaluate(
            engine,
            r#"
            function find(item, name) {
                if (item.objectName === name) return item;
                for (const child of item.children || []) { const result = find(child, name); if (result) return result; }
                return null;
            }
            const flick = find(settings.contentItem, 'settingsFlickable');
            flick.contentY = Math.max(0, flick.contentHeight - flick.height);
            const field = find(settings.contentItem, 'liveBufferMilliseconds');
            field.visible && field.value === JSON.parse(player.live_buffer_options).milliseconds
        "#,
        )?);
        capture(engine, &format!("settings-live-buffer-{width}.png"))?;
        assert!(evaluate(
            engine,
            r#"
            function find(item, name) {
                if (item.objectName === name) return item;
                for (const child of item.children || []) { const result = find(child, name); if (result) return result; }
                return null;
            }
            const guideNavigation = find(guideLoader.item, 'guideModeNavigation');
            const settingsNavigation = find(settings.contentItem, 'settingsModeNavigation');
            const windowEdgeMargin = 18 * root.uiScale;
            const pixelTolerance = 0.01;
            [modeNavigation, guideNavigation, settingsNavigation].every(navigation => {
                if (!navigation) return false;
                const corner = navigation.mapToItem(root.contentItem, navigation.width, 0);
                return Math.abs(corner.x - (root.width - windowEdgeMargin)) < pixelTolerance
                    && Math.abs(corner.y - windowEdgeMargin) < pixelTolerance
                    && navigation.width === modeNavigation.width && navigation.height === modeNavigation.height;
            })
        "#,
        )?);
        // Choosing Guide from settings must reveal the existing guide, not toggle it off.
        evaluate(engine, "settings.modeRequested(ModeNavigation.Guide); true")?;
        wait_for(
            app,
            engine,
            "!settings.visible && root.showGuide && !sidebar.visible && guideLoader.item.width === root.viewport.width",
        )?;
        evaluate(engine, "guideLoader.item.closeRequested(); true")?;
        wait_for(
            app,
            engine,
            "!root.showGuide && root.showProgram && sidebar.open && sidebar.reveal === 1 && surface.width === root.viewport.width - sidebar.width",
        )?;
        // Direct backend requests and rapid shortcut reversals share the same layout rules.
        evaluate(engine, "player.open_screen(2); true")?;
        wait_for(app, engine, "guideLoader.item !== null && !sidebar.visible")?;
        evaluate(
            engine,
            "viewerActions.toggleGuide.trigger(); viewerActions.toggleGuide.trigger(); true",
        )?;
        wait_for(
            app,
            engine,
            "guideLoader.item !== null && guideLoader.item.width === root.viewport.width && !sidebar.visible",
        )?;
        evaluate(engine, "root.requestMode(ModeNavigation.Settings); true")?;
        wait_for(app, engine, "settings.opened")?;
        evaluate(engine, "settings.modeRequested(ModeNavigation.Home); true")?;
        wait_for(
            app,
            engine,
            "!settings.visible && root.homeScreen && modeNavigation.mode === ModeNavigation.Home && !root.showGuide && !sidebar.visible && player.watching_available",
        )?;
        assert!(evaluate(
            engine,
            "player.open_screen(ViewerActions.WatchingScreen)"
        )?);
        wait_for(
            app,
            engine,
            "sidebar.open && sidebar.reveal === 1 && modeNavigation.mode === ModeNavigation.None",
        )?;
    }
    evaluate(engine, "root.requestMode(ModeNavigation.Settings); true")?;
    wait_for(app, engine, "settings.opened")?;
    evaluate(
        engine,
        "settings.modeRequested(ModeNavigation.Recording); true",
    )?;
    let picker =
        "Array.from(recordingInput.data).find(item => item.objectName === 'recordingSource')";
    wait_for(
        app,
        engine,
        "recordingLibrary.visible && !settings.visible && !root.showGuide && !sidebar.visible",
    )?;
    evaluate(engine, "recordingLibrary.urlRequested(); true")?;
    wait_for(app, engine, &format!("{picker}.visible"))?;
    evaluate(engine, &format!("{picker}.reject(); true"))?;
    wait_for(
        app,
        engine,
        &format!("!{picker}.visible && recordingLibrary.visible && !root.showGuide"),
    )?;
    evaluate(engine, "viewerActions.dismissTopmost.trigger(); true")?;
    wait_for(app, engine, "!recordingLibrary.visible && sidebar.open")?;
    evaluate(engine, "root.requestMode(ModeNavigation.Settings); true")?;
    wait_for(app, engine, "settings.opened")?;
    // Settings opened from viewing can also enter the guide for the first time.
    evaluate(engine, "settings.modeRequested(ModeNavigation.Guide); true")?;
    wait_for(
        app,
        engine,
        "!settings.visible && root.showGuide && !sidebar.visible",
    )?;
    evaluate(
        engine,
        "viewerActions.dismissTopmost.trigger(); root.showProgram = false; true",
    )?;
    wait_for(app, engine, "!sidebar.active")?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum StartupChecks {
    Integration,
    Launch,
}

enum WindowCheck {
    Startup(StartupChecks),
    RecordingActionsReview {
        deletion: bool,
    },
    PidChange,
    Timeshift,
    DataBroadcast,
    DataBroadcastLive {
        server: String,
        service: u64,
        output: std::path::PathBuf,
        press_data_again: bool,
    },
    Screenshots,
    VideoProcessing,
    PlaybackPerformance,
    RecordingAudit(std::path::PathBuf),
    RecordingProbe {
        path: std::path::PathBuf,
        seconds: u32,
    },
    LiveProbe {
        server: url::Url,
        service: u64,
        seconds: u32,
    },
}

fn window(
    app: &QGuiApplication,
    preferences: &settings::Preferences,
    mode: playback::deinterlace::Mode,
    check: WindowCheck,
) -> TestResult {
    let load_started = Instant::now();
    let mut first_run_phase = load_started;
    let _preloaded = playback::preload(mode)?;
    let mut engine = QQmlApplicationEngine::new();
    assert!(crate::qt::ffi::initialize_ui_language(
        engine.pin_mut(),
        &QString::from("en")
    ));
    engine
        .pin_mut()
        .load(&QUrl::from("qrc:/qt/qml/MinimalViewer/qml/Main.qml"));
    assert_eq!(ffi::root_count(&engine), 1);
    assert!(evaluate(&mut engine, "root.settings === null")?);
    assert!(evaluate(
        &mut engine,
        "player.live_recovery_state === 'idle' && player.live_recovery_message === ''"
    )?);
    assert!(evaluate(
        &mut engine,
        "player.retry_live_recovery(); player.live_recovery_state === 'idle'"
    )?);
    let startup_checks = match check {
        WindowCheck::PlaybackPerformance => {
            eprintln!(
                "PLAYBACK_LOAD_MS {}",
                load_started.elapsed().as_secs_f64() * 1000.0
            );
            let result = super::timeshift::run_performance(app, &mut engine);
            evaluate(&mut engine, "player.stop(); root.close(); true")?;
            return result;
        }
        WindowCheck::Startup(checks) => {
            assert!(evaluate(
                &mut engine,
                "player.recording_reservations_allowed && !player.recording_reservations_enabled && !player.reservations_enabled && !player.reservation_busy"
            )?);
            assert!(evaluate(
                &mut engine,
                "player.configure_recording_reservations(true); player.recording_reservations_enabled && !player.reservations_enabled && !player.reservation_busy"
            )?);
            assert!(evaluate(
                &mut engine,
                "player.configure_recording_reservations(false); !player.recording_reservations_enabled && !player.reservations_enabled && !player.reservation_busy"
            )?);
            assert!(evaluate(
                &mut engine,
                "root.minimumWidth === 640 && root.minimumHeight === 360"
            )?);
            match preferences.window_size {
                Some(size) => assert!(evaluate(
                    &mut engine,
                    &format!(
                        "root.width === {} && root.height === {}",
                        size.width(),
                        size.height()
                    )
                )?),
                None => assert!(evaluate(
                    &mut engine,
                    "root.width * 9 === root.height * 16 && root.width <= 1280 && root.height <= 720"
                )?),
            }
            checks
        }
        WindowCheck::RecordingActionsReview { deletion } => {
            let result = capture_recording_actions(app, &mut engine, deletion);
            evaluate(&mut engine, "root.close(); true")?;
            return result;
        }
        WindowCheck::VideoProcessing => {
            let result = super::video_processing::run(app, &mut engine, mode);
            evaluate(&mut engine, "player.stop(); root.close(); true")?;
            return result;
        }
        WindowCheck::Screenshots => {
            let result = super::screenshots::run(app, &mut engine);
            evaluate(&mut engine, "player.stop(); root.close(); true")?;
            return result;
        }
        WindowCheck::Timeshift => {
            let result = super::timeshift::run(app, &mut engine);
            assert!(evaluate(&mut engine, "root.close(); root.closing")?);
            app.process_events();
            return result;
        }
        WindowCheck::DataBroadcast => {
            let result = super::timeshift::run_data_broadcast(app, &mut engine);
            assert!(evaluate(&mut engine, "root.close(); root.closing")?);
            app.process_events();
            return result;
        }
        WindowCheck::DataBroadcastLive {
            server,
            service,
            output,
            press_data_again,
        } => {
            let result = super::timeshift::run_data_broadcast_live(
                app,
                &mut engine,
                &server,
                service,
                &output,
                press_data_again,
            );
            assert!(evaluate(&mut engine, "root.close(); root.closing")?);
            app.process_events();
            return result;
        }
        WindowCheck::PidChange => {
            // Targeted regression check, also included in the startup suite.
            let result = check_recording_recovery(app, &mut engine, "recording-pid-change.ts");
            assert!(evaluate(&mut engine, "root.close(); root.closing")?);
            app.process_events();
            return result;
        }
        WindowCheck::RecordingAudit(path) => {
            let result = super::recording_audit::run(app, &mut engine, &path);
            assert!(evaluate(&mut engine, "root.close(); root.closing")?);
            app.process_events();
            return result;
        }
        WindowCheck::RecordingProbe { path, seconds } => {
            let result = super::recording_audit::probe(app, &mut engine, &path, seconds);
            evaluate(&mut engine, "player.stop(); root.close(); true")?;
            return result;
        }
        WindowCheck::LiveProbe {
            server,
            service,
            seconds,
        } => {
            let result =
                super::recording_audit::probe_live(app, &mut engine, &server, service, seconds);
            evaluate(&mut engine, "player.stop(); root.close(); true")?;
            return result;
        }
    };
    assert!(evaluate(&mut engine, "!screenshot.canCapture")?);
    assert!(evaluate(
        &mut engine,
        "(root.homeScreen && modeNavigation.mode === ModeNavigation.Home) || (player.screen === ViewerActions.WatchingScreen && modeNavigation.mode === ModeNavigation.None)"
    )?);
    assert!(evaluate(
        &mut engine,
        &format!("player.autoplay === {}", preferences.autoplay)
    )?);
    assert!(evaluate(
        &mut engine,
        &format!(
            "JSON.parse(player.live_buffer_options).milliseconds === {}",
            preferences.live_buffer_ms.milliseconds()
        )
    )?);
    let configured_autoplay = if !preferences.server.is_empty() {
        wait_for(
            app,
            &mut engine,
            "!player.loading && player.channels.count === 2",
        )?;
        let autoplay = settings::autoplay_requested(
            preferences.autoplay,
            std::env::var("NAGAMETV_AUTOPLAY").ok().as_deref(),
        );
        assert!(evaluate(
            &mut engine,
            "!root.setupRequired && !setup.visible && player.server_configured && player.selected === 1"
        )?);
        if autoplay {
            // No explicit play(): the saved setting / launch override must start
            // the restored channel after its asynchronous catalog arrives.
            wait_for(
                app,
                &mut engine,
                "!player.connecting && player.playback_error.length > 0",
            )?;
        } else {
            assert!(evaluate(
                &mut engine,
                "!player.playing && !player.connecting && !player.playback_error.length"
            )?);
        }
        assert!(evaluate(
            &mut engine,
            if autoplay {
                "player.screen === ViewerActions.WatchingScreen && modeNavigation.mode === ModeNavigation.None"
            } else {
                "root.homeScreen && modeNavigation.mode === ModeNavigation.Home && !player.watching_available"
            },
        )?);
        Some(autoplay)
    } else {
        None
    };
    if let Some(autoplay) = configured_autoplay
        && startup_checks == StartupChecks::Integration
    {
        check_home_navigation(app, &mut engine)?;
        // The restored channel is now stable. Exercise danmaku before opening
        // the channel browser, whose navigation is checked separately below.
        check_danmaku_layout(app, &mut engine)?;
        check_shortcuts(app, &mut engine)?;
        check_screen_navigation(app, &mut engine)?;
        // Every way of changing guide visibility must run the same synchronization.
        evaluate(&mut engine, "viewerActions.toggleGuide.trigger(); true")?;
        wait_for(app, &mut engine, "root.showGuide")?;
        evaluate(&mut engine, "viewerActions.dismissTopmost.trigger(); true")?;
        assert!(evaluate(&mut engine, "!root.showGuide")?);
        evaluate(&mut engine, "viewerActions.toggleGuide.trigger(); true")?;
        wait_for(app, &mut engine, "guideLoader.item !== null")?;
        wait_for(
            app,
            &mut engine,
            "Array.from({length:guideLoader.item.guideModel.count}, (_,i) => guideLoader.item.guideModel.row(i)).some(row => guideLoader.item.guideModel.details(row.watchKey,0).id === '101')",
        )?;
        // A user can select this card only after channel visibility arrives.
        // Its initial publication clears selectedProgram; selecting earlier
        // races that update and can close the details popup during this wait.
        wait_for(
            app,
            &mut engine,
            "guideLoader.item.visibilityJson !== 'null' && guideLoader.item.visibleChannels.row_for_channel(player.selected) >= 0",
        )?;
        wait_for(app, &mut engine, "guideLoader.opacity === 1")?;
        assert!(evaluate(
            &mut engine,
            r#"
            const guide = guideLoader.item;
            const programs = guide.guideModel.revision;
            const visibility = guide.visibilityJson;
            const status = guide.status;
            player.go_back();
            !guideLoader.enabled && guideLoader.item === guide && guideLoader.opacity === 1
                && guide.guideModel.count > 0 && guide.guideModel.revision === programs
                && guide.visibilityJson === visibility && guide.status === status
                && guide.width === root.width
            "#,
        )?);
        wait_for(
            app,
            &mut engine,
            "guideLoader.opacity > 0 && guideLoader.opacity < 1",
        )?;
        assert!(evaluate(
            &mut engine,
            r#"
            const guide = guideLoader.item;
            const opacity = guideLoader.opacity;
            player.open_screen(2);
            guideLoader.item === guide && guideLoader.enabled && guideLoader.opacity === opacity
            "#,
        )?);
        wait_for(
            app,
            &mut engine,
            "guideLoader.opacity === 1 && guideLoader.item.guideModel.count > 0 && guideLoader.item.visibilityJson !== 'null'",
        )?;
        evaluate(
            &mut engine,
            r#"
            const guide = guideLoader.item;
            guide.selectedChannel = 'Saved TV';
            guide.selectedProgram = Array.from({length:guide.guideModel.count}, (_,i) => guide.guideModel.row(i)).find(row => guide.guideModel.details(row.watchKey,0).id === '101');
            true
        "#,
        )?;
        wait_for(
            app,
            &mut engine,
            r#"
            const loader = Array.from(guideLoader.item.data).find(item => item.objectName === 'scheduledDetailsLoader');
            Boolean(loader && loader.item && loader.item.opened)
        "#,
        )?;
        assert!(evaluate(
            &mut engine,
            r#"
            function find(item, name) {
                if (item.objectName === name) return item;
                for (const child of item.children || []) { const result = find(child, name); if (result) return result; }
                return null;
            }
            const loader = Array.from(guideLoader.item.data).find(item => item.objectName === 'scheduledDetailsLoader');
            const metadata = find(loader.item.contentItem, 'programMetadata');
            const valid = metadata.sections.some(section => section.heading === '出演者' && section.text === '出演者テスト')
                && metadata.broadcastFields.some(field => field.text === 'HD · 1080i / MPEG-2')
                && metadata.broadcastFields.some(field => field.text.includes('48 kHz'))
                && metadata.broadcastFields.some(field => field.text.includes('Test series'));
            loader.item.close();
            valid
        "#
        )?);
        wait_for(
            app,
            &mut engine,
            "guideLoader.item.selectedProgram === null",
        )?;
        evaluate(
            &mut engine,
            "guideLoader.item.modeRequested(ModeNavigation.Settings); true",
        )?;
        wait_for(app, &mut engine, "settings.opened && root.showGuide")?;
        evaluate(&mut engine, "settings.close(); true")?;
        wait_for(app, &mut engine, "!settings.visible")?;
        evaluate(
            &mut engine,
            "guideLoader.item.modeRequested(ModeNavigation.Recording); true",
        )?;
        wait_for(
            app,
            &mut engine,
            "recordingLibrary.visible && !root.showGuide",
        )?;
        evaluate(
            &mut engine,
            "recordingLibrary.modeRequested(ModeNavigation.Guide); true",
        )?;
        wait_for(
            app,
            &mut engine,
            "!recordingLibrary.visible && root.showGuide && guideLoader.item !== null",
        )?;
        evaluate(
            &mut engine,
            "guideLoader.item.modeRequested(ModeNavigation.Home); true",
        )?;
        wait_for(app, &mut engine, "!root.showGuide")?;
        evaluate(
            &mut engine,
            "viewerActions.toggleGuide.trigger(); root.chooseConnectedChannel(); true",
        )?;
        wait_for(
            app,
            &mut engine,
            "root.homeScreen && !root.showGuide && homeLoader.item !== null",
        )?;
        // Exercise real GStreamer start/failure/stop without an external tuner.
        evaluate(&mut engine, "player.play(); true")?;
        wait_for(
            app,
            &mut engine,
            "!player.connecting && player.playback_error.length > 0",
        )?;
        assert!(evaluate(
            &mut engine,
            "!player.playing && player.selected === 1"
        )?);
        evaluate(&mut engine, "player.stop(); true")?;
        // Exercise the production settings page and live listener lifecycle.
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        assert!(evaluate(
            &mut engine,
            &format!("player.configure_remote(true, '127.0.0.1', {port})")
        )?);
        wait_for(app, &mut engine, "player.remote_status === 'listening'")?;
        evaluate(&mut engine, "root.openSettings(SettingsPanel.Remote); true")?;
        wait_for(app, &mut engine, "settings.opened")?;
        assert!(evaluate(
            &mut engine,
            &format!(
                "player.remote_enabled && player.remote_port === {port} && player.remote_endpoints === '127.0.0.1:{port}'"
            )
        )?);
        assert!(evaluate(
            &mut engine,
            "player.configure_remote(false, '0.0.0.0', 50051)"
        )?);
        wait_for(app, &mut engine, "player.remote_status === 'disabled'")?;
        TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))?;
        evaluate(&mut engine, "settings.close(); true")?;
        if !autoplay {
            check_recording(app, &mut engine)?;
            evaluate(
                &mut engine,
                "modeNavigation.modeRequested(ModeNavigation.Home); true",
            )?;
            wait_for(
                app,
                &mut engine,
                "root.homeScreen && player.recording && !player.media_active && modeNavigation.mode === ModeNavigation.Home",
            )?;
            // Home leaves the recording selected. Returning to live is an explicit channel choice.
            evaluate(&mut engine, "player.select(player.selected); true")?;
            wait_for(
                app,
                &mut engine,
                "!player.recording && !player.connecting && player.playback_error.length > 0 && modeNavigation.mode === ModeNavigation.None",
            )?;
        }
    } else if configured_autoplay.is_none() {
        wait_for(app, &mut engine, "setup.opened")?;
        assert!(evaluate(
            &mut engine,
            "root.setupRequired && !player.server_configured && !player.loading && !player.server.length && !player.channels.count"
        )?);
        record_phase(&mut first_run_phase, "launch and setup ready");
        // Comments are enabled here with an empty catalog, so shortcut coverage
        // does not start external comment/activity requests.
        evaluate(&mut engine, "setup.close(); true")?;
        wait_for(
            app,
            &mut engine,
            "!setup.visible && !inputContext.popupOpen",
        )?;
        check_danmaku_layout(app, &mut engine)?;
        check_shortcuts(app, &mut engine)?;
        evaluate(&mut engine, "setup.open(); true")?;
        wait_for(app, &mut engine, "setup.opened")?;
        record_phase(&mut first_run_phase, "layout and shortcuts");
        check_recording(app, &mut engine)?;
        record_phase(&mut first_run_phase, "local recording");
        check_recording_recovery(app, &mut engine, "recording-clock-reset.ts")?;
        record_phase(&mut first_run_phase, "recording clock reset");
        check_recording_recovery(app, &mut engine, "recording-pid-change.ts")?;
        record_phase(&mut first_run_phase, "recording PID change");
        check_http_recording(app, &mut engine)?;
        record_phase(&mut first_run_phase, "EPGStation and HTTP recording");
        check_general_media(app, &mut engine)?;
        record_phase(&mut first_run_phase, "media formats");
        check_media_subtitles(app, &mut engine)?;
        record_phase(&mut first_run_phase, "media subtitles");
        super::timeshift::run(app, &mut engine)?;
        record_phase(&mut first_run_phase, "timeshift");
    }
    evaluate(
        &mut engine,
        &format!(
            "root.showNormal(); root.width = {SAVED_WINDOW_WIDTH}; root.height = {SAVED_WINDOW_HEIGHT}; true"
        ),
    )?;
    wait_for(
        app,
        &mut engine,
        &format!(
            "root.visibility === Window.Windowed && root.width === {SAVED_WINDOW_WIDTH} && root.height === {SAVED_WINDOW_HEIGHT}"
        ),
    )?;
    assert!(evaluate(&mut engine, "root.close(); root.closing")?);
    app.process_events();
    drop(engine);
    app.process_events();
    let warnings = UI_WARNINGS.lock().unwrap();
    assert!(warnings.is_empty(), "UI warnings: {warnings:?}");
    if configured_autoplay.is_none() {
        record_phase(&mut first_run_phase, "window cleanup");
    }
    Ok(())
}

fn check_recording_directions(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    const FIELD: &str = "root.activeFocusItem.objectName === 'epgstationKeyword'";
    // ListView forwards focus into its current delegate, while retaining its
    // own activeFocus. The focused row carries the stable recording ID.
    const LIST: &str =
        "root.activeFocusItem !== null && root.activeFocusItem.recordedId !== undefined";
    evaluate(engine, "recordingLibrary.activate(); true")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'libraryOpenFile' || root.activeFocusItem.objectName === 'libraryOpenUrl'",
    )?;
    if evaluate(
        engine,
        "root.activeFocusItem.objectName === 'libraryOpenUrl'",
    )? {
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Left"))?;
    }
    for (key, condition) in [
        (
            "Right",
            "root.activeFocusItem.objectName === 'libraryOpenUrl'",
        ),
        (
            "Return",
            "root.activeFocusItem.objectName === 'recordingUrl' && inputContext.popupOpen",
        ),
        (
            "Return",
            "root.activeFocusItem.interaction === NavigationField.Editing",
        ),
        (
            "Back",
            "root.activeFocusItem.interaction === NavigationField.Navigating && inputContext.popupOpen",
        ),
        (
            "Back",
            "root.activeFocusItem.objectName === 'libraryOpenUrl' && !inputContext.popupOpen",
        ),
        ("Down", FIELD),
        (
            "Return",
            "root.activeFocusItem.interaction === NavigationField.Editing",
        ),
        (
            "Back",
            "root.activeFocusItem.interaction === NavigationField.Navigating && recordingLibrary.visible",
        ),
    ] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
        wait_for(app, engine, condition)?;
    }
    let keyword = serde_json::to_string(crate::startup_test_server::PAGED_LIBRARY_KEYWORD)?;
    // Search from the editor, including an empty result and two-page catalogue.
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    evaluate(
        engine,
        &format!("root.activeFocusItem.text = {keyword}; true"),
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    let page_size = crate::epgstation::PAGE_SIZE;
    wait_for(
        app,
        engine,
        &format!("!player.epgstation_busy && player.recordings.count === {page_size}"),
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(
        app,
        engine,
        &format!("{LIST} && root.activeFocusItem.index === 0"),
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    ffi::clickRootItem(engine.pin_mut(), &QString::from("epgstationRecording-1000"))?;
    assert!(evaluate(
        engine,
        "recordingLibrary.visible && !player.recording_loading && !inputContext.popupOpen"
    )?);
    for _ in 0..page_size {
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    }
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'epgstationNext'",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{LIST} && !player.epgstation_busy && player.epgstation_page === '2' && player.recordings.count === 2 && root.activeFocusItem.index === 0"
        ),
    )?;
    for _ in 0..2 {
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    }
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'epgstationPrevious'",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{LIST} && !player.epgstation_busy && player.epgstation_page === '1' && player.recordings.count === {page_size}"
        ),
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    wait_for(app, engine, FIELD)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    evaluate(
        engine,
        "root.activeFocusItem.text = 'no matching recording'; true",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "!player.epgstation_busy && player.recordings.count === 0",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    assert!(evaluate(engine, FIELD)?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    evaluate(engine, "root.activeFocusItem.text = ''; true")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for_epgstation(app, engine)?;
    Ok(())
}

fn check_epgstation_library(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    server: &Server,
    authenticated: bool,
) -> TestResult {
    let endpoint = if authenticated {
        format!("{}/protected", server.url())
    } else {
        server.url()
    };
    let endpoint = serde_json::to_string(&endpoint)?;
    open_recordings(app, engine)?;
    wait_for(
        app,
        engine,
        "recordingLibrary.visible && !inputContext.popupOpen",
    )?;
    evaluate(
        engine,
        &format!("{FIND} find(recordingLibrary, 'epgstationConnection').clicked(); true"),
    )?;
    wait_for(
        app,
        engine,
        "settings.opened && settings.page === SettingsPanel.Connection",
    )?;
    assert!(evaluate(
        engine,
        &format!(
            "{FIND} const field = find(settings, 'epgstationServer'); const flick = find(settings, 'settingsFlickable'); const y = field.mapToItem(flick, 0, 0).y; find(recordingLibrary, 'epgstationServer') === null && field.activeFocus && y >= 0 && y + field.height <= flick.height"
        )
    )?);
    evaluate(
        engine,
        &format!("{FIND} find(settings, 'epgstationServer').text = {endpoint}; true"),
    )?;
    if authenticated {
        evaluate(
            engine,
            &format!("{FIND} find(settings, 'epgstationLogin').clicked(); true"),
        )?;
        wait_for(
            app,
            engine,
            &format!("{FIND} find(settings, 'epgstationLoginDialog').opened"),
        )?;
        evaluate(
            engine,
            &format!(
                r#"{FIND}
            find(settings, 'epgstationUsername').text = 'viewer';
            find(settings, 'epgstationPassword').text = 'fixture-password';
            find(settings, 'epgstationSubmitLogin').clicked(); true
        "#
            ),
        )?;
        wait_for(
            app,
            engine,
            &format!(
                "{FIND} !find(settings, 'epgstationLoginDialog').visible && find(settings, 'epgstationPassword').text.length === 0"
            ),
        )?;
    } else {
        evaluate(
            engine,
            &format!("{FIND} find(settings, 'epgstationConnect').clicked(); true"),
        )?;
    }
    wait_for_epgstation(app, engine)?;
    assert!(evaluate(
        engine,
        "!inputContext.viewing && !surface.enabled && settings.opened"
    )?);
    for (width, height) in [(640, 360), (960, 540)] {
        resize_navigation(app, engine, width, height)?;
        evaluate(engine, "settings.focusEpgstationConnection(); true")?;
        let visible = wait_for(
            app,
            engine,
            &format!(
                "{FIND} const field = find(settings, 'epgstationServer'); const flick = find(settings, 'settingsFlickable'); const y = field.mapToItem(flick, 0, 0).y; field.activeFocus && y >= 0 && y + field.height <= flick.height"
            ),
        );
        if let Err(error) = visible {
            let geometry = ffi::evaluate_root(engine.pin_mut(), &QString::from(format!(
                "{FIND} const field = find(settings, 'epgstationServer'); const flick = find(settings, 'settingsFlickable'); JSON.stringify({{window: [root.width, root.height], active: root.active, focus: field.activeFocus, fieldY: field.mapToItem(flick, 0, 0).y, fieldHeight: field.height, scrollY: flick.contentY, scrollHeight: flick.height, contentHeight: flick.contentHeight}})"
            )))?.value::<QString>().ok_or("missing connection layout snapshot")?;
            capture_navigation(app, engine, "epgstation-settings-failed.png")?;
            return Err(format!("{error}; connection layout: {geometry}").into());
        }
        capture_navigation(app, engine, &format!("epgstation-settings-{width}.png"))?;
    }
    evaluate(
        engine,
        &format!("{FIND} find(settings, 'epgstationBrowse').clicked(); true"),
    )?;
    wait_for(
        app,
        engine,
        "recordingLibrary.visible && !settings.visible && !inputContext.popupOpen",
    )?;
    for (width, height) in [(640, 360), (960, 540)] {
        resize_navigation(app, engine, width, height)?;
        wait_for(
            app,
            engine,
            &format!(
                "{FIND} const list = find(recordingLibrary, 'epgstationRecordings'); list.height > 0 && list.itemAtIndex(0) !== null && recordingLibrary.width === root.viewport.width && recordingLibrary.height === root.viewport.height"
            ),
        )?;
        capture_navigation(
            app,
            engine,
            &format!(
                "epgstation-{}-{width}.png",
                if authenticated {
                    "authenticated"
                } else {
                    "anonymous"
                }
            ),
        )?;
    }
    check_recording_directions(app, engine)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(
        app,
        engine,
        "root.activeFocusItem !== null && root.activeFocusItem.recordedId !== undefined",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "!recordingLibrary.visible && player.playing && player.recording && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    // Clicking a multi-file row plays its preferred file immediately.
    open_recordings(app, engine)?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} const list = find(recordingLibrary, 'epgstationRecordings'); list.positionViewAtIndex(1, ListView.Contain); list.itemAtIndex(1) !== null"
        ),
    )?;
    ffi::clickRootItem(engine.pin_mut(), &QString::from("epgstationRecording-2"))?;
    wait_for(
        app,
        engine,
        "!recordingLibrary.visible && !player.recording_loading && player.playing && player.duration_ms > 59000 && player.recording_name.endsWith('/api/videos/126')",
    )?;
    assert!(evaluate(engine, "player.pause() && player.seek_to(20000)")?);
    wait_for(
        app,
        engine,
        "player.paused && !player.seeking && Math.abs(player.position_ms - 20000) < 300",
    )?;
    evaluate(engine, "player.stop(); true")?;
    open_recordings(app, engine)?;
    focus_recording_row(app, engine, 1)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "!recordingLibrary.visible && player.playing && player.position_ms >= 19800 && player.position_ms < 25000",
    )?;
    open_recordings(app, engine)?;
    open_recording_actions(app, engine, 1)?;
    assert!(evaluate(
        engine,
        "root.activeFocusItem.text === 'Play from the beginning'"
    )?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "!recordingLibrary.visible && player.playing && player.position_ms >= 0 && player.position_ms < 5000",
    )?;

    // The panel still offers an explicit stable video ID. Cancelling the
    // chooser leaves TS playback intact.
    open_recordings(app, engine)?;
    open_recording_actions(app, engine, 1)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'recordingFiles').opened && player.recording_files.count === 2 && player.playing"
        ),
    )?;
    capture_navigation(
        app,
        engine,
        &format!(
            "epgstation-files-{}.png",
            if authenticated {
                "authenticated"
            } else {
                "anonymous"
            }
        ),
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} player.playing && player.duration_ms > 59000 && !inputContext.popupOpen && find(recordingLibrary, 'epgstationRecordings').activeFocus"
        ),
    )?;
    open_recording_actions(app, engine, 1)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} const dialog = find(recordingLibrary, 'recordingFiles'); dialog.opened && dialog.contentItem.itemAtIndex(1) !== null"
        ),
    )?;
    evaluate(
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'recordingFiles').contentItem.itemAtIndex(1).clicked(); true"
        ),
    )?;
    wait_for(
        app,
        engine,
        r#"
        const program = JSON.parse(player.current_program_data);
        !recordingLibrary.visible && player.playing && player.seekable
            && player.duration_ms > 11900 && player.duration_ms < 13000
            && player.media_subtitle_available && JSON.parse(player.video_stats()).rendered > 0
            && program !== null && program.source === 'epgstation'
            && program.name === 'EPGStation recording 2' && program.station === 'Test TV'
            && program.progressKnown === false
        "#,
    )?;
    assert!(evaluate(engine, "player.pause() && player.seek_to(8000)")?);
    wait_for(
        app,
        engine,
        "player.paused && !player.seeking && Math.abs(player.position_ms - 8000) < 250",
    )?;
    assert!(evaluate(engine, "player.set_playback_rate(15)")?);
    wait_for(
        app,
        engine,
        "player.paused && !player.seeking && player.playback_rate === 15",
    )?;
    open_recordings(app, engine)?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} const list = find(recordingLibrary, 'epgstationRecordings'); list.positionViewAtIndex(2, ListView.Contain); list.itemAtIndex(2) !== null"
        ),
    )?;
    ffi::clickRootItem(engine.pin_mut(), &QString::from("epgstationRecording-3"))?;
    wait_for(
        app,
        engine,
        "!recordingLibrary.visible && !player.recording_loading && player.playing && player.playback_rate === 10 && player.seekable && player.duration_ms < 13000 && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    // Return to TS without stopping first, covering source callbacks and subtitle ownership.
    assert!(evaluate(engine, "player.play_epgstation('1')")?);
    wait_for(
        app,
        engine,
        "player.playing && player.duration_ms > 59000 && player.subtitles_active && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    // Browsing during playback and leaving the page must retain the existing
    // stream and the search editor. Reopening refreshes the catalogue and
    // restores the scroll position once that refresh finishes.
    open_recordings(app, engine)?;
    wait_for(
        app,
        engine,
        "recordingLibrary.visible && player.playing && !inputContext.popupOpen",
    )?;
    evaluate(
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'epgstationKeyword').text = 'retained search'; const retainedScrollOffset = 200; find(recordingLibrary, 'epgstationRecordings').contentY = retainedScrollOffset; recordingLibrary.closeRequested(); true"
        ),
    )?;
    wait_for(app, engine, "!recordingLibrary.visible && player.playing")?;
    evaluate(engine, "root.requestMode(ModeNavigation.Recording); true")?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} const retainedScrollOffset = 200; find(recordingLibrary, 'epgstationKeyword').text === 'retained search' && find(recordingLibrary, 'epgstationRecordings').contentY === retainedScrollOffset && player.epgstation_loaded && !player.epgstation_busy && player.playing"
        ),
    )?;
    evaluate(
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'epgstationKeyword').text = ''; recordingLibrary.closeRequested(); true"
        ),
    )?;
    evaluate(engine, "player.stop(); true")?;
    println!(
        "EPGStation UI: authenticated={authenticated}, catalogue, playback and small window passed"
    );
    Ok(())
}

fn check_http_recording(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    let server = Server::new()?;
    check_epgstation_library(app, engine, &server, false)?;
    check_epgstation_library(app, engine, &server, true)?;
    let endpoint = serde_json::to_string(&format!("{}/protected", server.url()))?;
    assert!(evaluate(
        engine,
        &format!("player.login_epgstation({endpoint}, 'viewer', 'rejected-password')")
    )?);
    let error = wait_for_epgstation(app, engine).expect_err("invalid login must fail");
    assert!(
        error
            .to_string()
            .starts_with("EPGStation catalogue failed:"),
        "{error}"
    );
    println!(
        "EPGStation rejected login: HTTP error reported without waiting for catalogue success"
    );
    let url = serde_json::to_string(&format!("{}/api/videos/123", server.url()))?;
    evaluate(engine, "recordingInput.open(); true")?;
    let dialog =
        "Array.from(recordingInput.data).find(item => item.objectName === 'recordingSource')";
    wait_for(app, engine, &format!("{dialog}.opened"))?;
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'recordingUrl'",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    evaluate(engine, &format!("root.activeFocusItem.text = {url}; true"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "player.playing && player.recording && player.seekable && player.duration_ms > 59000 && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    assert!(evaluate(engine, "player.pause() && player.paused")?);
    for target in [45000, 10000] {
        assert!(evaluate(engine, &format!("player.seek_to({target})"))?);
        wait_for(
            app,
            engine,
            &format!(
                "!player.seeking && player.paused && Math.abs(player.position_ms - {target}) < 1500"
            ),
        )?;
    }
    let bad_url = serde_json::to_string(&format!("{}/not-a-recording", server.url()))?;
    assert!(evaluate(
        engine,
        &format!("player.open_recording({bad_url})")
    )?);
    wait_for(
        app,
        engine,
        "!player.recording_loading && player.file_error.length > 0 && player.recording && player.paused",
    )?;
    evaluate(
        engine,
        "Array.from(recordingInput.data).find(item => item.objectName === 'recordingOpenError').accept(); true",
    )?;
    evaluate(engine, "player.stop(); player.play(); true")?;
    wait_for(
        app,
        engine,
        "!player.recording_loading && player.playing && player.recording && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    evaluate(engine, "player.stop(); true")?;
    println!(
        "HTTP recording: URL dialog, playback, paused forward/backward seeks, failed replacement and replay passed"
    );
    Ok(())
}

fn check_general_media(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    for name in [
        "media-h264.mp4",
        "media-h264.mkv",
        "media-hevc.mp4",
        "media-hevc-10bit.mp4",
        "media-hevc.mkv",
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures")
            .join(name)
            .canonicalize()?;
        let url = url::Url::from_file_path(path).map_err(|_| "file URL")?;
        assert!(evaluate(
            engine,
            &format!(
                "player.open_recording({})",
                serde_json::to_string(url.as_str())?
            )
        )?);
        wait_for(
            app,
            engine,
            &format!(
                "!player.recording_loading && player.recording_name === {} && player.playing && player.seekable && player.duration_ms > 11900 && player.duration_ms < 13000 && player.media_subtitle_available && player.current_program_data === 'null' && JSON.parse(player.video_stats()).rendered > 0",
                serde_json::to_string(name)?
            ),
        )?;
        if name == "media-hevc-10bit.mp4" {
            let stats = super::screenshots::json(engine, "JSON.parse(player.video_stats())")?;
            assert_eq!(stats["output"]["memory"], "memory:GLMemory");
            if stats["input"]["memory"] == "memory:GLMemory"
                && stats["input"]["pixel_format"] == "P010_10LE"
            {
                assert_eq!(stats["output"]["pixel_format"], "RGBA");
            }
        }
        assert!(evaluate(engine, "player.pause() && player.paused")?);
        for target in [8000, 2000] {
            assert!(evaluate(engine, &format!("player.seek_to({target})"))?);
            wait_for(
                app,
                engine,
                &format!(
                    "!player.seeking && player.paused && Math.abs(player.position_ms - {target}) < 250"
                ),
            )?;
        }
        assert!(evaluate(engine, "player.set_playback_rate(15)")?);
        wait_for(
            app,
            engine,
            "!player.seeking && player.paused && player.playback_rate === 15",
        )?;
        evaluate(engine, "player.play(); true")?;
        wait_for(app, engine, "player.playing && player.position_ms > 2300")?;
        evaluate(engine, "player.stop(); player.play(); true")?;
        wait_for(
            app,
            engine,
            "!player.recording_loading && player.playing && player.playback_rate === 10 && player.position_ms < 2000 && JSON.parse(player.video_stats()).rendered > 0",
        )?;
        assert!(evaluate(engine, "player.seek_to(11000)")?);
        wait_for(app, engine, "player.ended && !player.playback_error.length")?;
        assert!(evaluate(engine, "player.seek_to(3000)")?);
        wait_for(
            app,
            engine,
            "!player.ended && !player.seeking && Math.abs(player.position_ms - 3000) < 1000",
        )?;
        println!("General media: {name}, playback, pause, seek, rate, replay and EOF passed");
    }
    evaluate(engine, "player.stop(); true")?;
    Ok(())
}

fn check_media_subtitles(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    fn image_visible(engine: &mut cxx::UniquePtr<QQmlApplicationEngine>) -> TestResult<bool> {
        let image = ffi::evaluate_root(
            engine.pin_mut(),
            &QString::from("player.media_subtitle_image"),
        )?
        .value::<cxx_qt_lib::QImage>()
        .ok_or("subtitle image")?;
        Ok((0..image.height()).step_by(4).any(|y| {
            (0..image.width())
                .step_by(4)
                .any(|x| image.pixel_color(x, y).alpha() > 0)
        }))
    }
    fn wait_image(
        app: &QGuiApplication,
        engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
        expected: bool,
    ) -> TestResult {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.process_events();
            if image_visible(engine)? == expected {
                return Ok(());
            }
            if Instant::now() >= deadline {
                let state = ffi::evaluate_root(engine.pin_mut(), &QString::from("JSON.stringify({name:player.recording_name, position:player.position_ms, subtitles:player.subtitle_tracks.count, error:player.media_subtitle_error})"))?.value::<QString>().unwrap();
                return Err(format!("subtitle pixels expected visible={expected}: {state}").into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    let fixture_url = |name: &str| -> TestResult<String> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures")
            .join(name)
            .canonicalize()?;
        Ok(serde_json::to_string(
            url::Url::from_file_path(path)
                .map_err(|_| "file URL")?
                .as_str(),
        )?)
    };
    evaluate(engine, "player.display_subtitles(true); true")?;
    for name in ["media-subtitles.mp4", "media-subtitles.mkv"] {
        assert!(evaluate(
            engine,
            &format!("player.open_recording({})", fixture_url(name)?)
        )?);
        wait_for(
            app,
            engine,
            "player.playing && player.seekable && player.media_subtitle_available && player.subtitle_tracks.count > 0",
        )?;
        assert!(evaluate(engine, "player.pause() && player.seek_to(2000)")?);
        wait_for(
            app,
            engine,
            "player.paused && !player.seeking && Math.abs(player.position_ms-2000)<250",
        )?;
        wait_image(app, engine, true)?;
        evaluate(engine, "playerControls.subtitlesRequested(); true")?;
        wait_for(app, engine, "mediaSubtitleSettings.opened")?;
        capture_navigation(app, engine, &format!("subtitles-{name}.png"))?;
        evaluate(
            engine,
            "mediaSubtitleSettings.close(); player.display_subtitles(false); true",
        )?;
        assert!(evaluate(engine, "!player.subtitle_display")?);
        evaluate(engine, "player.display_subtitles(true); true")?;
        for target in [5000, 8000, 2000] {
            assert!(evaluate(engine, &format!("player.seek_to({target})"))?);
            wait_for(app, engine, "!player.seeking && player.paused")?;
            wait_image(app, engine, target != 5000)?;
        }
        for external in ["media-subtitles.srt", "media-subtitles.ass"] {
            assert!(evaluate(
                engine,
                &format!("player.open_subtitle({})", fixture_url(external)?)
            )?);
            wait_for(
                app,
                engine,
                "!player.subtitle_loading && !player.media_subtitle_error.length",
            )?;
            wait_image(app, engine, true)?;
            assert!(evaluate(engine, "player.seek_to(8000)")?);
            wait_for(app, engine, "!player.seeking && player.paused")?;
            wait_image(app, engine, true)?;
            capture_navigation(app, engine, &format!("subtitles-external-{external}.png"))?;
            assert!(evaluate(engine, "player.seek_to(2000)")?);
            wait_for(app, engine, "!player.seeking && player.paused")?;
            wait_image(app, engine, true)?;
        }
        assert!(evaluate(
            engine,
            "player.open_subtitle('file:///missing/subtitle.srt')"
        )?);
        wait_for(
            app,
            engine,
            "!player.subtitle_loading && player.media_subtitle_error.length > 0",
        )?;
        assert!(
            image_visible(engine)?,
            "failed subtitle replacement keeps the displayed cue"
        );
        evaluate(
            engine,
            "root.showFullScreen(); playerControls.subtitleAnchor.forceActiveFocus(Qt.TabFocusReason); true",
        )?;
        wait_for(
            app,
            engine,
            "viewerActions.fullscreen && playerControls.subtitleAnchor.activeFocus",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
        wait_for(
            app,
            engine,
            "mediaSubtitleSettings.opened && root.activeFocusItem.objectName === 'mediaSubtitleToggle' && root.activeFocusItem.focusVisible && mediaSubtitleSettings.contentItem.children.some(item => item.objectName === 'mediaSubtitleStatus' && item.visible)",
        )?;
        let reached_retry = "root.activeFocusItem.objectName === 'openSubtitleButton' && root.activeFocusItem.focusVisible";
        for _ in 0..5 {
            ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
            if evaluate(engine, reached_retry)? {
                break;
            }
        }
        assert!(evaluate(engine, reached_retry)?);
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
        wait_for(
            app,
            engine,
            "viewerActions.fullscreen && !mediaSubtitleSettings.visible && playerControls.subtitleAnchor.activeFocus",
        )?;
        evaluate(engine, "root.showNormal(); true")?;
        wait_for(app, engine, "!viewerActions.fullscreen")?;
        evaluate(engine, "player.stop(); player.play(); true")?;
        wait_for(
            app,
            engine,
            "player.playing && player.seekable && player.media_subtitle_available",
        )?;
        assert!(evaluate(engine, "player.pause() && player.seek_to(2000)")?);
        wait_for(app, engine, "!player.seeking && player.paused")?;
        wait_image(app, engine, true)?;
    }
    assert!(evaluate(
        engine,
        &format!("player.open_recording({})", fixture_url("media-h264.mp4")?)
    )?);
    wait_for(
        app,
        engine,
        "player.playing && player.subtitle_tracks.count === 0",
    )?;
    wait_image(app, engine, false)?;
    evaluate(engine, "player.stop(); true")?;
    println!(
        "Embedded/external subtitles: Main.qml, pause/seek, visibility, replacement failure, replay and source switch passed"
    );
    Ok(())
}

fn check_recording(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    let mut phase = Instant::now();
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("録画 #100%.ts");
    std::fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/recording.ts"),
    )?;
    let url = url::Url::from_file_path(&path)
        .map_err(|_| "fixture URL")?
        .to_string();
    let quoted_url = serde_json::to_string(&url)?;
    // Exercise the real picker, not only drag-and-drop. Keep its options intact
    // so the test also covers the production startup dialog policy.
    let picker =
        "Array.from(recordingInput.data).find(item => item.objectName === 'recordingPicker')";
    evaluate(
        engine,
        &format!(
            "{picker}.selectedFile = {quoted_url}; modeNavigation.modeRequested(ModeNavigation.Recording); recordingInput.openFile(); true"
        ),
    )?;
    wait_for(app, engine, &format!("{picker}.visible"))?;
    evaluate(engine, &format!("{picker}.reject(); true"))?;
    wait_for(app, engine, &format!("!{picker}.visible"))?;
    assert!(evaluate(
        engine,
        r#"
        function find(item, name) {
            if (item.objectName === name) return item;
            for (const child of item.children || []) { const result = find(child, name); if (result) return result; }
            return null;
        }
        const navigation = find(recordingLibrary, 'recordingModeNavigation');
        !player.recording_loading && !player.recording && !player.playing
            && player.screen === ViewerActions.RecordingsScreen && root.libraryVisible
            && !modeNavigation.visible && navigation !== null && navigation.visible
            && navigation.mode === ModeNavigation.Recording
        "#
    )?);
    assert!(ffi::drop_file_on_root(
        engine.pin_mut(),
        &QString::from(&url),
        &cxx_qt_lib::QPoint::new(20, 200)
    ));
    wait_for(
        app,
        engine,
        "player.playing && JSON.parse(player.video_stats()).rendered > 0 && JSON.parse(player.audio_tracks()).length > 0",
    )?;
    record_phase(&mut phase, "local recording first frame and audio tracks");
    #[cfg(target_os = "linux")]
    super::desktop_media::check_playback(app)?;
    assert!(evaluate(
        engine,
        "player.recording && player.recording_name === '録画 #100%.ts' && player.screen === ViewerActions.WatchingScreen && modeNavigation.mode === ModeNavigation.None && !setup.visible && player.current_program_data === 'null' && !player.comment_post_available && !danmaku.active && player.subtitles_active"
    )?);
    evaluate(engine, "player.open_screen(ViewerActions.HomeScreen); true")?;
    wait_for(
        app,
        engine,
        "root.homeScreen && modeNavigation.mode === ModeNavigation.Home",
    )?;
    assert!(evaluate(
        engine,
        "player.recording && player.media_active && player.watching_available && !root.libraryVisible"
    )?);
    assert!(evaluate(
        engine,
        "player.open_screen(ViewerActions.WatchingScreen)"
    )?);
    wait_for(
        app,
        engine,
        "modeNavigation.mode === ModeNavigation.None && player.recording && player.media_active",
    )?;
    wait_for(
        app,
        engine,
        "!overlayVisibility.pinned && !overlayVisibility.navigating",
    )?;
    assert!(evaluate(
        engine,
        "surface.activity(); overlayVisibility.controlsVisible"
    )?);
    assert!(evaluate(
        engine,
        "surface.pointerExited(); !overlayVisibility.controlsVisible && !bottomPanel.enabled"
    )?);
    assert!(evaluate(
        engine,
        "surface.activity(); overlayVisibility.controlsVisible && bottomPanel.enabled"
    )?);
    // Capture a real playing video through Main.qml, then confirm the render
    // counter advances. Accepted saves must leave the transport actions enabled.
    let capture_directory =
        url::Url::from_directory_path(directory.path()).map_err(|_| "capture directory URL")?;
    let quoted_directory = serde_json::to_string(capture_directory.as_str())?;
    assert!(evaluate(
        engine,
        &format!("player.configure_screenshot_directory({quoted_directory})")
    )?);
    let rendered_before: u64 = ffi::evaluate_root(
        engine.pin_mut(),
        &QString::from("String(JSON.parse(player.video_stats()).rendered)"),
    )?
    .value::<QString>()
    .ok_or("rendered counter")?
    .to_string()
    .parse()?;
    assert!(evaluate(
        engine,
        "screenshot.canCapture && (screenshot.capture(), screenshot.busy && viewerActions.enabled)"
    )?);
    wait_for(app, engine, "!screenshot.busy")?;
    assert!(evaluate(
        engine,
        "player.screenshot_error.length === 0 && player.playing && viewerActions.enabled && screenshotNotice.visible && screenshotNotice.kind === ScreenshotNotice.Saved"
    )?);
    assert!(
        std::fs::read_dir(directory.path())?
            .filter_map(Result::ok)
            .any(|entry| entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "png"))
    );
    wait_for(
        app,
        engine,
        &format!("JSON.parse(player.video_stats()).rendered > {rendered_before}"),
    )?;
    // Invalid input and a multiple-file drop must leave the current stream intact.
    assert!(evaluate(
        engine,
        "!player.open_recording('ftp://example.invalid/recording.ts') && player.playing && player.recording && player.file_error.length > 0"
    )?);
    assert!(!ffi::drop_files_on_root(
        engine.pin_mut(),
        &[url.to_string(), url.to_string()],
        &cxx_qt_lib::QPoint::new(20, 200),
    ));
    assert!(evaluate(engine, "player.playing")?);
    evaluate(engine, "player.stop(); true")?;
    assert!(evaluate(
        engine,
        "!player.playing && !player.connecting && !player.subtitles_active && player.recording"
    )?);
    evaluate(
        engine,
        "modeNavigation.modeRequested(ModeNavigation.Recording); recordingInput.openFile(); true",
    )?;
    wait_for(app, engine, &format!("{picker}.visible"))?;
    evaluate(engine, &format!("{picker}.accept(); true"))?;
    wait_for(
        app,
        engine,
        "player.recording && player.playing && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    evaluate(engine, "player.stop(); true")?;
    // Replay through the ordinary Play button, then reach a normal file EOF.
    phase = Instant::now();
    evaluate(engine, "player.play(); true")?;
    wait_for(
        app,
        engine,
        "player.playing && JSON.parse(player.video_stats()).rendered > 0",
    )?;
    wait_for(
        app,
        engine,
        "!player.playing && !player.connecting && player.status === 'Playback finished'",
    )?;
    assert!(evaluate(
        engine,
        "!player.playback_error.length && player.ended && player.media_active && player.recording && player.seekable"
    )?);
    record_phase(&mut phase, "local recording replay to EOF");
    evaluate(engine, "player.play(); true")?;
    wait_for(
        app,
        engine,
        "player.playing && !player.seeking && !player.ended",
    )?;
    evaluate(engine, "player.stop(); true")?;
    std::fs::remove_file(&path)?;
    evaluate(engine, "player.play(); true")?;
    wait_for(
        app,
        engine,
        "!player.recording_loading && !player.playing && player.playback_error.length > 0 && player.recording",
    )?;
    std::fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/recording.ts"),
    )?;
    assert!(evaluate(
        engine,
        &format!("recordingInput.openUrl({quoted_url})")
    )?);
    // Cancellation during connection must not resurrect playback on a late message.
    evaluate(engine, "player.stop(); true")?;
    app.process_events();
    assert!(evaluate(
        engine,
        "!player.connecting && !player.playing && !player.subtitles_active"
    )?);
    // Long synthetic TS: use production playbin3, GL sink, audio and Main.qml.
    std::fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/recording-seek.ts"),
    )?;
    assert!(evaluate(
        engine,
        &format!("recordingInput.openUrl({quoted_url})")
    )?);
    wait_for(
        app,
        engine,
        "player.playing && player.seekable && player.duration_ms > 59000",
    )?;
    wait_for(
        app,
        engine,
        "JSON.parse(player.current_program_data)?.eventId === 1",
    )?;
    assert!(evaluate(
        engine,
        "JSON.parse(player.current_program_data).name === '日本語 1' && JSON.parse(player.current_program_data).station === '日本語 TV'"
    )?);
    evaluate(
        engine,
        "root.requestActivate(); surface.forceActiveFocus(); true",
    )?;
    wait_for(
        app,
        engine,
        "root.active && inputContext.accepts(InputContext.Playback)",
    )?;
    // Home owns its card clicks. Exercise the video gesture on Watching,
    // where the video surface is the hit-test target.
    for fullscreen in [true, false] {
        ffi::doubleClickRoot(engine.pin_mut(), &cxx_qt_lib::QPoint::new(450, 200))?;
        wait_for(
            app,
            engine,
            if fullscreen {
                "viewerActions.fullscreen"
            } else {
                "!viewerActions.fullscreen"
            },
        )?;
    }
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Space"))?;
    wait_for(
        app,
        engine,
        "player.paused && !player.playing && player.media_active",
    )?;
    for (target, event) in [(45000, 2), (10000, 1), (35000, 2)] {
        assert!(evaluate(
            engine,
            &format!("player.request_seek_preview({target}); player.paused && !player.seeking")
        )?);
        wait_for(
            app,
            engine,
            "player.seek_preview_image.startsWith('data:image/png;base64,')",
        )?;
        assert!(evaluate(
            engine,
            "player.clear_seek_preview(); player.seek_preview_image.length === 0 && player.paused && !player.seeking"
        )?);
        assert!(evaluate(
            engine,
            &format!("player.seek_to({target}) && player.seeking && player.paused")
        )?);
        wait_for(
            app,
            engine,
            &format!(
                "!player.seeking && player.paused && Math.abs(player.position_ms - {target}) < 1500"
            ),
        )?;
        wait_for(
            app,
            engine,
            &format!("JSON.parse(player.current_program_data)?.eventId === {event}"),
        )?;
    }
    // The visible order is reversible, including restoration of the last button.
    evaluate(engine, "screenshotNotice.dismiss(); true")?;
    evaluate(engine, "modeNavigation.enter(); true")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(
        app,
        engine,
        "recordingTimeline.navigationSlider.visualFocus",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(app, engine, "playerControls.navigating")?;
    evaluate(engine, "focusHistory.sidebar = root.activeFocusItem; true")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    wait_for(
        app,
        engine,
        "recordingTimeline.navigationSlider.visualFocus",
    )?;
    wait_for(
        app,
        engine,
        "recordingTimeline.navigationSlider.handle.children.find(item => item.objectName === 'seekFocusRing').opacity === 1",
    )?;
    capture_navigation(app, engine, "seek-recording-focus.png")?;
    resize_navigation(app, engine, 640, 360)?;
    capture_navigation(app, engine, "seek-recording-focus-640.png")?;
    resize_navigation(app, engine, 1280, 720)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    assert!(evaluate(
        engine,
        "root.activeFocusItem === focusHistory.sidebar"
    )?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Up"))?;
    wait_for(app, engine, "modeNavigation.navigating")?;
    assert!(evaluate(
        engine,
        "!player.seek_to(NaN) && player.paused && player.transport_error.length > 0"
    )?);
    // A video shortcut reveals feedback without taking focus or pinning controls.
    // Paused playback intentionally retains its UI, so resume before hiding it.
    evaluate(
        engine,
        "viewerActions.playbackToggle.trigger(); surface.forceActiveFocus(); true",
    )?;
    wait_for(app, engine, "player.playing && overlayVisibility.mayHide")?;
    evaluate(engine, "overlayVisibility.dismiss(); true")?;
    assert!(evaluate(engine, "!overlayVisibility.controlsVisible")?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Right"))?;
    assert!(evaluate(
        engine,
        "inputContext.videoFocused && overlayVisibility.controlsVisible && !overlayVisibility.pinned && recordingTimeline.navigationSlider.feedbackActive && recordingTimeline.navigationSlider.positionLabelVisible"
    )?);
    capture_navigation(app, engine, "seek-recording-shortcut.png")?;
    wait_for(
        app,
        engine,
        "!recordingTimeline.navigationSlider.feedbackActive",
    )?;
    assert!(evaluate(
        engine,
        "inputContext.videoFocused && !recordingTimeline.navigationSlider.emphasized"
    )?);
    wait_for(app, engine, "!overlayVisibility.controlsVisible")?;
    // Focused controls outlast the pointer timeout, then return focus to the video.
    evaluate(engine, "overlayVisibility.navigationHideDelay = 300; true")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(
        app,
        engine,
        "viewerActions.controlsFocused && overlayVisibility.controlsVisible",
    )?;
    wait_for(
        app,
        engine,
        "inputContext.videoFocused && !overlayVisibility.controlsVisible",
    )?;
    evaluate(engine, "overlayVisibility.navigationHideDelay = 5000; true")?;
    evaluate(engine, "viewerActions.playbackToggle.trigger(); true")?;
    wait_for(app, engine, "player.paused && !player.seeking")?;
    // Real key input must accumulate against the latest target even before the
    // native seek completes, without also firing the video-only shortcuts.
    assert!(evaluate(
        engine,
        "recordingTimeline.enter() && player.seek_to(10000) && player.seek_target_ms === 10000"
    )?);
    for (key, target) in [
        ("Right", 20000),
        ("Right", 30000),
        ("Right", 40000),
        ("Left", 30000),
    ] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
        assert!(evaluate(
            engine,
            &format!(
                "player.seeking && player.seek_target_ms === {target} && recordingTimeline.navigationSlider.value === player.position_ms && player.position_ms > 0 && player.duration_ms > 59000 && player.paused"
            )
        )?);
    }
    wait_for(
        app,
        engine,
        "!player.seeking && player.seek_target_ms < 0 && player.paused && Math.abs(player.position_ms - 30000) < 1500 && recordingTimeline.navigationSlider.value === player.position_ms",
    )?;
    evaluate(engine, "surface.forceActiveFocus(); true")?;
    assert!(evaluate(
        engine,
        "player.seek_to(20000) && player.seek_to(40000) && player.seek_to(15000)"
    )?);
    wait_for(
        app,
        engine,
        "!player.seeking && player.paused && Math.abs(player.position_ms - 15000) < 1500 && !player.transport_error.length",
    )?;
    evaluate(engine, "player.stop(); true")?;
    assert!(evaluate(engine, "player.continue_recordings.count > 0")?);
    assert!(evaluate(
        engine,
        &format!("recordingInput.openUrl({quoted_url})")
    )?);
    wait_for(
        app,
        engine,
        "player.playing && !player.seeking && player.position_ms > 12000 && player.position_ms < 19000",
    )?;
    assert!(evaluate(engine, "player.pause()")?);
    wait_for(app, engine, "player.paused")?;
    evaluate(engine, "viewerActions.playbackToggle.trigger(); true")?;
    wait_for(app, engine, "player.playing && !player.paused")?;
    assert!(evaluate(engine, "player.seek_to(59000)")?);
    wait_for(app, engine, "player.ended && !player.playing")?;
    assert!(evaluate(engine, "player.seek_to(5000)")?);
    wait_for(
        app,
        engine,
        "player.playing && !player.seeking && !player.ended && player.position_ms < 8000",
    )?;
    evaluate(engine, "player.stop(); true")?;
    assert!(evaluate(
        engine,
        "!player.media_active && !player.seekable && player.position_ms < 0 && !player.subtitles_active"
    )?);
    Ok(())
}

fn check_shortcuts(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    enter_watching(app, engine)?;
    evaluate(
        engine,
        "root.showProgram = false; root.showChannels = false; root.requestActivate(); surface.forceActiveFocus(); true",
    )?;
    wait_for(
        app,
        engine,
        "root.active && inputContext.navigationEnabled && player.back_screen === ViewerActions.HomeScreen",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("F11"))?;
    wait_for(app, engine, "viewerActions.fullscreen")?;
    // A viewing session lets Back and Escape navigate while staying fullscreen.
    for (key, condition) in [
        ("Back", "viewerActions.fullscreen && root.homeScreen"),
        (
            "Back",
            "viewerActions.fullscreen && player.screen === ViewerActions.WatchingScreen",
        ),
        ("Escape", "viewerActions.fullscreen && root.homeScreen"),
    ] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
        wait_for(app, engine, condition)?;
    }

    // Stopping on Home removes the back target. Only Escape leaves fullscreen.
    evaluate(engine, "player.stop(); true")?;
    wait_for(
        app,
        engine,
        "viewerActions.fullscreen && root.homeScreen && !player.watching_available && player.back_screen === -1",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    assert!(evaluate(
        engine,
        "viewerActions.fullscreen && root.homeScreen"
    )?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
    wait_for(app, engine, "!viewerActions.fullscreen && root.homeScreen")?;
    enter_watching(app, engine)?;
    wait_for(
        app,
        engine,
        "bottomPanel.enabled && bottomPanel.opacity === 1",
    )?;
    wait_navigation_frames(app, engine)?;
    ffi::clickRootItem(engine.pin_mut(), &QString::from("audioSettingsButton"))?;
    wait_for(
        app,
        engine,
        "audioSettings.opened && inputContext.popupOpen",
    )?;
    let review = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/audio-review");
    std::fs::create_dir_all(&review)?;
    let image = ffi::grabRoot(engine.pin_mut())?;
    assert!(crate::qt::ffi::save_screenshot_image(
        &image,
        &QString::from(review.join("audio-panel.png").to_string_lossy().as_ref()),
        &QString::from("png"),
        -1,
        60
    ));
    ffi::clickRootItem(engine.pin_mut(), &QString::from("muteButton"))?;
    assert!(evaluate(engine, "player.audio_muted")?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
    wait_for(app, engine, "!audioSettings.visible")?;
    evaluate(engine, "player.mute(false); true")?;
    for (key, condition) in [
        ("S", "root.showChannels"),
        ("G", "root.showGuide && root.showChannels"),
        ("Escape", "!root.showGuide && root.showChannels"),
        ("Escape", "!root.showGuide && !root.showChannels"),
        ("F11", "viewerActions.fullscreen"),
        ("F11", "!viewerActions.fullscreen"),
        ("S", "root.showChannels"),
        ("G", "root.showGuide && root.showChannels"),
    ] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
        wait_for(app, engine, condition)?;
    }
    ffi::clickRootKey(engine.pin_mut(), &QString::from("C"))?;
    if evaluate(engine, "player.comments_enabled")? {
        wait_for(
            app,
            engine,
            "root.showCommentComposer && composer.visible && inputContext.editingText && !root.showChannels && !root.showGuide",
        )?;
        assert!(evaluate(engine, "player.comment_draft.length === 0")?);
        // Opening focuses the editor without inserting C. Later letters are text.
        ffi::clickRootKey(engine.pin_mut(), &QString::from("C"))?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("S"))?;
        assert!(evaluate(
            engine,
            "!root.showChannels && player.comment_draft.toLowerCase() === 'cs'"
        )?);
        evaluate(engine, "surface.forceActiveFocus(); true")?;
        wait_for(app, engine, "!inputContext.editingText")?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("C"))?;
        wait_for(app, engine, "composer.visible && inputContext.editingText")?;
        assert!(evaluate(
            engine,
            "player.comment_draft.toLowerCase() === 'cs'"
        )?);
        assert!(ffi::sendTestInputMethodCursor(&QString::from("にほんご")));
        assert!(ffi::sendTestInputMethod(
            &QString::default(),
            &QString::from("日本語")
        ));
        assert!(ffi::sendTestInputMethodCursor(&QString::default()));
        assert!(evaluate(
            engine,
            "!composer.composing && player.comment_draft.endsWith('日本語')"
        )?);
        // This fixture has no posting target. Clicking its disabled send button
        // must stay inside the production composer, preserving the draft/focus.
        ffi::clickRootItem(engine.pin_mut(), &QString::from("sendComment"))?;
        assert!(evaluate(
            engine,
            "composer.visible && inputContext.editingText && player.comment_draft.endsWith('日本語')"
        )?);
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
        assert!(evaluate(engine, "!root.showCommentComposer")?);
        for (key, condition) in [
            ("S", "root.showChannels"),
            ("S", "!root.showChannels"),
            ("G", "root.showGuide"),
            ("G", "!root.showGuide"),
            ("C", "composer.visible && inputContext.editingText"),
            ("Escape", "!root.showCommentComposer"),
        ] {
            assert!(ffi::forwardFocusKey(&QString::from(key))?);
            wait_for(app, engine, condition)?;
        }
    } else {
        assert!(evaluate(
            engine,
            "!root.showCommentComposer && root.showChannels && root.showGuide"
        )?);
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
        wait_for(app, engine, "!root.showGuide && root.showChannels")?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
        wait_for(app, engine, "!root.showChannels")?;
    }
    evaluate(engine, "root.openSettings(SettingsPanel.System); true")?;
    wait_for(
        app,
        engine,
        "settings.opened && settings.page === SettingsPanel.System",
    )?;
    assert!(evaluate(
        engine,
        "player.update_check_status === Player.UpdateIdle && player.update_error === '' && !player.auto_update_check && player.automatic_updates_allowed && settings.pageFields[1].enabled && !settings.pageFields[2].visible"
    )?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'autoUpdateCheck'",
    )?;
    assert!(evaluate(
        engine,
        "player.configure_auto_update_check(true); const enabled = player.auto_update_check; player.configure_auto_update_check(false); enabled && !player.auto_update_check"
    )?);
    assert!(
        !settings::Loaded::open(settings::settings_path()?)?
            .preferences()
            .auto_update_check
    );
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    wait_for(
        app,
        engine,
        "root.activeFocusItem.objectName === 'checkUpdates'",
    )?;
    capture_navigation(app, engine, "settings-updates.png")?;
    assert!(evaluate(
        engine,
        "typeof player.recent_log() === 'string' && settings.pageFields.some(item => item.objectName === 'openRecentLog')"
    )?);
    evaluate(
        engine,
        "settings.pageFields.find(item => item.objectName === 'openRecentLog').clicked(); true",
    )?;
    wait_for(
        app,
        engine,
        "inputContext.popupOpen && root.activeFocusItem.objectName === 'recentLogView'",
    )?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    wait_for(
        app,
        engine,
        "settings.opened && root.activeFocusItem.objectName === 'openRecentLog'",
    )?;
    evaluate(engine, "settings.close(); true")?;
    wait_for(app, engine, "!settings.visible")?;
    evaluate(
        engine,
        "player.edit_comment_draft(''); root.openSettings(SettingsPanel.Display); true",
    )?;
    wait_for(app, engine, "settings.opened && inputContext.popupOpen")?;
    // Enter the form and a nested choice using real window key events. Back
    // must unwind the choice, form, and settings without reaching playback.
    for (key, condition) in [
        (
            "Return",
            "root.activeFocusItem.objectName === 'languageSetting'",
        ),
        (
            "Return",
            "settings.pageFields[0].popup.opened && settings.opened",
        ),
        (
            "Back",
            "root.activeFocusItem.objectName === 'languageSetting' && !settings.pageFields[0].popup.visible && settings.opened",
        ),
        (
            "Down",
            "settings.opened && !inputContext.accepts(InputContext.Playback)",
        ),
        (
            "Back",
            "root.activeFocusItem.objectName === 'settingsCategory2' && settings.opened",
        ),
    ] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
        wait_for(app, engine, condition)?;
    }
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    wait_for(app, engine, "!settings.visible && !inputContext.popupOpen")?;
    check_directional_navigation(app, engine)?;
    check_sidebar_navigation(app, engine)?;
    Ok(())
}

/// Opening the recordings screen refreshes the catalogue; act on rows only
/// after that refresh has replaced them.
fn open_recordings(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    evaluate(engine, "root.requestMode(ModeNavigation.Recording); true")?;
    wait_for(
        app,
        engine,
        "recordingLibrary.visible && !player.epgstation_busy",
    )
}

fn focus_recording_row(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    index: u32,
) -> TestResult {
    evaluate(
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'epgstationRecordings').currentIndex = {index}; recordingLibrary.focusRecordings(false); true"
        ),
    )?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} const list = find(recordingLibrary, 'epgstationRecordings'); list.activeFocus && list.currentIndex === {index} && list.currentItem !== null"
        ),
    )
}

fn open_recording_actions(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    index: u32,
) -> TestResult {
    focus_recording_row(app, engine, index)?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Right"))?;
    wait_for(
        app,
        engine,
        &format!(
            "{FIND} find(recordingLibrary, 'recordingActionPanel').opened && root.activeFocusItem.objectName === 'recordingActionPlay'"
        ),
    )
}

fn capture_recording_actions(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    deletion: bool,
) -> TestResult {
    let server = crate::startup_test_server::Server::new()?;
    let endpoint = serde_json::to_string(&server.url())?;
    assert!(evaluate(
        engine,
        &format!("setup.close(); player.browse_epgstation({endpoint}, '')")
    )?);
    wait_for(
        app,
        engine,
        "player.epgstation_loaded && !player.epgstation_busy && player.recordings.count > 1",
    )?;
    open_recordings(app, engine)?;
    let output =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/recording-actions");
    for (width, height) in [(960, 540), (1920, 1080)] {
        resize_navigation(app, engine, width, height)?;
        focus_recording_row(app, engine, 1)?;
        if !deletion {
            capture_review(app, engine, &output, &format!("list-{width}x{height}.png"))?;
        }
        open_recording_actions(app, engine, 1)?;
        assert!(evaluate(
            engine,
            &format!(
                "{FIND} find(recordingLibrary, 'recordingActionDelete').visible === {deletion}"
            ),
        )?);
        let panel = if deletion {
            "panel-with-delete"
        } else {
            "panel-without-delete"
        };
        capture_review(
            app,
            engine,
            &output,
            &format!("{panel}-{width}x{height}.png"),
        )?;
        if deletion {
            for _ in 0..3 {
                ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
            }
            wait_for(
                app,
                engine,
                "root.activeFocusItem.objectName === 'recordingActionDelete'",
            )?;
            ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
            wait_for(
                app,
                engine,
                "root.activeFocusItem.objectName === 'recordingDeletionCancel'",
            )?;
            capture_review(
                app,
                engine,
                &output,
                &format!("delete-confirmation-{width}x{height}.png"),
            )?;
        }
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
        wait_for(
            app,
            engine,
            &format!(
                "{FIND} !inputContext.popupOpen && find(recordingLibrary, 'epgstationRecordings').activeFocus"
            ),
        )?;
    }
    Ok(())
}

fn move_past_recovery_actions(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    key: &str,
) -> TestResult {
    // A failed stream adds a center stop between the mode and playback controls.
    ffi::clickRootKey(engine.pin_mut(), &QString::from(key))?;
    let direction = QString::from(if key == "Up" { "Up" } else { "Down" });
    for _ in 0..5 {
        app.process_events();
        if !evaluate(
            engine,
            "Boolean(stoppedLoader.view && stoppedLoader.view.recoveryAvailable && stoppedLoader.view.navigating)",
        )? {
            break;
        }
        ffi::clickRootKey(engine.pin_mut(), &direction)?;
    }
    Ok(())
}

fn check_sidebar_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    evaluate(
        engine,
        "root.showStats = false; surface.forceActiveFocus(); true",
    )?;
    enter_watching(app, engine)?;
    evaluate(engine, "surface.forceActiveFocus(); true")?;
    move_past_recovery_actions(app, engine, "Down")?;
    wait_for(app, engine, "playerControls.navigating")?;
    let focused = |name: &str| {
        format!("root.activeFocusItem && root.activeFocusItem.objectName === '{name}'")
    };
    for _ in 0..20 {
        if evaluate(engine, &focused("sidePanelButton"))? {
            break;
        }
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Right"))?;
    }
    assert!(evaluate(engine, &focused("sidePanelButton"))?);
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    wait_for(
        app,
        engine,
        "root.showProgram && sidebar.reveal === 1 && sidebar.view !== null && sidebar.view.activeFocus",
    )?;
    // Audio and subtitles come first so a remote reaches them with the fewest presses.
    wait_for(app, engine, &focused("settingSlider"))?;
    capture_navigation(app, engine, "sidebar-viewing-settings.png")?;
    if evaluate(engine, "player.comments_enabled")? {
        for _ in 0..20 {
            if evaluate(engine, &focused("playbackAppearanceButton"))? {
                break;
            }
            ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
        }
        assert!(evaluate(engine, &focused("playbackAppearanceButton"))?);
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
        capture_navigation(app, engine, "sidebar-comment-appearance.png")?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
    }
    for _ in 0..20 {
        if evaluate(engine, &focused("playbackStatsToggle"))? {
            break;
        }
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Down"))?;
    }
    wait_for(app, engine, &focused("playbackStatsToggle"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Enter"))?;
    assert!(evaluate(engine, "root.showStats")?);
    capture_navigation(app, engine, "sidebar-scrolled-settings.png")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    wait_for(app, engine, "!root.showProgram && root.showStats")?;
    wait_for(app, engine, &focused("sidePanelButton"))?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Back"))?;
    wait_for(app, engine, "!root.showStats")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
    wait_for(app, engine, "inputContext.videoFocused")?;
    Ok(())
}

fn check_directional_navigation(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
) -> TestResult {
    // Finish queued popup focus restoration before checking Watching controls.
    enter_watching(app, engine)?;
    app.process_events();
    evaluate(
        engine,
        "root.showProgram = false; surface.forceActiveFocus(); true",
    )?;
    wait_for(app, engine, "!sidebar.active && inputContext.videoFocused")?;
    move_past_recovery_actions(app, engine, "Return")?;
    wait_for(
        app,
        engine,
        "playerControls.navigating && !root.showChannels",
    )?;
    capture_navigation(app, engine, "dpad-controls.png")?;
    // Walk the real layout, including unavailable transport actions. No mouse
    // positioning or direct button activation is used to enter the browser.
    for _ in 0..20 {
        if evaluate(
            engine,
            "root.activeFocusItem && root.activeFocusItem.objectName === 'channelsButton'",
        )? {
            break;
        }
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Right"))?;
    }
    assert!(evaluate(
        engine,
        "root.activeFocusItem && root.activeFocusItem.objectName === 'channelsButton'"
    )?);
    for back in ["Escape", "Back"] {
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
        wait_for(
            app,
            engine,
            "root.showChannels && channelPanel.view !== null",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from(back))?;
        wait_for(
            app,
            engine,
            "!root.showChannels && root.activeFocusItem && root.activeFocusItem.objectName === 'channelsButton'",
        )?;
    }
    move_past_recovery_actions(app, engine, "Up")?;
    wait_for(app, engine, "modeNavigation.navigating")?;
    capture_navigation(app, engine, "dpad-navigation.png")?;
    move_past_recovery_actions(app, engine, "Down")?;
    wait_for(app, engine, "playerControls.navigating")?;
    ffi::clickRootKey(engine.pin_mut(), &QString::from("Escape"))?;
    wait_for(app, engine, "inputContext.videoFocused")?;
    if evaluate(engine, "player.channels.count > 0")? {
        move_past_recovery_actions(app, engine, "Down")?;
        wait_for(app, engine, "playerControls.navigating")?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
        wait_for(
            app,
            engine,
            "root.showChannels && channelPanel.view !== null",
        )?;
        ffi::clickRootKey(engine.pin_mut(), &QString::from("Return"))?;
        wait_for(
            app,
            engine,
            "!root.showChannels && inputContext.videoFocused",
        )?;
        evaluate(engine, "player.stop(); true")?;
    }
    Ok(())
}

fn check_recording_recovery(
    app: &QGuiApplication,
    engine: &mut cxx::UniquePtr<QQmlApplicationEngine>,
    name: &str,
) -> TestResult {
    // Each fixture contains two halves of 75 frames. Allow a few rendering
    // drops and a polling gap at a counter reset, but never an entire half.
    const MIN_RENDERED_FRAMES: u64 = 140;
    const RECOVERY_TIMEOUT: Duration = Duration::from_secs(12);
    const SAMPLE_INTERVAL: Duration = Duration::from_millis(5);
    #[derive(Debug, serde::Deserialize)]
    struct Snapshot {
        rendered: Option<u64>,
        ended: bool,
        playing: bool,
        error: String,
    }

    eprintln!("Recording recovery: {name}");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/fixtures")
        .join(name)
        .canonicalize()?;
    let url = url::Url::from_file_path(path).map_err(|_| "fixture URL")?;
    assert!(evaluate(
        engine,
        &format!(
            "recordingInput.openUrl({})",
            serde_json::to_string(url.as_str())?
        ),
    )?);
    wait_for(app, engine, "player.playing")?;
    let deadline = Instant::now() + RECOVERY_TIMEOUT;
    let mut previous = 0;
    let mut rendered = 0;
    let mut counter_resets = 0;
    loop {
        app.process_events();
        let state = ffi::evaluate_root(engine.pin_mut(), &QString::from(
            "JSON.stringify({status: player.status, error: player.playback_error, ended: player.ended, playing: player.playing, position: player.position_ms, rendered: JSON.parse(player.video_stats()).rendered, audio: JSON.parse(player.audio_tracks())})",
        ))?.value::<QString>().ok_or("missing recovery snapshot")?.to_string();
        let snapshot: Snapshot = serde_json::from_str(&state)?;
        if let Some(current) = snapshot.rendered {
            // GstBaseSink counters reset when replacement streams start. Sum
            // observed increments; the last sink snapshot is not a file total.
            rendered += if current < previous {
                counter_resets += 1;
                current
            } else {
                current - previous
            };
            previous = current;
        }
        if !snapshot.error.is_empty() || Instant::now() >= deadline {
            return Err(format!(
                "{name}: recovery failed; observed {rendered} frames, {counter_resets} counter resets; {state}"
            ).into());
        }
        if snapshot.ended && !snapshot.playing {
            if rendered < MIN_RENDERED_FRAMES {
                return Err(format!(
                    "{name}: incomplete playback; observed {rendered} frames, {counter_resets} counter resets; {state}"
                ).into());
            }
            eprintln!(
                "{name}: normal EOF; observed {rendered} frames, {counter_resets} counter resets; {state}"
            );
            break;
        }
        thread::sleep(SAMPLE_INTERVAL);
    }
    evaluate(engine, "player.stop(); true")?;
    Ok(())
}

fn checks() -> TestResult {
    let server = Server::new()?;
    let path = settings::settings_path()?;
    assert!(
        !path.exists(),
        "run via python3 scripts/test.py startup for isolated settings"
    );
    tracing::info!("Startup window check: first run");
    launch_window(StartupChecks::Integration, None)?;
    assert_eq!(server.requests(), 0);
    let expected_size = settings::WindowSize::checked(SAVED_WINDOW_WIDTH, SAVED_WINDOW_HEIGHT)
        .ok_or("saved window size")?;
    assert_eq!(
        settings::Loaded::open(path.clone())?
            .preferences()
            .window_size,
        Some(expected_size)
    );
    let mut preferences =
        settings::Loaded::open(path.clone())?.activate(Some(server.url()), Some("2".into()));
    preferences.change(settings::Change::Comments(false));
    const SAVED_LIVE_BUFFER_MS: i32 = 150;
    preferences.change(settings::Change::LiveBuffer(
        settings::LiveBuffer::checked(SAVED_LIVE_BUFFER_MS).ok_or("live buffer")?,
    ));
    preferences.flush()?;
    // Once startup has converged to Home or Watching, later actions use
    // that state. Repeat the launch assertions for restarts and overrides.
    for (autoplay, launch_override, checks) in [
        (false, None, StartupChecks::Integration),
        (false, None, StartupChecks::Launch),
        (true, None, StartupChecks::Integration),
        (true, Some("0"), StartupChecks::Launch),
        (false, Some("1"), StartupChecks::Launch),
    ] {
        preferences.change(settings::Change::Autoplay(autoplay));
        preferences.flush()?;
        let before = server.requests();
        tracing::info!(
            autoplay,
            launch_override,
            ?checks,
            "Startup window check: saved settings"
        );
        launch_window(checks, launch_override)?;
        assert!(server.requests() > before);
        let saved = settings::Loaded::open(path.clone())?;
        assert_eq!(saved.preferences().window_size, Some(expected_size));
        assert_eq!(saved.preferences().server, server.url());
        assert_eq!(saved.preferences().service_id, "2");
        assert_eq!(saved.preferences().autoplay, autoplay);
        assert_eq!(
            saved.preferences().live_buffer_ms.milliseconds(),
            SAVED_LIVE_BUFFER_MS
        );
    }
    println!(
        "Main.qml checks passed: first run, saved startup, autoplay and environment overrides, guide/channel visibility, clean shutdown"
    );
    Ok(())
}

fn launch_window(checks: StartupChecks, autoplay_override: Option<&str>) -> TestResult {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    let checks = clap::ValueEnum::to_possible_value(&checks).expect("startup checks name");
    command.args(["--native-tests", "startup-window", checks.get_name()]);
    match autoplay_override {
        Some(value) => {
            command.env("NAGAMETV_AUTOPLAY", value);
        }
        None => {
            command.env_remove("NAGAMETV_AUTOPLAY");
        }
    }
    let status = command.status()?;
    if !status.success() {
        return Err(format!("startup process failed: {status}").into());
    }
    Ok(())
}

pub(super) fn run_window(checks: StartupChecks) -> i32 {
    run_window_check(WindowCheck::Startup(checks))
}

pub fn run_timeshift() -> i32 {
    run_window_check(WindowCheck::Timeshift)
}
pub fn run_data_broadcast() -> i32 {
    run_window_check(WindowCheck::DataBroadcast)
}
pub fn run_data_broadcast_live(
    server: String,
    service: u64,
    output: std::path::PathBuf,
    press_data_again: bool,
) -> i32 {
    run_window_check(WindowCheck::DataBroadcastLive {
        server,
        service,
        output,
        press_data_again,
    })
}
pub fn run_video_processing() -> i32 {
    run_window_check(WindowCheck::VideoProcessing)
}

pub fn run_playback_performance() -> i32 {
    run_window_check(WindowCheck::PlaybackPerformance)
}

pub fn run_screenshots() -> i32 {
    run_window_check(WindowCheck::Screenshots)
}

pub fn run_pid_change() -> i32 {
    run_window_check(WindowCheck::PidChange)
}

pub fn run_recording_actions_review(deletion: bool) -> i32 {
    run_window_check(WindowCheck::RecordingActionsReview { deletion })
}

pub fn run_recording_audit(path: std::path::PathBuf) -> i32 {
    run_window_check(WindowCheck::RecordingAudit(path))
}
pub fn run_recording_probe(path: std::path::PathBuf, seconds: u32) -> i32 {
    run_window_check(WindowCheck::RecordingProbe { path, seconds })
}

pub fn run_live_probe(server: url::Url, service: u64, seconds: u32) -> i32 {
    run_window_check(WindowCheck::LiveProbe {
        server,
        service,
        seconds,
    })
}

fn run_window_check(check: WindowCheck) -> i32 {
    // Automatic first-run discovery must stay on fixture addresses.
    crate::services::discovery::limit_to_test_loopback();
    // Native GTK dialog warnings bypass Qt's message handler. Keep them visible
    // and fail this test if the GTK icon-surface regression returns.
    let gtk_log = glib::log_set_handler(
        Some("Gtk"),
        glib::LogLevels::LEVEL_WARNING | glib::LogLevels::LEVEL_CRITICAL,
        false,
        false,
        |domain, level, message| {
            glib::log_default_handler(domain, level, Some(message));
            UI_WARNINGS.lock().unwrap().push(format!("Gtk: {message}"));
        },
    );
    let result = (|| -> TestResult {
        let plan = match &check {
            WindowCheck::RecordingActionsReview { deletion } => {
                let names = if *deletion {
                    "subtitles,epg,recording-delete"
                } else {
                    "subtitles,epg"
                };
                features::LaunchPlan::Restricted(names.parse()?)
            }
            _ => features::LaunchPlan::Preferences,
        };
        features::PLAN
            .set(plan)
            .map_err(|_| "plan already initialized")?;
        // GUI fixtures must not depend on live GitHub release availability.
        let mut fixture = settings::Loaded::open(settings::settings_path()?)?.activate(None, None);
        fixture.change(settings::Change::AutoUpdateCheck(false));
        fixture.flush()?;
        let preferences = settings::Loaded::open(settings::settings_path()?)?;
        let mode = playback::deinterlace::Mode::for_launch(preferences.preferences().deinterlace)?;
        // SAFETY: This is a fresh subprocess, before Qt or worker initialization.
        #[cfg(target_os = "linux")]
        let dialogs = unsafe {
            crate::platform::configure_at_startup(mode);
            crate::platform::DialogSetup::prepare()
        };
        crate::qt::ffi::install_qt_logging(record_qt);
        cxx_qt::init_qml_module!("MinimalViewer");
        crate::qt::ffi::configure_qt_quick_open_gl();
        let app = QGuiApplication::new();
        assert!(!app.is_null());
        #[cfg(target_os = "linux")]
        dialogs.finish(&app);
        window(&app, preferences.preferences(), mode, check)
    })();
    glib::log_remove_handler(Some("Gtk"), gtk_log);
    match result {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(error = error.as_ref(), "Startup window failed");
            1
        }
    }
}

pub fn run() -> i32 {
    match checks() {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(error = error.as_ref(), "Startup checks failed");
            1
        }
    }
}
