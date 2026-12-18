use super::*;

#[test]
fn eq_changes_crossfade_and_coalesce_without_blocking() {
    let mut state = CallbackState::new(48000);
    let prepared = Mutex::new(GraphicEq::new(48000));
    let generation = AtomicU64::new(1);
    let mut last = 0.25_f32;
    let mut render = |state: &mut CallbackState, frames: usize| {
        let mut input = vec![0.25; frames * 2];
        state.process_eq(&mut input, &prepared, &generation);
        for pair in input.as_chunks::<2>().0 {
            assert_eq!(pair[0], pair[1]);
            assert!((pair[0] - last).abs() < 0.003);
            last = pair[0];
        }
    };
    render(&mut state, 128);
    for i in 0..10 {
        let mut guard = prepared.lock().unwrap();
        *guard = GraphicEq::prepared(
            48000,
            if i % 2 == 0 { [12.; 7] } else { [0.; 7] },
            i % 2 == 0,
            0.5,
        );
        generation.fetch_add(1, Ordering::Release);
        render(&mut state, 64);
        drop(guard);
        render(&mut state, 257);
    }
    render(&mut state, 960);
    render(&mut state, 1024);
    assert!(state.incoming.is_none() && state.eq.is_bypass());
    assert_eq!(state.eq_generation, 11);
    assert_eq!(last, 0.25 * perceptual_gain(0.5));
}

#[test]
fn volume_steps_keep_filter_history_and_full_eq_gain() {
    let sink = AudioOutput::headless_fallback().sink();
    let rate = sink.sample_rate();
    let mut state = CallbackState::new(rate);
    let bands = [0., 0., 0., 12., 0., 0., 0.];
    sink.set_eq(bands, false);
    let mut reference = GraphicEq::prepared(rate, bands, false, 1.);
    let mut phase = 0.;
    let mut previous = 0.;
    let mut peak = 0_f32;
    for volume in [0.2, 1., 0.2, 1., 0.] {
        sink.set_volume(volume);
        let target = f64::from(perceptual_gain(volume));
        let duration = rate as usize / 50;
        let mut input = vec![0.; duration * 4];
        for pair in input.as_chunks_mut::<2>().0 {
            pair.fill(f64::sin(phase) as f32);
            phase += std::f64::consts::TAU * 1000. / rate as f64;
        }
        let mut actual = input.clone();
        for chunk in actual.chunks_mut(254) {
            state.process_eq(chunk, &sink.prepared_eq, &sink.eq_generation);
            assert!(state.incoming.is_none());
        }
        for (i, pair) in input.as_chunks::<2>().0.iter().enumerate() {
            let (filtered, _) = reference.frame(pair[0], pair[1]);
            let t = ((i + 1) as f64 / duration as f64).min(1.);
            let gain = if previous == 0. {
                target
            } else {
                previous + (target - previous) * t * t * (3. - 2. * t)
            };
            assert!((actual[2 * i] as f64 - filtered * gain).abs() < 1e-6);
            peak = peak.max(actual[2 * i].abs());
        }
        previous = target;
    }
    eprintln!("Pre-limiter peak {peak:.6}");
    assert!((3.97..3.99).contains(&peak));
}

#[test]
fn eq_and_volume_are_adopted_together() {
    let mut state = CallbackState::new(48000);
    let prepared = Mutex::new(GraphicEq::prepared(48000, [0.; 7], false, 0.2));
    let generation = AtomicU64::new(1);
    let mut block = [1.; 128];
    state.process_eq(&mut block, &prepared, &generation);
    let mut guard = prepared.lock().unwrap();
    *guard = GraphicEq::prepared(48000, [12.; 7], true, 1.);
    generation.fetch_add(1, Ordering::Release);
    block.fill(1.);
    state.process_eq(&mut block, &prepared, &generation);
    assert!(block.iter().all(|&x| x == perceptual_gain(0.2)));
    drop(guard);
    block.fill(1.);
    state.process_eq(&mut block, &prepared, &generation);
    assert!(state.incoming.is_some());
    *prepared.lock().unwrap() = GraphicEq::prepared(48000, [0.; 7], false, 0.);
    generation.fetch_add(1, Ordering::Release);
    state.process_eq(&mut [1.; 1792], &prepared, &generation);
    assert_eq!(state.eq_generation, 2);
    let mut tail = [1.; 2048];
    state.process_eq(&mut tail, &prepared, &generation);
    assert_eq!(state.eq_generation, 3);
    assert!(tail[1920..].iter().all(|&x| x == 0.));
}

