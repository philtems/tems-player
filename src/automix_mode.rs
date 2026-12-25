//! Smart auto-mix planning built on the vendored `automix` analysis/matcher.
//!
//! The planner is intentionally independent from the regular No gap /
//! Crossfade transition code: when auto-mix is enabled and a plan is ready for
//! the current/next pair, it chooses the outgoing fade start, the incoming
//! start offset, the overlap duration and the fade curves.  Otherwise the
//! existing transition path is left untouched.

use automix::{
    Analyzer, AudioBuffer, CurveType, SmartMixSearchMode, TrackFeatures, TransitionPointFinder,
};
use std::sync::Arc;

pub(crate) const MIN_WINDOW_SECONDS: f32 = 15.0;
pub(crate) const MAX_WINDOW_SECONDS: f32 = 30.0;
pub(crate) const MIN_CROSSFADE_SECONDS: f32 = 1.0;
pub(crate) const MAX_CROSSFADE_SECONDS: f32 = 5.0;
pub(crate) const DEFAULT_CROSSFADE_SECONDS: f32 = 3.0;
const MIN_FADE_SECONDS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AutoMixSettings {
    pub enabled: bool,
    /// How far from the track edges the loudness matcher looks for a fade
    /// point. Clamped to 15..=30 seconds.
    pub window_seconds: f32,
    /// Enable an additional standard fade-out / fade-in crossfade at the end
    /// of tracks. Its interaction with the loudness plan depends on
    /// `smart_priority`.
    pub crossfade_enabled: bool,
    /// Duration of the end-of-track crossfade. Clamped to 1..=5 seconds.
    pub crossfade_seconds: f32,
    /// Keep the loudness-based plan as the priority transition and use the
    /// end-of-track crossfade only when the smart plan is unavailable or
    /// would be an abrupt cut. When false, the crossfade is overlaid on the
    /// loudness plan.
    pub smart_priority: bool,
}

impl Default for AutoMixSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            window_seconds: MAX_WINDOW_SECONDS,
            crossfade_enabled: false,
            crossfade_seconds: DEFAULT_CROSSFADE_SECONDS,
            smart_priority: false,
        }
    }
}

