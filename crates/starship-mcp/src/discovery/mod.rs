//! Real multi-source application discovery (Phase 17D, task 17.30).
//!
//! Scans, in priority order: plugin manifests, executables on PATH and the
//! common bin dirs, `.desktop` entries, Flatpak apps, and live bridge sockets.
//! Every candidate is tagged with the source it was found in. No entry is ever
//! invented: only real files, sockets and packages are reported.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where a discovered app was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscoverySource {
    Manifest,
    Path,
    Desktop,
    Flatpak,
    Socket,
}

impl DiscoverySource {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Path => "path",
            Self::Desktop => "desktop",
            Self::Flatpak => "flatpak",
            Self::Socket => "socket",
        }
    }
}

/// A real application found on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredApp {
    pub app_id: String,
    pub name: String,
    /// Empty when the source did not report a version.
    pub version: String,
    pub binary_path: Option<String>,
    pub source: DiscoverySource,
    pub socket_path: Option<String>,
    pub manifest_path: Option<String>,
    pub capabilities: serde_json::Value,
}

/// A known member of the Starship ecosystem. This is a catalog only — it maps
/// an app id to its binary aliases and display name. It never carries a fake
/// binary path or version (task 17.32).
#[derive(Debug, Clone)]
pub struct KnownApp {
    pub app_id: &'static str,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
}

/// The known-app catalog. Alias order is the most specific first.
#[must_use]
pub fn known_apps() -> Vec<KnownApp> {
    vec![
        KnownApp {
            app_id: "eep",
            name: "Easy Edits Pro",
            aliases: &["easy-edits-pro", "easyedits-pro", "easy-edits"],
        },
        KnownApp {
            app_id: "ssp",
            name: "ScreenStudio Pro",
            aliases: &["screen-studio-pro", "screenstudio-pro", "screen-studio"],
        },
        KnownApp {
            app_id: "alp",
            name: "Audio Labs Pro",
            aliases: &["audio-labs-pro", "audiolabs-pro", "audio-labs"],
        },
        KnownApp {
            app_id: "nwp",
            name: "Net Watch Pro",
            aliases: &["net-watch-pro", "netwatch-pro", "net-watch"],
        },
        KnownApp {
            app_id: "atp",
            name: "Agentic Tuneup Pro",
            aliases: &["agentic-tuneup-pro", "agentictuneup-pro", "agentic-tuneup"],
        },
    ]
}

/// The directories discovery reads. Injected so tests can point at temp dirs.
#[derive(Debug, Clone)]
pub struct DiscoveryRoots {
    pub manifest_dirs: Vec<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    pub desktop_dirs: Vec<PathBuf>,
    pub bridge_dir: PathBuf,
    /// Whether to run the (host-dependent) `flatpak list` source.
    pub flatpak: bool,
}

impl DiscoveryRoots {
    /// Detect the standard XDG locations on this machine.
    #[must_use]
    pub fn detect() -> Self {
        let data_home = dirs::data_dir();
        let manifest_dirs = match &data_home {
            Some(data_home) => vec![data_home.join("starship").join("plugins")],
            None => Vec::new(),
        };

        let mut path_dirs: Vec<PathBuf> = match std::env::var_os("PATH") {
            Some(path) => std::env::split_paths(&path).collect(),
            None => Vec::new(),
        };
        if let Some(home) = dirs::home_dir() {
            path_dirs.push(home.join(".local").join("bin"));
            path_dirs.push(home.join("Applications"));
        }
        path_dirs.push(PathBuf::from("/usr/local/bin"));
        path_dirs.push(PathBuf::from("/usr/bin"));
        collect_opt_bin_dirs(&mut path_dirs);

        let mut desktop_dirs: Vec<PathBuf> = match std::env::var_os("XDG_DATA_DIRS") {
            Some(path) => std::env::split_paths(&path)
                .map(|dir| dir.join("applications"))
                .collect(),
            None => vec![PathBuf::from("/usr/share/applications")],
        };
        if let Some(data_home) = &data_home {
            desktop_dirs.push(data_home.join("applications"));
        }

        let bridge_dir = match dirs::runtime_dir() {
            Some(dir) => dir.join("starship").join("bridges"),
            None => PathBuf::from("/tmp/starship/bridges"),
        };

        Self {
            manifest_dirs,
            path_dirs,
            desktop_dirs,
            bridge_dir,
            flatpak: true,
        }
    }
}

