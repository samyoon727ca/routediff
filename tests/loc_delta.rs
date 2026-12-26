use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempRepo {
    dir: PathBuf,
}

impl TempRepo {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "routediff-loc-delta-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp repo dir");
        let repo = Self { dir };
        repo.git(&["init", "-b", "main"]);
        repo.git(&["config", "user.name", "RouteDiff Test"]);
        repo.git(&["config", "user.email", "test@routediff.invalid"]);
        repo.write_file("README.md", "# test\n");
        repo.git(&["add", "README.md"]);
        repo.git(&["commit", "-m", "initial"]);
        repo
    }

    fn path(&self) -> &Path {
        &self.dir
    }

    fn write_file(&self, rel: &str, content: &str) {
        let full = self.dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content).expect("write file");
    }

    fn git(&self, args: &[&str]) -> Output {
        let out = Command::new("git")
            .current_dir(&self.dir)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn script_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/loc-delta.sh")
}

fn run_script(cwd: &Path, args: &[&str]) -> Output {
    Command::new("bash")
        .current_dir(cwd)
        .arg(script_path())
        .args(args)
        .output()
        .expect("run loc-delta.sh")
}

fn run_script_stdin(args: &[&str], input: &str) -> Output {
    let mut child = Command::new("bash")
        .arg(script_path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn loc-delta.sh");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait")
}

#[test]
fn diff_noprefix_true_regression_test() {
    let repo = TempRepo::new("noprefix");
    // Enable hostile user git diff configs that break naive diff parsers
    repo.git(&["config", "diff.noprefix", "true"]);
    repo.git(&["config", "diff.mnemonicPrefix", "true"]);
    repo.git(&["config", "color.diff", "always"]);
    repo.git(&["config", "diff.relative", "true"]);

    repo.git(&["checkout", "-b", "feature"]);
    repo.write_file("src/lib.rs", "pub fn a() -> i32 {\n    1\n}\n");
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "add lib"]);

    // Confirm raw git diff in this repo actually omits a/ and b/ prefixes
    let raw_diff = repo.git(&["diff", "--no-color", "main", "HEAD"]);
    let raw_text = String::from_utf8_lossy(&raw_diff.stdout);
    assert!(
        raw_text.contains("diff --git src/lib.rs src/lib.rs")
            || raw_text.contains("+++ src/lib.rs"),
        "expected diff.noprefix=true to drop prefixes in raw git diff, got:\n{raw_text}"
    );

    // Also set a broken external diff tool to verify --no-ext-diff is enforced
    repo.git(&["config", "diff.external", "false"]);

    // Committed diff succeeds and counts exact 3 lines
    let out = run_script(repo.path(), &["main", "HEAD"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("src/lib.rs: 3"), "stdout={stdout}");
    assert!(
        stdout.contains("3 non-test src/ lines added"),
        "stdout={stdout}"
    );

    // Also verify untracked files under src/ are counted properly even with diff.noprefix=true
    repo.write_file("src/extra.rs", "pub fn b() {}\npub fn c() {}\n");
    let out_untracked = run_script(repo.path(), &["main"]);
    assert!(
        out_untracked.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_untracked.stderr)
    );
    let stdout_u = String::from_utf8_lossy(&out_untracked.stdout);
    assert!(
        stdout_u.contains("5 non-test src/ lines added"),
        "stdout={stdout_u}"
    );

    // Verify >= 400 still fails closed even under diff.noprefix=true
    let big: String = (0..400)
        .map(|i| format!("pub const C{i}: usize = {i};\n"))
        .collect();
    repo.write_file("src/extra.rs", &big);
    let out_fail = run_script(repo.path(), &["main"]);
    assert_eq!(out_fail.status.code(), Some(1));
    let stderr_fail = String::from_utf8_lossy(&out_fail.stderr);
    assert!(stderr_fail.contains("FAIL"), "stderr={stderr_fail}");
    assert!(stderr_fail.contains("403"), "stderr={stderr_fail}");
}

