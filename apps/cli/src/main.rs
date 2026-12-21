//! gnom3d-cli — headless access to the GNOM3D core.

use glam::Vec3;
use gnom3d_core::camera::Camera;
use gnom3d_core::project::{self, ProjectFile};
use gnom3d_core::{ObjectKind, dmx, fixtures, templates};
use gnom3d_i18n::{t, tf};
use gnom3d_renderer::{Look, Quality, RenderMode, RenderOptions, Renderer, ToneMapper};
use std::path::Path;
use std::time::{Duration, Instant};

/// Help text, in the user's language.
fn usage() -> &'static str {
    t!("gnom3d-cli — GNOM3D command line

USAGE:
  gnom3d-cli new <file.g3d> [--template empty|concert|theatre|club|arena|outdoor] [--fixtures N] [--name NAME]
  gnom3d-cli info <file.g3d>
  gnom3d-cli validate <file.g3d>
  gnom3d-cli render <file.g3d> <out.png> [--width W] [--height H] [--quality Q] [--mode work|realistic|lux_map|clay|wireframe|beams_only|path_traced]
                    [--eye x,y,z] [--target x,y,z] [--exposure E] [--spp N]
                    [--tonemap aces|agx|neutral] [--auto-exposure] [--no-taa]
                    [--no-ssao] [--no-ssgi] [--no-ssr]   (also on bench)
                    [--no-denoise] [--white-balance K] [--contrast C] [--saturation S] [--vignette V] [--ae-comp EV]
  gnom3d-cli bench [--fixtures 100,500] [--frames N] [--width W] [--height H] [--quality Q] [--mode M]
  gnom3d-cli bench --show <file.g3d> [--camera NAME] [--frames N] [--width W] [--height H] [--quality Q] [--mode M] [--out PNG]
                    [--no-ssao] [--no-ssgi] [--no-ssr]
  gnom3d-cli artnet-test <file.g3d> [--sacn] [--target 127.0.0.1:6454|5568] [--seconds S]
  gnom3d-cli report <file.g3d> <out_dir>
  gnom3d-cli logo <logo.png|.jpg|.svg> | --remove   (logo printed on every report)
  gnom3d-cli import-gdtf <file.g3d> <fixture.gdtf>
  gnom3d-cli apply-ies <file.g3d> <beam.ies|.ldt> [--type TYPE_ID]
  gnom3d-cli export-mvr <file.g3d> <out.mvr>
  gnom3d-cli export-gdtf <type-id> <out.gdtf> [--project file.g3d]
  gnom3d-cli import-mvr <file.g3d> <in.mvr>
  gnom3d-cli import-splat <file.g3d> <capture.ply|.splat|.spz> [--scale METRES_PER_UNIT] [--at x,y,z]
  gnom3d-cli rest <file.g3d> [--only NAME_OR_LAYER_PART] [--together]   (stand objects on the ground under them)

Quality: ultra_low | low | medium | high | ultra")
}

fn main() {
    gnom3d_i18n::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("{}", tf!("error: {e}", e = e));
        std::process::exit(1);
    }
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn num<T: std::str::FromStr>(args: &[String], name: &str, default: T) -> Result<T, String> {
    flag(args, name).map_or(Ok(default), |v| v.parse().map_err(|_| tf!("{name}: invalid number '{v}'", name = name, v = v)))
}

fn vec3(s: &str) -> Result<Vec3, String> {
    let v: Vec<f32> =
        s.split(',').map(|x| x.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| tf!("bad vector '{s}'", s = s))?;
    (v.len() == 3).then(|| Vec3::new(v[0], v[1], v[2])).ok_or_else(|| tf!("expected x,y,z, got '{s}'", s = s))
}

fn quality(args: &[String]) -> Result<Quality, String> {
    flag(args, "--quality").map_or(Ok(Quality::Medium), |q| {
        serde_json::from_value(serde_json::Value::String(q.into())).map_err(|_| tf!("unknown quality '{q}'", q = q))
    })
}

fn mode(args: &[String]) -> Result<RenderMode, String> {
    flag(args, "--mode").map_or(Ok(RenderMode::Realistic), |m| {
        serde_json::from_value(serde_json::Value::String(m.into())).map_err(|_| tf!("unknown mode '{m}'", m = m))
    })
}

