//! A tartalom-mappák beolvasása: scriptek, kis alkalmazások, debloat presetek és eszközök.

use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Default)]
pub struct Script {
    pub path: PathBuf,
    pub name: String,
    pub category: String,
    pub description: String,
    pub order: i32,
    pub requires: Vec<String>,
    pub missing: Vec<String>,
    pub hidden: bool,
    pub own_window: bool,
}

#[derive(Clone, Deserialize)]
pub struct AppEntry {
    pub name: String,
    #[serde(default)]
    pub category: String,
    pub winget: Option<String>,
    pub choco: Option<String>,
}

#[derive(Deserialize)]
struct AppFile {
    #[serde(default)]
    app: Vec<AppEntry>,
}

#[derive(Clone, Deserialize)]
pub struct Step {
    pub name: Option<String>,
    /// A `Debloat` mappához képest relatív útvonal.
    pub script: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub step: Vec<Step>,
}

#[derive(Clone)]
pub struct Tool {
    pub name: String,
    pub version: String,
    pub update_script: Option<PathBuf>,
}

#[derive(Default)]
pub struct Catalog {
    pub scripts: Vec<Script>,
    pub apps: Vec<AppEntry>,
    pub presets: Vec<Preset>,
    pub tools: Vec<Tool>,
    pub errors: Vec<String>,
}

pub fn debloat_dir(root: &Path) -> PathBuf {
    root.join("Debloat")
}

pub fn load(root: &Path) -> Catalog {
    let mut cat = Catalog::default();

    let mut files = Vec::new();
    collect_files(&root.join("PowerShell_Scripts"), "ps1", true, &mut files);
    for path in files {
        let mut script = parse_script(&path);
        script.missing = script
            .requires
            .iter()
            .filter(|r| !requirement_met(root, r))
            .cloned()
            .collect();
        if !script.hidden {
            cat.scripts.push(script);
        }
    }
    cat.scripts
        .sort_by(|a, b| (&a.category, a.order, &a.name).cmp(&(&b.category, b.order, &b.name)));

    let mut files = Vec::new();
    collect_files(&root.join("Apps"), "toml", false, &mut files);
    files.sort();
    for path in files {
        match read_toml::<AppFile>(&path) {
            Ok(f) => cat.apps.extend(f.app),
            Err(e) => cat.errors.push(e),
        }
    }

    let mut files = Vec::new();
    collect_files(&debloat_dir(root).join("Presets"), "toml", false, &mut files);
    for path in files {
        match read_toml::<Preset>(&path) {
            Ok(p) => cat.presets.push(p),
            Err(e) => cat.errors.push(e),
        }
    }
    cat.presets
        .sort_by(|a, b| (a.order, &a.name).cmp(&(b.order, &b.name)));

    if let Ok(entries) = fs::read_dir(debloat_dir(root).join("Tools")) {
        for dir in entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && !file_name(p).starts_with('_'))
        {
            let update = dir.join("update.ps1");
            cat.tools.push(Tool {
                name: file_name(&dir),
                version: fs::read_to_string(dir.join("version.txt"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default(),
                update_script: update.is_file().then_some(update),
            });
        }
    }
    cat.tools.sort_by(|a, b| a.name.cmp(&b.name));
    cat
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", file_name(path)))?;
    toml::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{}: {}", file_name(path), e.message()))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A `_` kezdetű fájlokat és mappákat kihagyja.
fn collect_files(dir: &Path, ext: &str, recursive: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if file_name(&path).starts_with('_') {
            continue;
        }
        if path.is_dir() {
            if recursive {
                collect_files(&path, ext, true, out);
            }
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
            out.push(path);
        }
    }
}

fn parse_script(path: &Path) -> Script {
    let text = fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().replace(['_', '-'], " "))
        .unwrap_or_default();
    let mut script = Script {
        path: path.to_path_buf(),
        name: stem,
        category: "Telepítők".into(),
        order: 100,
        ..Default::default()
    };
    apply_header(&mut script, &text);
    script
}

/// `# gm:kulcs = érték` sorok a script első 40 sorában.
fn apply_header(script: &mut Script, text: &str) {
    for line in text.trim_start_matches('\u{feff}').lines().take(40) {
        let Some(rest) = line.trim().strip_prefix("# gm:") else { continue };
        let Some((key, value)) = rest.split_once('=') else { continue };
        let value = value.trim().to_string();
        match key.trim() {
            "name" => script.name = value,
            "category" => script.category = value,
            "description" => script.description = value,
            "order" => script.order = value.parse().unwrap_or(script.order),
            "requires" => script.requires.push(value),
            "hidden" => script.hidden = value == "true",
            "window" => script.own_window = value == "true",
            _ => {}
        }
    }
}

/// `Software\QGIS-*.msi` alakú feltétel; `*` csak az utolsó tagban lehet.
fn requirement_met(root: &Path, pattern: &str) -> bool {
    let full = root.join(pattern.replace('\\', "/"));
    let name = file_name(&full);
    if !name.contains('*') {
        return full.exists();
    }
    let Some(parent) = full.parent() else { return false };
    fs::read_dir(parent).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| wildcard(&name, &e.file_name().to_string_lossy()))
    })
}

fn wildcard(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.to_lowercase(), text.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for part in middle {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matches() {
        assert!(wildcard("QGIS-*.msi", "qgis-OSGeo4W-3.40.12-1.msi"));
        assert!(wildcard("a*b*c", "axxbyyc"));
        assert!(!wildcard("QGIS-*.msi", "QGIS.exe"));
        assert!(!wildcard("ab*ba", "aba"));
    }

    #[test]
    fn backup_folder_is_not_a_tool() {
        let root = std::env::temp_dir().join(format!("gm-tools-{}", std::process::id()));
        for dir in ["Win11Debloat", "_backup"] {
            fs::create_dir_all(root.join("Debloat/Tools").join(dir)).unwrap();
        }
        let tools: Vec<String> = load(&root).tools.into_iter().map(|t| t.name).collect();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(tools, ["Win11Debloat"]);
    }

    #[test]
    fn header_is_read() {
        let mut s = Script::default();
        apply_header(&mut s, "\u{feff}# gm:name = QGIS\r\n# gm:order=5\r\n# gm:hidden = true\r\nparam()");
        assert_eq!(s.name, "QGIS");
        assert_eq!(s.order, 5);
        assert!(s.hidden);
    }
}
