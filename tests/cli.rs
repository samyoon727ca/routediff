use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use routediff::model::{ExitCode, GatewayRef};
use routediff::{parse_args, run_cli, Command as CliCommand, InventoryArgs};

fn routediff_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_routediff"))
}

fn expected_mutations() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut active = Vec::new();
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-casefold"))]
    active.push("mutation-casefold");
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-segment"))]
    active.push("mutation-segment");
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-offset"))]
    active.push("mutation-offset");
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-fidelity"))]
    active.push("mutation-fidelity");
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-stale"))]
    active.push("mutation-stale");
    #[cfg(all(not(release_profile), debug_assertions, feature = "mutation-re2"))]
    active.push("mutation-re2");
    active
}

fn expected_mutations_line() -> String {
    let active = expected_mutations();
    if active.is_empty() {
        "mutations: none".to_string()
    } else {
        format!("mutations: {}", active.join(","))
    }
}

struct TempTargetDir(PathBuf);

impl TempTargetDir {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("routediff-cli-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp target dir");
        Self(dir)
    }
}

impl Drop for TempTargetDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn build_info_exits_zero_with_expected_mutations() {
    let out = routediff_bin()
        .arg("--build-info")
        .output()
        .expect("spawn routediff");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "unexpected stderr: {:?}", out.stderr);
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 stdout");
    let expected = expected_mutations();
    assert_eq!(routediff::active_mutations(), expected.as_slice());
    assert_eq!(
        stdout,
        format!(
            "routediff {}\n{}\n",
            routediff::version(),
            expected_mutations_line()
        )
    );

    #[cfg(not(any(
        feature = "mutation-casefold",
        feature = "mutation-segment",
        feature = "mutation-offset",
        feature = "mutation-fidelity",
        feature = "mutation-stale",
        feature = "mutation-re2",
    )))]
    {
        assert!(routediff::active_mutations().is_empty());
        assert!(stdout.contains("mutations: none\n"));
    }
}

#[test]
fn release_forbids_mutations_and_debug_reports_selected_mutations() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target = TempTargetDir::new("profile-check");

    // 1. Ordinary release build (and release with debug assertions enabled) succeeds
    //    and reports zero active mutations.
    for (label, extra_env) in [
        ("ordinary", None),
        (
            "debug-assertions",
            Some(("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true")),
        ),
    ] {
        let mut cmd = Command::new(&cargo);
        cmd.current_dir(&manifest_dir)
            .env("CARGO_TARGET_DIR", &target.0)
            .args([
                "run",
                "--release",
                "--locked",
                "--offline",
                "--",
                "--build-info",
            ]);
        if let Some((k, v)) = extra_env {
            cmd.env(k, v);
        }
        let rel_ok = cmd.output().expect("run release --build-info");
        assert!(
            rel_ok.status.success(),
            "release ({label}) --build-info failed: {}",
            String::from_utf8_lossy(&rel_ok.stderr)
        );
        let rel_stdout = String::from_utf8(rel_ok.stdout).expect("UTF-8 release stdout");
        assert_eq!(
            rel_stdout,
            format!("routediff {}\nmutations: none\n", routediff::version())
        );
    }

    // 2. Release build with any mutation-* feature must fail to compile, both normally
    //    and when CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true (or spoofed PROFILE=debug).
    for feat in [
        "mutation-casefold",
        "mutation-segment",
        "mutation-offset",
        "mutation-fidelity",
        "mutation-stale",
        "mutation-re2",
    ] {
        for (label, envs) in [
            ("release", &[][..]),
            (
                "release+debug-assertions",
                &[("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true")][..],
            ),
            (
                "release+debug-assertions+spoofed-profile",
                &[
                    ("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true"),
                    ("PROFILE", "debug"),
                ][..],
            ),
        ] {
            let mut cmd = Command::new(&cargo);
            cmd.current_dir(&manifest_dir)
                .env("CARGO_TARGET_DIR", &target.0)
                .args([
                    "check",
                    "--release",
                    "--locked",
                    "--offline",
                    "--features",
                    feat,
                ]);
            for (k, v) in envs {
                cmd.env(k, v);
            }
            let rel_bad = cmd.output().expect("check release with mutation feature");
            assert!(
                !rel_bad.status.success(),
                "{label} build with --features {feat} unexpectedly succeeded"
            );
            let stderr = String::from_utf8_lossy(&rel_bad.stderr);
            assert!(
                stderr.contains("mutation-* features are forbidden in release builds"),
                "unexpected stderr for {label} --features {feat}: {stderr}"
            );
        }
    }

    // 2b. Debug build with debug assertions disabled also forbids mutations.
    let dev_no_assert = Command::new(&cargo)
        .current_dir(&manifest_dir)
        .env("CARGO_TARGET_DIR", &target.0)
        .env("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "false")
        .args([
            "check",
            "--locked",
            "--offline",
            "--features",
            "mutation-casefold",
        ])
        .output()
        .expect("check dev without debug_assertions and mutation feature");
    assert!(
        !dev_no_assert.status.success(),
        "dev build with debug_assertions=false and mutation feature unexpectedly succeeded"
    );
    assert!(String::from_utf8_lossy(&dev_no_assert.stderr)
        .contains("mutation-* features are forbidden in release builds"));

    // 3. Debug build with explicitly enabled mutation features reports them positively.
    for (features, expected) in [
        ("mutation-casefold", "mutations: mutation-casefold"),
        (
            "mutation-casefold,mutation-re2",
            "mutations: mutation-casefold,mutation-re2",
        ),
    ] {
        let dbg_mut = Command::new(&cargo)
            .current_dir(&manifest_dir)
            .env("CARGO_TARGET_DIR", &target.0)
            .args([
                "run",
                "--locked",
                "--offline",
                "--features",
                features,
                "--",
                "--build-info",
            ])
            .output()
            .expect("run debug --build-info with mutation feature");
        assert!(
            dbg_mut.status.success(),
            "debug --features {features} failed: {}",
            String::from_utf8_lossy(&dbg_mut.stderr)
        );
        let stdout = String::from_utf8(dbg_mut.stdout).expect("UTF-8 debug stdout");
        assert_eq!(
            stdout,
            format!("routediff {}\n{expected}\n", routediff::version())
        );
    }
}