fn render(sink: &AudioSink, state: &mut CallbackState, out: &mut [f32]) {
    fill_audio_callback(out, 2, sink, state, |x, _| x);
}

#[test]
fn bass_boost_preserves_midrange_until_actual_peaks_trigger_limiting() {
    let sink = AudioOutput::headless_fallback().sink();
    let rate = sink.sample_rate() as usize;
    let mut state = CallbackState::new(rate as u32);
    let mut block = vec![0.; rate * 2];
    for (boost, loudness, amplitude) in [
        (0., false, 0.1),
        (0., true, 0.1),
        (12., false, 0.1),
        (12., true, 0.1),
        (12., true, 0.8),
    ] {
        sink.set_eq([boost, 0., 0., 0., 0., 0., 0.], loudness);
        for (i, pair) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let phase = std::f64::consts::TAU * i as f64 / rate as f64;
            pair[0] = amplitude * (63. * phase).sin() as f32;
            pair[1] = 0.1 * (1000. * phase).sin() as f32;
        }
        assert_eq!(sink.ring.lock().unwrap().push_slice(&block), block.len());
        for chunk in block.chunks_mut(512) {
            render(&sink, &mut state, chunk);
        }
        if amplitude > 0.1 {
            assert!(state.limiter.gain < 1.);
            assert!(block.iter().all(|v| v.abs() <= 0.94001));
            continue;
        }
        assert_eq!(state.limiter.gain, 1.);
        let db = |channel: usize| {
            let power = block[rate + channel..]
                .iter()
                .step_by(2)
                .map(|&x| f64::from(x).powi(2))
                .sum::<f64>();
            10. * (power * 4. / rate as f64 / 0.01).log10()
        };
        eprintln!(
            "Bass {boost}, Loudness {loudness}: 63 Hz {:.3} dB, 1 kHz {:.3} dB",
            db(0),
            db(1)
        );
        assert!(db(1).abs() < 0.05);
        if boost > 0. {
            assert!(db(0) > 9.);
        } else if loudness {
            assert!((8.7..9.1).contains(&db(0)));
        } else {
            assert!(db(0).abs() < 0.01);
        }
    }
}

#[test]
fn loudness_on_hot_mix_after_limiting() {
    let sink = AudioOutput::headless_fallback().sink();
    let rate = sink.sample_rate() as usize;
    let mut state = CallbackState::new(rate as u32);
    let mut baseline = [0.; 3];
    let frequencies = [125., 1000., 6000.];
    for enabled in [false, true] {
        sink.set_eq([0.; 7], enabled);
        let mut block = vec![0.; rate * 2];
        for (i, pair) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let phase = std::f64::consts::TAU * i as f64 / rate as f64;
            let sample = 0.45 * (125. * phase).cos()
                + 0.35 * (1000. * phase).cos()
                + 0.13 * (6000. * phase).cos();
            pair.fill(sample as f32);
        }
        assert_eq!(sink.ring.lock().unwrap().push_slice(&block), block.len());
        for chunk in block.chunks_mut(512) {
            render(&sink, &mut state, chunk);
        }
        assert!(block.iter().all(|v| v.abs() <= 0.94001));
        let levels = frequencies.map(|freq| {
            let mut c = 0.;
            let mut s = 0.;
            for (i, pair) in block[rate * 4 / 5..].as_chunks::<2>().0.iter().enumerate() {
                let phase = std::f64::consts::TAU * freq * i as f64 / rate as f64;
                c += f64::from(pair[0]) * phase.cos();
                s += f64::from(pair[0]) * phase.sin();
            }
            20. * c.hypot(s).log10()
        });
        if enabled {
            let [bass, mid, high] = std::array::from_fn(|i| levels[i] - baseline[i]);
            eprintln!("After limiter: 125 Hz {bass:.2}, 1 kHz {mid:.2}, 6 kHz {high:.2} dB");
            assert!(state.limiter.gain < 1.);
            assert!(bass - mid > 7. && high - mid > 4.);
        } else {
            baseline = levels;
        }
    }
}

