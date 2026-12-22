//! Full-resolution Program texture before egui zoom, display transforms or overlays.
//! Run explicitly on a physical Mac with the synthetic ProRes fixture generator on PATH:
//! cargo test -p filmcraft-ui-egui --test metal_program -- --ignored --nocapture
#![cfg(target_os = "macos")]

use eframe::wgpu;
use filmcraft_engine::Session;
use filmcraft_gpu::GpuCompositor;
use filmcraft_render::plan::FramePlan;
use filmcraft_time::Tick;
use filmcraft_ui_egui::frames::{FrameKey, FrameServer, Target};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

// No allowance for GPU rounding. Compare every RGB byte of the opaque moving chart.
// Histogram buckets count pixels by their largest absolute 8-bit channel difference.
const TOLERANCE_LSB: u8 = 0;

fn metal() -> GpuCompositor {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
    let info = adapter.get_info();
    assert_eq!(info.backend, wgpu::Backend::Metal);
    assert_ne!(info.device_type, wgpu::DeviceType::Cpu);
    let features = filmcraft_gpu::optional_features(&adapter);
    println!("{} {:?} {:?}", info.name, info.backend, features);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_features: features, ..Default::default() })).unwrap();
    GpuCompositor::new(&device, &queue)
}

fn program(s: &Session, server: &FrameServer, gpu: &mut GpuCompositor, frame: i64, time: Tick, size: (usize, usize)) -> Vec<u8> {
    let seq = s.state.active_sequence.unwrap();
    assert!(!s.media.use_proxies());
    assert!(s.previews.frame(&s.media, &s.project, seq, frame, 1.0).is_none());
    let key = FrameKey { target: Target::SequencePlan(seq, gpu.caps()), frame, size: 1000, revision: s.revision, draft: false };
    assert!(!server.is_ready(&key));
    server.request(key, time, 1.0, &s.project, 0);
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(job) = server.take_records().into_iter().find(|r| r.key == key) {
            assert!(!job.cancelled && !job.preview);
            break;
        }
        assert!(Instant::now() < until, "missing live Program job");
        std::thread::sleep(Duration::from_millis(2));
    }
    let p = server.get_plan(&key).unwrap();
    let FramePlan::Layers { width, height, layers } = &p.plan else { panic!("expected the live GPU layer plan") };
    assert_eq!((*width, *height), size);
    assert_eq!(layers.len(), 1);
    assert_eq!((layers[0].frame.width, layers[0].frame.height), (640, 360));
    assert!(matches!(layers[0].frame.data, filmcraft_frame::PixelData::Yuv16 { .. }));
    // Same prepared plan and compositor call as FilmcraftApp::gpu_present.
    gpu.composite_prepared(&p.plan, Some(&p.prepared));
    let (w, h, rgba) = gpu.read_output().unwrap();
    assert_eq!((w as usize, h as usize), size);
    assert_eq!(rgba.len(), size.0 * size.1 * 4);
    rgba
}

fn compare(gpu: &mut GpuCompositor, path: &Path, fps: f64, ticks: i64, (w, h): (usize, usize)) -> u8 {
    let mut s = Session::default();
    s.media.set_use_proxies(false);
    s.execute("file.newSequence", json!({"width":w,"height":h,"fps":fps})).unwrap();
    let import = s.execute("file.import", json!({"paths":[path]})).unwrap();
    let item = import["items"][0].as_u64().unwrap();
    s.execute("timeline.place", json!({"track":"V1","item":item,"time":0,"matchSequence":false})).unwrap();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let scale = 100.0 * (w as f64 / 640.0).max(h as f64 / 360.0);
    s.execute("effects.setParam", json!({"clip":clip,"effect":"motion","param":"scale","value":scale})).unwrap();
    assert_eq!(s.active_sequence().unwrap().settings.frame_rate.frame_duration(), Tick(ticks));
    let server = FrameServer::new(s.media.clone(), s.services.clone(), s.previews.clone(), 1);
    server.set_raw_16bit(gpu.uploads_raw_16bit());
    server.set_profiling(true);
    let mut hist = BTreeMap::<u8, usize>::new();
    let mut previous = None;
    for n in [0, 1] {
        let time = Tick(ticks * n);
        let rgba = program(&s, &server, gpu, n, time, (w, h));
        let still = path.with_file_name(format!("program-{w}-{n}.png"));
        let out = s.execute("file.exportFrame", json!({"target":"program","format":"png","path":still,"import":false,"time":time.0})).unwrap();
        assert_eq!(out["time"], time.0);
        assert_eq!(out["target"], "program");
        let reference = image::open(still).unwrap().into_rgba8();
        assert_eq!(reference.dimensions(), (w as u32, h as u32));
        assert!(rgba[4 * ((h / 2) * w + w / 2)] > 220 && rgba[0] < 40);
        if let Some(last) = previous {
            assert!(last != rgba, "stale viewer frame");
        }
        let mut peak = 0;
        let mut at = 0;
        let mut opaque_peak = 0;
        let mut edges = 0;
        for (index, (a, b)) in rgba.chunks_exact(4).zip(reference.pixels()).enumerate() {
            let d = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
            if d > peak {
                peak = d;
                at = index;
            }
            if b[3] == 255 {
                opaque_peak = opaque_peak.max(d);
            }
            if (a[0] >= 128) != (b[0] >= 128) {
                edges += 1;
            }
            *hist.entry(d).or_default() += 1;
        }
        let (x, y) = (at % w, at / w);
        println!(
            "frame={n} peak={peak} opaque_peak={opaque_peak} at ({x},{y}) Metal {:?} Export Frame {:?} threshold-crossings={edges}",
            &rgba[4 * at..4 * at + 4],
            reference.get_pixel(x as u32, y as u32).0
        );
        previous = Some(rgba);
    }
    let max = *hist.keys().next_back().unwrap();
    println!("{fps:.6} {w}x{h} frames 0+1 max={max} pixels={hist:?}");
    max
}

#[test]
#[ignore = "physical Apple Metal device and ffmpeg CLI required"]
fn full_program_metal_vs_file_export_frame_scale_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut gpu = metal();
    let mut worst = 0;
    for (rate, fps, ticks) in [("24", 24.0, 10_584_000_000), ("24000/1001", 24000.0 / 1001.0, 10_594_584_000)] {
        let movie = dir.path().join(format!("chart-{ticks}.mov"));
        let chart = format!("nullsrc=s=640x360:r={rate},geq=lum='if(between(X,150,490)*between(Y,60+8*N,310+8*N),235,16)':cb=128:cr=128");
        assert!(
            Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", &chart, "-frames:v", "4", "-an", "-c:v", "prores_ks", "-profile:v", "0", "-pix_fmt", "yuv422p10le"])
                .arg(&movie)
                .status()
                .unwrap()
                .success()
        );
        for size in [(3848, 1776), (3840, 2160), (1080, 1920), (1920, 1080)] {
            worst = worst.max(compare(&mut gpu, &movie, fps, ticks, size));
        }
    }
    assert!(worst <= TOLERANCE_LSB, "Program vs Export Frame max {worst} LSB exceeds {TOLERANCE_LSB}");
}