fn tone_mapper(args: &[String]) -> Result<ToneMapper, String> {
    flag(args, "--tonemap").map_or(Ok(ToneMapper::default()), |m| {
        serde_json::from_value(serde_json::Value::String(m.into()))
            .map_err(|_| tf!("unknown tone mapper '{m}' (aces | agx | neutral)", m = m))
    })
}

fn positional(args: &[String], i: usize) -> Result<&str, String> {
    args.get(i).map(String::as_str).filter(|a| !a.starts_with("--")).ok_or_else(|| usage().to_string())
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("new") => {
            let path = positional(args, 1)?;
            let scene = match flag(args, "--template").unwrap_or("concert") {
                "empty" => templates::empty(),
                "concert" => templates::concert(num(args, "--fixtures", 24)?),
                "theatre" => templates::theatre(),
                "club" => templates::club(),
                "arena" => templates::arena(),
                "outdoor" => templates::outdoor(),
                other => return Err(tf!("unknown template '{t}'", t = other)),
            };
            let name = flag(args, "--name").unwrap_or(t!("Untitled show"));
            project::save(Path::new(path), &ProjectFile::new(name, scene))?;
            println!("{}", tf!("created {path}", path = path));
            Ok(())
        }
        Some("import-gdtf") => {
            let path = Path::new(positional(args, 1)?);
            let p = project::load(path)?;
            let bytes = std::fs::read(positional(args, 2)?).map_err(|e| e.to_string())?;
            let (cmd, id, warnings) = gnom3d_gdtf::import_command(&bytes)?;
            let mut doc = gnom3d_core::Document::new(p.scene);
            doc.execute(cmd).map_err(|e| e.to_string())?;
            project::save(path, &ProjectFile::new(p.name, doc.scene))?;
            println!("{}", tf!("imported {id}", id = id));
            for w in warnings {
                println!("  {w}");
            }
            Ok(())
        }
        Some("apply-ies") => {
            let path = Path::new(positional(args, 1)?);
            let p = project::load(path)?;
            let file = positional(args, 2)?;
            let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
            let only = flag(args, "--type");
            let ids: Vec<_> = p.scene.fixtures().filter(|(_, f)| only.is_none_or(|t| f.type_id == t)).map(|(o, _)| o.id).collect();
            let name = Path::new(file).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
            let (commands, types) = gnom3d_core::ies::apply_commands(&p.scene, &ids, &bytes, &name)?;
            let mut doc = gnom3d_core::Document::new(p.scene);
            doc.execute(gnom3d_core::Command::Batch { commands }).map_err(|e| e.to_string())?;
            project::save(path, &ProjectFile::new(p.name, doc.scene))?;
            println!("{}", tf!("{n} fixtures now use {types}", n = ids.len(), types = types.join(", ")));
            Ok(())
        }
        Some("export-gdtf") => {
            // Imported types live in a project: loading it registers them.
            if let Some(project) = flag(args, "--project") {
                project::load(Path::new(project))?;
            }
            let id = positional(args, 1)?;
            let t = gnom3d_core::fixtures::find(id).ok_or_else(|| tf!("unknown fixture type {id}", id = id))?;
            let out = positional(args, 2)?;
            std::fs::write(out, gnom3d_gdtf::to_gdtf(t)?).map_err(|e| e.to_string())?;
            println!("{}", tf!("wrote {out}", out = out));
            Ok(())
        }
        Some("export-mvr") => {
            let p = project::load(Path::new(positional(args, 1)?))?;
            let out = positional(args, 2)?;
            std::fs::write(out, gnom3d_mvr::export_mvr(&p.scene, &p.name)?).map_err(|e| e.to_string())?;
            println!("{}", tf!("wrote {out}", out = out));
            Ok(())
        }
        Some("import-mvr") => {
            let path = Path::new(positional(args, 1)?);
            let p = project::load(path)?;
            let bytes = std::fs::read(positional(args, 2)?).map_err(|e| e.to_string())?;
            let (commands, warnings) = gnom3d_mvr::import_commands(&bytes)?;
            let mut doc = gnom3d_core::Document::new(p.scene);
            let out = doc.execute(gnom3d_core::Command::Batch { commands }).map_err(|e| e.to_string())?;
            project::save(path, &ProjectFile::new(p.name, doc.scene))?;
            println!("{}", tf!("imported {n} objects", n = out.affected.len()));
            for w in warnings {
                println!("  {w}");
            }
            Ok(())
        }
        Some("import-splat") => {
            let path = Path::new(positional(args, 1)?);
            let p = project::load(path)?;
            let file = Path::new(positional(args, 2)?);
            let at = flag(args, "--at").map_or(Ok(Vec3::ZERO), vec3)?;
            let start = Instant::now();
            let cloud = gnom3d_core::splat::load_file(file)?;
            let (splats, triangles) = (cloud.splats.len(), cloud.proxy.indices.len() / 3);
            let name = file.file_stem().map_or(t!("Venue").into(), |s| s.to_string_lossy().into_owned());
            let commands =
                gnom3d_core::splat::import_commands(&p.scene, &name, cloud, gnom3d_core::Transform::at(at), num(args, "--scale", 1.0)?);
            let mut doc = gnom3d_core::Document::new(p.scene);
            doc.execute(gnom3d_core::Command::Batch { commands }).map_err(|e| e.to_string())?;
            project::save(path, &ProjectFile::new(p.name, doc.scene))?;
            println!(
                "{}",
                tf!(
                    "imported {splats} splats, proxy of {triangles} triangles, in {s} s",
                    splats = splats,
                    triangles = triangles,
                    s = format!("{:.1}", start.elapsed().as_secs_f32())
                )
            );
            Ok(())
        }
        Some("rest") => {
            let path = Path::new(positional(args, 1)?);
            let p = project::load(path)?;
            let only = flag(args, "--only").unwrap_or("");
            let ids: Vec<_> = p.scene.objects.iter().filter(|o| o.name.contains(only) || o.layer.contains(only)).map(|o| o.id).collect();
            let start = Instant::now();
            let commands = gnom3d_core::ground::rest_commands(&p.scene, &ids, has(args, "--together"))?;
            let mut doc = gnom3d_core::Document::new(p.scene);
            let out = doc.execute(gnom3d_core::Command::Batch { commands }).map_err(|e| e.to_string())?;
            project::save(path, &ProjectFile::new(p.name, doc.scene))?;
            let n = out.affected.iter().collect::<std::collections::BTreeSet<_>>().len();
            println!("{}", tf!("{n} objects on the ground, in {s} s", n = n, s = format!("{:.2}", start.elapsed().as_secs_f32())));
            Ok(())
        }
        Some("info") => {
            let p = project::load(Path::new(positional(args, 1)?))?;
            let count = |k: &str| p.scene.objects.iter().filter(|o| o.kind.label() == k).count();
            println!("{}", tf!("name: {name}\nformat: {format} v{version}", name = p.name, format = p.format, version = p.version));
            println!(
                "{}",
                tf!(
                    "objects: {n} (stages {stages}, trusses {trusses}, truss corners {corners}, fixtures {fixtures}, LED screens {screens}, blocks {blocks}, haze machines {haze})",
                    n = p.scene.objects.len(),
                    stages = count("stage"),
                    trusses = count("truss"),
                    corners = count("truss_corner"),
                    fixtures = count("fixture"),
                    screens = count("led_screen"),
                    blocks = count("block"),
                    haze = count("haze_machine")
                )
            );
            let universes = dmx::encode(&p.scene);
            println!("{}", tf!("patched universes: {list}", list = format!("{:?}", universes.keys().collect::<Vec<_>>())));
            println!("{}", tf!("atmosphere: density {d} /m, g {g}", d = p.scene.atmosphere.density, g = p.scene.atmosphere.anisotropy));
            Ok(())
        }
        Some("validate") => {
            let p = project::load(Path::new(positional(args, 1)?))?;
            let issues = dmx::find_conflicts(&p.scene);
            let hierarchy = p.scene.hierarchy_issues();
            let unpatched: Vec<_> = p.scene.fixtures().filter(|(_, f)| f.patch.is_none()).map(|(o, _)| o.name.clone()).collect();
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({ "patch_issues": issues, "hierarchy_issues": hierarchy, "unpatched_fixtures": unpatched })
                )
                .unwrap()
            );
            if issues.is_empty() && hierarchy.is_empty() {
                Ok(())
            } else {
                Err(tf!("{p} patch issue(s), {h} hierarchy issue(s)", p = issues.len(), h = hierarchy.len()))
            }
        }
        Some("render") => {
            let p = project::load(Path::new(positional(args, 1)?))?;
            let out = positional(args, 2)?;
            let mut cam = Camera::default();
            if let Some(e) = flag(args, "--eye") {
                cam.eye = vec3(e)?;
            }
            if let Some(t) = flag(args, "--target") {
                cam.target = vec3(t)?;
            }
            let opts = RenderOptions {
                width: num(args, "--width", 1920)?,
                height: num(args, "--height", 1080)?,
                quality: quality(args)?,
                mode: mode(args)?,
                tone_mapper: tone_mapper(args)?,
                auto_exposure: args.iter().any(|a| a == "--auto-exposure"),
                taa: !args.iter().any(|a| a == "--no-taa"),
                exposure: num(args, "--exposure", RenderOptions::default().exposure)?,
                ssao: !has(args, "--no-ssao"),
                ssgi: !has(args, "--no-ssgi"),
                ssr: !has(args, "--no-ssr"),
                path_max_samples: num(args, "--spp", 256)?,
                path_spp: 8,
                path_denoise: !has(args, "--no-denoise"),
                look: Look {
                    white_balance_k: num(args, "--white-balance", 6500.0)?,
                    contrast: num(args, "--contrast", 1.0)?,
                    saturation: num(args, "--saturation", 1.0)?,
                    vignette: num(args, "--vignette", 0.0)?,
                },
                ae_compensation_ev: num(args, "--ae-comp", 0.0)?,
                ..Default::default()
            };
            let mut r = Renderer::headless()?;
            // A still has no clock: show haze machines as they settle at their output.
            let mut scene = p.scene.clone();
            gnom3d_core::haze::settle(&mut scene);
            gnom3d_core::media::apply(&mut scene, 0.0); // stills show each clip's first frame
            let start = Instant::now();
            if opts.mode == RenderMode::PathTraced {
                // Accumulate to the requested samples; waiting now and then keeps the GPU queue short.
                while r.render(&scene, &cam, &opts).samples < opts.path_max_samples {
                    r.wait_idle();
                }
            }
            let (img, stats) = r.capture(&scene, &cam, &opts)?;
            img.save(out).map_err(|e| e.to_string())?;
            println!(
                "{}",
                tf!(
                    "wrote {out} ({w}x{h}), {lights} active lights, {calls} draw calls",
                    out = out,
                    w = img.width(),
                    h = img.height(),
                    lights = stats.active_lights,
                    calls = stats.draw_calls
                )
            );
            if opts.mode == RenderMode::PathTraced {
                let s = start.elapsed().as_secs_f64();
                println!(
                    "{}",
                    tf!(
                        "{n} samples per pixel in {s} s ({rate} spp/s)",
                        n = stats.samples,
                        s = format!("{s:.1}"),
                        rate = format!("{:.2}", stats.samples as f64 / s)
                    )
                );
            }
            Ok(())
        }
        Some("bench") => bench(args),
        Some("artnet-test") => artnet_test(args),
        Some("report") => report(args),
        Some("logo") => logo(args),
        _ => Err(usage().into()),
    }
}

