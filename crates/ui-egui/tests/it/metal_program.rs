#![cfg(target_os = "macos")]

use eframe::egui_wgpu::{RenderState, Renderer};
use eframe::wgpu;
use filmcraft_engine::Session;
use filmcraft_render::plan::FramePlan;
use filmcraft_time::Tick;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::frames::{FrameKey, Target};
use serde_json::json;
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn metal() -> RenderState {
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
    let target_format = wgpu::TextureFormat::Bgra8Unorm;
    let renderer = Renderer::new(&device, target_format, Default::default());
    RenderState {
        adapter,
        instance,
        device,
        queue,
        target_format,
        renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        available_adapters: Vec::new(),
    }
}

fn program(app: &mut FilmcraftApp, frame: i64, time: Tick, size: (usize, usize), case: &str) -> Vec<u8> {
    let s = &app.session;
    let server = &app.frames;
    let gpu = &app.gpu.as_ref().unwrap().compositor;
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
    use filmcraft_frame::{Chroma, PixelData};
    let two = matches!(case, "stack" | "dissolve" | "alpha");
    assert_eq!(layers.len(), if two { 2 } else { 1 }, "{case}");
    match case {
        "422" => assert!(matches!(layers[0].frame.data, PixelData::Yuv16 { bits: 10, chroma: Chroma::C422, .. })),
        "420" => assert!(matches!(layers[0].frame.data, PixelData::Yuv8 { chroma: Chroma::C420, .. })),
        "alpha" => assert!(matches!(layers[1].frame.data, PixelData::Yuv16 { alpha: Some(_), .. })),
        "hdr" => assert!(layers[0].input.is_some()),
        "stack" | "dissolve" => assert!(layers[1].opacity > 0. && layers[1].opacity < 1.),
        _ => {}
    }
    let (_, presented) = app.gpu_present(key, &p).expect("Metal Program texture");
    assert_eq!(presented, (size.0 as u32, size.1 as u32));
    let rgba = app.gpu.as_ref().unwrap().compositor.read_output().unwrap().2;
    if case == "420" && size == (1920, 1080) {
        // Drive the normal device-error path, including the cached-key case.
        app.gpu.as_ref().unwrap().broken.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(app.gpu_present(key, &p).is_none());
        assert!(app.gpu.is_none());
        let cpu = FrameKey { target: Target::Sequence(seq), ..key };
        app.frames.request(cpu, time, 1., &app.session.project, 0);
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(image) = app.frames.get(&cpu) {
                assert!(rgba == image.px, "CPU fallback differs from the Metal frame");
                break;
            }
            assert!(Instant::now() < until, "missing CPU fallback frame");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    rgba
}

// Synthetic hard edge, high frequency detail, skin-like ramp and dark steps.
fn chart(dir: &Path, size: (usize, usize), rate: &str, kind: &str) -> std::path::PathBuf {
    let (w, h) = size;
    let png = dir.join("chart.png");
    image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let x = if kind == "420" { w as u32 - 1 - x } else { x };
        let u = x * 256 / w as u32;
        let c = match (u / 128, y * 2 / h as u32) {
            (0, 0) => {
                if x < w as u32 / 5 {
                    [0, 0, 0]
                } else {
                    [255, 252, 240]
                }
            }
            (1, 0) => {
                if (x ^ y) & 2 == 0 {
                    [255, 170, 30]
                } else {
                    [7, 24, 151]
                }
            }
            (0, _) => [124 + u as u8, 68 + (u / 2) as u8, 50 + (u / 3) as u8],
            _ => [8 + (x % 7) as u8, 12 + (y % 9) as u8, 16],
        };
        image::Rgba([c[0], c[1], c[2], if kind == "alpha" { u as u8 } else { 255 }])
    })
    .save(&png)
    .unwrap();
    let path = dir.join(format!("{kind}.mov"));
    let codec = match kind {
        "420" => ["libx264", "-preset", "ultrafast", "yuv420p"],
        "alpha" => ["prores_ks", "-profile:v", "4", "yuva444p10le"],
        _ => ["prores_ks", "-profile:v", "3", "yuv422p10le"],
    };
    assert!(
        Command::new(std::env::var_os("FILMCRAFT_FFMPEG").unwrap_or_else(|| "ffmpeg".into()))
            .args(["-v", "error", "-y", "-loop", "1", "-framerate", rate, "-i"])
            .arg(png)
            .args([
                "-vf",
                "drawbox=x=iw/2-16:y=ih/2-16:w=32:h=32:color=red:t=fill:enable='eq(n,4)'",
                "-frames:v",
                "16",
                "-c:v",
                codec[0],
                codec[1],
                codec[2],
                "-pix_fmt",
                codec[3]
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    path
}

fn compare(rs: &RenderState, files: &[&Path], fps: f64, size: (usize, usize), case: &str, scale: f64) -> usize {
    let (w, h) = size;
    let mut s = Session::default();
    s.media.set_use_proxies(false);
    s.execute("file.newSequence", json!({"width":w,"height":h,"fps":fps})).unwrap();
    let rate = s.active_sequence().unwrap().settings.frame_rate;
    assert_eq!(rate.as_f64(), fps);
    let step = rate.frame_duration().0;
    for (i, file) in files.iter().enumerate() {
        let item = s.execute("file.import", json!({"paths":[file]})).unwrap()["items"][0].as_u64().unwrap();
        if case == "hdr" {
            s.execute("clip.interpretFootage", json!({"items":[item],"colorSpace":"rec2100-pq"})).unwrap();
        }
        let track = if case == "dissolve" { 0 } else { i };
        let mut args = json!({"track":format!("V{}",track+1),"item":item,"time":0,"audio":false,"matchSequence":false});
        if case == "dissolve" {
            args["time"] = json!(8 * i as i64 * step);
            args["sourceIn"] = json!(4 * step);
            args["duration"] = json!(8 * step);
        }
        s.execute("timeline.place", args).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[track].items.last().unwrap().id.0;
        s.execute("effects.setParam", json!({"clip":clip,"effect":"motion","param":"scale","value":scale})).unwrap();
        if case == "stack" && i == 1 {
            s.execute("effects.setParam", json!({"clip":clip,"effect":"opacity","param":"opacity","value":37.})).unwrap();
        }
        if case == "speed" {
            s.execute("clip.speedDuration", json!({"clips":[clip],"speed":200})).unwrap();
        }
    }
    if case == "dissolve" {
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        s.execute("effects.apply", json!({"effect":"cross_dissolve","clip":clip,"edge":"out","frames":4})).unwrap();
    }
    // At 200% the third output frame must show source frame 4 (the red patch).
    let n = match case {
        "dissolve" => 8,
        "speed" => 2,
        _ => 0,
    };
    let t = Tick(n * step);
    let mut app = FilmcraftApp::new(s);
    app.set_wgpu(rs.clone());
    app.frames.set_profiling(true);
    let rgba = program(&mut app, n, t, size, case);
    let still = files[0].with_file_name(format!("program-{case}-{scale}.png"));
    let r = app.session.execute("file.exportFrame", json!({"target":"program","format":"png","path":still,"import":false,"time":t.0})).unwrap();
    assert_eq!(r["time"], t.0);
    let img = image::open(&still).unwrap().into_rgba8();
    assert_eq!(img.dimensions(), (w as u32, h as u32));
    assert_eq!(rgba.len(), w * h * 4);
    if case == "speed" {
        let p = img.get_pixel(w as u32 / 2, h as u32 / 2);
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "missing retimed patch {p:?}");
    }
    let (mut diff, mut peak, mut at) = (0, 0, 0);
    for (j, (a, b)) in rgba.as_chunks::<4>().0.iter().zip(img.pixels()).enumerate() {
        let d = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        if d > 0 {
            diff += 1;
        }
        if d > peak {
            peak = d;
            at = j;
        }
    }
    println!("METAL {case} {fps} {w}x{h} scale={scale} diff={diff} peak={peak} at={},{}", at % w, at / w);
    diff
}
// Compare all four channels, with zero tolerance. The alpha ramp is over
// an opaque second shot so a PNG and an opaque monitor have the same backing.
#[test]
fn metal_program_matches_file_export_frame() {
    let dir = tempfile::tempdir().unwrap();
    let state = metal();
    let mut diff = 0;
    for (rate, fps) in [("24", 24.), ("24000/1001", 24000. / 1001.)] {
        for size in [(3840, 2160), (3848, 1776), (1080, 1920), (1920, 1080)] {
            let a = chart(dir.path(), size, rate, "422");
            let b = chart(dir.path(), size, rate, "420");
            let alpha = chart(dir.path(), size, rate, "alpha");
            for (kind, movie) in [("422", &a), ("420", &b)] {
                for scale in [100., 137.] {
                    diff += compare(&state, &[movie], fps, size, kind, scale);
                }
            }
            for case in ["stack", "alpha", "dissolve", "speed", "hdr"] {
                let files = match case {
                    "stack" | "dissolve" => vec![a.as_path(), b.as_path()],
                    "alpha" => vec![b.as_path(), alpha.as_path()],
                    _ => vec![a.as_path()],
                };
                diff += compare(&state, &files, fps, size, case, 123.);
            }
        }
    }
    assert_eq!(diff, 0);
}