fn collect_opt_bin_dirs(out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir("/opt") else {
        return;
    };
    for entry in entries.flatten() {
        let bin = entry.path().join("bin");
        if bin.is_dir() {
            out.push(bin);
        }
    }
}

/// Run every source and return the deduplicated set. When the same app is seen
/// in several sources, the highest-priority source wins (Manifest > Socket >
/// Path > Desktop > Flatpak) and missing fields are filled from the others.
#[must_use]
pub fn discover(roots: &DiscoveryRoots, known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut found: Vec<DiscoveredApp> = Vec::new();

    for dir in &roots.manifest_dirs {
        merge_all(&mut found, scan_manifest_dir(dir, known));
    }
    merge_all(&mut found, scan_path_dirs(&roots.path_dirs, known));
    merge_all(&mut found, scan_desktop_files(&roots.desktop_dirs, known));
    if roots.flatpak {
        merge_all(&mut found, scan_flatpak(known));
    }
    merge_all(&mut found, scan_bridge_sockets(&roots.bridge_dir, known));

    found.retain(|app| known.iter().any(|k| k.app_id == app.app_id));
    found
}

/// Counts how many source categories are actually present/active on this host
/// (manifest, PATH, desktop, bridge, Flatpak). Used for the "sources checked"
/// line in the topology UI (task 17.34).
#[must_use]
pub fn count_active_sources(roots: &DiscoveryRoots) -> usize {
    let mut n = 0;
    if roots.manifest_dirs.iter().any(|d| d.is_dir()) {
        n += 1;
    }
    if !roots.path_dirs.is_empty() {
        n += 1;
    }
    if roots.desktop_dirs.iter().any(|d| d.is_dir()) {
        n += 1;
    }
    if roots.bridge_dir.is_dir() {
        n += 1;
    }
    if roots.flatpak {
        n += 1;
    }
    n
}

fn priority(source: DiscoverySource) -> u8 {
    match source {
        DiscoverySource::Manifest => 5,
        DiscoverySource::Socket => 4,
        DiscoverySource::Path => 3,
        DiscoverySource::Desktop => 2,
        DiscoverySource::Flatpak => 1,
    }
}

fn merge_all(found: &mut Vec<DiscoveredApp>, incoming: Vec<DiscoveredApp>) {
    for app in incoming {
        if let Some(existing) = found.iter_mut().find(|a| a.app_id == app.app_id) {
            if priority(app.source) > priority(existing.source) {
                existing.source = app.source;
            }
            if existing.version.is_empty() {
                existing.version.clone_from(&app.version);
            }
            if existing.binary_path.is_none() {
                existing.binary_path.clone_from(&app.binary_path);
            }
            if existing.socket_path.is_none() {
                existing.socket_path.clone_from(&app.socket_path);
            }
            if existing.manifest_path.is_none() {
                existing.manifest_path.clone_from(&app.manifest_path);
            }
            if existing.capabilities.is_null() {
                existing.capabilities.clone_from(&app.capabilities);
            }
        } else {
            found.push(app);
        }
    }
}

/// Source 1: `$XDG_DATA_HOME/starship/plugins/*.json` (plugin-SDK manifests).
#[must_use]
pub fn scan_manifest_dir(dir: &Path, known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && let Ok(content) = std::fs::read_to_string(&path)
            && let Ok(manifest) = starship_plugin::AppManifest::from_json(&content)
        {
            out.push(DiscoveredApp {
                app_id: manifest.app_id.clone(),
                name: if manifest.name.is_empty() {
                    display_name(&manifest.app_id, known)
                } else {
                    manifest.name.clone()
                },
                version: manifest.version.clone(),
                binary_path: nonempty(&manifest.binary_path),
                source: DiscoverySource::Manifest,
                socket_path: manifest.socket_path.clone().or_else(|| {
                    Some(
                        starship_plugin::socket_path_for(&manifest.app_id)
                            .to_string_lossy()
                            .to_string(),
                    )
                }),
                manifest_path: Some(path.to_string_lossy().to_string()),
                capabilities: manifest.capabilities.clone(),
            });
        }
    }
    out
}

/// Source 2: executables in the bin dirs whose file name matches a known alias.
#[must_use]
pub fn scan_path_dirs(dirs: &[PathBuf], known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(app) = known.iter().find(|k| k.aliases.contains(&name.as_ref()))
                && is_executable(&path)
            {
                out.push(DiscoveredApp {
                    app_id: app.app_id.to_string(),
                    name: app.name.to_string(),
                    version: String::new(),
                    binary_path: Some(path.to_string_lossy().to_string()),
                    source: DiscoverySource::Path,
                    socket_path: None,
                    manifest_path: None,
                    capabilities: serde_json::Value::Null,
                });
            }
        }
    }
    out
}

