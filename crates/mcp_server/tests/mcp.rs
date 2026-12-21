use gnom3d_mcp::{Config, Server, Session, http};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;

fn temp_root(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gnom3d-mcp-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn server(root: PathBuf, read_only: bool) -> Server {
    Server::new(Config { root, read_only }, Session::new("t", Default::default()))
}

fn call(s: &mut Server, name: &str, args: Value) -> Value {
    let r = s.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } })).unwrap();
    r["result"].clone()
}

fn ok(s: &mut Server, name: &str, args: Value) -> Value {
    let r = call(s, name, args);
    assert_eq!(r["isError"], false, "{name} failed: {r}");
    r["structuredContent"].clone()
}

#[test]
fn initialize_and_list_tools() {
    let mut s = server(temp_root("init"), false);
    let r = s.handle(&json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } })).unwrap();
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    let r = s.handle(&json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "1999-01-01" } })).unwrap();
    assert_eq!(r["result"]["protocolVersion"], gnom3d_mcp::SUPPORTED_PROTOCOL_VERSIONS[0]);
    assert!(s.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
    let tools = s.handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap()["result"]["tools"].clone();
    let tools = tools.as_array().unwrap();
    assert!(tools.len() >= 25);
    for t in tools {
        let n = t["name"].as_str().unwrap();
        assert!(n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'), "bad tool name {n}");
        assert_eq!(t["inputSchema"]["type"], "object");
    }
    let r =
        s.handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "rm_rf", "arguments": {} } })).unwrap();
    assert_eq!(r["error"]["code"], -32602);
    assert_eq!(
        s.handle_text("{not json").map(|t| serde_json::from_str::<Value>(&t).unwrap()["error"]["code"].clone()),
        Some(json!(-32700))
    );
}