#[test]
fn callback_two_tone_intermodulation() {
    for (amplitude_in, limited) in [(0.03, false), (0.45, true)] {
        let sink = AudioOutput::headless_fallback().sink();
        let rate = sink.sample_rate() as usize;
        let mut state = CallbackState::new(rate as u32);
        sink.set_eq([12.; 7], true);
        let mut signal = vec![0.; rate];
        for (i, pair) in signal.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let w = std::f64::consts::TAU * i as f64 / rate as f64;
            pair.fill((amplitude_in * ((1000. * w).sin() + (1300. * w).sin())) as f32);
        }
        assert_eq!(sink.ring.lock().unwrap().push_slice(&signal), signal.len());
        for block in signal.chunks_mut(512) {
            render(&sink, &mut state, block);
        }
        assert_eq!(state.limiter.gain < 1., limited);
        assert!(signal.iter().all(|v| v.abs() <= 0.94001));
        let tail = &signal[rate / 5..];
        let amplitude = |freq: f64| {
            let (mut c, mut s) = (0., 0.);
            for (i, pair) in tail.as_chunks::<2>().0.iter().enumerate() {
                let w = std::f64::consts::TAU * freq * i as f64 / rate as f64;
                c += pair[0] as f64 * w.cos();
                s += pair[0] as f64 * w.sin();
            }
            c.hypot(s) * 4. / tail.len() as f64
        };
        let fundamental = amplitude(1000.).min(amplitude(1300.));
        assert!(fundamental > 0.1);
        for freq in [300., 700., 1600., 2300.] {
            let db = 20. * (amplitude(freq) / fundamental).log10();
            eprintln!("limited={limited}, {freq} Hz {db:.1} dBc");
            assert!(db < -80.);
        }
    }
}
#[test]
fn callback_timing_during_crossfades() {
    let sink = AudioOutput::headless_fallback().sink();
    let rate = sink.sample_rate();
    let mut state = CallbackState::new(rate);
    let mut block = [0.1; 512];
    let mut times = Vec::new();
    sink.ring.lock().unwrap().push_slice(&[0.1; 16384]);
    for i in 0..512 {
        if i % 4 == 0 {
            sink.set_eq([if i % 8 == 0 { 12. } else { -12. }; 7], true);
        }
        sink.ring.lock().unwrap().push_slice(&[0.1; 512]);
        let start = std::time::Instant::now();
        render(&sink, &mut state, &mut block);
        times.push(start.elapsed());
        std::hint::black_box(&block);
    }
    times.sort_unstable();
    // Report timing without making CI depend on scheduler jitter.
    eprintln!(
        "256 frames at {rate} Hz, median {:?}, p99 {:?}, max {:?}",
        times[256], times[506], times[511]
    );
    assert_eq!(sink.callback_ticks.load(Ordering::Relaxed), 512);
}

// Only count on the rendering test thread. Other tests may run concurrently.
mod allocations {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    thread_local! { static COUNT: Cell<Option<usize>> = const { Cell::new(None) }; }
    struct Counting;
    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    // SAFETY: allocation and deallocation are paired through System, with the
    // original pointer/layout. Updating the thread-local Cell cannot allocate.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = COUNT.try_with(|c| c.set(c.get().map(|n| n + 1)));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }
    pub fn count(f: impl FnOnce()) -> usize {
        COUNT.set(Some(0));
        f();
        COUNT.replace(None).unwrap()
    }
}

fn test_sink(rate: u32) -> Arc<AudioSink> {
    let sink = AudioOutput::headless_fallback().sink();
    sink.sample_rate.store(rate, Ordering::Relaxed);
    *sink.ring.lock().unwrap() = AudioRing::new(65536, 2);
    // Mirror device setup before measuring the first callback. On macOS the
    // first lock can allocate the mutex's native storage.
    sink.vis_ring.lock().unwrap().clear();
    sink.prepare_eq();
    sink
}