impl AutoMixSettings {
    pub(crate) fn normalized(self) -> Self {
        Self {
            enabled: self.enabled,
            window_seconds: self
                .window_seconds
                .clamp(MIN_WINDOW_SECONDS, MAX_WINDOW_SECONDS),
            crossfade_enabled: self.crossfade_enabled,
            crossfade_seconds: self
                .crossfade_seconds
                .clamp(MIN_CROSSFADE_SECONDS, MAX_CROSSFADE_SECONDS),
            smart_priority: self.smart_priority,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AutoMixPlan {
    /// Position in the outgoing track where the fade-out starts.
    pub source_fade_start_secs: f64,
    /// Position in the incoming track where playback starts (the fade-in
    /// ramp point chosen by the matcher).
    pub incoming_start_secs: f64,
    /// Duration of the overlapping fade.
    pub fade_duration_secs: f32,
    pub fade_out_curve: CurveType,
    pub fade_in_curve: CurveType,
    /// Use the regular equal-power fade-out / fade-in envelope instead of the
    /// curves chosen by the loudness matcher.
    pub standard_crossfade: bool,
    /// When set, an additional standard equal-power fade-out / fade-in is
    /// overlaid on top of the loudness curves during the last seconds of the
    /// transition.
    pub overlay_crossfade_secs: Option<f32>,
    pub search_mode: SmartMixSearchMode,
    pub score: f32,
    pub volume_delta_db: f32,
}

/// Decodes the decoded PCM chunks into the mono buffer expected by the
/// analyzer and computes all available track features.
pub(crate) fn analyze_track(
    chunks: &[Arc<Vec<f32>>],
    sample_rate: u32,
    channels: u16,
) -> Option<TrackFeatures> {
    if chunks.is_empty() || sample_rate == 0 || channels == 0 {
        return None;
    }
    let channel_count = channels as usize;
    let total_samples = chunks.iter().map(|chunk| chunk.len()).sum::<usize>();
    let mut mono = Vec::with_capacity(total_samples / channel_count);
    for chunk in chunks {
        for frame in chunk.chunks_exact(channel_count) {
            let sum = frame.iter().copied().sum::<f32>();
            mono.push(sum / channel_count as f32);
        }
    }
    if mono.is_empty() {
        return None;
    }
    let buffer = AudioBuffer {
        samples: mono,
        sample_rate: sample_rate.min(i32::MAX as u32) as i32,
        channels: 1,
    };
    let mut analyzer = Analyzer::new();
    analyzer
        .analyze(&buffer)
        .ok()
        .filter(|features| features.duration > 0.0 && !features.loudness_curve_db.is_empty())
}

/// Builds a transition plan from the two tracks' features.  The analysis
/// window is enforced by slicing the loudness curves before calling the
/// matcher, whose internal 30/37/40 second windows then cannot see beyond the
/// requested range.
pub(crate) fn plan_transition(
    out_track: &TrackFeatures,
    in_track: &TrackFeatures,
    window_seconds: f32,
) -> Option<AutoMixPlan> {
    if out_track.duration <= 0.0
        || in_track.duration <= 0.0
        || out_track.loudness_curve_db.is_empty()
        || in_track.loudness_curve_db.is_empty()
    {
        return None;
    }
    let window = window_seconds.clamp(MIN_WINDOW_SECONDS, MAX_WINDOW_SECONDS);
    let out_trimmed = trim_features(out_track, window, true);
    let in_trimmed = trim_features(in_track, window, false);
    if out_trimmed.loudness_curve_db.is_empty() || in_trimmed.loudness_curve_db.is_empty() {
        return None;
    }

    let analysis = TransitionPointFinder::default().analyze(&out_trimmed, &in_trimmed);
    let duration_out = out_track.duration as f64;
    let duration_in = in_track.duration as f64;
    let ramp_out_start =
        (analysis.parameters.ramp_out_start_ms as f64 / 1000.0).clamp(0.0, duration_out);
    let incoming_start =
        (analysis.parameters.ramp_in_start_ms as f64 / 1000.0).clamp(0.0, duration_in);

    let available_out = (duration_out - ramp_out_start).max(0.0);
    let available_in = (duration_in - incoming_start).max(0.0);
    let overlap = available_out
        .min(available_in)
        .max(MIN_FADE_SECONDS as f64)
        .min(MAX_WINDOW_SECONDS as f64) as f32;
    // Fit the fade inside the outgoing track if the matcher picked the very
    // end (hard cut fallback), otherwise start exactly at the chosen point.
    let source_fade_start_secs = ramp_out_start
        .min((duration_out - overlap as f64).max(0.0))
        .max(0.0);

    Some(AutoMixPlan {
        source_fade_start_secs,
        incoming_start_secs: incoming_start,
        fade_duration_secs: overlap,
        fade_out_curve: analysis.parameters.fade_out_curve,
        fade_in_curve: analysis.parameters.fade_in_curve,
        standard_crossfade: false,
        overlay_crossfade_secs: None,
        search_mode: analysis.search_mode,
        score: analysis.score,
        volume_delta_db: analysis.volume_delta_db,
    })
}

impl AutoMixPlan {
    /// A loudness plan whose overlap is reduced to the minimum fade length is
    /// effectively a hard cut (for example when no natural fade point exists).
    pub(crate) fn is_abrupt(&self) -> bool {
        !self.standard_crossfade && self.fade_duration_secs <= MIN_FADE_SECONDS + 0.01
    }
}

/// Applies the end-of-track crossfade option on top of the loudness plan.
///
/// With `smart_priority`, the loudness plan remains the main transition and
/// the crossfade is only used when that plan is missing or would be an abrupt
/// cut. Otherwise the crossfade is overlaid on the last seconds of a usable
/// loudness plan. With the option disabled, the loudness plan is returned
/// unchanged.
pub(crate) fn apply_end_crossfade_option(
    smart_plan: Option<AutoMixPlan>,
    end_crossfade_plan: Option<AutoMixPlan>,
    crossfade_enabled: bool,
    crossfade_seconds: f32,
    smart_priority: bool,
) -> Option<AutoMixPlan> {
    if !crossfade_enabled {
        return smart_plan;
    }
    if smart_priority {
        return match smart_plan {
            Some(plan) if !plan.is_abrupt() => Some(plan),
            _ => end_crossfade_plan.or(smart_plan),
        };
    }
    match smart_plan {
        Some(mut plan) if !plan.is_abrupt() => {
            plan.overlay_crossfade_secs = Some(
                crossfade_seconds.clamp(MIN_CROSSFADE_SECONDS, MAX_CROSSFADE_SECONDS),
            );
            Some(plan)
        }
        _ => end_crossfade_plan.or_else(|| {
            smart_plan.map(|mut plan| {
                plan.overlay_crossfade_secs = Some(
                    crossfade_seconds.clamp(MIN_CROSSFADE_SECONDS, MAX_CROSSFADE_SECONDS),
                );
                plan
            })
        }),
    }
}

/// Overlays a standard equal-power fade-out / fade-in on the last
/// `overlay_seconds` of a transition of duration `duration_secs`, on top of
/// the loudness-curve gains `base_out` / `base_in`.
pub(crate) fn overlay_crossfade_gains(
    base_out: f32,
    base_in: f32,
    progress: f32,
    duration_secs: f32,
    overlay_seconds: f32,
) -> (f32, f32) {
    let base_out = base_out.clamp(0.0, 1.0);
    let base_in = base_in.clamp(0.0, 1.0);
    if duration_secs <= 0.0 || overlay_seconds <= 0.0 {
        return (base_out, base_in);
    }
    let overlay_duration = overlay_seconds.min(duration_secs).max(0.001);
    let overlay_fraction = (overlay_duration / duration_secs).clamp(0.0, 1.0);
    let p = progress.clamp(0.0, 1.0);
    let q = ((p - (1.0 - overlay_fraction)) / overlay_fraction).clamp(0.0, 1.0);
    if q <= 0.0 {
        return (base_out, base_in);
    }
    let fade_out = (q * std::f32::consts::FRAC_PI_2).cos();
    let fade_in = (q * std::f32::consts::FRAC_PI_2).sin();
    let out = base_out * fade_out;
    let incoming = (base_in + (1.0 - base_in) * fade_in).clamp(0.0, 1.0);
    (out, incoming)
}

/// Builds a simple end-of-track crossfade plan: the incoming track starts at
/// its beginning while the last `seconds` of the outgoing track fade out with
/// the regular equal-power envelope. No loudness analysis is required.
pub(crate) fn end_crossfade_plan(
    out_duration_secs: f64,
    in_duration_secs: f64,
    seconds: f32,
) -> Option<AutoMixPlan> {
    if out_duration_secs <= 0.0 || in_duration_secs <= 0.0 {
        return None;
    }
    let requested = seconds
        .clamp(MIN_CROSSFADE_SECONDS, MAX_CROSSFADE_SECONDS) as f64;
    let overlap = requested
        .min(out_duration_secs)
        .min(in_duration_secs)
        .max(MIN_FADE_SECONDS as f64) as f32;
    Some(AutoMixPlan {
        source_fade_start_secs: (out_duration_secs - overlap as f64).max(0.0),
        incoming_start_secs: 0.0,
        fade_duration_secs: overlap,
        fade_out_curve: CurveType::LinearMedium,
        fade_in_curve: CurveType::LinearMedium,
        standard_crossfade: true,
        overlay_crossfade_secs: None,
        search_mode: SmartMixSearchMode::Fallback,
        score: 0.0,
        volume_delta_db: 0.0,
    })
}

fn trim_features(track: &TrackFeatures, window_seconds: f32, tail: bool) -> TrackFeatures {
    let resolution = track.loudness_curve_resolution_seconds.max(0.001);
    let want = ((window_seconds / resolution).ceil() as usize).max(1);
    let len = track.loudness_curve_db.len();
    let curve = if tail {
        track.loudness_curve_db[len.saturating_sub(want)..].to_vec()
    } else {
        track.loudness_curve_db[..len.min(want)].to_vec()
    };
    TrackFeatures {
        duration: track.duration,
        loudness_curve_db: curve,
        loudness_curve_resolution_seconds: track.loudness_curve_resolution_seconds,
        ..Default::default()
    }
}

/// Computes the outgoing and incoming gains for an auto-mix fade at
/// `progress` (0 = start of fade, 1 = end of fade).  The curve shapes mirror
/// the upstream `automix` crossfader.
pub(crate) fn curve_gains(
    fade_out_curve: CurveType,
    fade_in_curve: CurveType,
    progress: f32,
) -> (f32, f32) {
    let t = progress.clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    let incoming = curve_shape(fade_in_curve, smooth).clamp(0.0, 1.0);
    let outgoing = (1.0 - curve_shape(fade_out_curve, smooth)).clamp(0.0, 1.0);
    (outgoing, incoming)
}

fn curve_shape(curve: CurveType, t: f32) -> f32 {
    match curve {
        CurveType::LinearFast => t.powf(0.6),
        CurveType::LinearMedium => t,
        CurveType::LinearSlow => t.powf(1.6),
        CurveType::BungeeFast => bungee(t, 10.0),
        CurveType::BungeeMedium => bungee(t, 6.0),
        CurveType::BungeeSlow => bungee(t, 3.0),
    }
}

fn bungee(t: f32, steepness: f32) -> f32 {
    let sigmoid = |x: f32| 1.0 / (1.0 + (-steepness * (x - 0.5)).exp());
    let lo = sigmoid(0.0);
    let hi = sigmoid(1.0);
    ((sigmoid(t) - lo) / (hi - lo)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge_track(
        duration_s: f32,
        floor_db: f32,
        peak_db: f32,
        ramp_s: f32,
        fade_in_at_start: bool,
    ) -> TrackFeatures {
        const RES: f32 = 0.1;
        let n = (duration_s / RES) as usize;
        let ramp_steps = ((ramp_s / RES) as usize).max(1);
        let mut curve = vec![peak_db; n];
        let steps = ramp_steps.min(n);
        let ramped = |i: usize| floor_db + (i as f32 / ramp_steps as f32) * (peak_db - floor_db);
        if fade_in_at_start {
            for (i, value) in curve.iter_mut().enumerate().take(steps) {
                *value = ramped(i);
            }
        } else {
            for (i, value) in curve.iter_mut().rev().enumerate().take(steps) {
                *value = ramped(i);
            }
        }
        TrackFeatures {
            duration: duration_s,
            loudness_curve_db: curve,
            loudness_curve_resolution_seconds: RES,
            ..Default::default()
        }
    }

    #[test]
    fn settings_clamp_the_window_to_15_30_seconds() {
        assert_eq!(
            AutoMixSettings {
                enabled: true,
                window_seconds: 2.0,
                ..Default::default()
            }
            .normalized()
            .window_seconds,
            MIN_WINDOW_SECONDS
        );
        assert_eq!(
            AutoMixSettings {
                enabled: true,
                window_seconds: 90.0,
                ..Default::default()
            }
            .normalized()
            .window_seconds,
            MAX_WINDOW_SECONDS
        );
        assert_eq!(
            AutoMixSettings {
                crossfade_seconds: 0.2,
                ..Default::default()
            }
            .normalized()
            .crossfade_seconds,
            MIN_CROSSFADE_SECONDS
        );
        assert_eq!(
            AutoMixSettings {
                crossfade_seconds: 12.0,
                ..Default::default()
            }
            .normalized()
            .crossfade_seconds,
            MAX_CROSSFADE_SECONDS
        );
    }

    #[test]
    fn end_crossfade_plan_overlaps_the_track_ends_with_the_standard_envelope() {
        let plan = end_crossfade_plan(120.0, 90.0, 3.0).expect("plan");
        assert!(plan.standard_crossfade);
        assert_eq!(plan.incoming_start_secs, 0.0);
        assert_eq!(plan.fade_duration_secs, 3.0);
        assert!((plan.source_fade_start_secs - 117.0).abs() < 1e-6);

        let short = end_crossfade_plan(2.0, 10.0, 5.0).expect("short plan");
        assert_eq!(short.fade_duration_secs, 2.0);
        assert_eq!(short.source_fade_start_secs, 0.0);
        assert!(end_crossfade_plan(0.0, 10.0, 3.0).is_none());
    }

    #[test]
    fn end_crossfade_option_overlays_the_smart_plan_and_handles_abrupt_plans() {
        let out_track = edge_track(60.0, -60.0, -6.0, 10.0, false);
        let in_track = edge_track(60.0, -60.0, -6.0, 10.0, true);
        let smart = plan_transition(&out_track, &in_track, 30.0).expect("smart plan");
        let end_plan = end_crossfade_plan(60.0, 60.0, 3.0).expect("end plan");

        let chosen = apply_end_crossfade_option(Some(smart), Some(end_plan), true, 3.0, false)
            .expect("chosen plan");
        assert!(!chosen.standard_crossfade);
        assert_eq!(chosen.fade_duration_secs, smart.fade_duration_secs);
        assert_eq!(chosen.incoming_start_secs, smart.incoming_start_secs);
        assert_eq!(chosen.fade_out_curve, smart.fade_out_curve);
        assert_eq!(chosen.fade_in_curve, smart.fade_in_curve);
        assert_eq!(chosen.overlay_crossfade_secs, Some(3.0));

        let abrupt = AutoMixPlan {
            fade_duration_secs: MIN_FADE_SECONDS,
            ..smart
        };
        let chosen = apply_end_crossfade_option(Some(abrupt), Some(end_plan), true, 3.0, false)
            .expect("end crossfade plan");
        assert!(chosen.standard_crossfade);
        assert_eq!(chosen.fade_duration_secs, 3.0);

        let chosen = apply_end_crossfade_option(None, Some(end_plan), true, 3.0, false)
            .expect("end crossfade plan");
        assert!(chosen.standard_crossfade);

        let chosen = apply_end_crossfade_option(Some(smart), Some(end_plan), false, 3.0, false)
            .expect("smart plan");
        assert!(!chosen.standard_crossfade);
        assert_eq!(chosen.fade_duration_secs, smart.fade_duration_secs);
        assert_eq!(chosen.overlay_crossfade_secs, None);

        // Smart priority keeps the loudness plan as-is and only uses the
        // crossfade when the loudness plan is missing or abrupt.
        let chosen = apply_end_crossfade_option(Some(smart), Some(end_plan), true, 3.0, true)
            .expect("smart plan");
        assert!(!chosen.standard_crossfade);
        assert_eq!(chosen.fade_duration_secs, smart.fade_duration_secs);
        assert_eq!(chosen.overlay_crossfade_secs, None);
        let chosen = apply_end_crossfade_option(Some(abrupt), Some(end_plan), true, 3.0, true)
            .expect("end crossfade plan");
        assert!(chosen.standard_crossfade);
        let chosen = apply_end_crossfade_option(None, Some(end_plan), true, 3.0, true)
            .expect("end crossfade plan");
        assert!(chosen.standard_crossfade);
    }

    #[test]
    fn crossfade_overlay_adds_a_standard_fade_at_the_end_of_the_transition() {
        // Transition of 10 s with a 2 s overlay starting at 80% of the fade.
        let (out_before, in_before) = overlay_crossfade_gains(0.6, 0.4, 0.75, 10.0, 2.0);
        assert!((out_before - 0.6).abs() < 1e-6);
        assert!((in_before - 0.4).abs() < 1e-6);

        let (out_mid, in_mid) = overlay_crossfade_gains(0.5, 0.5, 0.9, 10.0, 2.0);
        assert!(out_mid < 0.5);
        assert!(in_mid > 0.5);
        assert!(out_mid <= 1.0 && in_mid <= 1.0);

        let (out_end, in_end) = overlay_crossfade_gains(0.6, 0.4, 1.0, 10.0, 2.0);
        assert!(out_end.abs() < 1e-5);
        assert!((in_end - 1.0).abs() < 1e-5);

        // An overlay longer than the transition covers the whole fade.
        let (out_start, in_start) = overlay_crossfade_gains(1.0, 0.0, 0.0, 2.0, 5.0);
        assert!((out_start - 1.0).abs() < 1e-5);
        assert!(in_start.abs() < 1e-5);
    }

    #[test]
    fn plan_uses_natural_fade_edges_and_starts_incoming_at_ramp_point() {
        let out_track = edge_track(60.0, -60.0, -6.0, 10.0, false);
        let in_track = edge_track(60.0, -60.0, -6.0, 10.0, true);

        let plan = plan_transition(&out_track, &in_track, 30.0).expect("plan");

        assert!(plan.source_fade_start_secs < 60.0);
        assert!(plan.source_fade_start_secs > 40.0);
        assert!(plan.incoming_start_secs > 0.0);
        assert!(plan.incoming_start_secs < 20.0);
        assert!(plan.fade_duration_secs >= MIN_FADE_SECONDS);
        assert!(plan.fade_duration_secs <= MAX_WINDOW_SECONDS);
        assert!(matches!(
            plan.search_mode,
            SmartMixSearchMode::Strict | SmartMixSearchMode::Relaxed
        ));
    }

    #[test]
    fn window_limits_the_part_of_the_tracks_considered() {
        // Very long natural fades: the -24 dB point lies beyond 15 s from the
        // edges but is visible inside the 30 s window.
        let out_track = edge_track(60.0, -60.0, -6.0, 50.0, false);
        let in_track = edge_track(60.0, -60.0, -6.0, 50.0, true);

        let narrow = plan_transition(&out_track, &in_track, 15.0).expect("plan");
        let wide = plan_transition(&out_track, &in_track, 30.0).expect("plan");

        assert!(narrow.fade_duration_secs <= 15.0);
        assert!(wide.fade_duration_secs <= 30.0);
        assert!(wide.source_fade_start_secs < narrow.source_fade_start_secs);
        assert!(wide.incoming_start_secs > narrow.incoming_start_secs);
    }

    #[test]
    fn hard_cut_plan_keeps_a_short_fade_at_the_end() {
        let out_track = edge_track(60.0, -6.0, -6.0, 0.1, false);
        let in_track = edge_track(60.0, -6.0, -6.0, 0.1, true);

        let plan = plan_transition(&out_track, &in_track, 30.0).expect("plan");

        assert_eq!(plan.incoming_start_secs, 0.0);
        assert_eq!(plan.fade_duration_secs, MIN_FADE_SECONDS);
        assert!((plan.source_fade_start_secs - 59.95).abs() < 0.01);
        assert!(matches!(
            plan.fade_out_curve,
            CurveType::BungeeFast | CurveType::BungeeMedium | CurveType::BungeeSlow
        ));
    }

    #[test]
    fn missing_loudness_data_has_no_plan() {
        let out_track = TrackFeatures {
            duration: 60.0,
            ..Default::default()
        };
        let in_track = TrackFeatures {
            duration: 60.0,
            ..Default::default()
        };
        assert!(plan_transition(&out_track, &in_track, 30.0).is_none());
    }

    #[test]
    fn curve_gains_are_bounded_and_reach_their_endpoints() {
        let curves = [
            CurveType::LinearFast,
            CurveType::LinearMedium,
            CurveType::LinearSlow,
            CurveType::BungeeFast,
            CurveType::BungeeMedium,
            CurveType::BungeeSlow,
        ];
        for &curve in &curves {
            let (out_start, in_start) = curve_gains(curve, curve, 0.0);
            let (out_end, in_end) = curve_gains(curve, curve, 1.0);
            assert!((out_start - 1.0).abs() < 1e-5);
            assert!(in_start.abs() < 1e-5);
            assert!(out_end.abs() < 1e-5);
            assert!((in_end - 1.0).abs() < 1e-5);
            let mut previous = (out_start, in_start);
            for step in 1..=20 {
                let gains = curve_gains(curve, curve, step as f32 / 20.0);
                assert!(gains.0 <= previous.0 + 1e-5);
                assert!(gains.1 >= previous.1 - 1e-5);
                assert!((0.0..=1.0).contains(&gains.0));
                assert!((0.0..=1.0).contains(&gains.1));
                previous = gains;
            }
        }
    }

    #[test]
    fn analyzer_accepts_downmixed_chunks() {
        let sample_rate = 8000u32;
        let frames = sample_rate as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let value = (i as f32 / sample_rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.2;
            samples.push(value);
            samples.push(value);
        }
        let chunks = vec![Arc::new(samples)];
        let features = analyze_track(&chunks, sample_rate, 2).expect("features");
        assert!((features.duration - 1.0).abs() < 0.01);
        assert!(!features.loudness_curve_db.is_empty());
        assert!(features.loudness_curve_resolution_seconds > 0.0);
    }
}
