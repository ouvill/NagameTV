use super::*;

#[test]
fn automatic_updates_default_on_and_the_choice_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\nfuture_setting = 'keep'\n")?;
    assert!(open(path.clone())?.preferences().auto_update_check);
    for enabled in [false, true] {
        let mut session = open(path.clone())?;
        session.change(Change::AutoUpdateCheck(enabled));
        session.flush()?;
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().auto_update_check, enabled);
        assert!(restored.preferences().autoplay);
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn window_size_is_optional_for_old_settings_and_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let old: Preferences = toml::from_str("autoplay = true")?;
    assert_eq!(old.window_size, None);
    for (width, height) in [(0, 720), (1280, -1)] {
        assert!(WindowSize::checked(width, height).is_none());
        assert!(
            toml::from_str::<Preferences>(&format!(
                "[window_size]\nwidth = {width}\nheight = {height}"
            ))
            .is_err()
        );
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    let size = WindowSize::checked(850, 610).ok_or("window size")?;
    session.change(Change::WindowSize(size));
    session.flush()?;
    assert_eq!(open(path)?.preferences().window_size, Some(size));
    Ok(())
}

#[test]
fn window_decoration_defaults_to_custom_and_the_choice_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\n")?;
    assert_eq!(
        open(path.clone())?.preferences().window_decoration,
        WindowDecoration::Custom
    );
    for decoration in [WindowDecoration::System, WindowDecoration::Custom] {
        let mut session = open(path.clone())?;
        session.change(Change::WindowDecoration(decoration));
        session.flush()?;
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().window_decoration, decoration);
        assert!(restored.preferences().autoplay);
    }
    let future: Preferences = toml::from_str("window_decoration = 'future'\nautoplay = true")?;
    assert_eq!(future.window_decoration, WindowDecoration::Custom);
    assert!(future.autoplay);
    Ok(())
}

#[test]
fn deinterlace_defaults_to_greedyl_and_the_choice_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\n")?;
    assert_eq!(
        open(path.clone())?.preferences().deinterlace,
        Deinterlace::GreedyL
    );
    for method in [
        Deinterlace::Yadif,
        Deinterlace::Linear,
        Deinterlace::Off,
        Deinterlace::GreedyL,
    ] {
        let mut session = open(path.clone())?;
        session.change(Change::Deinterlace(method));
        session.flush()?;
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().deinterlace, method);
        assert!(restored.preferences().autoplay);
    }
    // GPU modes need startup environment setup and are not saved choices.
    let future: Preferences = toml::from_str("deinterlace = 'va'\nautoplay = true")?;
    assert_eq!(future.deinterlace, Deinterlace::GreedyL);
    assert!(future.autoplay);
    Ok(())
}

#[test]
fn startup_display_defaults_to_a_window_and_the_choice_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\n")?;
    assert_eq!(
        open(path.clone())?.preferences().startup_display,
        StartupDisplay::Window
    );
    for display in [
        StartupDisplay::Fullscreen,
        StartupDisplay::Kiosk,
        StartupDisplay::Window,
    ] {
        let mut session = open(path.clone())?;
        session.change(Change::StartupDisplay(display));
        session.flush()?;
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().startup_display, display);
        assert!(restored.preferences().autoplay);
    }
    let future: Preferences = toml::from_str("startup_display = 'tiled'\nautoplay = true")?;
    assert_eq!(future.startup_display, StartupDisplay::Window);
    assert!(future.autoplay);
    Ok(())
}

