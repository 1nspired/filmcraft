// Lane D's seam, ramp and partition probes from b5462d4b, with assertions.
use super::*;
#[test]
fn poema_crossfade_edges() {
    let mut report = String::new();
    let mut cases = 0;
    for rate in [FrameRate::FPS_29_97, FrameRate::FPS_59_94, FrameRate::FPS_24, FrameRate::FPS_23_976] {
        for poema in [false, true] {
            for cut_frame in 40..46i64 {
                for half in [2i64, 3] {
                    let mut r = Rig::new(&[dc1, dc1]);
                    let (a_src, b_src) = (r.track(0).items[0].item, r.track(1).items[0].item);
                    let mut a =
                        r.p.make_track_item(a_src, TrackKind::Audio, Tick::ZERO, TimeRange::new(rate.tick_of(100), rate.tick_of(cut_frame)), rate).unwrap();
                    let mut b =
                        r.p.make_track_item(b_src, TrackKind::Audio, rate.tick_of(cut_frame), TimeRange::new(rate.tick_of(300), rate.tick_of(60)), rate)
                            .unwrap();
                    if poema {
                        mark_poema_phase(&mut a);
                        mark_poema_phase(&mut b);
                    }
                    r.p.sequence_mut(r.seq).unwrap().settings.frame_rate = rate;
                    let effect =
                        filmcraft_project::vtransition::find_transition("constant_gain", filmcraft_project::EffectKind::AudioTransition).unwrap().instance();
                    let tr = Transition {
                        id: TransitionId(1),
                        effect,
                        start: rate.tick_of(cut_frame - half),
                        duration: rate.tick_of(2 * half),
                        from: Some(a.id),
                        to: Some(b.id),
                        align: Default::default(),
                        reverse: false,
                    };
                    r.track(1).items.clear();
                    let t0 = r.track(0);
                    t0.items = vec![a, b];
                    t0.transitions.push(tr);
                    let s_lo = rate.tick_of(cut_frame - half).to_units_floor(SR) - 3;
                    let s_hi = rate.tick_of(cut_frame + half).to_units_floor(SR) + 3;
                    let steady = r.mix(s_lo - 200, 1)[0][0];
                    let mix = r.mix(s_lo, (s_hi - s_lo) as usize);
                    let bad: Vec<(i64, f32)> = (0..(s_hi - s_lo))
                        .filter_map(|i| {
                            let v = mix[0][i as usize];
                            (!close(v, steady, 1e-4)).then_some((s_lo + i, v))
                        })
                        .collect();
                    let start_t = rate.tick_of(cut_frame - half);
                    let frac = (i128::from(start_t.0) * i128::from(SR)).rem_euclid(i128::from(TICKS_PER_SECOND)) as f64 / TICKS_PER_SECOND as f64;
                    report += &format!(
                        "LANE-D XF rate={rate:?} poema={poema} cut={cut_frame} half={half} trStartFrac={frac:.3} steady={steady:.4} bad={}{}\n",
                        bad.len(),
                        if bad.is_empty() { String::new() } else { format!(" first={:?}", &bad[..bad.len().min(3)]) }
                    );
                    cases += 1;
                    assert!(bad.is_empty(), "{report}");
                }
            }
        }
    }
    assert_eq!(cases, 96);
    println!("{report}");
}

// LANE-D PROBE: butt seam between a Poema (identity) clip and an unmanaged clip.
#[test]
fn mixed_identity_butt_seam() {
    let mut report = String::new();
    let mut cases = 0;
    for rate in [FrameRate::FPS_29_97, FrameRate::FPS_59_94] {
        for (a_poema, b_poema) in [(true, true), (false, false), (true, false), (false, true)] {
            for cut_frame in 40..46i64 {
                let mut r = Rig::new(&[dc1, dc1]);
                let (a_src, b_src) = (r.track(0).items[0].item, r.track(1).items[0].item);
                let mut a = r.p.make_track_item(a_src, TrackKind::Audio, Tick::ZERO, TimeRange::new(rate.tick_of(100), rate.tick_of(cut_frame)), rate).unwrap();
                let mut b =
                    r.p.make_track_item(b_src, TrackKind::Audio, rate.tick_of(cut_frame), TimeRange::new(rate.tick_of(300), rate.tick_of(60)), rate).unwrap();
                if a_poema {
                    mark_poema_phase(&mut a);
                }
                if b_poema {
                    mark_poema_phase(&mut b);
                }
                r.p.sequence_mut(r.seq).unwrap().settings.frame_rate = rate;
                r.track(1).items.clear();
                r.track(0).items = vec![a, b];
                let cut = rate.tick_of(cut_frame).to_units_floor(SR);
                let steady = r.mix(cut - 200, 1)[0][0];
                let mix = r.mix(cut - 3, 7);
                let bad: Vec<(i64, f32)> = (0..7)
                    .filter_map(|i| {
                        let v = mix[0][i];
                        (!close(v, steady, 1e-4)).then_some((cut - 3 + i as i64, v))
                    })
                    .collect();
                let frac = (i128::from(rate.tick_of(cut_frame).0) * i128::from(SR)).rem_euclid(i128::from(TICKS_PER_SECOND)) as f64 / TICKS_PER_SECOND as f64;
                report +=
                    &format!("LANE-D SEAM rate={rate:?} aPoema={a_poema} bPoema={b_poema} cut={cut_frame} frac={frac:.3} steady={steady:.4} bad={:?}\n", bad);
                cases += 1;
                assert!(bad.is_empty(), "{report}");
            }
        }
    }
    assert_eq!(cases, 48);
    println!("{report}");
}