/// Reference scene #10: a project built entirely through MCP.
#[test]
fn full_project_built_through_mcp() {
    let root = temp_root("flow");
    let mut s = server(root.clone(), false);
    ok(&mut s, "project_create", json!({ "name": "MCP show" }));
    ok(&mut s, "transaction_begin", json!({}));
    let stage = ok(&mut s, "venue_create_stage", json!({ "width": 14, "depth": 10, "height": 1.5 }));
    let truss = ok(&mut s, "venue_create_truss", json!({ "length": 12, "position": [0, 7, 0] }));
    assert_ne!(stage["affected"][0], truss["affected"][0]);
    let heads = ok(
        &mut s,
        "fixture_add",
        json!({ "type_id": "generic.spot", "position": [-5.5, 6.8, 0], "spacing": [1, 0, 0], "count": 12, "hung": true }),
    );
    assert_eq!(heads["affected"].as_array().unwrap().len(), 12);
    let patch = ok(&mut s, "fixture_auto_patch", json!({}));
    assert_eq!(patch["assigned"][1]["patch"], "1.012");
    ok(&mut s, "fixture_set_attributes", json!({ "all": true, "dimmer": 1.0, "color": [0, 0, 1], "tilt_deg": 0 }));
    let clamped = ok(&mut s, "fixture_set_attributes", json!({ "ids": [heads["affected"][0]], "pan_deg": 9999 }));
    assert_eq!(clamped["status"], "ok");
    let first = ok(&mut s, "scene_get_object", json!({ "id": heads["affected"][0] }));
    assert_eq!(first["kind"]["state"]["pan_deg"], 270.0, "pan clamped to the mechanical range");
    ok(
        &mut s,
        "fixture_set_attributes",
        json!({ "ids": [heads["affected"][0]], "gobo": 3, "gobo_rpm": 20, "prism": true, "strobe_hz": 8 }),
    );
    let st = &ok(&mut s, "scene_get_object", json!({ "id": heads["affected"][0] }))["kind"]["state"];
    assert_eq!((st["gobo"].as_u64(), st["prism"].as_bool(), st["strobe_hz"].as_f64()), (Some(3), Some(true), Some(8.0)), "{st}");
    ok(&mut s, "atmosphere_set", json!({ "density": 0.04 }));
    assert_eq!(ok(&mut s, "project_validate", json!({}))["valid"], true);
    let diff = ok(&mut s, "transaction_diff", json!({}));
    assert_eq!(diff["added"].as_array().unwrap().len(), 14);
    assert_eq!(diff["atmosphere_changed"], true);
    ok(&mut s, "transaction_commit", json!({}));

    // First point is right under spot #7 (x = 0.5), the second far outside every beam.
    let lux = ok(&mut s, "lighting_calculate_illuminance", json!({ "points": [[0.5, 1.5, 0], [0, 1.5, 30]] }));
    assert!(lux["lux"][0].as_f64().unwrap() > 50.0, "stage should be lit: {lux}");
    assert_eq!(lux["lux"][1], 0.0);

    let page = ok(&mut s, "scene_list_objects", json!({ "kind": "fixture", "limit": 5 }));
    assert_eq!((page["total"].as_u64(), page["next_offset"].as_u64()), (Some(12), Some(5)));
    let dmx = ok(&mut s, "fixture_get_dmx_state", json!({ "universe": 1 }));
    assert_eq!(dmx["values"][4], 255, "dimmer channel of the first spot");

    ok(&mut s, "scene_undo", json!({}));
    assert_eq!(ok(&mut s, "project_get_info", json!({}))["atmosphere"]["density"].as_f64().map(|d| (d * 100.0).round()), Some(3.0));
    ok(&mut s, "scene_redo", json!({}));

    ok(&mut s, "project_save", json!({ "path": "show.g3d" }));
    let before = s.session.doc.scene.clone();
    ok(&mut s, "project_open", json!({ "path": "show.g3d" }));
    assert_eq!(s.session.doc.scene, before);

    let cap = call(&mut s, "render_capture_view", json!({ "width": 160, "height": 90, "save_path": "view.png" }));
    if cap["isError"] == true {
        assert!(cap["structuredContent"]["error"].as_str().unwrap().contains("GPU"), "{cap}");
        eprintln!("SKIPPED capture: no GPU");
    } else {
        assert_eq!(cap["content"][0]["type"], "image");
        assert!(cap["content"][0]["data"].as_str().unwrap().starts_with("iVBORw0KGgo"), "PNG signature");
        assert!(root.join("view.png").exists());
    }
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn rollback_and_safety_rules() {
    let root = temp_root("safety");
    let mut s = server(root.clone(), false);
    ok(&mut s, "venue_create_stage", json!({ "width": 4, "depth": 4, "height": 1 }));
    let before = s.session.doc.scene.clone();
    ok(&mut s, "transaction_begin", json!({}));
    ok(&mut s, "fixture_add", json!({ "type_id": "generic.wash", "position": [0, 5, 0], "count": 3 }));
    ok(&mut s, "atmosphere_set", json!({ "density": 0.5 }));
    assert_eq!(ok(&mut s, "transaction_rollback", json!({}))["restored"], true);
    assert_eq!((&s.session.doc.scene.objects, s.session.doc.scene.atmosphere), (&before.objects, before.atmosphere));

    let id = s.session.doc.scene.objects[0].id;
    assert_eq!(call(&mut s, "scene_delete_objects", json!({ "ids": [id], "confirm": false }))["isError"], true);
    assert_eq!(call(&mut s, "project_save", json!({ "path": "../escape.g3d" }))["isError"], true);
    assert_eq!(call(&mut s, "project_save", json!({ "path": "notes.txt" }))["isError"], true);
    assert_eq!(call(&mut s, "venue_create_stage", json!({ "width": -1, "depth": 4, "height": 1 }))["isError"], true);
    assert_eq!(call(&mut s, "project_create", json!({ "name": "x" }))["isError"], true, "unsaved changes need confirm");
    assert_eq!(
        call(&mut s, "scene_batch_execute", json!({ "commands": [{ "op": "delete", "id": id }, { "op": "delete", "id": 999 }] }))["isError"],
        true
    );
    assert!(s.session.doc.scene.get(id).is_some(), "failed batch must not delete anything");

    let mut ro = server(root.clone(), true);
    assert_eq!(call(&mut ro, "venue_create_stage", json!({ "width": 1, "depth": 1, "height": 1 }))["isError"], true);
    assert_eq!(call(&mut ro, "project_get_info", json!({}))["isError"], false);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn splat_captures() {
    let root = temp_root("splat");
    let room = gnom3d_core::splat::sample_room(glam::Vec3::new(6.0, 3.0, 4.0), 0.1, 1.0);
    std::fs::write(root.join("room.splat"), room).unwrap();
    std::fs::write(root.join("bad.spz"), b"not a capture").unwrap();
    let mut s = server(root.clone(), false);
    let m = ok(&mut s, "scene_import_splat", json!({ "path": "room.splat", "name": "Sala" }));
    let id = m["affected"][0].clone();
    ok(&mut s, "scene_calibrate_splat", json!({ "id": id, "a": [-3, 0, 0], "b": [3, 0, 0], "metres": 12 }));
    let o = ok(&mut s, "scene_get_object", json!({ "id": id }));
    assert!((o["kind"]["scale"].as_f64().unwrap() - 2.0).abs() < 1e-4, "{o}");
    let deck = ok(&mut s, "venue_create_stage", json!({ "width": 2, "depth": 1, "height": 0.4, "position": [0, 2, 3] }));
    let deck = deck["affected"][0].clone();
    ok(&mut s, "scene_rest_on_ground", json!({ "ids": [deck] }));
    let o = ok(&mut s, "scene_get_object", json!({ "id": deck }));
    assert!(o["transform"]["position"][1].as_f64().unwrap().abs() < 0.05, "on the captured floor: {o}");
    assert!(o["feet"].as_array().unwrap().iter().all(|f| f.as_f64().unwrap() < 0.05), "{o}");
    for (tool, args) in [
        ("scene_rest_on_ground", json!({ "ids": [] })),
        ("scene_import_splat", json!({ "path": "bad.spz" })),
        ("scene_import_splat", json!({ "path": "../room.splat" })),
        ("scene_import_splat", json!({ "path": "room.glb" })),
        ("scene_import_splat", json!({ "path": "room.splat", "scale": -1 })),
        ("scene_calibrate_splat", json!({ "id": id, "a": [0, 0, 0], "b": [0, 0, 0], "metres": 1 })),
    ] {
        assert_eq!(call(&mut s, tool, args.clone())["isError"], true, "{tool} {args}");
    }
    ok(&mut s, "project_save", json!({ "path": "show.g3d" }));
    assert!(ok(&mut s, "project_open", json!({ "path": "show.g3d" }))["missing_captures"].is_null());
    std::fs::remove_dir_all(root.join("splats")).unwrap();
    assert_eq!(ok(&mut s, "project_open", json!({ "path": "show.g3d" }))["missing_captures"].as_array().unwrap().len(), 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn models_and_cameras() {
    let root = temp_root("model");
    std::fs::write(root.join("tri.glb"), gnom3d_core::model::sample_triangle_glb()).unwrap();
    std::fs::write(root.join("bad.glb"), b"not a model").unwrap();
    let mut s = server(root.clone(), false);
    let m = ok(&mut s, "scene_import_model", json!({ "path": "tri.glb", "position": [0, 1, 0], "color": [1, 0, 0] }));
    let id = m["affected"][0].clone();
    assert_eq!(ok(&mut s, "scene_get_object", json!({ "id": id }))["kind"]["color"], json!([1.0, 0.0, 0.0]));
    ok(&mut s, "scene_import_model", json!({ "path": "tri.glb", "name": "again" }));
    assert_eq!(ok(&mut s, "project_get_info", json!({}))["assets"], 1, "same file embeds one mesh");
    assert_eq!(call(&mut s, "scene_import_model", json!({ "path": "bad.glb" }))["isError"], true);
    assert_eq!(call(&mut s, "scene_import_model", json!({ "path": "../tri.glb" }))["isError"], true);

    let cam = ok(&mut s, "camera_create", json!({ "name": "FOH", "eye": [0, 2, 10], "target": [0, 1, 0], "fov_y_deg": 40 }));
    let cam_id = cam["affected"][0].clone();
    assert_eq!(call(&mut s, "render_capture_view", json!({ "camera_id": id }))["isError"], true, "a model is not a camera");

    ok(&mut s, "project_save", json!({ "path": "models.g3d" }));
    let before = s.session.doc.scene.clone();
    ok(&mut s, "project_open", json!({ "path": "models.g3d" }));
    assert_eq!(s.session.doc.scene, before, "embedded mesh survives save/open");

    let cap = call(&mut s, "render_capture_view", json!({ "camera_id": cam_id, "width": 64, "height": 36 }));
    if cap["isError"] == true {
        assert!(cap["structuredContent"]["error"].as_str().unwrap().contains("GPU"), "{cap}");
        eprintln!("SKIPPED capture: no GPU");
    } else {
        assert_eq!(cap["structuredContent"]["camera"]["fov_y_deg"], 40.0);
    }
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn theatre_arrange_and_arrays() {
    let mut s = server(temp_root("arrange"), false);
    ok(&mut s, "project_create", json!({ "name": "T", "template": "theatre" }));
    assert_eq!(ok(&mut s, "project_validate", json!({}))["valid"], true);
    let b = ok(&mut s, "fixture_add", json!({ "type_id": "generic.ledpar", "position": [0, 0, 0], "spacing": [1, 0, 3], "count": 3 }));
    let ids = b["affected"].clone();
    ok(&mut s, "scene_arrange", json!({ "ids": ids, "op": "align", "axis": "z" }));
    let last = ok(&mut s, "scene_get_object", json!({ "id": ids[2] }));
    assert_eq!(last["transform"]["position"][2], 0.0);
    let arr = ok(&mut s, "scene_array", json!({ "ids": [ids[0]], "count": 8, "rotate_deg": 45, "center": [0, 0, -4] }));
    assert_eq!(arr["affected"].as_array().unwrap().len(), 7);
    assert_eq!(call(&mut s, "scene_arrange", json!({ "ids": [ids[0]], "op": "distribute", "axis": "x" }))["isError"], true);
    ok(&mut s, "scene_undo", json!({}));
    assert_eq!(ok(&mut s, "scene_list_objects", json!({ "kind": "fixture" }))["total"], 15, "array undone in one step");
}

#[test]
fn resources_and_prompts() {
    let mut s = server(temp_root("res"), false);
    let list = s.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" })).unwrap();
    for r in list["result"]["resources"].as_array().unwrap() {
        let read = s.handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": { "uri": r["uri"] } })).unwrap();
        let text = read["result"]["contents"][0]["text"].as_str().unwrap_or_else(|| panic!("{read}"));
        serde_json::from_str::<Value>(text).unwrap();
    }
    let p = s.handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/get", "params": { "name": "design_stage", "arguments": { "width": "10", "depth": "6" } } })).unwrap();
    assert!(p["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("10 m wide"));
    let prompts = s.handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "prompts/list" })).unwrap();
    for pr in prompts["result"]["prompts"].as_array().unwrap() {
        let got = s.handle(&json!({ "jsonrpc": "2.0", "id": 5, "method": "prompts/get", "params": { "name": pr["name"] } })).unwrap();
        assert!(got["result"]["messages"][0]["content"]["text"].as_str().is_some_and(|t| !t.is_empty()), "{got}");
    }
}

#[test]
fn streamable_http_roundtrip() {
    let h = http::start("127.0.0.1:0", None, || {}).unwrap();
    let addr = h.addr.clone();
    std::thread::spawn(move || {
        let mut s = server(temp_root("http"), false);
        for req in h.requests {
            let _ = req.reply.send(s.handle_text(&req.body));
        }
    });
    let post = |body: &str, origin: Option<&str>| {
        let mut c = std::net::TcpStream::connect(&addr).unwrap();
        let o = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        write!(c, "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{o}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    };
    let r = post(
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"venue_create_stage","arguments":{"width":8,"depth":6,"height":1}}}"#,
        None,
    );
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains(r#"\"status\":\"ok\""#), "{r}");
    let r = post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, Some("http://localhost:5173"));
    assert!(r.starts_with("HTTP/1.1 202"), "{r}");
    let r = post(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, Some("https://evil.example"));
    assert!(r.starts_with("HTTP/1.1 403"), "{r}");
}

#[test]
fn reports_mvr_and_gdtf_stay_inside_the_root() {
    let root = temp_root("reports");
    let mut s = server(root.clone(), false);
    ok(&mut s, "project_create", json!({ "name": "R", "template": "club" }));
    let rider = ok(&mut s, "report_get", json!({ "kind": "rider" }));
    assert!(rider["markdown"].as_str().unwrap().contains("Technical rider"));
    assert!(ok(&mut s, "report_get", json!({ "kind": "checks" }))["checks"].is_array());
    ok(&mut s, "report_export", json!({ "path": "plot.svg" }));
    assert!(std::fs::read_to_string(root.join("plot.svg")).unwrap().contains("<svg"));
    assert_eq!(call(&mut s, "report_export", json!({ "path": "plot.svg" }))["isError"], true, "overwrite needs confirm");
    assert_eq!(call(&mut s, "report_export", json!({ "path": "../escape.md" }))["isError"], true);
    assert_eq!(call(&mut s, "report_export", json!({ "path": "x.exe" }))["isError"], true);
    assert!(ok(&mut s, "report_get", json!({ "kind": "elevation_svg" }))["svg"].as_str().unwrap().contains("Front elevation"));
    ok(&mut s, "report_export", json!({ "path": "elevation.svg", "view": "front" }));
    assert_eq!(call(&mut s, "report_export", json!({ "path": "side.svg", "view": "side" }))["isError"], true);
    // MVR out and back in doubles the fixtures, in one undo step.
    ok(&mut s, "project_export_mvr", json!({ "path": "club.mvr" }));
    let before = ok(&mut s, "project_get_info", json!({}))["objects"].as_u64().unwrap();
    ok(&mut s, "scene_import_mvr", json!({ "path": "club.mvr" }));
    let after = ok(&mut s, "project_get_info", json!({}))["objects"].as_u64().unwrap();
    assert_eq!(after, before * 2);
    assert_eq!(call(&mut s, "fixture_type_import_gdtf", json!({ "path": "missing.gdtf" }))["isError"], true);
    // GDTF out: a built-in type, inside the root, overwrite needs confirm.
    ok(&mut s, "fixture_type_export_gdtf", json!({ "type_id": "generic.spot", "path": "spot.gdtf" }));
    assert!(gnom3d_gdtf::read_gdtf(&std::fs::read(root.join("spot.gdtf")).unwrap()).is_ok());
    assert_eq!(call(&mut s, "fixture_type_export_gdtf", json!({ "type_id": "generic.spot", "path": "spot.gdtf" }))["isError"], true);
    ok(&mut s, "fixture_type_export_gdtf", json!({ "type_id": "generic.spot", "path": "spot.gdtf", "confirm": true }));
    assert_eq!(call(&mut s, "fixture_type_export_gdtf", json!({ "type_id": "generic.spot", "path": "../out.gdtf" }))["isError"], true);
    assert_eq!(call(&mut s, "fixture_type_export_gdtf", json!({ "type_id": "nope", "path": "x.gdtf" }))["isError"], true);
    let mut ro = server(root.clone(), true);
    assert_eq!(call(&mut ro, "report_export", json!({ "path": "ro.md" }))["isError"], true, "read-only refuses writes");
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn cmy_cto_and_color_wheel_types_are_exposed_in_mcp() {
    let root = temp_root("color-types");
    let mut s = server(root.clone(), false);
    let cmy = ok(&mut s, "fixture_get_specifications", json!({ "type_id": "generic.cmy_spot" }));
    assert_eq!(cmy["color"]["kind"], "cmy");
    let attrs: Vec<&str> = cmy["modes"][0]["channels"].as_array().unwrap().iter().filter_map(|c| c["attribute"].as_str()).collect();
    assert!(attrs.contains(&"cyan") && attrs.contains(&"magenta") && attrs.contains(&"yellow") && attrs.contains(&"cto"), "{attrs:?}");

    let wheel = ok(&mut s, "fixture_get_specifications", json!({ "type_id": "generic.wheel_spot" }));
    assert_eq!(wheel["color"]["kind"], "color_wheel");
    let slots = wheel["modes"][0]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|c| c["attribute"]["color_wheel"]["slots"].as_array())
        .expect("color_wheel slots present");
    assert_eq!(slots.len(), 8);
    assert_eq!(slots[0]["start_dmx"], 0);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn scene_set_parent_hierarchy_and_listings() {
    let root = temp_root("parent");
    let mut s = server(root.clone(), false);
    let truss = ok(&mut s, "venue_create_truss", json!({ "name": "Front", "length": 10, "position": [0, 7, 0] }))["affected"][0].clone();
    let spot = ok(
        &mut s,
        "fixture_add",
        json!({ "type_id": "generic.spot", "name": "S1", "position": [2, 6.82, 0], "hung": true, "state": { "dimmer": 1.0, "zoom_deg": 20.0 } }),
    )["affected"][0]
        .clone();

    // Hang spot on truss keeping world position.
    ok(&mut s, "scene_set_parent", json!({ "id": spot, "parent": truss, "keep_world": true }));
    let list = ok(&mut s, "scene_list_objects", json!({ "kind": "fixture" }));
    let item = &list["objects"][0];
    assert_eq!(item["parent"], truss);
    assert!((item["position"][1].as_f64().unwrap() - (-0.18)).abs() < 1e-3, "local y: {item}");
    assert!((item["world_position"][1].as_f64().unwrap() - 6.82).abs() < 1e-3, "world y: {item}");

    // Moving the truss moves the fixture's world position and illuminated floor spot.
    ok(&mut s, "scene_update_object", json!({ "id": truss, "position": [5, 7, 0] }));
    let list = ok(&mut s, "scene_list_objects", json!({ "kind": "fixture" }));
    assert!((list["objects"][0]["world_position"][0].as_f64().unwrap() - 7.0).abs() < 1e-3);
    let lux = ok(&mut s, "lighting_calculate_illuminance", json!({ "points": [[7.0, 0.0, 0.0], [2.0, 0.0, 0.0]] }));
    assert!(lux["lux"][0].as_f64().unwrap() > 100.0, "beam followed truss: {lux}");
    assert!(lux["lux"][1].as_f64().unwrap() < 1.0, "old position is dark: {lux}");

    // Validation & argument checks: cycles, missing ids, read-only.
    assert_eq!(call(&mut s, "scene_set_parent", json!({ "id": truss, "parent": spot }))["isError"], true, "cycle refused");
    assert_eq!(call(&mut s, "scene_set_parent", json!({ "id": spot, "parent": spot }))["isError"], true, "self-parent refused");
    assert_eq!(call(&mut s, "scene_set_parent", json!({ "id": spot, "parent": 9999 }))["isError"], true, "missing parent refused");
    assert_eq!(call(&mut s, "scene_set_parent", json!({ "id": "bad" }))["isError"], true, "bad id type refused");

    // Deleting the parent keeps the child at its world position, and undo restores the link.
    ok(&mut s, "scene_delete_objects", json!({ "ids": [truss], "confirm": true }));
    let after_del = ok(&mut s, "scene_get_object", json!({ "id": spot }));
    assert_eq!(after_del["parent"], Value::Null);
    assert!((after_del["transform"]["position"][0].as_f64().unwrap() - 7.0).abs() < 1e-3);
    ok(&mut s, "scene_undo", json!({}));
    let restored = ok(&mut s, "scene_get_object", json!({ "id": spot }));
    assert_eq!(restored["parent"], truss);
    assert_eq!(ok(&mut s, "project_validate", json!({}))["valid"], true);

    // Detach with parent:null.
    ok(&mut s, "scene_set_parent", json!({ "id": spot, "parent": null }));
    assert_eq!(ok(&mut s, "scene_get_object", json!({ "id": spot }))["parent"], Value::Null);

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn led_screen_and_pixel_bar_mcp_flow() {
    let root = temp_root("led-pixels");
    let mut s = server(root.clone(), false);

    // Pixel bar specs and per-cell colours.
    let spec = ok(&mut s, "fixture_get_specifications", json!({ "type_id": "generic.pixelbar" }));
    assert_eq!(spec["data_source"], "estimated");
    assert_eq!(spec["footprints"][0], 32);
    let bar = ok(&mut s, "fixture_add", json!({ "type_id": "generic.pixelbar", "name": "Bar 1", "position": [0, 1.2, -2] }))["affected"][0]
        .clone();
    ok(&mut s, "fixture_set_patch", json!({ "id": bar, "universe": 1, "address": 1 }));
    ok(&mut s, "fixture_set_attributes", json!({ "ids": [bar], "dimmer": 1.0, "cell_colors": [[1, 0, 0], [0, 1, 0], [0, 0, 1]] }));
    let got_bar = ok(&mut s, "scene_get_object", json!({ "id": bar }));
    assert_eq!(got_bar["kind"]["state"]["cell_colors"].as_array().unwrap().len(), 3);
    assert_eq!(got_bar["kind"]["state"]["cell_colors"][0], json!([1.0, 0.0, 0.0]));

    // LED screen create, list, update and validation bounds.
    assert_eq!(call(&mut s, "venue_create_led_screen", json!({ "width": 0, "height": 2, "pixels_x": 16, "pixels_y": 9 }))["isError"], true);
    assert_eq!(call(&mut s, "venue_create_led_screen", json!({ "width": 4, "height": 2, "pixels_x": 65, "pixels_y": 9 }))["isError"], true);
    assert_eq!(
        call(&mut s, "venue_create_led_screen", json!({ "width": 4, "height": 2, "pixels_x": 16, "pixels_y": 37 }))["isError"],
        true
    );
    assert_eq!(
        call(
            &mut s,
            "venue_create_led_screen",
            json!({ "width": 4, "height": 2, "pixels_x": 16, "pixels_y": 9, "universe": 2, "address": 511 })
        )["isError"],
        true
    );
    assert_eq!(
        call(&mut s, "venue_create_led_screen", json!({ "width": 4, "height": 2, "pixels_x": 16, "pixels_y": 9, "address": 1 }))["isError"],
        true
    );

    let screen = ok(
        &mut s,
        "venue_create_led_screen",
        json!({ "name": "Upstage LED", "width": 6, "height": 3.375, "pixels_x": 16, "pixels_y": 16, "position": [0, 3.5, -4], "universe": 2, "address": 1 }),
    )["affected"][0]
        .clone();
    let list = ok(&mut s, "scene_list_objects", json!({ "kind": "led_screen" }));
    assert_eq!(list["total"], 1);
    assert_eq!(list["objects"][0]["universes"], 2);
    assert_eq!(ok(&mut s, "project_get_info", json!({}))["counts"]["led_screen"], 1);

    // Update size, resolution and patch through scene_update_object (and reject out-of-bounds update).
    assert_eq!(
        call(
            &mut s,
            "scene_update_object",
            json!({ "id": screen, "kind": { "type": "led_screen", "width": 8, "height": 4, "pixels_x": 100, "pixels_y": 10, "patch": null } })
        )["isError"],
        true
    );
    ok(
        &mut s,
        "scene_update_object",
        json!({ "id": screen, "kind": { "type": "led_screen", "width": 8, "height": 4.5, "pixels_x": 32, "pixels_y": 18, "patch": { "universe": 2, "address": 1 } } }),
    );
    let updated = ok(&mut s, "scene_get_object", json!({ "id": screen }));
    assert_eq!((updated["kind"]["pixels_x"].as_u64(), updated["kind"]["pixels_y"].as_u64()), (Some(32), Some(18)));
    let u2 = ok(&mut s, "fixture_get_dmx_state", json!({ "universe": 2 }));
    assert_eq!(u2["led_screens"][0]["first"], 1);
    assert_eq!(u2["led_screens"][0]["last"], 510);

    // Read-only server refuses creation.
    let mut ro = server(root.clone(), true);
    assert_eq!(call(&mut ro, "venue_create_led_screen", json!({ "width": 4, "height": 2, "pixels_x": 8, "pixels_y": 4 }))["isError"], true);

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn screen_media_is_set_summarised_kept_and_removed() {
    let root = temp_root("screen-media");
    for (i, c) in [[255u8, 0, 0], [0, 0, 255]].iter().enumerate() {
        image::RgbImage::from_pixel(8, 4, image::Rgb(*c)).save(root.join(format!("f{i}.png"))).unwrap();
    }
    let mut s = server(root.clone(), false);
    let screen =
        ok(&mut s, "venue_create_led_screen", json!({ "width": 4, "height": 2, "pixels_x": 16, "pixels_y": 9 }))["affected"][0].clone();
    assert_eq!(call(&mut s, "venue_set_screen_media", json!({ "id": screen, "paths": ["missing.png"] }))["isError"], true);
    // Too many frames is refused from the count alone, before any file is read.
    let many = vec!["f0.png"; 60_000];
    let r = call(&mut s, "venue_set_screen_media", json!({ "id": screen, "paths": many }));
    assert!(r["isError"] == true && r.to_string().contains("MiB"), "{r}");
    std::fs::copy(root.join("f0.png"), root.join("UP.PNG")).unwrap();
    ok(&mut s, "venue_set_screen_media", json!({ "id": screen, "paths": ["UP.PNG"] }));
    ok(&mut s, "venue_set_screen_media", json!({ "id": screen, "paths": ["f0.png", "f1.png"], "fps": 10 }));
    let got = ok(&mut s, "scene_get_object", json!({ "id": screen }));
    assert_eq!(got["kind"]["media"], json!({ "fps": 10.0, "frames": 2 }));

    // Sending the summarised kind back (as an agent would) keeps the frames and may change the speed.
    let mut kind = got["kind"].clone();
    kind["media"]["fps"] = json!(5);
    ok(&mut s, "scene_update_object", json!({ "id": screen, "kind": kind }));
    assert_eq!(ok(&mut s, "scene_get_object", json!({ "id": screen }))["kind"]["media"], json!({ "fps": 5.0, "frames": 2 }));

    ok(&mut s, "venue_set_screen_media", json!({ "id": screen, "paths": [] }));
    assert!(ok(&mut s, "scene_get_object", json!({ "id": screen }))["kind"].get("media").is_none());
    let _ = std::fs::remove_dir_all(root);
}
