//! Human listing structure and machine record preservation.
#![cfg(feature = "cli")]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

struct Listing {
    root: tempfile::TempDir,
    _namespace: tempfile::TempDir,
}

impl Listing {
    fn new() -> Self {
        std::fs::create_dir_all("/tmp/libtmux-rs-test").unwrap();
        let namespace = tempfile::tempdir_in("/tmp/libtmux-rs-test").unwrap();
        let physical = namespace.path().join("physical");
        std::fs::create_dir(&physical).unwrap();
        #[cfg(unix)]
        let parent = {
            let alias = namespace.path().join("alias");
            std::os::unix::fs::symlink("physical", &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let parent = physical;
        let root = tempfile::tempdir_in(parent).unwrap();
        let fixture = Self {
            root,
            _namespace: namespace,
        };
        for file in [
            "project/child/.tmuxp.json",
            "project/.tmuxp.json",
            "global/alpha.json",
            "global/beta.json",
            "xdg/tmuxp/inactive.json",
            ".tmuxp/legacy.json",
        ] {
            fixture.write(file);
        }
        fixture
    }

    fn write(&self, file: &str) {
        let path = self.root.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            json!({"session_name":"listed-session", "windows":[{"panes":[]}]}).to_string(),
        )
        .unwrap();
    }

    fn run(&self, arguments: &[&str]) -> String {
        let output = self.output(arguments);
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn output(&self, arguments: &[&str]) -> Output {
        let root = self.root.path().canonicalize().unwrap();
        Command::new(env!("CARGO_BIN_EXE_tmux-workspace"))
            .args(arguments)
            .current_dir(root.join("project/child"))
            .env_clear()
            .env("HOME", &root)
            .env("TMUXP_CONFIGDIR", root.join("global"))
            .env("XDG_CONFIG_HOME", root.join("xdg"))
            .env("WORKSPACE_SUFFIX", "prod")
            .env("PATH", "/nonexistent")
            .env("TERM", "dumb")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn dry_run_source(&self, workspace: &str) -> Value {
        let output = self.run(&["--json", "load", "--dry-run", workspace]);
        let plan: Value = serde_json::from_str(&output).unwrap();
        plan["sessions"][0]["source"].clone()
    }
}

#[test]
fn a_listed_dotted_name_resolves_in_the_active_catalogue() {
    let fixture = Listing::new();
    fixture.write("global/fleet.prod.yaml");
    fixture.write("project/child/fleet.yaml");
    fixture.write("project/child/fleet.prod.yaml");
    fixture.write("xdg/tmuxp/fleet.prod.json");

    let listing: Value = serde_json::from_str(&fixture.run(&["--json", "ls"])).unwrap();
    let record = listing["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "fleet.prod")
        .unwrap();
    assert_eq!(record["path"], "~/global/fleet.prod.yaml");
    assert_eq!(fixture.dry_run_source("fleet.prod"), record["path"]);
    assert_eq!(
        fixture.dry_run_source("fleet.prod.yaml"),
        "~/project/child/fleet.prod.yaml"
    );
    assert_eq!(
        fixture.dry_run_source("./fleet.prod.yaml"),
        "~/project/child/fleet.prod.yaml"
    );
    assert_eq!(
        fixture.dry_run_source(record["path"].as_str().unwrap()),
        record["path"]
    );
}

#[test]
fn a_listed_name_keeps_literal_environment_tokens() {
    let fixture = Listing::new();
    fixture.write("global/fleet.$WORKSPACE_SUFFIX.YAML");
    fixture.write("global/fleet.prod.yaml");
    fixture.write("global/fallback.prod.json");

    let listing: Value = serde_json::from_str(&fixture.run(&["--json", "ls"])).unwrap();
    let record = listing["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "fleet.$WORKSPACE_SUFFIX")
        .unwrap();
    for token in ["name", "path"] {
        assert_eq!(
            fixture.dry_run_source(record[token].as_str().unwrap()),
            record["path"]
        );
    }
    assert_eq!(
        fixture.dry_run_source("fallback.$WORKSPACE_SUFFIX"),
        "~/global/fallback.prod.json"
    );
}

#[test]
fn listed_extensions_ignore_ascii_case() {
    let fixture = Listing::new();
    fixture.write("global/blue.YAML");
    fixture.write("global/chart.Json");
    fixture.write("global/config.yaml.json");
    std::fs::create_dir(fixture.root.path().join("global/directory.JSON")).unwrap();

    let listing: Value = serde_json::from_str(&fixture.run(&["--json", "ls"])).unwrap();
    assert_eq!(listing["global_workspace_dirs"][0]["workspace_count"], 5);
    for (name, format) in [("blue", "yaml"), ("chart", "json"), ("config.yaml", "json")] {
        let record = listing["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing {name:?}: {listing}"));
        assert_eq!(record["format"], format);
        assert_eq!(fixture.dry_run_source(name), record["path"]);
    }

    fixture.run(&["--json", "convert", "chart", "--save-to", "chart.yaml"]);
    let saved =
        std::fs::read_to_string(fixture.root.path().join("project/child/chart.yaml")).unwrap();
    assert!(saved.starts_with("---\n"), "{saved}");
}

#[test]
fn an_ambiguous_bare_name_requires_a_file() {
    let fixture = Listing::new();
    fixture.write("global/duplicate.yaml");
    fixture.write("global/duplicate.YML");
    fixture.write("project/child/duplicate.json");

    let output = fixture.output(&["--json", "load", "--dry-run", "duplicate"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["code"], "usage");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("~/global/duplicate.yaml"), "{message}");
    assert!(message.contains("~/global/duplicate.YML"), "{message}");
    assert_eq!(
        fixture.dry_run_source("duplicate.YML"),
        "~/global/duplicate.YML"
    );
    assert_eq!(
        fixture.dry_run_source("~/global/duplicate.yaml"),
        "~/global/duplicate.yaml"
    );
}

#[test]
fn tree_groups_discovered_workspaces_by_directory() {
    let fixture = Listing::new();
    let tree = fixture.run(&["--color", "never", "ls", "--tree"]);
    let headings = ["~/project/child", "~/project", "~/global"];
    let mut previous = 0;
    for (index, heading) in headings.iter().enumerate() {
        let position = tree
            .lines()
            .position(|line| line.trim_end() == *heading)
            .unwrap_or_else(|| panic!("missing directory group {heading:?}: {tree:?}"));
        assert!(index == 0 || position > previous, "{tree:?}");
        previous = position;
    }
    let rows: Vec<_> = tree.lines().filter(|line| line.contains(".json")).collect();
    assert_eq!(rows.len(), 4, "{tree:?}");
    for (row, path) in rows.iter().zip([
        "~/project/child/.tmuxp.json",
        "~/project/.tmuxp.json",
        "~/global/alpha.json",
        "~/global/beta.json",
    ]) {
        assert!(row.ends_with(path), "{tree:?}");
        assert!(row.contains("──"), "workspace lacks a tree branch: {row:?}");
    }
    assert!(!tree.contains("inactive.json") && !tree.contains("legacy.json"));
}

#[test]
fn tree_preserves_full_content_and_machine_records() {
    let fixture = Listing::new();
    for mode in ["--json", "--ndjson"] {
        for full in [false, true] {
            let mut args = vec![mode, "ls"];
            if full {
                args.push("--full");
            }
            let flat = fixture.run(&args);
            args.push("--tree");
            assert_eq!(fixture.run(&args), flat);
            let records: Vec<Value> = if mode == "--json" {
                let document: Value = serde_json::from_str(&flat).unwrap();
                assert_eq!(
                    document["global_workspace_dirs"].as_array().unwrap().len(),
                    3
                );
                document["workspaces"].as_array().unwrap().clone()
            } else {
                flat.lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect()
            };
            assert_eq!(records.len(), 4);
            for record in records {
                assert_eq!(record.get("config").is_some(), full);
                if full {
                    assert_eq!(record["config"]["session_name"], "listed-session");
                }
            }
        }
    }
    for tree in [false, true] {
        let mut args = vec!["--color", "never", "ls", "--full"];
        if tree {
            args.push("--tree");
        }
        assert_eq!(
            fixture
                .run(&args)
                .matches("session_name: listed-session")
                .count(),
            4
        );
    }
}

#[cfg(unix)]
#[test]
fn human_listing_escapes_controls_and_preserves_unicode_names() {
    let fixture = Listing::new();
    let name = "安全\u{1b}]8;;bad\u{7}\r\n\t\u{9b}31m";
    fixture.write(&format!("global/{name}.json"));
    for tree in [false, true] {
        for full in [false, true] {
            let mut args = vec!["--color", "never", "ls"];
            if tree {
                args.push("--tree");
            }
            if full {
                args.push("--full");
            }
            let human = fixture.run(&args);
            assert!(human.contains("安全"), "{human:?}");
            assert!(
                human.chars().all(|c| c == '\n' || !c.is_control()),
                "untrusted terminal controls in listing: {human:?}"
            );
            assert_eq!(
                human.lines().filter(|line| line.contains("安全")).count(),
                1
            );
            assert!(
                human.contains("\\u{1b}") && human.contains("\\u{9b}"),
                "{human:?}"
            );
        }
    }
    let machine: Value = serde_json::from_str(&fixture.run(&["--json", "ls", "--tree"])).unwrap();
    let record = machine["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap();
    assert_eq!(
        record["path"],
        Path::new("~/global")
            .join(format!("{name}.json"))
            .to_str()
            .unwrap()
    );
}

#[test]
fn a_global_directory_named_twice_is_reported_once() {
    let fixture = Listing::new();
    let root = fixture.root.path().canonicalize().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tmux-workspace"))
        .args(["--json", "debug-info"])
        .current_dir(&root)
        .env_clear()
        .env("HOME", &root)
        .env("TMUXP_CONFIGDIR", root.join(".tmuxp"))
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env("PATH", "/nonexistent")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    let listed: Vec<&str> = document["workspace_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap())
        .collect();
    let mut unique = listed.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), listed.len(), "{listed:?}");
}