#[test]
fn ui_scale_defaults_to_standard_and_all_saved_codes_survive_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\n")?;
    assert_eq!(
        open(path.clone())?.preferences().ui_scale,
        UiScale::Standard
    );
    for (scale, code) in [
        (UiScale::Percent125, "125"),
        (UiScale::Percent150, "150"),
        (UiScale::Percent200, "200"),
        (UiScale::Standard, "100"),
    ] {
        let mut session = open(path.clone())?;
        session.change(Change::UiScale(scale));
        session.flush()?;
        let serialized: toml::Value = toml::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(serialized["ui_scale"].as_str(), Some(code));
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().ui_scale, scale);
        assert!(restored.preferences().autoplay);
    }
    let future: Preferences = toml::from_str("ui_scale = '250'\nautoplay = true")?;
    assert_eq!(future.ui_scale, UiScale::Standard);
    assert!(future.autoplay);
    Ok(())
}

#[test]
fn live_buffer_defaults_migrate_and_custom_values_survive_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let old: Preferences = toml::from_str("autoplay = true")?;
    assert_eq!(old.live_buffer_ms, LiveBuffer::default());
    for value in [i32::MIN, 0, LiveBuffer::MAX_MS + 1, i32::MAX] {
        assert!(LiveBuffer::checked(value).is_none());
        assert!(toml::from_str::<Preferences>(&format!("live_buffer_ms = {value}")).is_err());
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    const CUSTOM_MS: i32 = 150;
    for value in [
        LiveBuffer::MIN_MS,
        CUSTOM_MS,
        250, // Existing saved defaults remain explicit values.
        1000,
        LiveBuffer::MAX_MS,
        LiveBuffer::DEFAULT_MS,
    ] {
        let buffer = LiveBuffer::checked(value).ok_or("live buffer")?;
        session.change(Change::LiveBuffer(buffer));
        session.flush()?;
        assert_eq!(open(path.clone())?.preferences().live_buffer_ms, buffer);
    }
    Ok(())
}

#[test]
fn screenshot_directory_defaults_and_custom_paths_survive_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let temporary = tempfile::tempdir()?;
    let path = temporary.path().join("settings.toml");
    let pictures = temporary.path().join("Pictures");
    let mut session = open(path.clone())?;
    assert_eq!(
        session
            .preferences()
            .screenshot_directory
            .resolve(&pictures),
        Some(pictures.join("nagametv"))
    );
    assert!(
        session
            .preferences()
            .screenshot_directory
            .resolve(Path::new(""))
            .is_none()
    );
    let custom = temporary.path().join("スクリーンショット #100%");
    session.change(Change::ScreenshotDirectory(ScreenshotDirectory::try_from(
        custom.to_string_lossy().into_owned(),
    )?));
    session.flush()?;
    assert_eq!(
        open(path.clone())?
            .preferences()
            .screenshot_directory
            .resolve(&pictures),
        Some(custom)
    );
    session.change(Change::ScreenshotDirectory(ScreenshotDirectory::Pictures));
    session.flush()?;
    assert_eq!(
        open(path)?.preferences().screenshot_directory,
        ScreenshotDirectory::Pictures
    );
    assert!(ScreenshotDirectory::try_from("relative/path".to_owned()).is_err());
    assert!(toml::from_str::<Preferences>("screenshot_directory = '../relative'").is_err());
    Ok(())
}

#[test]
fn unconfigured_settings_stay_unconfigured_when_other_preferences_are_saved()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    assert!(session.preferences().server.is_empty());
    session.change(Change::Language(Language::Japanese));
    session.flush()?;
    assert!(open(path.clone())?.preferences().server.is_empty());
    fs::write(&path, "server = 'http://127.0.0.1:40772'\n")?;
    assert_eq!(open(path)?.preferences().server, "http://127.0.0.1:40772");
    Ok(())
}

#[test]
fn autoplay_preserves_main_environment_convention() {
    for saved in [false, true] {
        assert_eq!(autoplay_requested(saved, None), saved);
        assert!(!autoplay_requested(saved, Some("0")));
        for value in ["1", "true", "yes", "", "false", " 0 "] {
            assert!(
                autoplay_requested(saved, Some(value)),
                "main enables {value:?}"
            );
        }
    }
}