#[test]
fn inventory_parses_args_and_fails_closed_stub() {
    let parsed = parse_args([
        OsString::from("routediff"),
        OsString::from("inventory"),
        OsString::from("old_dir"),
        OsString::from("new_dir"),
        OsString::from("--gateway"),
        OsString::from("infra/main"),
    ])
    .expect("valid inventory args");
    assert_eq!(
        parsed,
        CliCommand::Inventory(InventoryArgs {
            old_dir: PathBuf::from("old_dir"),
            new_dir: PathBuf::from("new_dir"),
            gateway: Some(GatewayRef {
                namespace: "infra".to_string(),
                name: "main".to_string(),
            }),
        })
    );

    let parsed_eq = parse_args([
        OsString::from("routediff"),
        OsString::from("inventory"),
        OsString::from("--gateway=edge/gw"),
        OsString::from("--"),
        OsString::from("-old"),
        OsString::from("-new"),
    ])
    .expect("valid --gateway= and -- separator");
    assert_eq!(
        parsed_eq,
        CliCommand::Inventory(InventoryArgs {
            old_dir: PathBuf::from("-old"),
            new_dir: PathBuf::from("-new"),
            gateway: Some(GatewayRef {
                namespace: "edge".to_string(),
                name: "gw".to_string(),
            }),
        })
    );

    let gw64 = format!("infra/{}", "a".repeat(64));
    for args in [
        &["inventory", "old", "new"][..],
        &["inventory", "old", "new", "--gateway", "default/gw"][..],
        &["inventory", "--gateway=default/gw", "old", "new"][..],
        &["inventory", "old", "new", "--gateway", &gw64][..],
    ] {
        let out = routediff_bin().args(args).output().expect("spawn");
        assert_eq!(
            out.status.code(),
            Some(ExitCode::Incomplete.code() as i32),
            "expected non-zero incomplete stub exit for {args:?}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("UNIMPLEMENTED"), "stderr={stderr}");
        assert!(stderr.contains("inventory"), "stderr={stderr}");
    }
}

#[test]
fn pack_fetch_and_verify_fail_closed_stub() {
    for sub in ["fetch", "verify"] {
        let out = routediff_bin().args(["pack", sub]).output().expect("spawn");
        assert_eq!(
            out.status.code(),
            Some(ExitCode::Incomplete.code() as i32),
            "expected non-zero incomplete stub exit for pack {sub}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("UNIMPLEMENTED"), "stderr={stderr}");
        assert!(stderr.contains(sub), "stderr={stderr}");
    }
}

#[test]
fn invalid_cli_invocations_exit_64() {
    let cases: &[&[&str]] = &[
        &[],
        &["unknown"],
        &["--build-info", "extra"],
        &["inventory"],
        &["inventory", "old"],
        &["inventory", "old", "new", "extra"],
        &["inventory", "", "new"],
        &["inventory", "old", "new", "--gateway"],
        &["inventory", "old", "new", "--gateway="],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "--gateway=infra/main",
        ],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "--gateway",
            "infra/main",
        ],
        &["inventory", "old", "new", "--gateway", "--"],
        &["inventory", "old", "new", "--gateway", "--other"],
        &["inventory", "old", "new", "--gateway", "-infra/main"],
        &["inventory", "old", "new", "--gateway=-infra/main"],
        &["inventory", "old", "new", "--gateway=--gateway=infra/main"],
        &["inventory", "old", "new", "--gateway", "no-slash"],
        &["inventory", "old", "new", "--gateway", "/name"],
        &["inventory", "old", "new", "--gateway", "ns/"],
        &["inventory", "old", "new", "--gateway", "a/b/c"],
        &["inventory", "old", "new", "--gateway", "Infra/main"],
        &["inventory", "old", "new", "--gateway", "a.b/main"],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "a/b",
            "--gateway",
            "c/d",
        ],
        &["inventory", "old", "new", "--gateway=a/b", "--gateway=c/d"],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "a/b",
            "--gateway=c/d",
        ],
        &[
            "inventory",
            "old",
            "new",
            "--gateway=a/b",
            "--gateway",
            "c/d",
        ],
        &["inventory", "old", "new", "--gateway=a/b", "--gateway"],
        &[
            "inventory",
            "old",
            "new",
            "--gateway=a/b",
            "--gateway",
            "--gateway=c/d",
        ],
        &["inventory", "old", "new", "--bogus"],
        &["pack"],
        &["pack", "bogus"],
        &["pack", "fetch", "extra"],
        &["pack", "verify", "--extra"],
    ];

    for args in cases {
        let out = routediff_bin().args(*args).output().expect("spawn");
        assert_eq!(
            out.status.code(),
            Some(ExitCode::InputOrUsage.code() as i32),
            "expected exit 64 for {args:?}, stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("CLI_USAGE"), "stderr={stderr}");
    }
}

