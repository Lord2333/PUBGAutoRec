use serde::{Deserialize, Serialize};

use crate::config::{AppConfig, EventWindow};
use crate::pubg_demo::{EventType, RawDemoEvent};

const OUT_OF_RANGE_TOLERANCE_SEC: f64 = 5.0;
const MIN_CLIP_DURATION_SEC: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedEvent {
    pub id: String,
    pub event_type: EventType,
    pub match_time_sec: f64,
    pub offset_in_clip_sec: f64,
    pub actor: String,
    pub target: String,
    pub self_inflicted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedClip {
    pub id: String,
    pub file: String,
    pub match_start_sec: f64,
    pub match_end_sec: f64,
    pub video_start_sec: f64,
    pub video_end_sec: f64,
    pub duration_sec: f64,
    pub trim_start_sec: f64,
    pub trim_end_sec: f64,
    pub events: Vec<PlannedEvent>,
}

#[derive(Debug, Clone)]
pub struct PlanInput<'a> {
    pub match_started_at_ms: i64,
    pub match_duration_sec: f64,
    pub recording_start_utc_ms: i64,
    pub video_duration_sec: Option<f64>,
    pub demo_events: &'a [RawDemoEvent],
    pub manual_marks_ms: &'a [i64],
    pub config: &'a AppConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanOutput {
    pub clips: Vec<PlannedClip>,
    pub out_of_range_events: usize,
}

struct ClusterWindow {
    events: Vec<RawDemoEvent>,
    match_start: f64,
    match_end: f64,
}

fn event_window_for(config: &AppConfig, event_type: EventType) -> &EventWindow {
    match event_type {
        EventType::Knockout => &config.event_windows.knockout,
        EventType::Kill => &config.event_windows.kill,
        EventType::Knocked => &config.event_windows.knocked,
        EventType::Death => &config.event_windows.death,
        EventType::Manual => &config.event_windows.manual,
    }
}

/// Splits recorded manual `F8` marks into:
/// - `in_match_marks`: marks within `[match_started_at_ms, match_started_at_ms + match_duration_sec * 1000]`
/// - `pre_match_orphan_marks`: marks within `[recording_start_utc_ms, match_started_at_ms)`
///
/// Marks outside both intervals are ignored. Both returned vectors are sorted ascending.
pub fn partition_manual_marks(
    recording_start_utc_ms: i64,
    match_started_at_ms: i64,
    match_duration_sec: f64,
    manual_marks_ms: &[i64],
) -> (Vec<i64>, Vec<i64>) {
    let duration_ms = if match_duration_sec.is_finite() && match_duration_sec > 0.0 {
        (match_duration_sec * 1000.0).round() as i64
    } else {
        0
    };
    let match_end_ms = match_started_at_ms.saturating_add(duration_ms);

    let mut in_match = Vec::new();
    let mut pre_match_orphans = Vec::new();

    for &mark_ms in manual_marks_ms {
        if mark_ms >= match_started_at_ms && mark_ms <= match_end_ms {
            in_match.push(mark_ms);
        } else if mark_ms >= recording_start_utc_ms && mark_ms < match_started_at_ms {
            pre_match_orphans.push(mark_ms);
        }
    }

    in_match.sort_unstable();
    pre_match_orphans.sort_unstable();

    (in_match, pre_match_orphans)
}