/// Source 3: `.desktop` files whose `Exec=` basename matches a known alias.
#[must_use]
pub fn scan_desktop_files(dirs: &[PathBuf], known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "desktop")
                && let Ok(content) = std::fs::read_to_string(&path)
            {
                let fields = parse_desktop(&content);
                let exec = fields.get("Exec").cloned().unwrap_or_default();
                let bin = exec
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches('"');
                let base = Path::new(bin)
                    .file_name()
                    .map_or_else(String::new, |s| s.to_string_lossy().to_string());
                if let Some(app) = known.iter().find(|k| k.aliases.contains(&base.as_str())) {
                    out.push(DiscoveredApp {
                        app_id: app.app_id.to_string(),
                        name: fields
                            .get("Name")
                            .cloned()
                            .unwrap_or_else(|| app.name.to_string()),
                        version: fields.get("Version").cloned().unwrap_or_default(),
                        binary_path: nonempty(bin),
                        source: DiscoverySource::Desktop,
                        socket_path: None,
                        manifest_path: None,
                        capabilities: serde_json::Value::Null,
                    });
                }
            }
        }
    }
    out
}

/// Source 4: Flatpak apps (`flatpak list --app --columns=application,version`).
#[must_use]
pub fn scan_flatpak(known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let out = Vec::new();
    let Ok(output) = std::process::Command::new("flatpak")
        .args(["list", "--app", "--columns=application,version"])
        .output()
    else {
        return out;
    };
    if !output.status.success() {
        return out;
    }
    parse_flatpak(&String::from_utf8_lossy(&output.stdout), known)
}

fn parse_flatpak(text: &str, known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(2, '\t');
        let app_id = parts.next().unwrap_or("").trim();
        let version = parts.next().unwrap_or("").trim();
        if app_id.is_empty() {
            continue;
        }
        // Match a known app if the flatpak id ends with one of its aliases.
        let matched = known.iter().find(|k| {
            k.aliases
                .iter()
                .any(|alias| app_id.eq_ignore_ascii_case(alias))
                || app_id
                    .rsplit('.')
                    .next()
                    .is_some_and(|tail| k.aliases.contains(&tail))
        });
        let Some(app) = matched else { continue };
        let (id, name) = (app.app_id.to_owned(), app.name.to_owned());
        out.push(DiscoveredApp {
            app_id: id,
            name,
            version: version.to_string(),
            binary_path: None,
            source: DiscoverySource::Flatpak,
            socket_path: None,
            manifest_path: None,
            capabilities: serde_json::Value::Null,
        });
    }
    out
}

/// Source 5: live bridge sockets in the bridge dir (`*.sock`).
#[must_use]
pub fn scan_bridge_sockets(dir: &Path, known: &[KnownApp]) -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "sock") {
            let app_id = path
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().to_string());
            let name = display_name(&app_id, known);
            out.push(DiscoveredApp {
                app_id,
                name,
                version: String::new(),
                binary_path: None,
                source: DiscoverySource::Socket,
                socket_path: Some(path.to_string_lossy().to_string()),
                manifest_path: None,
                capabilities: serde_json::Value::Null,
            });
        }
    }
    out
}

fn display_name(app_id: &str, known: &[KnownApp]) -> String {
    known
        .iter()
        .find(|k| k.app_id == app_id)
        .map_or_else(|| app_id.to_string(), |k| k.name.to_string())
}

fn nonempty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn parse_desktop(content: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            map.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    map
}