fn bench(args: &[String]) -> Result<(), String> {
    if let Some(path) = flag(args, "--show") {
        return bench_show(path, args);
    }
    let counts: Vec<usize> = flag(args, "--fixtures")
        .unwrap_or("100,500")
        .split(',')
        .map(|s| s.trim().parse().map_err(|_| tf!("bad count '{s}'", s = s)))
        .collect::<Result<_, _>>()?;
    let frames: usize = num(args, "--frames", 60)?;
    let opts = RenderOptions {
        width: num(args, "--width", 1920)?,
        height: num(args, "--height", 1080)?,
        quality: quality(args)?,
        mode: mode(args)?,
        tone_mapper: tone_mapper(args)?,
        auto_exposure: args.iter().any(|a| a == "--auto-exposure"),
        taa: !args.iter().any(|a| a == "--no-taa"),
        ..Default::default()
    };
    let mut r = Renderer::headless()?;
    if let Some(i) = &r.adapter_info {
        println!("adapter: {} ({:?}, {:?})", i.name, i.device_type, i.backend);
    }
    println!(
        "output {}x{}, quality {}, {} frames per scene (CPU+GPU, waits for the GPU every frame)",
        opts.width,
        opts.height,
        opts.quality.label(),
        frames
    );
    println!("{:>9} {:>7} {:>9} {:>11} {:>9} {:>9} {:>9}", "fixtures", "lights", "instances", "triangles", "avg ms", "p95 ms", "cpu ms");
    let cam = Camera { eye: Vec3::new(0.0, 8.0, 30.0), target: Vec3::new(0.0, 3.0, 0.0), ..Default::default() };
    for n in counts {
        let scene = templates::concert(n);
        for f in 0..5 {
            r.render(&scene, &cam, &RenderOptions { frame: f, ..opts.clone() });
        }
        r.wait_idle();
        let mut times = Vec::with_capacity(frames);
        let mut cpu = 0.0;
        let mut stats = Default::default();
        for f in 0..frames {
            let t = Instant::now();
            stats = r.render(&scene, &cam, &RenderOptions { frame: f as u32, ..opts.clone() });
            r.wait_idle();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            cpu += stats.cpu_ms as f64;
        }
        times.sort_by(f64::total_cmp);
        let avg = times.iter().sum::<f64>() / frames as f64;
        let p95 = times[((frames as f64 * 0.95) as usize).min(frames - 1)];
        println!(
            "{:>9} {:>7} {:>9} {:>11} {:>9.2} {:>9.2} {:>9.2}",
            n,
            stats.active_lights,
            stats.instances,
            stats.triangles,
            avg,
            p95,
            cpu / frames as f64
        );
    }
    Ok(())
}

