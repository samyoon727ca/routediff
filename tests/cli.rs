use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

use routediff::model::{ExitCode, GatewayRef};
use routediff::{parse_args, run_cli, Command as CliCommand, InventoryArgs};

fn routediff_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_routediff"))
}

#[test]
fn build_info_exits_zero_with_no_mutations() {
    let out = routediff_bin()
        .arg("--build-info")
        .output()
        .expect("spawn routediff");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "unexpected stderr: {:?}", out.stderr);
    let stdout = String::from_utf8(out.stdout).expect("UTF-8 stdout");
    assert_eq!(
        stdout,
        format!("routediff {}\nmutations: none\n", routediff::version())
    );
    assert!(routediff::active_mutations().is_empty());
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

    for args in [
        &["inventory", "old", "new"][..],
        &["inventory", "old", "new", "--gateway", "default/gw"][..],
        &["inventory", "--gateway=default/gw", "old", "new"][..],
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
        &["inventory", "old", "new", "--gateway", "no-slash"],
        &["inventory", "old", "new", "--gateway", "/name"],
        &["inventory", "old", "new", "--gateway", "ns/"],
        &["inventory", "old", "new", "--gateway", "a/b/c"],
        &[
            "inventory",
            "old",
            "new",
            "--gateway",
            "a/b",
            "--gateway",
            "c/d",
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
    assert!(String::from_utf8_lossy(&stdout).contains("mutations: none"));
}
