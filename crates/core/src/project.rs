//! `.g3d` project files: versioned, human-readable JSON, saved atomically with a backup.

use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::scene::Scene;

pub const FORMAT: &str = "gnom3d-project";
pub const VERSION: u32 = 1;
pub const EXTENSION: &str = "g3d";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub scene: Scene,
}

impl ProjectFile {
    pub fn new(name: impl Into<String>, scene: Scene) -> Self {
        Self { format: FORMAT.into(), version: VERSION, name: name.into(), scene }
    }
}

/// Writes to a temporary file and renames it over the target, keeping the previous version as
/// `<file>.bak`, so a crash during save never destroys the last good copy.
pub fn save(path: &Path, project: &ProjectFile) -> Result<(), String> {
    crate::splat::save_all(path, &project.scene)?;
    let json = serde_json::to_vec_pretty(project).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("g3d.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    if path.exists() {
        let _ = std::fs::copy(path, path.with_extension("g3d.bak"));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

pub fn load(path: &Path) -> Result<ProjectFile, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut p: ProjectFile = serde_json::from_slice(&bytes).map_err(|e| format!("{} is not a valid project: {e}", path.display()))?;
    if p.format != FORMAT {
        return Err(format!("unknown format '{}'", p.format));
    }
    if p.version > VERSION {
        return Err(format!("project version {} is newer than this build supports ({VERSION})", p.version));
    }
    // Migrations from older versions go here, one step per version.
    p.scene.validate_hierarchy().map_err(|e| format!("{}: invalid hierarchy: {e}", path.display()))?;
    crate::splat::load_all(path, &mut p.scene);
    for t in &mut p.scene.fixture_types {
        crate::fixtures::migrate(t);
    }
    // The types must be registered to check the fixtures that use them; if the file is refused,
    // the registry goes back to what the open show had.
    let previous: Vec<_> = p.scene.fixture_types.iter().map(|t| (t.id.clone(), crate::fixtures::find(&t.id))).collect();
    let checked = p
        .scene
        .fixture_types
        .iter()
        .try_for_each(|t| crate::fixtures::register(t.clone()).map(|_| ()).map_err(|e| format!("fixture type: {e}")))
        // Same limits as the commands: a file must not be able to ask for millions of people, an
        // unusable patch or NaN geometry.
        .and_then(|()| crate::command::validate_loaded(&mut p.scene));
    if let Err(e) = checked {
        for (id, old) in previous {
            crate::fixtures::restore(&id, old);
        }
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_roundtrip_with_backup() {
        let dir = std::env::temp_dir().join(format!("gnom3d-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("show.g3d");
        let p = ProjectFile::new("Show", crate::templates::concert(8));
        save(&path, &p).unwrap();
        save(&path, &p).unwrap();
        assert!(path.with_extension("g3d.bak").exists());
        assert_eq!(load(&path).unwrap(), p);
        std::fs::write(&path, br#"{"format":"gnom3d-project","version":99,"name":"x","scene":{"objects":[]}}"#).unwrap();
        assert!(load(&path).unwrap_err().contains("newer"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn projects_saved_with_cues_still_load() {
        // 0.3.0 development builds stored a cue list; GNOM3D is now a visualiser and ignores it.
        let mut v = serde_json::to_value(ProjectFile::new("Old", crate::templates::concert(2))).unwrap();
        v["scene"]["cues"] = serde_json::json!([{ "name": "Cue 1", "fade_s": 3.0, "states": [] }]);
        for o in v["scene"]["objects"].as_array_mut().unwrap() {
            o.as_object_mut().unwrap().remove("parent");
        }
        let p: ProjectFile = serde_json::from_value(v).unwrap();
        assert_eq!(p.name, "Old");
        assert!(p.scene.objects.iter().all(|o| o.parent.is_none()));
    }

    #[test]
    fn load_rejects_cyclic_parent_hierarchy() {
        let dir = std::env::temp_dir().join(format!("gnom3d-cycle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cycle.g3d");
        let mut s = Scene::default();
        let mut a = crate::SceneObject::new("A", crate::Transform::default(), crate::ObjectKind::truss(4.0));
        a.id = crate::ObjectId(1);
        a.parent = Some(crate::ObjectId(2));
        let mut b = crate::SceneObject::new("B", crate::Transform::default(), crate::ObjectKind::truss(4.0));
        b.id = crate::ObjectId(2);
        b.parent = Some(crate::ObjectId(1));
        s.objects = vec![a, b];
        save(&path, &ProjectFile::new("Bad", s)).unwrap();
        assert!(load(&path).unwrap_err().contains("cycle"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn load_applies_command_limits_to_untrusted_files() {
        let dir = std::env::temp_dir().join(format!("gnom3d-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.g3d");
        let try_load = |scene: Scene| {
            save(&path, &ProjectFile::new("Bad", scene)).unwrap();
            load(&path)
        };
        let one = |kind: crate::ObjectKind| {
            let mut s = Scene::default();
            let mut o = crate::SceneObject::new("x", crate::Transform::default(), kind);
            o.id = crate::ObjectId(1);
            s.objects.push(o);
            s
        };
        let crowd = crate::ObjectKind::Audience { width: 8000.0, depth: 8000.0, spacing: 0.4 };
        assert!(try_load(one(crowd)).unwrap_err().contains("audience"), "10^8 people must not reach the renderer");
        let haze = crate::ObjectKind::HazeVolume { size: glam::Vec3::ONE, density: f32::MAX };
        assert!(try_load(one(haze)).is_err());
        let mut rig = crate::templates::concert(2);
        let f = rig.objects.iter_mut().find_map(|o| match &mut o.kind {
            crate::ObjectKind::Fixture(f) if f.patch.is_some() => Some(f),
            _ => None,
        });
        f.unwrap().patch.as_mut().unwrap().address = 0;
        assert!(try_load(rig).is_err(), "DMX address 0 would underflow when decoding");
        // A 10 000-deep parent chain: refused quickly, and world transforms never recurse.
        let mut chain = Scene::default();
        for i in 1..=10_000u64 {
            let mut o = crate::SceneObject::new("b", crate::Transform::default(), crate::ObjectKind::truss(1.0));
            o.id = crate::ObjectId(i);
            o.parent = (i > 1).then(|| crate::ObjectId(i - 1));
            chain.objects.push(o);
        }
        assert_eq!(chain.world_transforms().len(), 10_000);
        assert!(try_load(chain).unwrap_err().contains("deeper"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_refused_file_leaves_registered_types_alone_and_old_tables_migrate() {
        let dir = std::env::temp_dir().join(format!("gnom3d-registry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.g3d");
        let mut t = crate::fixtures::find("generic.spot").unwrap().clone();
        t.id = "test.registry_restore".into();
        crate::fixtures::register(t.clone()).unwrap();
        // Same id, different data, in a file that is refused (an audience far too big).
        let mut other = t.clone();
        other.model = "Other".into();
        let mut s = Scene::default();
        s.fixture_types.push(other);
        let mut crowd = crate::SceneObject::new(
            "x",
            crate::Transform::default(),
            crate::ObjectKind::Audience { width: 8000.0, depth: 8000.0, spacing: 0.4 },
        );
        crowd.id = crate::ObjectId(1);
        s.objects.push(crowd);
        save(&path, &ProjectFile::new("Bad", s)).unwrap();
        assert!(load(&path).is_err());
        assert_eq!(crate::fixtures::find("test.registry_restore").unwrap().model, t.model, "the open show keeps its type");
        // A table saved by an older build with its first range above 0 opens, starting at 0.
        let mut old = crate::fixtures::find("generic.spot").unwrap().clone();
        old.id = "test.old_table".into();
        use crate::fixtures::{Attribute, DmxRange, RangeEffect};
        old.modes[0].channels[0].attribute = Attribute::ShutterTable {
            ranges: vec![DmxRange { start_dmx: 10, effect: RangeEffect::Closed }, DmxRange { start_dmx: 20, effect: RangeEffect::Open }],
        };
        let mut s = Scene::default();
        s.fixture_types.push(old);
        save(&path, &ProjectFile::new("Old", s)).unwrap();
        let p = load(&path).unwrap();
        assert!(
            matches!(&p.scene.fixture_types[0].modes[0].channels[0].attribute, Attribute::ShutterTable { ranges } if ranges[0].start_dmx == 0)
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