/// Virtual DMX source: animates every patched fixture of a project and sends it as Art-Net
/// (or sACN with --sacn, unicast to --target).
fn artnet_test(args: &[String]) -> Result<(), String> {
    let mut scene = project::load(Path::new(positional(args, 1)?))?.scene;
    let sacn = args.iter().any(|a| a == "--sacn");
    let target = flag(args, "--target").unwrap_or(if sacn { "127.0.0.1:5568" } else { "127.0.0.1:6454" });
    let seconds: f32 = num(args, "--seconds", 30.0)?;
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    if target.starts_with("255.") || target.ends_with(".255:6454") {
        socket.set_broadcast(true).map_err(|e| e.to_string())?;
    }
    println!(
        "{}",
        tf!(
            "sending {protocol} to {target} for {seconds} s (Ctrl+C to stop)",
            protocol = if sacn { "sACN" } else { "Art-Net" },
            target = target,
            seconds = seconds
        )
    );
    let start = Instant::now();
    let mut seq = 1u8;
    while start.elapsed().as_secs_f32() < seconds {
        let t = start.elapsed().as_secs_f32();
        animate(&mut scene, t);
        for (u, data) in dmx::encode(&scene) {
            let packet = if sacn {
                gnom3d_artnet::sacn::encode(u, 100, seq, "gnom3d-cli", false, &data)
            } else {
                gnom3d_artnet::encode(u - 1, seq, &data)
            };
            socket.send_to(&packet, target).map_err(|e| e.to_string())?;
        }
        if !sacn {
            // EBU 25 fps timecode running from 00:00:00:00, like a console playing a show.
            let f = (t * 25.0) as u32;
            let tc = gnom3d_artnet::TimeCode {
                hours: (f / 90_000 % 24) as u8,
                minutes: (f / 1500 % 60) as u8,
                seconds: (f / 25 % 60) as u8,
                frames: (f % 25) as u8,
                kind: 1,
            };
            socket.send_to(&gnom3d_artnet::encode_timecode(tc), target).map_err(|e| e.to_string())?;
        }
        seq = seq.wrapping_add(1).max(1);
        std::thread::sleep(Duration::from_millis(25)); // ~40 Hz, typical DMX refresh
    }
    Ok(())
}