#[test]
fn empty_args_iterator_exits_64_without_panicking() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_cli(std::iter::empty(), &mut out, &mut err);
    assert_eq!(code, ExitCode::InputOrUsage);
    assert!(out.is_empty());
    assert!(String::from_utf8_lossy(&err).contains("CLI_USAGE"));
}

#[cfg(unix)]
#[test]
fn non_utf8_cli_args_exit_64_without_panicking() {
    use std::os::unix::ffi::OsStringExt;

    let bad = OsString::from_vec(vec![0xff, 0xfe]);

    // Subprocess with invalid UTF-8 in command position
    let out = routediff_bin().arg(&bad).output().expect("spawn");
    assert_eq!(out.status.code(), Some(64));
    assert!(String::from_utf8_lossy(&out.stderr).contains("non-UTF-8"));

    // Subprocess with invalid UTF-8 in inventory argument position
    let out2 = routediff_bin()
        .arg("inventory")
        .arg(&bad)
        .arg("new_dir")
        .output()
        .expect("spawn");
    assert_eq!(out2.status.code(), Some(64));
    assert!(String::from_utf8_lossy(&out2.stderr).contains("non-UTF-8"));

    // Non-UTF-8 argv[0] does not panic and still allows --build-info
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_cli(
        [bad, OsString::from("--build-info")],
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(code, ExitCode::Equivalent);
    assert!(stderr.is_empty());
    assert!(String::from_utf8_lossy(&stdout).contains(&expected_mutations_line()));
}
