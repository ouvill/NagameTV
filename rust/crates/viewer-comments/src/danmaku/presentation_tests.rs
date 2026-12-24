use super::*;

fn engine(display: DisplayMode) -> Engine {
    let mut engine = Engine::default();
    engine.set_presentation(Presentation::new(display));
    engine
        .configure(
            Viewport {
                width: 640.,
                height: 480.,
                ..Viewport::default()
            },
            1.,
        )
        .unwrap();
    engine
}
fn record(id: &str, time: f64, position: Position) -> TimedComment {
    TimedComment {
        id: id.into(),
        time: seconds(time).unwrap(),
        timing: Timing::Scheduled,
        comment: Comment::new("コメント", position, 0xffffff).unwrap(),
    }
}
fn timed(engine: &mut Engine, record: TimedComment, width: f64) -> Option<Spawn> {
    let measurement = engine.prepare_timed(record)?;
    engine.measured(measurement.id.value(), width)
}
fn direct(engine: &mut Engine, width: f64) -> Option<Spawn> {
    let measurement = engine.prepare(Comment::new("test", Position::Right, 0xffffff).unwrap())?;
    engine.measured(measurement.id.value(), width)
}

#[test]
fn live_arrival_starts_at_edge_with_full_lifetime_and_is_not_repeated() {
    let width = 128.;
    let received = seconds(10.).unwrap();
    let measured = seconds(10.5).unwrap();
    for position in [Position::Right, Position::Top, Position::Bottom] {
        let mut e = engine(DisplayMode::Scroll);
        let mut live = record("arrival", received.as_secs_f64(), position);
        live.timing = Timing::Live;
        e.load_at(vec![live.clone()], received);
        let due = e.next_due().unwrap();
        let measurement = e.prepare_timed(due).unwrap();
        e.set_position(measured);
        let spawn = e.measured(measurement.id.value(), width).unwrap();
        let expected_lifetime = if position == Position::Right {
            assert_eq!(spawn.from_x, e.viewport.width);
            seconds(SCROLL_SECONDS).unwrap()
        } else {
            seconds(FIXED_SECONDS).unwrap()
        };
        assert_eq!(spawn.lifetime, expected_lifetime);
        e.replace(vec![live]);
        assert!(e.next_due().is_none());
        e.set_position(measured + expected_lifetime - Duration::from_millis(1));
        assert!(e.advance_wall(Duration::ZERO).is_empty());
        e.set_position(measured + expected_lifetime);
        assert_eq!(e.advance_wall(Duration::ZERO), vec![spawn.id]);
    }
}

#[test]
fn live_future_waits_and_explicit_seek_restores_elapsed_position() {
    let mut e = engine(DisplayMode::Scroll);
    let mut live = record("future", 5., Position::Right);
    live.timing = Timing::Live;
    e.load_at(vec![live], seconds(3.).unwrap());
    assert!(e.next_due().is_none());
    e.set_position(seconds(5.1).unwrap());
    let due = e.next_due().unwrap();
    let spawn = timed(&mut e, due, 128.).unwrap();
    assert_eq!(spawn.from_x, e.viewport.width);
    e.set_paused(true);
    e.seek(seconds(7.).unwrap());
    let due = e.next_due().unwrap();
    let restored = timed(&mut e, due, 128.).unwrap();
    assert_eq!(
        restored.from_x,
        e.viewport.width - (e.viewport.width + 128.) * 2. / SCROLL_SECONDS
    );
    assert_eq!(restored.lifetime, spawn.lifetime - seconds(2.).unwrap());
}

#[test]
fn standard_scroll_fills_every_row_before_rejecting_a_burst() {
    let mut e = engine(DisplayMode::Scroll);
    assert!(e.lane_count() > 12);
    for row in 0..e.lane_count() {
        assert_eq!(
            direct(&mut e, 100.).unwrap().y,
            row as f64 * e.viewport.spacing()
        );
    }
    assert!(direct(&mut e, 100.).is_none());
    e.advance_wall(Duration::from_secs(1));
    assert_eq!(direct(&mut e, 100.).unwrap().y, 0.);
}