#[test]
fn exclusions_blank_comments_and_tests_rs() {
    let repo = TempRepo::new("exclusions");

    // 7 actual code lines in src/lib.rs; blanks, //, ///, //!, /* ... */, nested block comments excluded
    repo.write_file(
        "src/lib.rs",
        concat!(
            "//! module doc comment\n",
            "\n",
            "   \t  \n",
            "// single line comment\n",
            "/// item doc comment\n",
            "/* single-line block comment */\n",
            "/* multi-line\n",
            "   /* nested block comment */\n",
            "   still comment */\n",
            "pub fn f() {\n",                       // 1
            "    let a = 1; // trailing comment\n", // 2
            "    /* leading */ let b = 2;\n",       // 3
            "    let s = \"// /* not comment\";\n", // 4
            "    let q = '\"'; /* inline */\n",     // 5
            "    let _ = (a, b, s, q);\n",          // 6
            "}\n",                                  // 7
        ),
    );
    // Excluded by src/**/tests.rs
    repo.write_file("src/tests.rs", "fn t1() {}\nfn t2() {}\n");
    repo.write_file("src/model/tests.rs", "fn t3() {}\nfn t4() {}\n");
    repo.write_file("src/a/b/tests.rs", "fn t5() {}\n");
    // NOT excluded (not named tests.rs)
    repo.write_file("src/testing.rs", "pub const X: u8 = 1;\n"); // 8
                                                                 // Excluded outside src/
    repo.write_file("tests/integration.rs", "fn it() {}\n");
    repo.write_file("fixtures/demo/old/a.yaml", "kind: Ingress\n");
    repo.write_file("docs/guide.md", "documentation\n");
    repo.write_file(".github/workflows/ci.yml", "name: CI\n");

    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "mixed files"]);

    let out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("src/lib.rs: 7"), "stdout={stdout}");
    assert!(stdout.contains("src/testing.rs: 1"), "stdout={stdout}");
    assert!(
        stdout.contains("8 non-test src/ lines added"),
        "stdout={stdout}"
    );
    assert!(!stdout.contains("tests.rs"), "stdout={stdout}");
}

#[test]
fn threshold_boundary_399_passes_and_400_fails() {
    let repo = TempRepo::new("threshold");

    let mut content: String = (0..399)
        .map(|i| format!("pub const K{i}: usize = {i};\n"))
        .collect();
    // Add many blank/comment lines that must not push over 399
    for i in 0..100 {
        content.push_str(&format!("\n// comment {i}\n"));
    }
    repo.write_file("src/big.rs", &content);
    // Add 500 lines in excluded paths
    let excluded: String = (0..500).map(|i| format!("fn test_{i}() {{}}\n")).collect();
    repo.write_file("src/big/tests.rs", &excluded);
    repo.write_file("tests/it.rs", &excluded);
    repo.write_file("fixtures/big.yaml", &excluded);

    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "399 lines"]);

    let ok = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(ok.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("399 non-test src/ lines added"));

    // Add 1 more code line -> 400 -> must fail!
    content.push_str("pub const K399: usize = 399;\n");
    repo.write_file("src/big.rs", &content);
    repo.git(&["add", "src/big.rs"]);
    repo.git(&["commit", "-m", "400 lines"]);

    let fail = run_script(repo.path(), &["HEAD~2", "HEAD"]);
    assert_eq!(fail.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&fail.stderr).contains("400 non-test src/ lines added"));
}

#[test]
fn fail_closed_on_malformed_diff_headers_and_git_failures() {
    let malformed_diffs = [
        // noprefix leaked into diff --git
        "diff --git src/lib.rs src/lib.rs\n--- src/lib.rs\n+++ src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n",
        // mnemonicPrefix leaked
        "diff --git i/src/lib.rs w/src/lib.rs\n--- i/src/lib.rs\n+++ w/src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n",
        // missing a/ prefix on ---
        "diff --git a/src/lib.rs b/src/lib.rs\n--- src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n",
        // missing b/ prefix on +++
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n",
        // missing +++ header after ---
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n",
        // missing hunk header
        "diff --git a/src/lib.rs b/src/lib.rs\n--- /dev/null\n+++ b/src/lib.rs\n+fn a() {}\n",
        // malformed hunk header
        "diff --git a/src/lib.rs b/src/lib.rs\n--- /dev/null\n+++ b/src/lib.rs\n@@ bad @@\n+fn a() {}\n",
        // truncated hunk (expects 2 added lines, only 1 present)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- /dev/null\n+++ b/src/lib.rs\n@@ -0,0 +1,2 @@\n+fn a() {}\n",
        // hunk overflow (expects 1 added line, 2 present)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- /dev/null\n+++ b/src/lib.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n+fn b() {}\n",
        // garbage outside diff
        "not a git diff\n",
        // unexpected extended header
        "diff --git a/src/lib.rs b/src/lib.rs\nweird header line\n",
        // binary file added under counted src/
        "diff --git a/src/blob.bin b/src/blob.bin\nnew file mode 100644\nindex 0000000..1234567\nBinary files /dev/null and b/src/blob.bin differ\n",
    ];

    for (idx, bad) in malformed_diffs.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "case {idx} must fail closed with exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Binary file outside src/ (e.g., fixtures/) is allowed
    let bin_fixture = "diff --git a/fixtures/data.bin b/fixtures/data.bin\nnew file mode 100644\nindex 0000000..1234567\nBinary files /dev/null and b/fixtures/data.bin differ\n";
    let ok_bin = run_script_stdin(&["--stdin"], bin_fixture);
    assert_eq!(
        ok_bin.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&ok_bin.stderr)
    );

    // Git error (nonexistent revision) must fail closed
    let repo = TempRepo::new("giterr");
    let bad_rev = run_script(repo.path(), &["no-such-revision", "HEAD"]);
    assert!(!bad_rev.status.success());

    // Invalid --limit must fail closed
    let bad_limit = run_script_stdin(&["--limit", "0", "--stdin"], "");
    assert_eq!(bad_limit.status.code(), Some(2));
}