#[test]
fn autoplay_defaults_off_and_survives_restart() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(&path, "service_id = '123'\nfuture_setting = 'keep'\n")?;
    assert!(!open(path.clone())?.preferences().autoplay);
    for enabled in [true, false] {
        let mut session = open(path.clone())?;
        session.change(Change::Autoplay(enabled));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().autoplay, enabled);
        assert_eq!(restored.preferences().service_id, "123");
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn explicit_commit_persists_latest_changes_without_waiting_for_shutdown()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let mut session = open(path.clone())?;
    assert_eq!(session.flush()?, SaveStatus::Unchanged);
    for volume in [10.0, 20.0, 30.0] {
        session.change(Change::Volume(Volume::from(volume)));
    }
    assert!(!path.exists(), "editing alone must not perform IO");
    assert_eq!(session.flush()?, SaveStatus::Saved);
    let reader = open(path.clone())?;
    assert_eq!(reader.preferences().volume.fraction(), 0.3);
    // Even an inaccessible destination needs no IO when the snapshot is unchanged.
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    assert_eq!(session.flush()?, SaveStatus::Unchanged);
    session.change(Change::Service("123".into()));
    assert!(matches!(session.flush(), Err(Error::Io { .. })));
    fs::remove_dir(&path)?;
    assert_eq!(session.flush()?, SaveStatus::Saved);
    assert_eq!(open(path)?.preferences().service_id, "123");
    let mut transient = Loaded::transient(Preferences::default()).activate(None, None);
    transient.change(Change::Volume(Volume::from(50.0)));
    assert_eq!(transient.flush()?, SaveStatus::Transient);
    Ok(())
}

// Tests return Result for filesystem/setup failures; assertions describe contracts.
#[test]
fn compatible_main_settings_preserve_unported_fields() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(
        &path,
        r#"
server = "http://example.test:40772"
service_id = "3209641984"
volume = 42.5
language = "ja"
danmaku_enabled = true
comment_font_size = 28.0
comment_opacity = 0.7
comment_speed = 1.25
subtitles_enabled = true
"#,
    )?;
    let mut session = open(path.clone())?;
    assert_eq!(session.preferences().volume.fraction(), 0.425);
    assert!(session.preferences().show_subtitles);
    assert!(session.preferences().comments_enabled);
    session.change(Change::Comments(true));
    session.change(Change::Volume(Volume::from(20.0)));
    session.flush()?;
    let loaded = load(&path)?;
    assert_eq!(loaded.volume.fraction(), 0.2);
    assert!(loaded.comments_enabled);
    assert_eq!(loaded.language, Language::Japanese);
    assert!(loaded.danmaku_enabled);
    assert_eq!(f64::from(loaded.comment_speed), 1.25);
    assert_eq!(f64::from(loaded.comment_font_size), 28.0);
    assert_eq!(f64::from(loaded.comment_opacity), 0.7);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn experimental_data_broadcast_defaults_off_even_with_legacy_prefetch()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(
        &path,
        "data_broadcast_prefetch = true\nfuture_setting = 'keep'\n",
    )?;
    let mut session = open(path.clone())?;
    assert!(!Preferences::default().data_broadcast_enabled);
    assert!(!session.preferences().data_broadcast_enabled);
    for enabled in [true, false] {
        session.change(Change::DataBroadcastEnabled(enabled));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().data_broadcast_enabled, enabled);
        assert!(restored.preferences().data_broadcast_prefetch);
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn data_broadcast_prefetch_defaults_off_and_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(&path, "future_setting = 'keep'\n")?;
    let mut session = open(path.clone())?;
    assert!(!session.preferences().data_broadcast_prefetch);
    for enabled in [true, false] {
        session.change(Change::DataBroadcastPrefetch(enabled));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().data_broadcast_prefetch, enabled);
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn subtitle_visibility_uses_the_existing_key_and_survives_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    assert!(!Preferences::default().show_subtitles);
    for visible in [false, true] {
        fs::write(
            &path,
            format!(
                "subtitles_enabled = {visible}\nepg_enabled = false\nfuture_setting = 'keep'\n"
            ),
        )?;
        let mut session = open(path.clone())?;
        assert_eq!(session.preferences().show_subtitles, visible);
        // Legacy feature-disable flags cannot disable the normal launch's workers.
        let plan = crate::features::LaunchPlan::Preferences;
        assert!(plan.subtitles() && plan.epg());
        session.change(Change::SubtitleDisplay(!visible));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().show_subtitles, !visible);
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
        let document: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(document["subtitles_enabled"].as_bool(), Some(!visible));
    }
    Ok(())
}