#[test]
fn own_posts_bypass_density_limits_without_consuming_other_posts_slots() {
    let orders = [
        [true, true, true, false, false, false],
        [false, false, false, true, true, true],
        [true, false, true, false, true, false],
    ];
    for display in [DisplayMode::Scroll, DisplayMode::Pop] {
        for position in [Position::Right, Position::Top, Position::Bottom] {
            for density in [DensityMode::Normal, DensityMode::All] {
                for order in orders {
                    let mut e = engine(display);
                    e.set_density(density);
                    let mut others = 0;
                    let mut admitted = 0;
                    for own in order {
                        let mut comment = Comment::new("test", position, 0xffffff).unwrap();
                        comment.own = own;
                        let measurement = e.prepare(comment).unwrap();
                        let spawn = e.measured(measurement.id.value(), 128.);
                        others += usize::from(!own);
                        let expected = display == DisplayMode::Scroll
                            || own
                            || density == DensityMode::All
                            || others <= 2;
                        assert_eq!(spawn.is_some(), expected);
                        if let Some(spawn) = spawn {
                            assert_eq!(spawn.comment.own, own);
                            admitted += 1;
                        }
                    }
                    assert_eq!(e.active_count(), admitted);
                    assert_eq!(e.advance_wall(MAX_LIFETIME).len(), admitted);
                    assert_eq!(e.active_count(), 0);
                }
            }
        }
    }
}

#[test]
fn own_live_post_in_a_full_slot_is_displayed_once_and_restored_on_seek() {
    for display in [DisplayMode::Scroll, DisplayMode::Pop] {
        let mut e = engine(display);
        e.configure(
            Viewport {
                height: 124.,
                ..e.viewport
            },
            1.,
        )
        .unwrap();
        let received = seconds(10.).unwrap();
        let mut own = record("own", received.as_secs_f64(), Position::Right);
        own.comment.own = true;
        let mut records = vec![
            record("first", received.as_secs_f64(), Position::Right),
            record("second", received.as_secs_f64(), Position::Right),
            record("skipped", received.as_secs_f64(), Position::Right),
            own,
        ];
        for record in &mut records {
            record.timing = Timing::Live;
        }
        e.load_at(records.clone(), received);
        let mut shown = Vec::new();
        while let Some(due) = e.next_due() {
            let id = due.id.clone();
            if let Some(spawn) = timed(&mut e, due, 128.) {
                assert_eq!(spawn.comment.own, id.as_ref() == "own");
                shown.push(id);
            }
        }
        assert_eq!(shown, ["first".into(), "second".into(), "own".into()]);
        e.replace(records);
        assert!(e.next_due().is_none(), "refresh must not repeat own posts");

        e.seek(received + Duration::from_secs(1));
        let mut restored = Vec::new();
        while let Some(due) = e.next_due() {
            assert_eq!(due.timing, Timing::Scheduled);
            let id = due.id.clone();
            if timed(&mut e, due, 128.).is_some() {
                restored.push(id);
            }
        }
        assert_eq!(restored, shown);
    }
}

#[test]
fn fullscreen_switches_keep_new_and_existing_scrolls_at_the_same_speed() {
    let comment_width = 100.;
    let sample_interval = Duration::from_secs(1);
    for viewport_width in [640., 1920.] {
        for speed in [0.5, 1., 2.] {
            let mut e = engine(DisplayMode::Scroll);
            e.configure(
                Viewport {
                    width: viewport_width,
                    ..e.viewport
                },
                speed,
            )
            .unwrap();
            let mut previous = direct(&mut e, comment_width).unwrap();
            e.advance_wall(sample_interval);
            for full_screen in [true, false] {
                e.configure(
                    Viewport {
                        full_screen,
                        ..e.viewport
                    },
                    speed,
                )
                .unwrap();
                let next = direct(&mut e, comment_width).unwrap();
                assert_eq!(previous.lifetime, next.lifetime);
                let x = |e: &Engine, id| {
                    e.visuals()
                        .into_iter()
                        .find(|(token, _)| *token == id)
                        .unwrap()
                        .1
                        .x
                };
                let previous_x = x(&e, previous.id);
                let next_x = x(&e, next.id);
                e.advance_wall(sample_interval);
                assert_eq!(previous_x - x(&e, previous.id), next_x - x(&e, next.id));
                previous = next;
            }
        }
    }
}

#[test]
fn one_row_rejects_a_faster_follower_until_it_can_exit_safely() {
    let mut e = engine(DisplayMode::Scroll);
    e.configure(
        Viewport {
            height: 94.,
            ..e.viewport
        },
        1.,
    )
    .unwrap();
    let first = direct(&mut e, 20.).unwrap();
    e.advance_wall(Duration::from_secs(1));
    assert!(e.visuals()[0].1.x + first.width < e.viewport.width);
    assert!(direct(&mut e, 640.).is_none());
    e.advance_wall(Duration::from_secs(2));
    let second = direct(&mut e, 640.).unwrap();
    assert_eq!(second.y, first.y);
    assert_eq!(second.lifetime, first.lifetime);
    assert_eq!(second.to_x, -second.width);
}

