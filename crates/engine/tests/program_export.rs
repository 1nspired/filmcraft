// Synthetic full-resolution monitor/export comparison by @1nspired.
use filmcraft_engine::Session;
use filmcraft_render::{RenderOptions, render_sequence_rgba8};
use filmcraft_time::Tick;
use serde_json::json;

#[test]
fn program_monitor_and_opaque_export_keep_the_same_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("chart.png");
    image::RgbImage::from_fn(640, 360, |x, y| {
        let patch = (150..=490).contains(&x) && (60..=310).contains(&y);
        image::Rgb(if patch { [255, 250, 234] } else { [56, 88, 129] })
    })
    .save(&source)
    .unwrap();
    for (fps, frame_ticks) in [(24.0, 10_584_000_000), (24000.0 / 1001.0, 10_594_584_000)] {
        for (width, height) in [(3848, 1776), (3840, 2160), (1080, 1920), (1920, 1080)] {
            let mut s = Session::default();
            s.execute("file.newSequence", json!({"width":width,"height":height,"fps":fps})).unwrap();
            let import = s.execute("file.import", json!({"paths":[source]})).unwrap();
            let item = import["items"][0].as_u64().unwrap();
            s.execute("timeline.place", json!({"track":"V1","item":item,"time":0})).unwrap();
            let seq = s.state.active_sequence.unwrap();
            assert_eq!(s.active_sequence().unwrap().settings.frame_rate.frame_duration(), Tick(frame_ticks));
            let provider = s.media.full_res_provider(s.project.clone(), s.services.clone());
            let (w, h, monitor) =
                render_sequence_rgba8(&s.project, seq, Tick(0), RenderOptions { scale: 1.0, captions: true, ..Default::default() }, &provider);
            assert_eq!((w, h), (width, height));
            assert_eq!(monitor.len(), width * height * 4);
            assert!(monitor[4 * (width * (height / 2) + width / 2)] > 220);
            assert!(monitor.chunks_exact(4).any(|p| p[0] < 100));
            let path = dir.path().join(format!("frame-{width}-{fps}.png"));
            let out = s
                .execute(
                    "file.exportMedia",
                    json!({"path":path,"format":"png","alpha":false,"range":"custom","startSeconds":0,"endSeconds":1.0/fps,"wait":true}),
                )
                .unwrap();
            let export = image::open(out["path"].as_str().unwrap()).unwrap().to_rgb8();
            assert_eq!(export.dimensions(), (width as u32, height as u32));
            // Monitor RGB is composited over black, but the fourth byte retains source coverage.
            let errors = monitor.chunks_exact(4).zip(export.pixels()).filter(|(p, q)| p[..3] != q.0).count();
            println!("{width}x{height} at {fps}: {errors} mismatched RGB pixels");
            assert_eq!(errors, 0);
        }
    }
}