/// Computes the initial fine-trim range `(trim_start_sec, trim_end_sec)` for a clip.
///
/// Follows Spec §7.3:
/// - `trim_start_sec = clamp(first_event_offset - pre_sec, 0, first_event_offset)`
/// - `trim_end_sec = clamp(last_event_offset + post_sec, last_event_offset, duration_sec)`
///
/// Guarantees `0.0 <= trim_start < trim_end <= duration_sec` for every finite `duration_sec > 0.0`,
/// even when `events` is empty or `pre_sec`/`post_sec` are zero.
pub fn compute_default_trim(
    duration_sec: f64,
    events: &[PlannedEvent],
    pre_sec: f64,
    post_sec: f64,
) -> (f64, f64) {
    let duration = if duration_sec.is_finite() && duration_sec > 0.0 {
        duration_sec
    } else {
        return (0.0, 0.0);
    };

    let pre = if pre_sec.is_finite() {
        pre_sec.max(0.0)
    } else {
        0.0
    };
    let post = if post_sec.is_finite() {
        post_sec.max(0.0)
    } else {
        0.0
    };

    let mut first_offset: Option<f64> = None;
    let mut last_offset: Option<f64> = None;
    for evt in events {
        if !evt.offset_in_clip_sec.is_finite() {
            continue;
        }
        let clamped = evt.offset_in_clip_sec.clamp(0.0, duration);
        first_offset = Some(match first_offset {
            Some(curr) => curr.min(clamped),
            None => clamped,
        });
        last_offset = Some(match last_offset {
            Some(curr) => curr.max(clamped),
            None => clamped,
        });
    }

    let (Some(first_off), Some(last_off)) = (first_offset, last_offset) else {
        return (0.0, duration);
    };

    let mut trim_start = (first_off - pre).clamp(0.0, first_off);
    let mut trim_end = (last_off + post).clamp(last_off, duration);

    if trim_end <= trim_start {
        let min_span = MIN_CLIP_DURATION_SEC.min(duration);
        trim_end = (trim_start + min_span).min(duration);
        trim_start = (trim_end - min_span).max(0.0);
    }

    if trim_start >= trim_end {
        return (0.0, duration);
    }

    (trim_start, trim_end)
}