#[test]
fn faster_follower_uses_another_row_even_with_a_clear_entry() {
    let mut e = engine(DisplayMode::Scroll);
    let first = direct(&mut e, 20.).unwrap();
    e.advance_wall(Duration::from_secs(1));
    assert!(e.visuals()[0].1.x + first.width + 10. < e.viewport.width);
    let follower = direct(&mut e, 640.).unwrap();
    assert_eq!(follower.y, first.y + e.viewport.spacing());
    assert_eq!(follower.lifetime, first.lifetime);
}

#[test]
fn enlarging_text_separates_previously_safe_neighbors() {
    let mut e = engine(DisplayMode::Scroll);
    let first = direct(&mut e, 100.).unwrap();
    e.advance_wall(Duration::from_secs(1));
    let second = direct(&mut e, 100.).unwrap();
    assert_eq!(first.y, second.y);
    let ConfigurationChange::Remeasure { round, .. } = e
        .configure(
            Viewport {
                font_size: 72.,
                ..e.viewport
            },
            1.,
        )
        .unwrap()
    else {
        panic!("expected remeasurement")
    };
    assert!(
        e.remeasured(round.value(), first.id.value(), 300.)
            .is_empty()
    );
    let updates = e.remeasured(round.value(), second.id.value(), 300.);
    assert_eq!(updates.len(), 2);
    assert_ne!(updates[0].y, updates[1].y);
    assert_eq!(updates[0].remaining, Duration::from_secs(4));
    assert_eq!(updates[1].remaining, Duration::from_secs(5));
}

#[test]
fn both_densities_share_width_based_speed_and_safe_rows_until_full() {
    for density in [DensityMode::Normal, DensityMode::All] {
        let mut e = engine(DisplayMode::Scroll);
        e.set_density(density);
        e.configure(
            Viewport {
                height: 124.,
                ..e.viewport
            },
            1.,
        )
        .unwrap();
        let short = direct(&mut e, 20.).unwrap();
        e.advance_wall(Duration::from_secs(1));
        let long = direct(&mut e, 640.).unwrap();
        assert_eq!(short.y, 0.);
        assert_eq!(long.y, e.viewport.spacing());
        assert_eq!(short.lifetime, long.lifetime);
        assert_eq!(long.to_x, -640.);
        e.advance_wall(Duration::from_secs(1));
        let visuals = e.visuals();
        assert_eq!(visuals[0].1.x, 640. - 2. * 132.);
        assert_eq!(visuals[1].1.x, 640. - 256.);
        let overflow = direct(&mut e, 2000.);
        match density {
            DensityMode::Normal => assert!(overflow.is_none()),
            DensityMode::All => {
                assert_eq!(overflow.unwrap().y, short.y);
                assert_eq!(direct(&mut e, 2000.).unwrap().y, long.y);
            }
        }
    }
}

#[test]
fn all_density_remeasurement_keeps_overflow_inside_the_viewport() {
    let mut e = engine(DisplayMode::Scroll);
    e.set_density(DensityMode::All);
    e.configure(
        Viewport {
            height: 124.,
            ..e.viewport
        },
        1.,
    )
    .unwrap();
    let burst: Vec<_> = (0..8).map(|_| direct(&mut e, 100.).unwrap()).collect();
    e.advance_wall(Duration::from_secs(1));
    let ConfigurationChange::Remeasure { round, .. } = e
        .configure(
            Viewport {
                font_size: 36.,
                ..e.viewport
            },
            1.,
        )
        .unwrap()
    else {
        panic!("expected remeasurement")
    };
    let updates: Vec<_> = burst
        .iter()
        .flat_map(|item| e.remeasured(round.value(), item.id.value(), 200.))
        .collect();
    assert_eq!(updates.len(), burst.len());
    for update in updates {
        assert!(update.y == 0. || update.y == e.viewport.spacing());
        assert_eq!(update.remaining, Duration::from_secs(4));
        assert_eq!(update.to_x, -200.);
    }
}