// LANE-D PROBE (#99): mixed-ownership seams when one side is varispeed or reversed, and the read law
// of unmanaged varispeed/reverse clips (must stay linear).
fn ramp(i: i64, _c: usize) -> f32 {
    (i as f32) * 1e-5
}
#[test]
fn speed_seams() {
    let mut report = String::new();
    let mut cases = 0;
    for rate in [FrameRate::FPS_29_97, FrameRate::FPS_59_94] {
        for (sa, ra, sb, rb) in [
            (0.5, false, 1.0, false),
            (1.0, false, 0.5, false),
            (2.0, false, 1.0, false),
            (1.0, false, 2.0, false),
            (1.0, true, 1.0, false),
            (1.0, false, 1.0, true),
            (0.5, false, 0.5, false),
        ] {
            for (a_poema, b_poema) in [(true, false), (false, true), (false, false)] {
                for cut_frame in [41i64, 42, 43, 44] {
                    let mut r = Rig::new(&[dc1, dc1]);
                    let (a_src, b_src) = (r.track(0).items[0].item, r.track(1).items[0].item);
                    let mut a =
                        r.p.make_track_item(a_src, TrackKind::Audio, Tick::ZERO, TimeRange::new(rate.tick_of(100), rate.tick_of(cut_frame)), rate).unwrap();
                    let mut b =
                        r.p.make_track_item(b_src, TrackKind::Audio, rate.tick_of(cut_frame), TimeRange::new(rate.tick_of(300), rate.tick_of(60)), rate)
                            .unwrap();
                    a.speed = sa;
                    a.reverse = ra;
                    b.speed = sb;
                    b.reverse = rb;
                    if a_poema {
                        mark_poema_phase(&mut a);
                    }
                    if b_poema {
                        mark_poema_phase(&mut b);
                    }
                    r.p.sequence_mut(r.seq).unwrap().settings.frame_rate = rate;
                    r.track(1).items.clear();
                    r.track(0).items = vec![a, b];
                    let cut = rate.tick_of(cut_frame).to_units_floor(SR);
                    let steady = r.mix(cut - 200, 1)[0][0];
                    let mix = r.mix(cut - 3, 7);
                    let bad: Vec<(i64, f32)> = (0..7)
                        .filter_map(|i| {
                            let v = mix[0][i];
                            (!close(v, steady, 1e-4)).then_some((cut - 3 + i as i64, v))
                        })
                        .collect();
                    let frac =
                        (i128::from(rate.tick_of(cut_frame).0) * i128::from(SR)).rem_euclid(i128::from(TICKS_PER_SECOND)) as f64 / TICKS_PER_SECOND as f64;
                    report += &format!(
                        "LANE-D SPEEDSEAM rate={rate:?} a=({sa},{ra},{a_poema}) b=({sb},{rb},{b_poema}) cut={cut_frame} frac={frac:.3} bad={:?}\n",
                        bad
                    );
                    cases += 1;
                    assert!(bad.is_empty(), "{report}");
                }
            }
        }
    }
    assert_eq!(cases, 168);
    println!("{report}");
}
#[test]
fn unmanaged_read_law() {
    let mut report = String::new();
    let mut cases = 0;
    for rate in [FrameRate::FPS_29_97, FrameRate::FPS_59_94] {
        for (speed, rev) in [(0.5, false), (0.75, false), (1.001, false), (0.999, false), (1.0, true), (0.5, true), (1.0, false)] {
            let mut r = Rig::new(&[ramp]);
            let src = r.track(0).items[0].item;
            let mut a = r.p.make_track_item(src, TrackKind::Audio, rate.tick_of(41), TimeRange::new(rate.tick_of(100), rate.tick_of(30)), rate).unwrap();
            a.speed = speed;
            a.reverse = rev;
            r.p.sequence_mut(r.seq).unwrap().settings.frame_rate = rate;
            r.track(0).items = vec![a];
            let s0 = rate.tick_of(45).to_units_floor(SR);
            let mix = r.mix(s0, 400);
            let d: Vec<f64> = mix[0].windows(2).map(|w| ((w[1] - w[0]) as f64) / 1e-5).collect();
            let (mn, mx) = d.iter().fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            // linear read of a ramp: constant step = ±speed (scaled by pan gain); nearest: steps alternate between integers
            report += &format!("LANE-D READLAW rate={rate:?} speed={speed} reverse={rev} step_min={mn:.4} step_max={mx:.4}\n");
            let signed = if rev { -speed } else { speed };
            cases += 1;
            // Two f32 ramp values, each rounded once at the source and once
            // at interpolation. Express their combined error in ramp steps.
            let peak = mix[0].iter().copied().map(f32::abs).fold(0.0, f32::max);
            let rounding = 2.0 * f64::from(peak) * f64::from(f32::EPSILON) / 1e-5;
            assert!((mn - signed).abs().max((mx - signed).abs()) <= rounding, "{report}");
        }
    }
    assert_eq!(cases, 14);
    println!("{report}");
}

