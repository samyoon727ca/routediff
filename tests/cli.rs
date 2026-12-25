use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "routediff-cli-test-{}-{}-{id}",
            std::process::id(),
            tag
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_routediff"))
        .args(args)
        .output()
        .expect("failed to execute routediff binary")
}

#[test]
fn build_info_reports_version_and_zero_mutations() {
    let out = run(&["--build-info"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(&format!("version: {}", routediff::version())));
    assert!(stdout.lines().any(|line| line == "mutations: none"));
    assert!(routediff::ACTIVE_MUTATIONS.is_empty());
}

#[test]
fn help_exits_zero() {
    for flag in ["--help", "-h"] {
        let out = run(&[flag]);
        assert_eq!(out.status.code(), Some(0));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("inventory"));
        assert!(stdout.contains("pack fetch"));
        assert!(stdout.contains("pack verify"));
    }
}

#[test]
fn invalid_cli_invocations_exit_64() {
    let cases: &[&[&str]] = &[
        &[],
        &["unknown"],
        &["--build-info", "extra"],
        &["inventory"],
        &["inventory", "only-old"],
        &["inventory", "old", "new", "extra"],
        &["inventory", "old", "new", "--bogus"],
        &["inventory", "old", "new", "--gateway"],
        &["inventory", "old", "new", "--gateway", "no-slash"],
        &["inventory", "old", "new", "--gateway", "/missing-ns"],
        &["inventory", "old", "new", "--gateway", "missing-name/"],
        &["inventory", "old", "new", "--gateway", "a/b/c"],
        &["inventory", "old", "new", "--gateway=bad"],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "ns/gw1",
            "--gateway",
            "ns/gw2",
        ],
        &["pack"],
        &["pack", "unknown"],
        &["pack", "fetch", "extra"],
        &["pack", "verify", "--extra"],
    ];

    for args in cases {
        let out = run(args);
        assert_eq!(
            out.status.code(),
            Some(64),
            "expected exit 64 for args {args:?}, got {:?} (stderr: {})",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn pack_commands_fail_closed_nonzero_with_diagnostic() {
    for sub in ["fetch", "verify"] {
        let out = run(&["pack", sub]);
        assert_eq!(out.status.code(), Some(3));
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("PACK_UNIMPLEMENTED"));
        assert!(stderr.contains(sub));
    }
}

#[test]
fn inventory_loads_valid_dirs_and_exits_64_on_malformed_yaml() {
    let old = TempDir::new("inv-old");
    let new = TempDir::new("inv-new");
    fs::write(
        old.0.join("api.yaml"),
        "apiVersion: networking.k8s.io/v1\nkind: Ingress\n",
    )
    .unwrap();
    fs::write(
        new.0.join("gw.yaml"),
        "apiVersion: gateway.networking.k8s.io/v1\nkind: Gateway\n",
    )
    .unwrap();

    let out = run(&[
        "inventory",
        old.0.to_str().unwrap(),
        new.0.to_str().unwrap(),
        "--gateway",
        "infra/main-gw",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["gateway"]["namespace"], "infra");
    assert_eq!(parsed["gateway"]["name"], "main-gw");
    assert_eq!(parsed["old_documents"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["new_documents"].as_array().unwrap().len(), 1);

    // Also verify `--gateway=ns/name` syntax
    let out_eq = run(&[
        "inventory",
        "--gateway=infra/main-gw",
        old.0.to_str().unwrap(),
        new.0.to_str().unwrap(),
    ]);
    assert_eq!(out_eq.status.code(), Some(0));
    assert_eq!(out.stdout, out_eq.stdout);

    // Malformed YAML in second document exits 64 with exact file, doc index, line, and byte span
    fs::write(
        old.0.join("broken.yaml"),
        "kind: Ingress\n---\nkind: [1, 2}\n",
    )
    .unwrap();
    let bad = run(&[
        "inventory",
        old.0.to_str().unwrap(),
        new.0.to_str().unwrap(),
    ]);
    assert_eq!(bad.status.code(), Some(64));
    let stderr = String::from_utf8(bad.stderr).unwrap();
    assert!(stderr.contains("MALFORMED_YAML"), "stderr: {stderr}");
    assert!(stderr.contains("broken.yaml:3"), "stderr: {stderr}");
    assert!(stderr.contains("doc 1"), "stderr: {stderr}");
    assert!(stderr.contains("bytes "), "stderr: {stderr}");
}