#[test]
fn commentary_defaults_match_main_and_explicit_disable_survives_roundtrip()
-> Result<(), Box<dyn std::error::Error>> {
    let defaults: Preferences = toml::from_str("")?;
    assert!(defaults.comments_enabled);
    assert!(!defaults.danmaku_enabled);
    // Legacy main files only store the overlay choice. Both choices still
    // receive history; new files may explicitly disable the entire feature.
    for overlay in [false, true] {
        let legacy: Preferences = toml::from_str(&format!("danmaku_enabled = {overlay}"))?;
        assert!(legacy.comments_enabled);
        assert_eq!(legacy.danmaku_enabled, overlay);
        let disabled: Preferences = toml::from_str(&format!(
            "comments_enabled = false\ndanmaku_enabled = {overlay}"
        ))?;
        assert!(!disabled.comments_enabled);
        assert_eq!(disabled.danmaku_enabled, overlay);
        assert_eq!(
            toml::from_str::<Preferences>(&toml::to_string(&disabled)?)?,
            disabled
        );
    }
    Ok(())
}

#[test]
fn new_install_uses_pause_retention_and_legacy_settings_keep_their_mode()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::playback::input::{Activation, Retention};
    let defaults = Preferences::default();
    assert_eq!(defaults.timeshift, Retention::Memory);
    assert_eq!(defaults.timeshift_activation, Activation::OnPause);
    for (saved, storage) in [
        ("", Retention::Off),
        ("timeshift = 'off'", Retention::Off),
        ("timeshift = 'memory'", Retention::Memory),
        ("timeshift = 'filesystem'", Retention::Filesystem),
    ] {
        let preferences: Preferences = toml::from_str(saved)?;
        assert_eq!(preferences.timeshift, storage);
        assert_eq!(preferences.timeshift_activation, Activation::Always);
        assert_eq!(
            toml::from_str::<Preferences>(&toml::to_string(&preferences)?)?,
            preferences
        );
    }
    assert_eq!(
        toml::from_str::<Preferences>(&toml::to_string(&defaults)?)?,
        defaults
    );
    Ok(())
}

#[test]
fn missing_corrupt_and_oversized_files_are_distinct() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    assert_eq!(load(&path)?, Preferences::default());
    let mut session = open(path.clone())?;
    session.flush()?;
    assert!(!path.exists(), "unchanged defaults need no write");
    fs::write(&path, "volume = [")?;
    assert!(matches!(open(path.clone()), Err(Error::Parse { .. })));
    assert_eq!(fs::read_to_string(&path)?, "volume = [");
    fs::write(&path, vec![b' '; MAX_SETTINGS_BYTES as usize + 1])?;
    assert!(matches!(load(&path), Err(Error::TooLarge)));
    Ok(())
}