/// Renders a saved show with every fixture moving (see `animate`) and reports frame time and, where
/// the GPU can time passes, the milliseconds of each pass.
fn bench_show(path: &str, args: &[String]) -> Result<(), String> {
    let mut scene = project::load(Path::new(path))?.scene;
    gnom3d_core::haze::settle(&mut scene);
    let frames: usize = num(args, "--frames", 120)?;
    let opts = RenderOptions {
        width: num(args, "--width", 1920)?,
        height: num(args, "--height", 1080)?,
        quality: quality(args)?,
        mode: mode(args)?,
        tone_mapper: tone_mapper(args)?,
        auto_exposure: args.iter().any(|a| a == "--auto-exposure"),
        taa: !args.iter().any(|a| a == "--no-taa"),
        exposure: num(args, "--exposure", 0.02)?,
        ssao: !has(args, "--no-ssao"),
        ssgi: !has(args, "--no-ssgi"),
        ssr: !has(args, "--no-ssr"),
        ..Default::default()
    };
    let mut cam = Camera { eye: Vec3::new(0.0, 6.0, 32.0), target: Vec3::new(0.0, 6.0, -4.0), ..Default::default() };
    if let Some(name) = flag(args, "--camera") {
        let worlds = scene.world_transforms();
        let o = scene
            .objects
            .iter()
            .find(|o| o.name == name && matches!(o.kind, ObjectKind::Camera { .. }))
            .ok_or_else(|| tf!("no camera named '{name}'", name = name))?;
        let m = worlds.get(&o.id).copied().unwrap_or(o.transform).matrix();
        cam.eye = m.transform_point3(Vec3::ZERO);
        cam.target = cam.eye + m.transform_vector3(Vec3::NEG_Z);
        if let ObjectKind::Camera { fov_y_deg } = o.kind {
            cam.fov_y_deg = fov_y_deg;
        }
    }
    let mut r = Renderer::headless()?;
    if let Some(i) = &r.adapter_info {
        println!("adapter: {} ({:?}, {:?})", i.name, i.device_type, i.backend);
    }
    let mut times = Vec::with_capacity(frames);
    let (mut cpu, mut gpu) = (0.0, [0.0f64; gnom3d_renderer::gpu_timer::STAGES.len()]);
    let mut stats = Default::default();
    for f in 0..frames + 5 {
        let t = f as f32 / 60.0;
        animate(&mut scene, t);
        gnom3d_core::media::apply(&mut scene, t as f64);
        let start = Instant::now();
        stats = r.render(&scene, &cam, &RenderOptions { frame: f as u32, time_s: t, ..opts.clone() });
        r.wait_idle();
        if f < 5 {
            continue; // warm-up: pipelines, buffers, model uploads
        }
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        cpu += stats.cpu_ms as f64;
        if let Some(p) = r.gpu_pass_ms() {
            for (g, v) in gpu.iter_mut().zip(p) {
                *g += v as f64;
            }
        }
    }
    times.sort_by(f64::total_cmp);
    let n = frames as f64;
    println!(
        "{} lights ({:.0} per pixel, {} whole-screen), {} instances, {} triangles, {} draw calls, {}x{} internal",
        stats.active_lights,
        stats.lights_per_pixel,
        stats.global_lights,
        stats.instances,
        stats.triangles,
        stats.draw_calls,
        stats.internal_width,
        stats.internal_height
    );
    println!("{} shadow maps, {} redrawn last frame", stats.shadow_maps, stats.shadow_redrawn);
    println!(
        "frame avg {:.2} ms, p95 {:.2} ms, cpu {:.2} ms",
        times.iter().sum::<f64>() / n,
        times[((n * 0.95) as usize).min(frames - 1)],
        cpu / n
    );
    if let Some(out) = flag(args, "--out") {
        let t = frames as f32 / 60.0;
        let (img, _) = r.capture(&scene, &cam, &RenderOptions { frame: frames as u32, time_s: t, ..opts.clone() })?;
        img.save(out).map_err(|e| e.to_string())?;
        println!("{}", tf!("wrote {out}", out = out));
    }
    let passes: Vec<String> = gnom3d_renderer::gpu_timer::STAGES.iter().zip(gpu).map(|(k, v)| format!("{k} {:.2}", v / n)).collect();
    println!("gpu ms: {}", passes.join(" | "));
    Ok(())
}