/// Clusters enabled demo events and in-match manual `F8` marks, expands rough-cut windows,
/// clamps overlapping adjacent clusters at their boundary-event midpoint for strict disjointness,
/// projects windows onto the cached OBS recording timeline, and computes default export trims.
pub fn build_rough_cut_plan(input: PlanInput<'_>) -> PlanOutput {
    let match_duration_sec =
        if input.match_duration_sec.is_finite() && input.match_duration_sec > 0.0 {
            input.match_duration_sec
        } else {
            0.0
        };

    let match_offset_in_video =
        (input.match_started_at_ms as i128 - input.recording_start_utc_ms as i128) as f64 / 1000.0;

    // 1. Filter enabled demo events and merge in-match manual F8 marks.
    let mut events: Vec<RawDemoEvent> = input
        .demo_events
        .iter()
        .filter(|evt| {
            evt.match_time_sec.is_finite() && event_window_for(input.config, evt.event_type).enabled
        })
        .cloned()
        .collect();

    if input.config.event_windows.manual.enabled && !input.manual_marks_ms.is_empty() {
        let (in_match_marks, _) = partition_manual_marks(
            input.recording_start_utc_ms,
            input.match_started_at_ms,
            match_duration_sec,
            input.manual_marks_ms,
        );
        for mark_ms in in_match_marks {
            let match_time_sec =
                (mark_ms as i128 - input.match_started_at_ms as i128) as f64 / 1000.0;
            events.push(RawDemoEvent {
                event_type: EventType::Manual,
                match_time_sec,
                actor: String::new(),
                target: String::new(),
                self_inflicted: false,
            });
        }
    }

    events.sort_by(|a, b| a.match_time_sec.total_cmp(&b.match_time_sec));

    // 2. Detect & count events outside the recorded video bounds (with ±5s clock-skew tolerance).
    let mut out_of_range_events = 0usize;
    let clamped_video_duration = input
        .video_duration_sec
        .map(|vdur| if vdur.is_finite() && vdur > 0.0 { vdur } else { 0.0 });

    if let Some(vdur) = clamped_video_duration {
        events.retain(|evt| {
            let video_time = match_offset_in_video + evt.match_time_sec;
            if video_time < -OUT_OF_RANGE_TOLERANCE_SEC
                || video_time > vdur + OUT_OF_RANGE_TOLERANCE_SEC
            {
                out_of_range_events += 1;
                false
            } else {
                true
            }
        });
    }

    if events.is_empty() || match_duration_sec <= 0.0 {
        return PlanOutput {
            clips: Vec::new(),
            out_of_range_events,
        };
    }

    // 3. Group consecutive events whose raw time gap <= merge_gap_sec.
    let merge_gap_sec = input.config.merge_gap_sec as f64;
    let mut clusters: Vec<Vec<RawDemoEvent>> = Vec::new();
    for evt in events {
        if let Some(cluster) = clusters.last_mut() {
            let prev_time = cluster
                .last()
                .map(|e| e.match_time_sec)
                .unwrap_or(evt.match_time_sec);
            if evt.match_time_sec - prev_time <= merge_gap_sec {
                cluster.push(evt);
                continue;
            }
        }
        clusters.push(vec![evt]);
    }

    // 4. Expand each cluster's desired rough-cut window clamped to [0, match_duration_sec].
    let mut windows: Vec<ClusterWindow> = Vec::with_capacity(clusters.len());
    for cluster in clusters {
        let (Some(first), Some(last)) = (cluster.first(), cluster.last()) else {
            continue;
        };
        let first_win = event_window_for(input.config, first.event_type);
        let last_win = event_window_for(input.config, last.event_type);

        let match_start =
            (first.match_time_sec - first_win.pre_sec as f64).clamp(0.0, match_duration_sec);
        let match_end =
            (last.match_time_sec + last_win.post_sec as f64).clamp(0.0, match_duration_sec);

        windows.push(ClusterWindow {
            events: cluster,
            match_start,
            match_end,
        });
    }

    // 5. Midpoint anti-overlap clamping between adjacent non-merged clusters.
    // Guarantees windows[i].match_end <= windows[i + 1].match_start strictly.
    for i in 0..windows.len().saturating_sub(1) {
        if windows[i].match_end > windows[i + 1].match_start {
            let prev_last = windows[i]
                .events
                .last()
                .map(|e| e.match_time_sec)
                .unwrap_or(windows[i].match_end);
            let next_first = windows[i + 1]
                .events
                .first()
                .map(|e| e.match_time_sec)
                .unwrap_or(windows[i + 1].match_start);
            let mid = ((prev_last + next_first) / 2.0).clamp(0.0, match_duration_sec);

            windows[i].match_end = windows[i].match_end.min(mid);
            windows[i + 1].match_start = windows[i + 1].match_start.max(mid);
        }
    }

    // 6. Project onto video timeline, clamp to valid video bounds, skip clips < 1.0s,
    // and assign IDs + default export trims.
    let mut clips = Vec::with_capacity(windows.len());
    let mut clip_counter = 0usize;
    let mut event_counter = 0usize;
    let default_pre = input.config.default_export_pre_sec as f64;
    let default_post = input.config.default_export_post_sec as f64;

    for w in windows {
        let raw_video_start = match_offset_in_video + w.match_start;
        let raw_video_end = match_offset_in_video + w.match_end;

        let (video_start_sec, video_end_sec) = match clamped_video_duration {
            Some(vdur) => (
                raw_video_start.clamp(0.0, vdur),
                raw_video_end.clamp(0.0, vdur),
            ),
            None => (raw_video_start.max(0.0), raw_video_end.max(0.0)),
        };

        let duration_sec = video_end_sec - video_start_sec;
        if duration_sec < MIN_CLIP_DURATION_SEC {
            continue;
        }

        let start_shift = video_start_sec - raw_video_start;
        let end_shift = raw_video_end - video_end_sec;
        let match_start_sec = w.match_start + start_shift;
        let match_end_sec = w.match_end - end_shift;

        clip_counter += 1;
        let clip_id = format!("clip_{clip_counter:02}");
        let clip_file = format!("{clip_id}.mp4");

        let planned_events: Vec<PlannedEvent> = w
            .events
            .into_iter()
            .map(|evt| {
                event_counter += 1;
                let offset_in_clip_sec =
                    (evt.match_time_sec - match_start_sec).clamp(0.0, duration_sec);
                PlannedEvent {
                    id: format!("evt_{event_counter}"),
                    event_type: evt.event_type,
                    match_time_sec: evt.match_time_sec,
                    offset_in_clip_sec,
                    actor: evt.actor,
                    target: evt.target,
                    self_inflicted: evt.self_inflicted,
                }
            })
            .collect();

        let (trim_start_sec, trim_end_sec) =
            compute_default_trim(duration_sec, &planned_events, default_pre, default_post);

        clips.push(PlannedClip {
            id: clip_id,
            file: clip_file,
            match_start_sec,
            match_end_sec,
            video_start_sec,
            video_end_sec,
            duration_sec,
            trim_start_sec,
            trim_end_sec,
            events: planned_events,
        });
    }

    PlanOutput {
        clips,
        out_of_range_events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_event(event_type: EventType, match_time_sec: f64) -> RawDemoEvent {
        RawDemoEvent {
            event_type,
            match_time_sec,
            actor: "PlayerA".to_string(),
            target: "EnemyB".to_string(),
            self_inflicted: false,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn clusters_within_merge_gap_and_computes_default_trim() {
        let config = AppConfig::default();
        let events = vec![
            raw_event(EventType::Knockout, 300.0),
            raw_event(EventType::Kill, 318.0),
        ];

        // Recording started 100s before match start.
        let out = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_100_000,
            match_duration_sec: 1660.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(2000.0),
            demo_events: &events,
            manual_marks_ms: &[],
            config: &config,
        });

        assert_eq!(out.out_of_range_events, 0);
        assert_eq!(out.clips.len(), 1);

        let clip = &out.clips[0];
        assert_eq!(clip.id, "clip_01");
        assert_eq!(clip.file, "clip_01.mp4");
        assert_close(clip.match_start_sec, 270.0);
        assert_close(clip.match_end_sec, 328.0);
        assert_close(clip.video_start_sec, 370.0);
        assert_close(clip.video_end_sec, 428.0);
        assert_close(clip.duration_sec, 58.0);
        assert_close(clip.trim_start_sec, 15.0);
        assert_close(clip.trim_end_sec, 53.0);

        assert_eq!(clip.events.len(), 2);
        assert_eq!(clip.events[0].id, "evt_1");
        assert_eq!(clip.events[0].event_type, EventType::Knockout);
        assert_close(clip.events[0].offset_in_clip_sec, 30.0);
        assert_eq!(clip.events[1].id, "evt_2");
        assert_eq!(clip.events[1].event_type, EventType::Kill);
        assert_close(clip.events[1].offset_in_clip_sec, 48.0);
    }

    #[test]
    fn unmerged_adjacent_clusters_clamp_at_midpoint_for_strict_disjointness() {
        let config = AppConfig::default();

        // Part A: Gap 40s (> 25s) -> desired [70, 110] and [110, 150], already disjoint.
        let non_overlapping = vec![
            raw_event(EventType::Kill, 100.0),
            raw_event(EventType::Kill, 140.0),
        ];
        let out_a = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(1200.0),
            demo_events: &non_overlapping,
            manual_marks_ms: &[],
            config: &config,
        });
        assert_eq!(out_a.clips.len(), 2);
        assert_close(out_a.clips[0].match_start_sec, 70.0);
        assert_close(out_a.clips[0].match_end_sec, 110.0);
        assert_close(out_a.clips[1].match_start_sec, 110.0);
        assert_close(out_a.clips[1].match_end_sec, 150.0);
        assert!(out_a.clips[0].match_end_sec <= out_a.clips[1].match_start_sec);

        // Part B: Gap 30s (> 25s) -> desired [70, 110] and [100, 140] overlap -> midpoint = 115.0.
        let overlapping = vec![
            raw_event(EventType::Kill, 100.0),
            raw_event(EventType::Kill, 130.0),
        ];
        let out_b = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(1200.0),
            demo_events: &overlapping,
            manual_marks_ms: &[],
            config: &config,
        });
        assert_eq!(out_b.clips.len(), 2);
        assert_eq!(out_b.clips[0].id, "clip_01");
        assert_eq!(out_b.clips[1].id, "clip_02");
        assert!(out_b.clips[0].match_end_sec <= 115.0);
        assert!(out_b.clips[1].match_start_sec >= 115.0);
        assert!(out_b.clips[0].match_end_sec <= out_b.clips[1].match_start_sec);
        assert_close(out_b.clips[0].match_end_sec, 110.0);
        assert_close(out_b.clips[1].match_start_sec, 115.0);
        assert_close(out_b.clips[1].events[0].offset_in_clip_sec, 15.0);

        // Part C: Symmetric large post/pre across 3 consecutive clusters -> both sides clamp at midpoints.
        let mut wide_cfg = AppConfig::default();
        wide_cfg.event_windows.kill.pre_sec = 30;
        wide_cfg.event_windows.kill.post_sec = 25;
        let three_events = vec![
            raw_event(EventType::Kill, 100.0),
            raw_event(EventType::Kill, 130.0),
            raw_event(EventType::Kill, 160.0),
        ];
        let out_c = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(1200.0),
            demo_events: &three_events,
            manual_marks_ms: &[],
            config: &wide_cfg,
        });
        assert_eq!(out_c.clips.len(), 3);
        assert_close(out_c.clips[0].match_end_sec, 115.0);
        assert_close(out_c.clips[1].match_start_sec, 115.0);
        assert_close(out_c.clips[1].match_end_sec, 145.0);
        assert_close(out_c.clips[2].match_start_sec, 145.0);
        for pair in out_c.clips.windows(2) {
            assert!(pair[0].match_end_sec <= pair[1].match_start_sec);
        }
    }

    #[test]
    fn disabled_event_types_are_filtered_and_out_of_range_video_is_flagged() {
        let mut config = AppConfig::default();
        config.event_windows.death.enabled = false;

        // Disabled death event inside valid video range is ignored; enabled kill stays.
        let mixed = vec![
            raw_event(EventType::Death, 20.0),
            raw_event(EventType::Kill, 35.0),
        ];
        let out_filtered = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 300.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(60.0),
            demo_events: &mixed,
            manual_marks_ms: &[],
            config: &config,
        });
        assert_eq!(out_filtered.out_of_range_events, 0);
        assert_eq!(out_filtered.clips.len(), 1);
        assert_eq!(out_filtered.clips[0].events.len(), 1);
        assert_eq!(out_filtered.clips[0].events[0].event_type, EventType::Kill);

        // Video duration 60s, enabled events map to video_sec > 65s (and disabled death ignored).
        let out_of_range_events = vec![
            raw_event(EventType::Kill, 70.0),
            raw_event(EventType::Knockout, 150.0),
            raw_event(EventType::Death, 200.0),
        ];
        let out_oob = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 300.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(60.0),
            demo_events: &out_of_range_events,
            manual_marks_ms: &[],
            config: &config,
        });
        assert!(out_oob.clips.is_empty());
        assert_eq!(out_oob.out_of_range_events, 2);
    }

    #[test]
    fn partitions_pre_br_tdm_f8_marks_from_in_match_marks() {
        let (in_match, orphans) =
            partition_manual_marks(1_000_000, 1_600_000, 1200.0, &[1_200_000, 1_700_000]);
        assert_eq!(in_match, vec![1_700_000]);
        assert_eq!(orphans, vec![1_200_000]);

        // Boundary checks: before recording start and after match end are dropped,
        // exact boundaries [rec_start, match_start) and [match_start, match_end] are respected.
        let (in_match_b, orphans_b) = partition_manual_marks(
            1_000_000,
            1_600_000,
            1200.0,
            &[999_999, 1_000_000, 1_599_999, 1_600_000, 2_800_000, 2_800_001],
        );
        assert_eq!(orphans_b, vec![1_000_000, 1_599_999]);
        assert_eq!(in_match_b, vec![1_600_000, 2_800_000]);
    }

    #[test]
    fn recording_started_slightly_after_match_start_clamps_video_and_adjusts_match_bounds() {
        let config = AppConfig::default();
        // Match started at 1_000_000, recording began 20s later at 1_020_000 (offset = -20s).
        let events = vec![
            // video_time = -10s (< -5s) -> out of range
            raw_event(EventType::Knockout, 10.0),
            // video_time = +15s -> desired match [5, 45], raw video [-15, 25] -> clamped video [0, 25], match [20, 45]
            raw_event(EventType::Kill, 35.0),
        ];

        let out = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_020_000,
            video_duration_sec: Some(600.0),
            demo_events: &events,
            manual_marks_ms: &[],
            config: &config,
        });

        assert_eq!(out.out_of_range_events, 1);
        assert_eq!(out.clips.len(), 1);

        let clip = &out.clips[0];
        assert_close(clip.video_start_sec, 0.0);
        assert_close(clip.video_end_sec, 25.0);
        assert_close(clip.match_start_sec, 20.0);
        assert_close(clip.match_end_sec, 45.0);
        assert_close(clip.duration_sec, 25.0);
        assert_close(clip.match_end_sec - clip.match_start_sec, clip.duration_sec);
        assert_close(clip.events[0].offset_in_clip_sec, 15.0);
        assert_close(clip.trim_start_sec, 0.0);
        assert_close(clip.trim_end_sec, 20.0);
    }

    #[test]
    fn multiple_rapid_kills_chain_into_single_cluster_even_when_unsorted() {
        let config = AppConfig::default();
        // Unsorted chain: 100, 118 (+18), 140 (+22), 165 (+25) -> 1 cluster;
        // then 200 (+35 > 25) -> 2nd cluster.
        let events = vec![
            raw_event(EventType::Kill, 165.0),
            raw_event(EventType::Knockout, 100.0),
            raw_event(EventType::Kill, 200.0),
            raw_event(EventType::Kill, 140.0),
            raw_event(EventType::Knockout, 118.0),
        ];

        let out = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: None,
            demo_events: &events,
            manual_marks_ms: &[],
            config: &config,
        });

        assert_eq!(out.out_of_range_events, 0);
        assert_eq!(out.clips.len(), 2);

        let c1 = &out.clips[0];
        let c2 = &out.clips[1];
        assert_eq!(c1.events.len(), 4);
        assert_eq!(c2.events.len(), 1);
        assert_close(c1.match_start_sec, 70.0);
        // c1 desired end = 175.0, c2 desired start = 170.0 -> mid = (165 + 200) / 2 = 182.5.
        // c1 end = min(175.0, 182.5) = 175.0; c2 start = max(170.0, 182.5) = 182.5.
        assert_close(c1.match_end_sec, 175.0);
        assert_close(c2.match_start_sec, 182.5);
        assert_close(c2.match_end_sec, 210.0);
        assert!(c1.match_end_sec <= c2.match_start_sec);

        assert_eq!(c1.events[0].id, "evt_1");
        assert_eq!(c1.events[3].id, "evt_4");
        assert_eq!(c2.events[0].id, "evt_5");
    }

    #[test]
    fn empty_events_and_single_manual_mark_work_cleanly() {
        let config = AppConfig::default();

        let empty = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(1200.0),
            demo_events: &[],
            manual_marks_ms: &[],
            config: &config,
        });
        assert!(empty.clips.is_empty());
        assert_eq!(empty.out_of_range_events, 0);

        // Single manual mark at +100s into match (default manual pre=25, post=5),
        // plus one pre-match orphan mark that must not leak into this match plan.
        let single_manual = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_600_000,
            match_duration_sec: 1200.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(1800.0),
            demo_events: &[],
            manual_marks_ms: &[1_200_000, 1_700_000],
            config: &config,
        });
        assert_eq!(single_manual.out_of_range_events, 0);
        assert_eq!(single_manual.clips.len(), 1);

        let clip = &single_manual.clips[0];
        assert_eq!(clip.id, "clip_01");
        assert_eq!(clip.file, "clip_01.mp4");
        assert_close(clip.match_start_sec, 75.0);
        assert_close(clip.match_end_sec, 105.0);
        assert_close(clip.video_start_sec, 675.0);
        assert_close(clip.video_end_sec, 705.0);
        assert_close(clip.duration_sec, 30.0);
        assert_eq!(clip.events.len(), 1);
        assert_eq!(clip.events[0].event_type, EventType::Manual);
        assert_close(clip.events[0].match_time_sec, 100.0);
        assert_close(clip.events[0].offset_in_clip_sec, 25.0);
        assert_close(clip.trim_start_sec, 10.0);
        assert_close(clip.trim_end_sec, 30.0);
    }

    #[test]
    fn compute_default_trim_guarantees_valid_bounds_for_edge_cases() {
        // Empty events -> full clip.
        let (s, e) = compute_default_trim(20.0, &[], 15.0, 5.0);
        assert_close(s, 0.0);
        assert_close(e, 20.0);
        assert!(0.0 <= s && s < e && e <= 20.0);

        // Zero pre/post with event at exact end of clip -> still satisfies 0 <= s < e <= dur.
        let at_end = vec![PlannedEvent {
            id: "evt_1".into(),
            event_type: EventType::Kill,
            match_time_sec: 100.0,
            offset_in_clip_sec: 10.0,
            actor: "A".into(),
            target: "B".into(),
            self_inflicted: false,
        }];
        let (s, e) = compute_default_trim(10.0, &at_end, 0.0, 0.0);
        assert!(0.0 <= s && s < e && e <= 10.0);
        assert_close(s, 9.0);
        assert_close(e, 10.0);

        // Tiny duration (< 1.0s) with zero pre/post -> falls back to valid non-empty span inside duration.
        let tiny_evt = vec![PlannedEvent {
            id: "evt_1".into(),
            event_type: EventType::Manual,
            match_time_sec: 0.2,
            offset_in_clip_sec: 0.2,
            actor: String::new(),
            target: String::new(),
            self_inflicted: false,
        }];
        let (s, e) = compute_default_trim(0.4, &tiny_evt, 0.0, 0.0);
        assert!(0.0 <= s && s < e && e <= 0.4);
        assert_close(s, 0.0);
        assert_close(e, 0.4);
    }

    #[test]
    fn skips_sub_second_clips_and_keeps_clip_ids_contiguous() {
        let mut config = AppConfig::default();
        config.event_windows.knockout.pre_sec = 0;
        config.event_windows.knockout.post_sec = 0;

        // First event produces 0.0s window (< 1.0s, skipped); second produces 40.0s window -> becomes clip_01.
        let events = vec![
            raw_event(EventType::Knockout, 10.0),
            raw_event(EventType::Kill, 100.0),
        ];
        let out = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 600.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(600.0),
            demo_events: &events,
            manual_marks_ms: &[],
            config: &config,
        });

        assert_eq!(out.clips.len(), 1);
        assert_eq!(out.clips[0].id, "clip_01");
        assert_eq!(out.clips[0].file, "clip_01.mp4");
        assert_eq!(out.clips[0].events[0].id, "evt_1");
    }

    #[test]
    fn video_end_clamping_and_clock_skew_tolerance_within_five_seconds() {
        let config = AppConfig::default();

        // Event at video_time = 63.0 with video_duration = 60.0 is within +5s tolerance (not flagged OOB).
        // Desired [33, 73] clamps to video [33, 60], match [33, 60], duration 27, offset clamped to 27.
        let near_end = vec![raw_event(EventType::Kill, 63.0)];
        let out_end = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 300.0,
            recording_start_utc_ms: 1_000_000,
            video_duration_sec: Some(60.0),
            demo_events: &near_end,
            manual_marks_ms: &[],
            config: &config,
        });
        assert_eq!(out_end.out_of_range_events, 0);
        assert_eq!(out_end.clips.len(), 1);
        let c_end = &out_end.clips[0];
        assert_close(c_end.video_start_sec, 33.0);
        assert_close(c_end.video_end_sec, 60.0);
        assert_close(c_end.match_start_sec, 33.0);
        assert_close(c_end.match_end_sec, 60.0);
        assert_close(c_end.duration_sec, 27.0);
        assert_close(c_end.events[0].offset_in_clip_sec, 27.0);
        assert_close(c_end.trim_start_sec, 12.0);
        assert_close(c_end.trim_end_sec, 27.0);

        // Event at video_time = -2.0 (recording started 20s after match, event at 18s) is within -5s tolerance.
        // Desired match [0, 28], raw video [-20, 8] -> clamped video [0, 8], match [20, 28], duration 8, offset 0.
        let near_start = vec![raw_event(EventType::Kill, 18.0)];
        let out_start = build_rough_cut_plan(PlanInput {
            match_started_at_ms: 1_000_000,
            match_duration_sec: 300.0,
            recording_start_utc_ms: 1_020_000,
            video_duration_sec: Some(60.0),
            demo_events: &near_start,
            manual_marks_ms: &[],
            config: &config,
        });
        assert_eq!(out_start.out_of_range_events, 0);
        assert_eq!(out_start.clips.len(), 1);
        let c_start = &out_start.clips[0];
        assert_close(c_start.video_start_sec, 0.0);
        assert_close(c_start.video_end_sec, 8.0);
        assert_close(c_start.match_start_sec, 20.0);
        assert_close(c_start.match_end_sec, 28.0);
        assert_close(c_start.duration_sec, 8.0);
        assert_close(c_start.events[0].offset_in_clip_sec, 0.0);
        assert_close(c_start.trim_start_sec, 0.0);
        assert_close(c_start.trim_end_sec, 5.0);
    }
}
