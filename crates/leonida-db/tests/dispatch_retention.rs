use leonida_core::{PoliceLayoutConfig, PoliceVisualState};
use leonida_db::PoliceDispatchFsm;
use serde_json::{json, Value};

fn report(fsm: &mut PoliceDispatchFsm, effects: Value) {
    fsm.apply_annotation(&json!({"effects": effects}).to_string(), None, 0.0);
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.001, "{actual} vs {expected}");
}

fn pursuit(keep: bool) -> PoliceDispatchFsm {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        keep_intel_until_clear: keep,
        show_status_card: true,
        show_major_event_banner: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    let mut prior = 66.881;
    for (at, effect) in [
        (
            66.881,
            json!({"target":"location","values":{"place":"Pier","role":"incident_site"}}),
        ),
        (
            68.336,
            json!({"target":"wantedPhase","values":{"state":"reported"}}),
        ),
        (
            73.352,
            json!({"target":"appearance","values":{"subjectId":"suspect_single","attributes":{"build":{"description":"Medium"}}}}),
        ),
        (
            78.940,
            json!({"target":"clothing","values":{"subjectId":"unattributed","parts":{"top":{"description":"Shirt"},"headgear":{"description":"Cap"}}}}),
        ),
        (
            81.251,
            json!({"target":"threat","values":{"label":"Armed"}}),
        ),
        (
            82.938,
            json!({"target":"visual","values":{"state":"suspected"}}),
        ),
        (84.952, Value::Null),
        (
            110.489,
            json!({"target":"deployment","values":{"unit":"Alpha","stage":"on_scene","instanceScope":"named_unit"}}),
        ),
    ] {
        fsm.tick(at - prior);
        prior = at;
        if effect.is_null() {
            fsm.apply_annotation(r#"{"effects":[]}"#, Some("A"), 1.8);
            close(fsm.snapshot().report_age_sec, 2.014);
        } else {
            report(&mut fsm, json!([effect]));
        }
    }
    fsm
}

#[test]
fn quiet_pursuit_keeps_facts_after_the_last_unit_stops_pulsing() {
    let mut fsm = pursuit(true);
    assert!(fsm.snapshot().deployments[0].is_urgent);
    fsm.tick(130.505 - 110.489);
    let state = fsm.snapshot();
    assert!(state.visible && state.card_alpha > 0.0 && !state.caption_visible);
    assert_eq!(state.visual_headline, "Possible sighting");
    assert_eq!(state.location_text.as_deref(), Some("Incident Pier"));
    assert_eq!(state.suspects.len(), 1);
    assert_eq!(state.suspects[0].appearance, "Medium");
    assert_eq!(state.suspects[0].clothing.top.as_deref(), Some("Shirt"));
    assert_eq!(state.suspects[0].clothing.headgear.as_deref(), Some("Cap"));
    assert_eq!(state.threat_tags, ["Armed"]);
    close(state.report_age_sec, 20.016);
    close(state.visual_age_sec, 47.567);
    close(state.location_age_sec, 63.624);
    assert_eq!(state.deployments.len(), 1);
    let unit = &state.deployments[0];
    close(unit.age_sec, 20.016);
    assert!(!unit.is_urgent && unit.remaining_sec == 0.0);

    fsm.tick(3600.0);
    fsm.set_wanted_level(3);
    assert!(fsm.snapshot().card_alpha > 0.0);
    fsm.set_wanted_level(0);
    fsm.apply_annotation(r#"{"location":"Elsewhere"}"#, Some("B"), 2.0);
    assert!(!fsm.snapshot().visible && !fsm.snapshot().has_dispatch_facts());
    fsm.set_wanted_level(1);
    assert!(!fsm.snapshot().has_dispatch_facts());
}

#[test]
fn ambient_captions_are_opt_in_and_disabling_them_clears_the_current_line() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        caption_trigger: leonida_core::PoliceCaptionTrigger::Always,
        ..Default::default()
    });
    fsm.apply_annotation(r#"{"location":"Elsewhere"}"#, Some("B"), 2.0);
    assert!(fsm.snapshot().caption_visible && !fsm.snapshot().has_dispatch_facts());
    fsm.set_config(PoliceLayoutConfig::default());
    assert!(!fsm.snapshot().visible);
    fsm.set_wanted_level(1);
    assert!(fsm.snapshot().caption_source.is_empty());
}