#[test]
fn callback_sizes_are_allocation_free_and_match_split_buffers() {
    for rate in [44100, 48000, 88200, 96000, 176400, 192000] {
        let sink = test_sink(rate);
        let mut state = CallbackState::new(rate);
        for size in [64, 128, 256, 512, 1024, 2047, 2048, 2049, 4096, 8192] {
            let mut out = vec![0.; 2 * size];
            sink.set_eq([12., 9., 5., 0., 0., 0., 0.], true);
            sink.set_volume(if size % 2 == 0 { 1.4 } else { 0.4 });
            let input: Vec<_> = (0..size * 2)
                .map(|i| (i as f32 * 0.003).sin() * 0.8)
                .collect();
            sink.ring.lock().unwrap().push_slice(&input);
            assert_eq!(
                allocations::count(|| render(&sink, &mut state, &mut out)),
                0
            );
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.));
            assert!(sink.ring.lock().unwrap().is_empty());
        }
        assert_eq!(sink.callback_ticks(), 10);
        let simulate = |block: usize| {
            let sink = test_sink(rate);
            let mut state = CallbackState::new(rate);
            let mut out = vec![0.; 16384];
            sink.set_eq([12., 12., 6., 0., 0., 0., 0.], true);
            sink.ring.lock().unwrap().push_slice(&[0.4; 4096]);
            render(&sink, &mut state, &mut [0.; 4096]);
            sink.set_volume(0.55);
            sink.set_eq([10., 8., 0., 0., 0., 0., 0.], true);
            sink.ring.lock().unwrap().push_slice(&[0.7; 4080]);
            for chunk in out.chunks_mut(block * 2) {
                render(&sink, &mut state, chunk);
            }
            assert!(out.iter().any(|v| v.abs() > 0.1));
            out
        };
        assert_eq!(simulate(8192), simulate(127));
    }
}

#[test]
fn underrun_and_resume_ramp_raw_input_once_even_across_short_buffers() {
    let sink = test_sink(48000);
    sink.set_volume(0.5);
    let mut state = CallbackState::new(48000);
    let mut out = [0.; 2 * 2049];
    sink.ring.lock().unwrap().push_slice(&[0.8; 4080]);
    render(&sink, &mut state, &mut out);
    assert_eq!(sink.diagnostics().underruns, 1);
    let mut gap = [0.; 110];
    render(&sink, &mut state, &mut gap);
    let mut resumed = [0.; 128];
    sink.ring.lock().unwrap().push_slice(&[-0.8; 128]);
    render(&sink, &mut state, &mut resumed);
    let mut prev = 0.2;
    let mut max_step = 0_f32;
    for &v in out.iter().chain(&gap).chain(&resumed) {
        max_step = max_step.max((prev - v).abs());
        prev = v;
    }
    eprintln!("Partial underrun + resume, peak step {max_step:.7}");
    assert!(max_step <= 0.2 / 64. + 1e-6);
    assert_eq!(gap[109], 0.);
    assert_eq!(prev, -0.2);
    render(&sink, &mut state, &mut resumed);
    assert!((resumed[0] + 0.2 * 63. / 64.).abs() < 1e-6);
    assert_eq!(resumed[127], 0.);
}

#[test]
fn pause_mute_and_contended_locks_with_loudness() {
    let sink = test_sink(44100);
    let mut state = CallbackState::new(44100);
    sink.set_eq([12., 12., 6., 0., 0., 0., 0.], true);
    let mut out = vec![0.; 16384];
    sink.ring.lock().unwrap().push_slice(&vec![0.4; 65536]);
    render(&sink, &mut state, &mut out);
    sink.set_muted(true);
    render(&sink, &mut state, &mut out);
    assert!(out.last().unwrap().abs() < 1e-4);
    sink.set_paused(true);
    sink.set_volume(0.7);
    sink.set_muted(false);
    let before = sink.ring.lock().unwrap().len();
    render(&sink, &mut state, &mut out);
    assert_eq!(before, sink.ring.lock().unwrap().len());
    assert_eq!(sink.diagnostics().underruns, 0);
    sink.set_paused(false);
    render(&sink, &mut state, &mut out);
    assert!(out[0].abs() < 0.001 && out.last().unwrap().abs() > 0.05);
    sink.set_volume(1.);
    let _ring = sink.ring.lock().unwrap();
    let _vis = sink.vis_ring.lock().unwrap();
    let _eq = sink.prepared_eq.lock().unwrap();
    assert_eq!(
        allocations::count(|| render(&sink, &mut state, &mut out)),
        0
    );
    assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.));
}