#[cfg(unix)]
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write_exec(path: &Path) {
        fs::write(path, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }
    }

    #[test]
    fn unrelated_flatpaks_are_not_integrations() {
        let apps = parse_flatpak(
            "ai.storyteller.pdfcraft\t1.2\ncom.example.screen-studio-pro\t2",
            &known_apps(),
        );
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].app_id, "ssp");
    }

    #[test]
    fn known_catalog_has_no_fake_paths() {
        for app in known_apps() {
            assert_ne!(app.app_id.len(), 0);
            assert_ne!(app.aliases.len(), 0);
        }
    }

    #[test]
    fn discovers_manifest_path_and_socket_sources() {
        let tmp = TempDir::new().unwrap();
        let manifest_dir = tmp.path().join("plugins");
        let bridge_dir = tmp.path().join("bridges");
        fs::create_dir_all(&manifest_dir).unwrap();
        fs::create_dir_all(&bridge_dir).unwrap();

        let manifest = starship_plugin::AppManifest {
            schema_version: "1.0".to_string(),
            app_id: "atp".to_string(),
            name: "Agentic Tuneup Pro".to_string(),
            version: "0.1.0".to_string(),
            binary_path: "/usr/bin/agentic-tuneup-pro".to_string(),
            launch_args: vec![],
            mcp_cli_args: vec!["--mcp".to_string()],
            socket_path: None,
            capabilities: serde_json::json!({"cacheCleaner": true}),
        };
        fs::write(manifest_dir.join("atp.json"), manifest.to_json().unwrap()).unwrap();
        fs::write(bridge_dir.join("eep.sock"), b"").unwrap();
        fs::write(bridge_dir.join("other.sock"), b"").unwrap();

        let roots = DiscoveryRoots {
            manifest_dirs: vec![manifest_dir],
            path_dirs: vec![],
            desktop_dirs: vec![],
            bridge_dir,
            flatpak: false,
        };
        let found = discover(&roots, &known_apps());
        let atp = found.iter().find(|a| a.app_id == "atp").unwrap();
        assert_eq!(atp.source, DiscoverySource::Manifest);
        assert_eq!(atp.version, "0.1.0");
        assert!(atp.socket_path.is_some());
        assert_eq!(found.len(), 2, "only supported apps belong in the cockpit");
        let eep = found.iter().find(|a| a.app_id == "eep").unwrap();
        assert_eq!(eep.source, DiscoverySource::Socket);
    }

    #[test]
    fn discovers_binaries_on_path_and_desktop() {
        let tmp = TempDir::new().unwrap();
        let bin_dir = tmp.path().join("bin");
        let desktop_dir = tmp.path().join("applications");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&desktop_dir).unwrap();

        write_exec(&bin_dir.join("agentic-tuneup-pro"));
        fs::write(
            desktop_dir.join("net-watch-pro.desktop"),
            "[Desktop Entry]\nName=Net Watch Pro\nExec=net-watch-pro --gui\nVersion=0.1.1\n",
        )
        .unwrap();

        let roots = DiscoveryRoots {
            manifest_dirs: vec![],
            path_dirs: vec![bin_dir],
            desktop_dirs: vec![desktop_dir],
            bridge_dir: tmp.path().join("empty"),
            flatpak: false,
        };
        let found = discover(&roots, &known_apps());
        let atp = found.iter().find(|a| a.app_id == "atp").unwrap();
        assert_eq!(atp.source, DiscoverySource::Path);
        assert!(atp.binary_path.is_some());
        let nwp = found.iter().find(|a| a.app_id == "nwp").unwrap();
        assert_eq!(nwp.source, DiscoverySource::Desktop);
        assert_eq!(nwp.version, "0.1.1");
    }

    #[test]
    fn manifest_wins_over_path_for_same_app() {
        let tmp = TempDir::new().unwrap();
        let bin_dir = tmp.path().join("bin");
        let manifest_dir = tmp.path().join("plugins");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&manifest_dir).unwrap();
        write_exec(&bin_dir.join("easy-edits-pro"));
        let manifest = starship_plugin::AppManifest {
            schema_version: "1.0".to_string(),
            app_id: "eep".to_string(),
            name: "Easy Edits Pro".to_string(),
            version: "9.9.9".to_string(),
            binary_path: String::new(),
            launch_args: vec![],
            mcp_cli_args: vec!["--mcp".to_string()],
            socket_path: None,
            capabilities: serde_json::json!({}),
        };
        fs::write(manifest_dir.join("eep.json"), manifest.to_json().unwrap()).unwrap();

        let roots = DiscoveryRoots {
            manifest_dirs: vec![manifest_dir],
            path_dirs: vec![bin_dir],
            desktop_dirs: vec![],
            bridge_dir: tmp.path().join("empty"),
            flatpak: false,
        };
        let found = discover(&roots, &known_apps());
        let eep = found.iter().find(|a| a.app_id == "eep").unwrap();
        assert_eq!(eep.source, DiscoverySource::Manifest);
        // binary path filled from the PATH source even though manifest won.
        assert!(eep.binary_path.is_some());
    }
}