#[test]
fn changing_banner_duration_respects_elapsed_time_and_never_revives_an_expired_banner() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_major_event_banner: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    report(
        &mut fsm,
        json!([{"target":"majorEvent","values":{"kind":"officer_down"}}]),
    );
    fsm.tick(2.0);
    assert!(fsm.snapshot().major_event.visible);
    for (duration, visible) in [(12.0, true), (1.5, false), (8.0, false)] {
        fsm.set_config(PoliceLayoutConfig {
            show_major_event_banner: true,
            major_event_duration_sec: duration,
            ..Default::default()
        });
        assert_eq!(fsm.snapshot().major_event.visible, visible);
    }
}

#[test]
fn timed_mode_and_hot_switch_still_expire_old_reports() {
    for keep in [false, true] {
        let mut fsm = pursuit(keep);
        fsm.tick(20.016);
        assert_eq!(fsm.snapshot().has_dispatch_facts(), keep);
        fsm.set_config(PoliceLayoutConfig {
            keep_intel_until_clear: false,
            show_status_card: true,
            show_major_event_banner: true,
            ..Default::default()
        });
        fsm.tick(0.1);
        assert!(!fsm.snapshot().visible);
    }
}

#[test]
fn ignored_updates_preserve_timestamps_and_real_clips_can_end_independently() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        show_major_event_banner: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    report(
        &mut fsm,
        json!([
            {"target":"location","values":{"role":"observed","place":"South Bridge"}},
            {"target":"visual","values":{"state":"lost"}},
            {"target":"tracker","values":{"state":"active"}},
            {"target":"mobility","values":{"mode":"car","colorKey":"red"}},
            {"target":"majorEvent","values":{"kind":"officer_down"}}
        ]),
    );
    fsm.tick(9.0);
    fsm.set_caption("A", 1.0);
    fsm.tick(0.5);
    fsm.set_caption("A", 1.0);
    fsm.tick(0.6);
    assert!(fsm.snapshot().caption_visible);
    fsm.clear_caption();
    report(
        &mut fsm,
        json!([
            {"target":"search","values":{"state":"searching"}},
            {"target":"wantedPhase","operation":"clear"},
            {"target":"location","values":{"role":"incident_site","place":"North Gate"}},
            {"target":"visual","values":{"state":"unknown"}},
            {"target":"tracker","values":{}},
            {"target":"mobility","qualifiers":{"time_scope":"historical"},"values":{"mode":"foot"}},
            {"target":"clothing","qualifiers":{"subject_scope":"bystander"},"values":{"parts":{"top":{"description":"Jacket"}}}},
            {"target":"unsupported","values":{"label":"?"}}
        ]),
    );
    let state = fsm.snapshot();
    assert!(state.visible && !state.major_event.visible && !state.caption_visible);
    assert!(state.caption_source.is_empty());
    assert_eq!(state.visual_state, PoliceVisualState::VisualLost);
    assert_eq!(state.location_text.as_deref(), Some("South Bridge"));
    assert_eq!(state.tracker_text.as_deref(), Some("Tracker active"));
    assert!(state.suspects.is_empty());
    for age in [
        state.report_age_sec,
        state.location_age_sec,
        state.mobility_age_sec,
        state.tracker_age_sec,
    ] {
        close(age, 10.1);
    }
}