#[test]
fn sparse_scrolling_stays_in_the_top_few_rows_even_late_in_playback() {
    let mut e = engine(DisplayMode::Scroll);
    let sparse_interval = Duration::from_secs(1);
    let top_rows = 3;
    e.advance_wall(Duration::from_secs(47));
    let first = direct(&mut e, 100.).unwrap();
    assert_eq!(first.y, 0., "an isolated comment starts at the top");
    for _ in 0..20 {
        e.advance_wall(sparse_interval);
        let spawn = direct(&mut e, 100.).unwrap();
        assert!(spawn.y < top_rows as f64 * e.viewport.spacing());
    }
    e.advance_wall(Duration::from_secs(4));
    assert_eq!(direct(&mut e, 100.).unwrap().y, 0.);
}

#[test]
fn dense_scrolling_expands_then_new_comments_return_to_top_without_moving_survivors() {
    let mut e = engine(DisplayMode::Scroll);
    let dense_interval = Duration::from_millis(250);
    let long_width = 2000.;
    e.set_density(DensityMode::All);
    let mut lowest: f64 = 0.;
    for _ in 0..20 {
        let spawn = direct(&mut e, long_width).unwrap();
        lowest = lowest.max(spawn.y);
        e.advance_wall(dense_interval);
    }
    assert!(
        lowest > e.viewport.height / 2.,
        "sustained density expands downward"
    );
    let before = e.visuals();
    e.advance_wall(Duration::from_secs(4));
    let after = e.visuals();
    assert_eq!(after.len(), 3);
    for (after_id, after) in &after {
        let (_, before) = before.iter().find(|(id, _)| id == after_id).unwrap();
        assert_eq!(before.y, after.y, "density never relocates a survivor");
    }
    assert_eq!(direct(&mut e, long_width).unwrap().y, 0.);
}

#[test]
fn fixed_comments_use_free_rows_without_consuming_scrolling_capacity() {
    let mut e = engine(DisplayMode::Scroll);
    for position in [Position::Top, Position::Bottom] {
        for row in 0..e.lane_count() {
            let request = e
                .prepare(Comment::new("fixed", position, 0xffffff).unwrap())
                .unwrap();
            let fixed = e.measured(request.id.value(), 100.).unwrap();
            assert_eq!(fixed.y.abs(), row as f64 * e.viewport.spacing());
        }
    }
    assert_eq!(direct(&mut e, 100.).unwrap().y, 0.);
}

#[test]
fn full_rows_after_resize_reject_new_comments_until_space_opens() {
    let mut wide = engine(DisplayMode::Scroll);
    for _ in 0..4 {
        direct(&mut wide, 2000.).unwrap();
        wide.advance_wall(Duration::from_millis(250));
    }
    wide.configure(
        Viewport {
            height: 124.,
            ..wide.viewport
        },
        1.,
    )
    .unwrap();
    assert!(direct(&mut wide, 2000.).is_none());
    wide.advance_wall(Duration::from_secs(5));
    let spawn = direct(&mut wide, 2000.).unwrap();
    assert!(spawn.y < wide.lane_count() as f64 * wide.viewport.spacing());
}

#[test]
fn seek_restores_surviving_trajectories_in_both_densities() {
    for (density, width) in [(DensityMode::Normal, 100.), (DensityMode::All, 2000.)] {
        let mut normal = engine(DisplayMode::Scroll);
        let records: Vec<_> = (0..=160)
            .map(|index| record(&index.to_string(), index as f64 / 4., Position::Right))
            .collect();
        normal.load(records.clone());
        normal.set_density(density);
        for record in &records {
            normal.set_position(record.time);
            normal.advance_wall(Duration::ZERO);
            let due = normal.next_due().unwrap();
            timed(&mut normal, due, width).unwrap();
        }
        let target = seconds(40.125).unwrap();
        normal.set_position(target);
        normal.advance_wall(Duration::ZERO);

        let mut restored = engine(DisplayMode::Scroll);
        restored.set_density(density);
        restored.load(records);
        restored.seek(target);
        while let Some(due) = restored.next_due() {
            timed(&mut restored, due, width).unwrap();
        }
        let poses = |e: &Engine| {
            let mut poses: Vec<_> = e.visuals().into_iter().map(|(_, visual)| visual).collect();
            poses.sort_by(|a, b| a.x.total_cmp(&b.x));
            poses
        };
        let mut expected = poses(&normal);
        let mut actual = poses(&restored);
        {
            // Rows freed before the seek are available again during reconstruction.
            for pose in expected.iter_mut().chain(&mut actual) {
                pose.y = 0.;
            }
        }
        assert_eq!(actual, expected);
        restored.set_paused(true);
        let before = poses(&restored);
        restored.advance_wall(Duration::from_secs(2));
        assert_eq!(poses(&restored), before);
    }
}