// LANE-D PROBE (#99): varispeed reads re-anchor on floor(source clock) at every request. Does the
// output depend on how the mix is partitioned, and how far is it from one continuous linear read?
fn sine(i: i64, _c: usize) -> f32 {
    (0.25 * (2.0 * std::f64::consts::PI * 9000.0 * i as f64 / 48000.0).sin()) as f32
}
#[test]
fn varispeed_partition() {
    let mut report = String::new();
    let mut cases = 0;
    let rate = FrameRate::FPS_24;
    for speed in [1.001, 0.999, 0.5] {
        for poema in [false, true] {
            let mut r = Rig::new(&[sine]);
            let src = r.track(0).items[0].item;
            let mut a =
                r.p.make_track_item(
                    src,
                    TrackKind::Audio,
                    Tick(12 * TICKS_PER_SECOND / 48000 * 1000 + 7),
                    TimeRange::new(Tick(TICKS_PER_SECOND / 4), Tick(4 * TICKS_PER_SECOND)),
                    rate,
                )
                .unwrap();
            a.speed = speed;
            if poema {
                mark_poema_phase(&mut a);
            }
            r.track(0).items = vec![a.clone()];
            let s0 = a.start.to_units_floor(SR) + 10;
            let n = 9600usize;
            let whole = r.mix(s0, n);

            for sizes in [&[1601usize][..], &[7, 19][..], &[512][..], &[1][..]] {
                let cut = r.mix_cut(s0, n, sizes, None);
                let d = whole[0].iter().zip(&cut[0]).map(|(x, y)| (x - y).abs() as f64).fold(0.0, f64::max);

                report += &format!("LANE-D PART speed={speed} poema={poema} sizes={sizes:?} maxdiff={d:.6} ({:.1} LSB)\n", d * 32768.0);
                cases += 1;
                assert!(d == 0.0, "{report}");
            }
            // continuous linear model of the same clip, gain fitted by least squares
            let model: Vec<f64> = (0..n)
                .map(|k| {
                    let t = Tick::from_units(s0 + k as i64, SR);
                    let sc = a.source_time_at(t).0 as f64 * 48000.0 / TICKS_PER_SECOND as f64;
                    let i0 = sc.floor();
                    let fr = sc - i0;
                    let x0 = sine(i0 as i64, 0) as f64;
                    let x1 = sine(i0 as i64 + 1, 0) as f64;
                    x0 + (x1 - x0) * fr
                })
                .collect();
            let g = model.iter().zip(&whole[0]).map(|(m, o)| m * *o as f64).sum::<f64>() / model.iter().map(|m| m * m).sum::<f64>();
            let res = model.iter().zip(&whole[0]).map(|(m, o)| (g * m - *o as f64).abs()).fold(0.0, f64::max);
            assert!(res < 1.0 / 32768.0, "{res}");
            report += &format!("LANE-D CONT speed={speed} poema={poema} gain={g:.4} maxResidualVsContinuousLinear={res:.6} ({:.1} LSB)\n", res * 32768.0);
        }
    }
    assert_eq!(cases, 24);
    println!("{report}");
}