#[test]
fn vehicle_details_accumulate_but_only_matching_trackers_survive_a_switch() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(4);
    report(
        &mut fsm,
        json!([
            {"target":"mobility","values":{"mode":"vehicle","colorKey":"red"}},
            {"target":"tracker","values":{"label":"Located","trackedObject":"vehicle"}}
        ]),
    );
    fsm.tick(2.0);
    report(
        &mut fsm,
        json!([{"target":"mobility","values":{"vehicleClass":"Sedan","mode":"car"}}]),
    );
    fsm.tick(50.0);
    let state = fsm.snapshot();
    assert_eq!(
        state.mobility_text.as_deref(),
        Some("Driving · Red · Sedan")
    );
    close(state.mobility_age_sec, 50.0);
    close(state.tracker_age_sec, 52.0);
    report(
        &mut fsm,
        json!([{"target":"mobility","operation":"replace","values":{"mode":"car","model":"Coupe"}}]),
    );
    let state = fsm.snapshot();
    assert_eq!(state.mobility_text.as_deref(), Some("Driving · Coupe"));
    assert!(state.tracker_text.is_none());
    let car = json!({"target":"mobility","operation":"replace","values":{"mode":"vehicle","colorKey":"white"}});
    let tracker =
        json!({"target":"tracker","values":{"state":"restored","trackedObject":"vehicle"}});
    for pair in [json!([tracker, car]), json!([car, tracker])] {
        report(&mut fsm, pair);
        assert_eq!(
            fsm.snapshot().tracker_text.as_deref(),
            Some("Tracker restored")
        );
    }
    report(
        &mut fsm,
        json!([{"target":"tracker","values":{"state":"active","trackedObject":"person"}}]),
    );
    report(
        &mut fsm,
        json!([{"target":"mobility","values":{"mode":"foot"}}]),
    );
    assert_eq!(fsm.snapshot().mobility_text.as_deref(), Some("On foot"));
    assert!(fsm.snapshot().tracker_text.is_some());
    report(
        &mut fsm,
        json!([{"target":"clear","operation":"clear","values":{"scope":["vehicle","tracker"]}}]),
    );
    assert_eq!(fsm.snapshot().mobility_text.as_deref(), Some("On foot"));
    assert!(fsm.snapshot().tracker_text.is_none());
}

#[test]
fn a_new_unit_confirmation_renews_the_full_highlight_and_a_plan_cannot_replace_it() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(4);
    let arrived = json!([{"target":"deployment","values":{"unit":"Alpha","stage":"on_scene"}}]);
    report(&mut fsm, arrived.clone());
    fsm.tick(19.0);
    report(&mut fsm, arrived);
    close(fsm.snapshot().deployments[0].remaining_sec, 20.0);
    fsm.tick(12.0);
    report(
        &mut fsm,
        json!([
            {"target":"deployment","values":{"unit":"Alpha","stage":"ordered"}},
            {"target":"deployment","values":{"unit":"Alpha","stage":"unavailable","instanceScope":"single_unspecified"}},
            {"target":"deployment","values":{"unit":"Alpha","stage":"reported"}}
        ]),
    );
    let s = fsm.snapshot();
    assert_eq!(s.deployments.len(), 1);
    assert_eq!(s.deployments[0].stage_label, "On scene");
    close(s.report_age_sec, 12.0);
    close(s.deployments[0].remaining_sec, 8.0);
    report(
        &mut fsm,
        json!([{"target":"deployment","values":{"unit":"Alpha","stage":"withdrawn"}}]),
    );
    assert!(!fsm.snapshot().visible);
}

#[test]
fn standalone_unit_locations_can_advance_without_displacing_a_suspect_location() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    let destination = |place: &str| json!([{"target":"location","values":{"role":"police_destination","place":place}}]);
    report(&mut fsm, destination("North Bridge"));
    fsm.tick(3.0);
    report(&mut fsm, destination("South Bridge"));
    let s = fsm.snapshot();
    assert_eq!(
        s.location_text.as_deref(),
        Some("Responding to South Bridge")
    );
    close(s.location_age_sec, 0.0);
    report(
        &mut fsm,
        json!([{"target":"location","values":{"role":"observed","place":"Pier"}}]),
    );
    fsm.tick(90.0);
    report(&mut fsm, destination("North Bridge"));
    assert_eq!(fsm.snapshot().location_text.as_deref(), Some("Pier"));
}

#[test]
fn transport_changes_and_all_mobility_retractions_end_the_previous_vehicle_signal() {
    for change in [
        json!({"target":"mobility","values":{"mode":"motorcycle"}}),
        json!({"target":"mobility","operation":"clear"}),
        json!({"target":"clear","operation":"clear","values":{"scope":"mobility"}}),
        json!({"target":"clear","operation":"clear","values":{"scope":"suspect_vehicle"}}),
    ] {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            show_status_card: true,
            ..Default::default()
        });
        fsm.set_wanted_level(2);
        report(
            &mut fsm,
            json!([
                {"target":"mobility","values":{"mode":"car","model":"Alpha"}},
                {"target":"tracker","values":{"state":"active","trackedObject":"vehicle"}}
            ]),
        );
        report(&mut fsm, json!([change]));
        let state = fsm.snapshot();
        assert!(state.tracker_text.is_none(), "{change}");
        assert!(!state
            .mobility_text
            .as_deref()
            .is_some_and(|s| s.contains("Alpha")));
    }
}