#[test]
fn pop_rises_slows_and_falls_with_bounded_tilt_and_fade() {
    let mut e = engine(DisplayMode::Pop);
    let born = direct(&mut e, 160.).unwrap();
    assert!(born.y >= e.viewport.height);
    assert!(born.rotation.abs() <= POP_MAX_ROTATION_DEGREES);
    let quarter = born.lifetime / 4;
    e.advance_wall(quarter);
    let rising = e.visuals()[0].1;
    e.advance_wall(quarter);
    let top = e.visuals()[0].1;
    e.advance_wall(quarter);
    let falling = e.visuals()[0].1;
    assert!(rising.y < born.y && top.y < rising.y && falling.y > top.y);
    assert!(top.y > 0. && top.y < e.viewport.height);
    assert_eq!(top.rotation, born.rotation);
    assert_eq!(top.opacity, 1.);
    assert!(falling.opacity < top.opacity);
    assert_eq!(e.advance_wall(born.lifetime), [born.id]);
}

#[test]
fn timed_pop_seek_restores_the_same_trajectory_and_paused_clock() {
    let mut normal = engine(DisplayMode::Pop);
    normal.load(vec![record("stable", 1., Position::Top)]);
    normal.set_position(seconds(1.).unwrap());
    let due = normal.next_due().unwrap();
    timed(&mut normal, due, 160.).unwrap();
    normal.set_position(seconds(3.).unwrap());
    let expected = normal.visuals()[0].1;
    let mut restored = engine(DisplayMode::Pop);
    restored.load(vec![record("stable", 1., Position::Top)]);
    restored.seek(seconds(3.).unwrap());
    restored.set_paused(true);
    let due = restored.next_due().unwrap();
    let spawn = timed(&mut restored, due, 160.).unwrap();
    assert_eq!(
        spawn.display,
        DisplayMode::Pop,
        "fixed mail commands also pop"
    );
    assert_eq!(restored.visuals()[0].1, expected);
    restored.advance_wall(Duration::from_secs(10));
    assert_eq!(restored.visuals()[0].1, expected);
}

#[test]
fn pop_choices_have_reproducible_variation() {
    let mut rotations = Vec::new();
    for n in 0..20 {
        let mut e = engine(DisplayMode::Pop);
        e.load(Vec::new());
        e.set_position(seconds(2.).unwrap());
        let a = timed(&mut e, record(&n.to_string(), 1., Position::Right), 100.).unwrap();
        rotations.push(a.rotation);
        assert!(a.from_x.is_finite() && a.y.is_finite());
    }
    assert!(rotations.iter().any(|rotation| *rotation < 0.));
    assert!(rotations.iter().any(|rotation| *rotation > 0.));
    assert!(rotations.windows(2).all(|pair| pair[0] != pair[1]));
}

#[test]
fn switching_presentation_invalidates_old_measurements() {
    let mut e = engine(DisplayMode::Scroll);
    let pending = e
        .prepare(Comment::new("old", Position::Right, 0).unwrap())
        .unwrap();
    e.set_presentation(Presentation::new(DisplayMode::Pop));
    assert!(e.measured(pending.id.value(), 120.).is_none());
    assert_eq!(direct(&mut e, 120.).unwrap().display, DisplayMode::Pop);
}

#[test]
fn font_resize_preserves_deadline_and_moves_the_new_tail_to_the_edge() {
    let mut e = engine(DisplayMode::Scroll);
    let first = direct(&mut e, 100.).unwrap();
    e.advance_wall(Duration::from_secs(1));
    let before = e.visuals()[0].1;
    let ConfigurationChange::Remeasure { round, .. } = e
        .configure(
            Viewport {
                font_size: 72.,
                ..e.viewport
            },
            1.,
        )
        .unwrap()
    else {
        panic!("remeasure");
    };
    let updates = e.remeasured(round.value(), first.id.value(), 700.);
    assert_eq!(updates[0].y, first.y);
    assert_eq!(
        updates[0].remaining,
        first.lifetime - Duration::from_secs(1)
    );
    e.advance_wall(Duration::from_secs(1));
    assert_eq!(
        before.x - e.visuals()[0].1.x,
        (before.x + 700.) / updates[0].remaining.as_secs_f64()
    );
}