#[test]
fn packets_at_previous_device_rate_do_not_enter_new_ring() {
    let sink = test_sink(48_000);
    sink.device_available.store(true, Ordering::Release);
    let session = sink.start_new_session();
    let cancel = AtomicBool::new(false);
    sink.push_at_rate(&[0.1; 16], 44_100, session, &cancel);
    assert!(sink.ring.lock().unwrap().is_empty());
    sink.push_at_rate(&[0.2; 16], 48_000, session, &cancel);
    assert_eq!(sink.ring.lock().unwrap().len(), 16);
}

#[cfg(windows)]
#[test]
#[ignore = "requires two active Windows audio outputs"]
fn follow_default_output_with_two_live_endpoints() {
    use cpal::platform::DeviceInner::Wasapi;
    let default = default_output_device().unwrap();
    let other = cpal::default_host()
        .output_devices()
        .unwrap()
        .find(|d| matches!((d.as_inner(), default.as_inner()), (Wasapi(a), Wasapi(b)) if a != b))
        .expect("connect a second audio output");

    // Reproduce a still-working old endpoint without changing Windows settings.
    let mut output = AudioOutput::headless_fallback();
    let sink = output.sink();
    sink.set_muted(true);
    sink.set_volume(0.35);
    sink.set_eq([3.; EQ_BAND_COUNT], true);
    let session = sink.start_new_session();
    output.reopen_on(Ok(other)).unwrap();
    let old_name = sink.output_device_name();
    let wait_for_audio = || {
        let start = std::time::Instant::now();
        let silence = vec![0.; sink.sample_rate() as usize / 2];
        sink.push_samples_for_session(&silence, session, &AtomicBool::new(false));
        while !sink.ring.lock().unwrap().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!sink.has_stream_error());
    };
    wait_for_audio();
    assert!(output.default_device_changed());
    output.reopen().unwrap();
    eprintln!("{old_name} -> {}", sink.output_device_name());
    assert!(!output.default_device_changed());
    assert_eq!(sink.active_session(), session);
    assert!(sink.is_muted() && sink.is_eq_loudness());
    assert_eq!(sink.eq_bands(), [3.; EQ_BAND_COUNT]);
    assert_eq!(sink.volume(), 0.35);
    wait_for_audio();
    sink.set_paused(true);
    output.reopen().unwrap();
    assert!(sink.is_paused());
}

#[test]
#[ignore = "requires a working default CPAL output device"]
fn reopen_after_device_error_and_simulated_wake_consumes_audio() {
    use std::time::{Instant, SystemTime};
    let mut output = AudioOutput::new();
    let sink = output.sink();
    assert!(sink.is_device_available());
    sink.set_muted(true);
    let mut now = SystemTime::now();
    let mut watchdog = OutputWatchdog::new(now, true, sink.callback_ticks());
    for (advance, error, expected) in [
        (
            Duration::from_millis(250),
            true,
            RecoveryAction::ReopenAudio,
        ),
        (
            Duration::from_secs(30),
            false,
            RecoveryAction::SystemWakeRecover,
        ),
    ] {
        now += advance;
        assert_eq!(
            watchdog.poll(now, true, error, sink.callback_ticks(), true),
            expected
        );
        let generation = sink.audio_generation();
        output.reopen().unwrap();
        watchdog.record_reopen_result(true, sink.callback_ticks());
        assert_eq!(sink.audio_generation(), generation + 1);
        let id = sink.start_new_session();
        let samples = vec![0.; sink.sample_rate() as usize / 2];
        sink.push_samples_for_session(&samples, id, &AtomicBool::new(false));
        let start = Instant::now();
        while !sink.ring.lock().unwrap().is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "output did not drain"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn large_device_buffers_preserve_mono_and_surround_mapping() {
    for channels in [1, 2, 6] {
        let sink = test_sink(48000);
        let mut state = CallbackState::new(48000);
        let mut out = vec![f32::NAN; 8192 * channels];
        let input = [0.6, -0.2].repeat(8192);
        sink.ring.lock().unwrap().push_slice(&input);
        assert_eq!(
            allocations::count(|| fill_audio_callback(
                &mut out,
                channels,
                &sink,
                &mut state,
                |v, _| v
            )),
            0
        );
        for frame in out.chunks_exact(channels) {
            if channels == 1 {
                assert!((frame[0] - 0.2).abs() < 1e-6);
            } else {
                assert_eq!(&frame[..2], &input[..2]);
                assert!(frame[2..].iter().all(|&s| s == 0.));
            }
        }
        assert_eq!(sink.callback_ticks(), 1);
    }
}