#[test]
fn failed_replace_keeps_destination_and_cleans_temporary_file()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::create_dir(&path)?;
    fs::write(path.join("keep"), b"existing data")?;
    assert!(matches!(
        save(&path, &Preferences::default()),
        Err(Error::Io { .. })
    ));
    assert_eq!(fs::read(path.join("keep"))?, b"existing data");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn overrides_and_normalization_are_independent_of_io() -> Result<(), Box<dyn std::error::Error>> {
    let mut prefs: Preferences = toml::from_str("volume = nan\nservice_id = '12'\n")?;
    assert_eq!(prefs.volume, Volume::default());
    assert_eq!(Volume::from(-1.0).fraction(), 0.0);
    assert_eq!(Volume::from(120.0).fraction(), 1.0);
    assert!(Volume::from_fraction(f64::INFINITY).is_none());
    assert_eq!(prefs.service_id, "12");
    prefs.apply_overrides(Some("http://other:40772".into()), None);
    assert!(
        prefs.service_id.is_empty(),
        "saved channel belongs to old server"
    );
    prefs.apply_overrides(None, Some("14".into()));
    assert_eq!(prefs.service_id, "14");
    let mut session = Loaded::transient(prefs).activate(None, None);
    session.change(Change::Volume(Volume::from(30.0)));
    session.flush()?;
    assert!(matches!(session.persistence, Persistence::Transient));
    Ok(())
}

#[test]
fn comment_presentation_bounds_survive_invalid_persisted_values()
-> Result<(), Box<dyn std::error::Error>> {
    let prefs: Preferences =
        toml::from_str("comment_font_size = 500.0\ncomment_opacity = nan\ncomment_speed = -1.0")?;
    assert_eq!(f64::from(prefs.comment_font_size), 72.0);
    assert_eq!(f64::from(prefs.comment_opacity), 1.0);
    assert_eq!(f64::from(prefs.comment_speed), 0.5);
    assert!(CommentFontSize::checked(f64::NAN).is_none());
    assert!(CommentOpacity::checked(f64::INFINITY).is_none());
    assert!(CommentSpeed::checked(f64::NEG_INFINITY).is_none());
    let saved = toml::to_string(&prefs)?;
    assert_eq!(toml::from_str::<Preferences>(&saved)?, prefs);
    Ok(())
}

#[test]
fn language_codes_follow_main_and_unknown_ui_requests_are_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let prefs: Preferences = toml::from_str("")?;
    assert_eq!(prefs.language, Language::System);
    for (code, expected) in [
        ("ja", Language::Japanese),
        ("en", Language::English),
        ("system", Language::System),
        ("unsupported", Language::English),
    ] {
        let prefs: Preferences = toml::from_str(&format!("language = {code:?}"))?;
        assert_eq!(prefs.language, expected);
        let saved = toml::to_string(&prefs)?;
        assert_eq!(toml::from_str::<Preferences>(&saved)?.language, expected);
    }
    assert!(Language::parse("unsupported").is_none());
    Ok(())
}

/// Manual filesystem measurement; no display, audio, or user settings are used.
#[test]
#[ignore = "manual latency measurement; requires SETTINGS_BENCH_DIR"]
fn measure_explicit_save_latency() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::Instant;
    let base = std::env::var_os("SETTINGS_BENCH_DIR")
        .ok_or("set SETTINGS_BENCH_DIR to a scratch directory")?;
    let directory = tempfile::tempdir_in(base)?;
    for extra_bytes in [0, 60 * 1024] {
        let path = directory
            .path()
            .join(format!("settings-{extra_bytes}.toml"));
        let mut session = open(path.clone())?;
        if extra_bytes > 0 {
            session.preferences.extra.insert(
                "benchmark_payload".into(),
                toml::Value::String("x".repeat(extra_bytes)),
            );
        }
        let mut saves = Vec::with_capacity(100);
        let mut unchanged = Vec::with_capacity(100);
        for index in 0..100 {
            session.change(Change::Service(index.to_string()));
            let start = Instant::now();
            assert_eq!(session.flush()?, SaveStatus::Saved);
            saves.push(start.elapsed());
            let start = Instant::now();
            assert_eq!(session.flush()?, SaveStatus::Unchanged);
            unchanged.push(start.elapsed());
        }
        assert_eq!(open(path.clone())?.preferences().service_id, "99");
        saves.sort_unstable();
        unchanged.sort_unstable();
        println!(
            "settings_bytes={} samples=100 save_us_p50={} save_us_p95={} save_us_max={} unchanged_us_p95={} unchanged_us_max={}",
            fs::metadata(path)?.len(),
            saves[49].as_micros(),
            saves[94].as_micros(),
            saves[99].as_micros(),
            unchanged[94].as_micros(),
            unchanged[99].as_micros()
        );
    }
    Ok(())
}