/// Show-like motion on every fixture (pan/tilt sweeps, colour, pixel chases) and patched LED screens
/// at time `t`: what `artnet-test` sends and `bench --show` renders.
fn animate(scene: &mut gnom3d_core::Scene, t: f32) {
    for (i, o) in scene.objects.iter_mut().enumerate() {
        match &mut o.kind {
            ObjectKind::Fixture(f) => {
                let ph = t * 0.6 + i as f32 * 0.35;
                f.state.pan_deg = 60.0 * ph.sin();
                f.state.tilt_deg = -30.0 + 25.0 * (ph * 0.7).cos();
                f.state.dimmer = 1.0;
                f.state.shutter_open = true;
                f.state.color = [0.5 + 0.5 * ph.sin(), 0.5 + 0.5 * (ph + 2.1).sin(), 0.5 + 0.5 * (ph + 4.2).sin()];
                if let Some(ft) = fixtures::find(&f.type_id) {
                    let cells = ft.mode_cell_count(f.mode);
                    if cells > 0 {
                        f.state.cell_colors = (0..cells)
                            .map(|c| {
                                let cph = t * 2.4 + i as f32 * 0.4 + c as f32 * 0.65;
                                [
                                    (0.5 + 0.5 * cph.sin()).powf(1.8),
                                    (0.5 + 0.5 * (cph + 2.094).sin()).powf(1.8),
                                    (0.5 + 0.5 * (cph + 4.189).sin()).powf(1.8),
                                ]
                            })
                            .collect();
                    }
                }
            }
            ObjectKind::LedScreen { pixels_x, pixels_y, patch: Some(_), pixels, .. } => {
                let (w, h) = (*pixels_x as usize, *pixels_y as usize);
                pixels.resize(w * h * 4, 255);
                for y in 0..h {
                    for x in 0..w {
                        let u = x as f32 / w.max(1) as f32;
                        let v = y as f32 / h.max(1) as f32;
                        let wave = (u * std::f32::consts::TAU + t * 2.0).sin() + (v * 4.5 - t * 1.4).cos();
                        let hue = u * std::f32::consts::TAU + v * 2.2 + t * 1.5;
                        let glow = (0.65 + 0.35 * (wave * 0.5)).clamp(0.15, 1.0);
                        let idx = (y * w + x) * 4;
                        pixels[idx] = ((0.5 + 0.5 * hue.sin()) * glow * 255.0) as u8;
                        pixels[idx + 1] = ((0.5 + 0.5 * (hue + 2.094).sin()) * glow * 255.0) as u8;
                        pixels[idx + 2] = ((0.5 + 0.5 * (hue + 4.189).sin()) * glow * 255.0) as u8;
                        pixels[idx + 3] = 255;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Write the printed paperwork into `out_dir`: dossier, plan and elevation (PDF) and patch (CSV).
fn logo(args: &[String]) -> Result<(), String> {
    let path = gnom3d_reports::logo_path().ok_or(t!("no config folder (APPDATA/HOME)"))?;
    if positional(args, 1)? == "--remove" {
        gnom3d_reports::remove_logo()?;
        println!("{}", t!("logo removed"));
    } else {
        gnom3d_reports::save_logo(Path::new(positional(args, 1)?))?;
        println!("{}", tf!("logo saved to {path}", path = path.display()));
    }
    Ok(())
}

fn report(args: &[String]) -> Result<(), String> {
    let p = project::load(Path::new(positional(args, 1)?))?;
    let out_dir = Path::new(positional(args, 2)?);
    std::fs::create_dir_all(out_dir).map_err(|e| tf!("cannot create {path}: {e}", path = out_dir.display(), e = e))?;
    for (name, content) in gnom3d_reports::paperwork(&gnom3d_reports::DocInfo::today(&p.name), &p.scene)? {
        let path = out_dir.join(name);
        std::fs::write(&path, content).map_err(|e| tf!("cannot write {path}: {e}", path = path.display(), e = e))?;
        println!("{}", tf!("wrote {out}", out = path.display()));
    }
    Ok(())
}
