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
    let p: ProjectFile = serde_json::from_slice(&bytes).map_err(|e| format!("{} is not a valid project: {e}", path.display()))?;
    if p.format != FORMAT {
        return Err(format!("unknown format '{}'", p.format));
    }
    if p.version > VERSION {
        return Err(format!("project version {} is newer than this build supports ({VERSION})", p.version));
    }
    // Migrations from older versions go here, one step per version.
    for t in &p.scene.fixture_types {
        crate::fixtures::register(t.clone()).map_err(|e| format!("{}: fixture type: {e}", path.display()))?;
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
        let p: ProjectFile = serde_json::from_value(v).unwrap();
        assert_eq!(p.name, "Old");
    }
}