#[test]
fn comment_send_shortcut_defaults_and_persists() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "comments_enabled = true\n")?;
    let mut session = open(path.clone())?;
    assert!(!session.preferences().comment_send_on_enter);
    for enabled in [true, false] {
        session.change(Change::CommentSendOnEnter(enabled));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        assert_eq!(
            open(path.clone())?.preferences().comment_send_on_enter,
            enabled
        );
    }
    Ok(())
}

#[test]
fn comment_shadow_and_large_font_survive_settings_reload() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    // Existing settings acquire the default shadow without changing their size.
    fs::write(&path, "comment_font_size = 36.0\n")?;
    let mut session = open(path.clone())?;
    assert!(session.preferences().comment_shadow_enabled);
    assert_eq!(f64::from(session.preferences().comment_font_size), 36.0);
    for (shadow, size) in [(false, 72.0), (true, 60.0), (false, 14.0)] {
        session.change(Change::CommentShadow(shadow));
        let preferences = session.preferences();
        session.change(Change::Danmaku {
            enabled: preferences.danmaku_enabled,
            size: CommentFontSize::checked(size).unwrap(),
            opacity: preferences.comment_opacity,
            speed: preferences.comment_speed,
        });
        assert_eq!(session.flush()?, SaveStatus::Saved);
        session = open(path.clone())?;
        assert_eq!(session.preferences().comment_shadow_enabled, shadow);
        assert_eq!(f64::from(session.preferences().comment_font_size), size);
    }
    Ok(())
}

fn open(path: std::path::PathBuf) -> Result<Session, Error> {
    Loaded::open(path).map(|loaded| loaded.activate(None, None))
}

#[test]
fn screenshot_format_defaults_and_selections_survive_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let temporary = tempfile::tempdir()?;
    let path = temporary.path().join("settings.toml");
    fs::write(&path, "autoplay = true\n")?;
    let mut session = open(path.clone())?;
    assert_eq!(
        session.preferences().screenshot_format,
        ScreenshotFormat::Png
    );
    for format in [
        ScreenshotFormat::Jpg,
        ScreenshotFormat::Webp,
        ScreenshotFormat::Png,
    ] {
        session.change(Change::ScreenshotFormat(format));
        session.flush()?;
        assert_eq!(open(path.clone())?.preferences().screenshot_format, format);
        assert!(open(path.clone())?.preferences().autoplay);
    }
    assert!(ScreenshotFormat::from_key("gif").is_none());
    assert!(toml::from_str::<Preferences>("screenshot_format = 'gif'").is_err());
    Ok(())
}

#[test]
fn screenshot_parameters_round_trip_without_losing_other_formats()
-> Result<(), Box<dyn std::error::Error>> {
    let defaults: Preferences = toml::from_str("screenshot_format = \"png\"")?;
    assert_eq!(defaults.screenshot_options, ScreenshotOptions::default());
    let preferences = Preferences {
        screenshot_format: ScreenshotFormat::Webp,
        screenshot_options: ScreenshotOptions {
            png_compression: 0.try_into()?,
            jpg_quality: 73.try_into()?,
            webp_quality: 99.try_into()?,
            webp_mode: WebpMode::Lossless,
        },
        ..Default::default()
    };
    let text = toml::to_string(&preferences)?;
    assert_eq!(toml::from_str::<Preferences>(&text)?, preferences);
    for invalid in [
        "png_compression = 10",
        "jpg_quality = 0",
        "webp_quality = 100",
        "webp_mode = 'other'",
    ] {
        assert!(
            toml::from_str::<Preferences>(&format!("[screenshot_options]\n{invalid}")).is_err()
        );
    }
    Ok(())
}