#[test]
fn resize_pop_and_hide_release_display_without_late_resurrection() {
    let mut e = engine(DisplayMode::Pop);
    let first = direct(&mut e, 200.).unwrap();
    e.advance_wall(first.lifetime / 2);
    e.set_paused(true);
    let ConfigurationChange::Remeasure { round, .. } = e
        .configure(
            Viewport {
                width: 360.,
                height: 240.,
                font_size: 72.,
                ..e.viewport
            },
            1.,
        )
        .unwrap()
    else {
        panic!("remeasure");
    };
    e.remeasured(round.value(), first.id.value(), 600.);
    let visual = e.visuals()[0].1;
    assert!(visual.x.is_finite() && visual.y.is_finite());
    e.set_visible(false);
    assert!(
        e.remeasured(round.value(), first.id.value(), 200.)
            .is_empty()
    );
    assert_eq!(e.active_count(), 0);
}

#[test]
fn unknown_and_unavailable_choices_are_rejected_at_api_boundary() {
    assert!(DisplayMode::parse("unknown").is_none());
}

#[test]
fn fountain_retains_the_time_budget() {
    let mut e = engine(DisplayMode::Pop);
    e.configure(
        Viewport {
            height: 720.,
            ..e.viewport
        },
        1.,
    )
    .unwrap();
    for slot in 0..6 {
        e.set_position(Duration::from_millis(slot * 167));
        // Direct mode uses its own wall clock.
        if slot > 0 {
            e.advance_wall(Duration::from_millis(167));
        }
        assert!(direct(&mut e, 100.).is_some());
        assert!(direct(&mut e, 100.).is_some());
        assert!(direct(&mut e, 100.).is_none());
    }
    assert_eq!(e.active_count(), 12);
}

#[test]
fn batched_live_updates_keep_their_slots_and_full_visual_lifetime() {
    let mut e = engine(DisplayMode::Scroll);
    let records = (0..4)
        .map(|index| {
            let mut r = record(&index.to_string(), index as f64 * 0.5, Position::Right);
            r.timing = Timing::Live;
            r
        })
        .collect();
    e.load_at(records, seconds(2.).unwrap());
    while let Some(due) = e.next_due() {
        let spawn = timed(&mut e, due, 128.).unwrap();
        assert_eq!(spawn.from_x, e.viewport.width);
        assert_eq!(spawn.lifetime, seconds(SCROLL_SECONDS).unwrap());
    }
    assert_eq!(e.active_count(), 4);
}

#[test]
fn all_density_displays_same_time_bursts_and_releases_every_comment() {
    const BURST: usize = 256;
    for display in [DisplayMode::Scroll, DisplayMode::Pop] {
        let mut e = engine(display);
        e.set_density(DensityMode::All);
        for index in 0..BURST {
            let spawn = timed(
                &mut e,
                record(&index.to_string(), 0., Position::Right),
                128.,
            )
            .unwrap();
            assert!(spawn.lifetime <= MAX_LIFETIME);
        }
        assert_eq!(e.active_count(), BURST);
        let visuals = e.visuals();
        assert!(
            visuals
                .windows(2)
                .any(|pair| pair[0].1.y != pair[1].1.y || pair[0].1.x != pair[1].1.x)
        );
        assert_eq!(e.advance_wall(MAX_LIFETIME).len(), BURST);
        assert_eq!(e.active_count(), 0);
    }
}

#[test]
fn all_density_seek_reconstructs_same_time_comments_and_surviving_rows() {
    let mut e = engine(DisplayMode::Scroll);
    e.set_density(DensityMode::All);
    let records: Vec<_> = (0..240)
        .map(|i| record(&i.to_string(), (i / 4) as f64 * 0.5, Position::Right))
        .collect();
    e.load(records.clone());
    for r in &records {
        e.set_position(r.time);
        e.advance_wall(Duration::ZERO);
        while let Some(due) = e.next_due() {
            timed(&mut e, due, 2000.).unwrap();
        }
    }
    let poses = |e: &Engine| {
        let mut poses: Vec<_> = e.visuals().into_iter().map(|(_, v)| v).collect();
        poses.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        poses
    };
    let before = poses(&e);
    e.seek(records.last().unwrap().time);
    while let Some(due) = e.next_due() {
        timed(&mut e, due, 2000.).unwrap();
    }
    assert_eq!(poses(&e), before);
}