#[test]
fn implicit_identity_retraction_requires_a_unique_subject() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    let person = |id: &str, name: &str| json!({"target":"appearance","values":{"subjectId":id,"name":name,"identityConfirmed":true}});
    let retract = json!([{"target":"clear","op":"clear","values":{"scope":"appearance.name"}}]);
    report(&mut fsm, json!([person("suspect_a", "Alpha")]));
    report(&mut fsm, retract.clone());
    assert!(fsm.snapshot().suspects.is_empty());
    report(
        &mut fsm,
        json!([person("suspect_a", "Alpha"), person("suspect_b", "Bravo")]),
    );
    report(&mut fsm, retract);
    assert_eq!(fsm.snapshot().suspects.len(), 2);
    report(
        &mut fsm,
        json!([{"target":"clear","op":"clear","values":{"subjectId":"suspect_b","scope":"appearance.identityConfirmed"}}]),
    );
    assert_eq!(fsm.snapshot().suspects.len(), 1);
    assert_eq!(fsm.snapshot().suspects[0].appearance, "Alpha");
}

#[test]
fn vehicle_attributes_neither_cross_subjects_nor_gain_certainty_from_a_generic_report() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    report(
        &mut fsm,
        json!([
            {"target":"mobility","values":{"subjectId":"suspect_a","mode":"car","colorKey":"red","model":"Alpha"}},
            {"target":"tracker","values":{"state":"active","trackedObject":"vehicle"}},
            {"target":"mobility","values":{"subjectId":"suspect_b","mode":"car","model":"Bravo"}}
        ]),
    );
    let s = fsm.snapshot();
    assert_eq!(s.mobility_text.as_deref(), Some("Driving · Bravo"));
    assert!(s.tracker_text.is_none());
    fsm.clear();
    report(
        &mut fsm,
        json!([{"target":"mobility","values":{"mode":"car","colorKey":"red","model":"Alpha"},"qualifiers":{"certainty":"possible"}}]),
    );
    assert_eq!(
        fsm.snapshot().mobility_text.as_deref(),
        Some("Possible Driving · Red · Alpha")
    );
    report(
        &mut fsm,
        json!([{"target":"mobility","values":{"mode":"car"}}]),
    );
    assert_eq!(fsm.snapshot().mobility_text.as_deref(), Some("Driving"));
}

#[test]
fn current_candidates_can_replace_stale_facts_and_history_cannot_make_them_fresh() {
    for state in ["visual", "lost"] {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            fact_expire_sec: 5.0,
            show_status_card: true,
            ..Default::default()
        });
        fsm.set_wanted_level(2);
        report(
            &mut fsm,
            json!([
                {"target":"visual","values":{"state":state}},
                {"target":"location","values":{"role":"observed","place":"North Bridge"}},
                {"target":"mobility","values":{"mode":"car","colorKey":"red"}}
            ]),
        );
        let candidate = json!([
            {"target":"visual","values":{"state":"suspected"},"qualifiers":{"certainty":"possible","time_scope":"current"}},
            {"target":"location","values":{"role":"possible_sighting","place":"South Bridge"},"qualifiers":{"certainty":"possible","time_scope":"current"}},
            {"target":"mobility","values":{"mode":"car","model":"Bravo"},"qualifiers":{"certainty":"possible","time_scope":"current"}}
        ]);
        fsm.tick(4.0);
        report(&mut fsm, candidate.clone());
        close(fsm.snapshot().report_age_sec, 4.0);
        fsm.tick(1.0);
        report(
            &mut fsm,
            json!([
                {"target":"visual","values":{"state":"visual"},"qualifiers":{"time_scope":"historical"}},
                {"target":"location","values":{"place":"Riverbank"},"qualifiers":{"time_scope":"historical"}},
                {"target":"mobility","values":{"mode":"foot"},"qualifiers":{"time_scope":"historical"}}
            ]),
        );
        let s = fsm.snapshot();
        assert_eq!(s.location_text.as_deref(), Some("North Bridge"));
        assert_eq!(s.mobility_text.as_deref(), Some("Driving · Red"));
        close(s.visual_age_sec, 5.0);
        close(s.report_age_sec, 5.0);
        report(&mut fsm, candidate);
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::Searching);
        assert_eq!(s.visual_headline, "Possible sighting");
        assert_eq!(
            s.location_text.as_deref(),
            Some("Possible sighting South Bridge")
        );
        assert_eq!(s.mobility_text.as_deref(), Some("Possible Driving · Bravo"));
        close(s.report_age_sec, 0.0);
        report(
            &mut fsm,
            json!([{"target":"clear","op":"clear","values":{"scope":["visual.candidate_match","mobility.candidate_vehicle_match"]}}]),
        );
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::None);
        assert!(s.mobility_text.is_none());
    }
}