#[test]
fn comment_density_defaults_and_choice_survive_restart() -> Result<(), Box<dyn std::error::Error>> {
    use viewer_comments::danmaku::DensityMode;
    for input in ["danmaku_enabled = true", "comment_density = 'unknown'"] {
        assert_eq!(
            toml::from_str::<Preferences>(input)?.comment_density,
            DensityMode::Normal
        );
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    for density in [DensityMode::All, DensityMode::Normal] {
        session.change(Change::CommentDensity(density));
        session.flush()?;
        assert_eq!(open(path.clone())?.preferences().comment_density, density);
    }
    Ok(())
}

#[test]
fn comment_modes_roundtrip_and_old_preferences_keep_normal_defaults() {
    use viewer_comments::danmaku::{DisplayMode, Presentation};
    let mut prefs: Preferences = toml::from_str("danmaku_enabled = true").unwrap();
    assert_eq!(prefs.comment_presentation, Presentation::default());
    prefs.comment_presentation = Presentation::new(DisplayMode::Pop);
    let saved = toml::to_string(&prefs).unwrap();
    assert_eq!(
        toml::from_str::<Preferences>(&saved)
            .unwrap()
            .comment_presentation,
        prefs.comment_presentation
    );
    let old = toml::from_str::<Preferences>(
        "[comment_presentation]\ndisplay = 'unknown'\nplacement = 'collision'",
    )
    .unwrap();
    assert_eq!(old.comment_presentation.display(), DisplayMode::Scroll);
    let previous = toml::from_str::<Preferences>(
        "[comment_presentation]
display = 'pop'
placement = 'random'",
    )
    .unwrap();
    assert_eq!(previous.comment_presentation.display(), DisplayMode::Pop);
    assert!(!toml::to_string(&previous).unwrap().contains("placement ="));
}

#[test]
fn comment_cache_budget_is_validated_and_persisted() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    assert_eq!(
        session.preferences().comment_cache_limit_mib.bytes(),
        viewer_comments::cache::DEFAULT_CACHE_BYTES
    );
    for invalid in [-1, 0, 63, 65537] {
        assert!(CommentCacheLimit::checked(invalid).is_none());
    }
    session.change(Change::CommentCacheLimit(
        CommentCacheLimit::checked(2048).unwrap(),
    ));
    session.flush()?;
    assert_eq!(
        open(path)?.preferences().comment_cache_limit_mib.mib(),
        2048
    );
    assert_eq!(
        toml::from_str::<Preferences>("comment_cache_limit_mib = 0")?
            .comment_cache_limit_mib
            .mib(),
        64
    );
    Ok(())
}

#[test]
fn subtitle_outline_migrates_disabled_and_survives_reopening()
-> Result<(), Box<dyn std::error::Error>> {
    let old: Preferences = toml::from_str("subtitles_enabled = true")?;
    assert!(old.show_subtitles);
    assert!(!old.subtitle_force_outline);
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    let mut session = open(path.clone())?;
    for enabled in [true, false] {
        session.change(Change::SubtitleForceOutline(enabled));
        session.flush()?;
        assert_eq!(
            open(path.clone())?.preferences().subtitle_force_outline,
            enabled
        );
    }
    Ok(())
}

