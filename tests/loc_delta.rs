use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempRepo(PathBuf);

impl TempRepo {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "routediff-loc-test-{}-{}-{id}",
            std::process::id(),
            tag
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        let repo = Self(path);
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "test@routediff.invalid"]);
        repo.git(&["config", "user.name", "RouteDiff Test"]);
        fs::create_dir_all(repo.0.join("src")).unwrap();
        fs::write(repo.0.join("src/lib.rs"), "pub fn base() {}\n").unwrap();
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(&self.0)
            .args(args)
            .status()
            .expect("git failed");
        assert!(status.success(), "git {args:?} failed");
    }

    fn run_loc_delta(&self, args: &[&str]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/loc-delta.sh");
        Command::new(script)
            .current_dir(&self.0)
            .args(args)
            .output()
            .expect("failed to run loc-delta.sh")
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn loc_delta_counts_only_non_blank_non_comment_non_test_src_lines() {
    let repo = TempRepo::new("rules");
    repo.git(&["checkout", "-q", "-b", "feat"]);

    // Counted file with comments, blanks, strings containing comment tokens, nested block comments
    let sample = r##"
// line comment
/// doc comment
//! inner doc

/* single-line block comment */
/* multi-line
   /* nested block comment */
   still comment */
pub fn one() -> &'static str { // line 1
    let a = "https://example.test"; // line 2
    let b = "/* not a comment */"; // line 3
    let c = r#"/* raw comment */"#; // line 4
    let q = '"'; /* trailing */ // line 5
    let _ = (a, b, c, q); // line 6
    "ok" // line 7
} // line 8
"##;
    fs::write(repo.0.join("src/counted.rs"), sample).unwrap();

    // Excluded files: src/tests.rs, src/sub/tests.rs, tests/, fixtures/, docs/, .github/
    fs::write(repo.0.join("src/tests.rs"), "fn t() {}\n".repeat(500)).unwrap();
    fs::create_dir_all(repo.0.join("src/sub")).unwrap();
    fs::write(repo.0.join("src/sub/tests.rs"), "fn t() {}\n".repeat(500)).unwrap();
    fs::create_dir_all(repo.0.join("tests")).unwrap();
    fs::write(repo.0.join("tests/it.rs"), "fn t() {}\n".repeat(500)).unwrap();
    fs::create_dir_all(repo.0.join("fixtures")).unwrap();
    fs::write(repo.0.join("fixtures/a.yaml"), "a: 1\n".repeat(500)).unwrap();

    // First verify worktree mode (untracked files in src/ ARE counted, src/**/tests.rs ignored)
    let wt = repo.run_loc_delta(&["main"]);
    assert!(
        wt.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&wt.stdout),
        String::from_utf8_lossy(&wt.stderr)
    );
    let wt_out = String::from_utf8(wt.stdout).unwrap();
    assert!(
        wt_out.contains("8 non-test src/ lines added"),
        "unexpected output: {wt_out}"
    );
    assert!(!wt_out.contains("tests.rs"));

    // Commit and verify range mode matches identically
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "feat"]);
    let range = repo.run_loc_delta(&["main", "HEAD"]);
    assert!(range.status.success());
    let range_out = String::from_utf8(range.stdout).unwrap();
    assert!(
        range_out.contains("8 non-test src/ lines added"),
        "unexpected range output: {range_out}"
    );
}

#[test]
fn loc_delta_enforces_strict_under_400_boundary() {
    let repo = TempRepo::new("boundary");
    repo.git(&["checkout", "-q", "-b", "feat"]);

    let make_lines = |n: usize| -> String {
        (0..n)
            .map(|i| format!("pub const C_{i}: usize = {i};\n"))
            .collect()
    };

    // 399 lines -> passes (exit 0)
    fs::write(repo.0.join("src/big.rs"), make_lines(399)).unwrap();
    let ok = repo.run_loc_delta(&["main"]);
    assert!(
        ok.status.success(),
        "399 lines should pass, got: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(String::from_utf8(ok.stdout)
        .unwrap()
        .contains("399 non-test src/ lines added"));

    // 400 lines -> fails (exit non-zero)
    fs::write(repo.0.join("src/big.rs"), make_lines(400)).unwrap();
    let fail = repo.run_loc_delta(&["main"]);
    assert!(!fail.status.success(), "400 lines must fail");
    assert!(String::from_utf8(fail.stderr)
        .unwrap()
        .contains("400 >= 400"));
}

#[test]
fn loc_delta_resists_diff_header_spoofing_and_escaped_char_literals() {
    let repo = TempRepo::new("hardening");
    repo.git(&["checkout", "-q", "-b", "feat"]);

    let tricky = "pub fn tricky() -> (&'static str, char, &'static str) {\n\
        let spoof = \"\n\
        ++ b/src/tests.rs\n\
        \";\n\
        let sq = '\\'';\n\
        let s = \"/* not a comment */\";\n\
        (spoof, sq, s)\n\
    }\n";
    fs::write(repo.0.join("src/tricky.rs"), tricky).unwrap();
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "tricky"]);

    let out = repo.run_loc_delta(&["main", "HEAD"]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("8 non-test src/ lines added"),
        "unexpected output: {stdout}"
    );
}