#[test]
fn assignments_obey_location_qualifiers_and_missing_units_do_not_imply_a_general_withdrawal() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    let sent = json!({"target":"deployment","values":{"unit":"Alpha","stage":"dispatched"}});
    for place in [
        json!({"target":"location","op":"clear","values":{"role":"police_destination","place":"North Bridge"}}),
        json!({"target":"location","qualifiers":{"time_scope":"historical"},"values":{"role":"police_destination","place":"South Bridge"}}),
        json!({"target":"location","qualifiers":{"time_scope":"future"},"values":{"role":"police_destination","place":"Pier"}}),
    ] {
        report(&mut fsm, json!([sent, place]));
        assert!(fsm.snapshot().deployments[0].direction.is_none(), "{place}");
    }
    report(
        &mut fsm,
        json!([{"target":"clear","op":"clear","values":{"scope":"deployment"}}]),
    );
    report(
        &mut fsm,
        json!([{"target":"deployment","op":"clear","values":{}}]),
    );
    assert_eq!(fsm.snapshot().deployments.len(), 1);
    report(
        &mut fsm,
        json!([{"target":"deployment","op":"clear","values":{"all":true}}]),
    );
    assert!(fsm.snapshot().deployments.is_empty());
    report(
        &mut fsm,
        json!([
            {"target":"deployment","qualifiers":{"time_scope":"future"},"values":{"unit":"Bravo","stage":"ordered"}},
            {"target":"location","qualifiers":{"time_scope":"future"},"values":{"role":"police_destination","place":"Pier"}}
        ]),
    );
    let planned = fsm.snapshot();
    assert_eq!(planned.deployments[0].direction.as_deref(), Some("Pier"));
    assert!(planned.location_text.is_none());
}

#[test]
fn a_route_refines_a_suspect_location_without_redating_or_borrowing_a_dispatch_site() {
    let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
        show_status_card: true,
        ..Default::default()
    });
    fsm.set_wanted_level(2);
    report(
        &mut fsm,
        json!([{"target":"location","values":{"role":"last_seen","place":"South Bridge","direction":"north"}}]),
    );
    let route = |direction: &str| json!([{"target":"location","values":{"role":"route","direction":direction}}]);
    fsm.tick(50.0);
    report(&mut fsm, route("east"));
    let s = fsm.snapshot();
    assert_eq!(
        s.location_text.as_deref(),
        Some("Last seen South Bridge · Eastbound")
    );
    close(s.location_age_sec, 50.0);
    close(s.report_age_sec, 0.0);
    fsm.tick(1.0);
    report(&mut fsm, route("west"));
    let s = fsm.snapshot();
    assert_eq!(
        s.location_text.as_deref(),
        Some("Last seen South Bridge · Westbound")
    );
    close(s.location_age_sec, 51.0);
    for role in ["incident_site", "police_destination"] {
        fsm.clear();
        report(
            &mut fsm,
            json!([{"target":"location","values":{"role":role,"place":"North Bridge"}}]),
        );
        report(&mut fsm, route("east"));
        assert_eq!(fsm.snapshot().location_text.as_deref(), Some("Eastbound"));
    }
}