#[test]
fn recording_reservations_default_off_and_restore_explicit_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(&path, "future_setting = 'keep'\n")?;
    let mut session = open(path.clone())?;
    assert!(!Preferences::default().recording_reservations_enabled);
    assert!(!session.preferences().recording_reservations_enabled);
    for enabled in [true, false] {
        session.change(Change::RecordingReservationsEnabled(enabled));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(
            restored.preferences().recording_reservations_enabled,
            enabled
        );
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn reservation_encode_choices_round_trip_without_requiring_a_connected_server()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    fs::write(
        &path,
        "future_setting = 'keep'\nrecording_delete_original = true\n",
    )?;
    let mut session = open(path.clone())?;
    assert!(session.preferences().recording_encode_mode.is_empty());
    assert!(
        !session
            .preferences()
            .extra
            .contains_key("recording_delete_original")
    );
    for mode in ["高画質", ""] {
        session.change(Change::RecordingEncode(mode.into()));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert_eq!(restored.preferences().recording_encode_mode, mode);
        assert!(!fs::read_to_string(&path)?.contains("recording_delete_original"));
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    let mut transient = Loaded::transient(Preferences::default()).activate(None, None);
    transient.change(Change::RecordingEncode("temporary".into()));
    assert_eq!(transient.flush()?, SaveStatus::Transient);
    assert!(open(path)?.preferences().recording_encode_mode.is_empty());
    Ok(())
}

#[test]
fn retired_navigation_settings_load_and_are_dropped_on_save_without_erasing_future_keys()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    for enabled in [true, false] {
        fs::write(
            &path,
            format!(
                "screen_navigation_enabled = {enabled}\nautoplay = true\nfuture_setting = 'keep'\n"
            ),
        )?;
        let mut session = open(path.clone())?;
        assert!(
            !session
                .preferences()
                .extra
                .contains_key("screen_navigation_enabled")
        );
        assert!(session.preferences().autoplay);
        session.change(Change::Autoplay(false));
        assert_eq!(session.flush()?, SaveStatus::Saved);
        let restored = open(path.clone())?;
        assert!(!restored.preferences().autoplay);
        assert!(!fs::read_to_string(&path)?.contains("screen_navigation_enabled"));
        assert_eq!(
            restored.preferences().extra["future_setting"].as_str(),
            Some("keep")
        );
    }
    Ok(())
}

#[test]
fn sleep_inhibition_defaults_on_and_round_trips_without_changing_transient_settings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.toml");
    let mut session = Loaded::open(path.clone()).unwrap().activate(None, None);
    assert!(session.preferences().sleep_inhibit_enabled);
    session.change(Change::SleepInhibit(false));
    session.flush().unwrap();
    let loaded = Loaded::open(path.clone()).unwrap();
    assert!(!loaded.preferences().sleep_inhibit_enabled);
    let original = std::fs::read(&path).unwrap();
    let mut transient = Loaded::transient(Preferences::default()).activate(None, None);
    transient.change(Change::SleepInhibit(false));
    transient.flush().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(
        toml::from_str::<Preferences>("autoplay = true")
            .unwrap()
            .sleep_inhibit_enabled
    );
}

#[test]
fn hdmi_cec_defaults_off_roundtrips_and_transient_sessions_preserve_saved_choices()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.toml");
    fs::write(&path, "autoplay = true\nfuture_setting = 'keep'\n")?;
    let mut session = open(path.clone())?;
    assert!(!session.preferences().hdmi_cec_enabled);
    assert!(session.preferences().hdmi_cec_device.is_empty());
    session.change(Change::HdmiCecEnabled(true));
    session.change(Change::HdmiCecDevice("/dev/cec2".into()));
    session.flush()?;
    let restored = open(path.clone())?;
    assert!(restored.preferences().hdmi_cec_enabled);
    assert_eq!(restored.preferences().hdmi_cec_device, "/dev/cec2");
    assert!(restored.preferences().autoplay);
    assert_eq!(
        restored.preferences().extra["future_setting"].as_str(),
        Some("keep")
    );
    let mut transient = Loaded::transient(Preferences::default()).activate(None, None);
    transient.change(Change::HdmiCecEnabled(false));
    assert_eq!(transient.flush()?, SaveStatus::Transient);
    assert!(open(path)?.preferences().hdmi_cec_enabled);
    Ok(())
}
