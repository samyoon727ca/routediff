use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const GIT_ISOLATION_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_SUPER_PREFIX",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_GRAFT_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_SHALLOW_FILE",
    "GIT_QUARANTINE_PATH",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

fn clear_git_repo_env(cmd: &mut Command) {
    for var in GIT_ISOLATION_ENV_VARS {
        cmd.env_remove(var);
    }
    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str() {
            if name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_") {
                cmd.env_remove(&key);
            }
        }
    }
    // Isolate test Git commands from host global and system configs by default while
    // allowing individual tests to override GIT_CONFIG_GLOBAL / GIT_CONFIG_SYSTEM.
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env("GIT_CONFIG_SYSTEM", "/dev/null");
}

struct TempRepo {
    dir: PathBuf,
}

impl TempRepo {
    fn new(label: &str) -> Self {
        Self::new_with_init(label, &["init", "--object-format=sha1", "-b", "main"])
    }

    fn new_sha256(label: &str) -> Self {
        Self::new_with_init(label, &["init", "--object-format=sha256", "-b", "main"])
    }

    fn new_with_init(label: &str, init_args: &[&str]) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "routediff-loc-delta-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp repo dir");
        let repo = Self { dir };
        repo.git(init_args);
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
        let mut cmd = Command::new("git");
        clear_git_repo_env(&mut cmd);
        let out = cmd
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
    run_script_with_env(cwd, args, &[])
}

fn run_script_with_env(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new("bash");
    clear_git_repo_env(&mut cmd);
    cmd.current_dir(cwd).arg(script_path()).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("run loc-delta.sh")
}

fn run_script_stdin_in(cwd: Option<&Path>, args: &[&str], input: &str) -> Output {
    run_script_stdin_in_with_env(cwd, args, input, &[])
}

fn run_script_stdin_in_with_env(
    cwd: Option<&Path>,
    args: &[&str],
    input: &str,
    envs: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new("bash");
    clear_git_repo_env(&mut cmd);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd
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

fn run_script_stdin(args: &[&str], input: &str) -> Output {
    let tmp = std::env::temp_dir();
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = tmp.join(format!(
        "routediff-loc-delta-nongit-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create non-git temp dir");
    let mut cmd = Command::new("bash");
    clear_git_repo_env(&mut cmd);
    cmd.current_dir(&dir)
        .env("GIT_CEILING_DIRECTORIES", &tmp)
        .arg(script_path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn loc-delta.sh");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait");
    let _ = fs::remove_dir_all(&dir);
    out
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

#[test]
fn raw_strings_and_rust_lexical_constructs_regression() {
    // Reviewer's exact 400-line raw-string probe: r#""/*"# followed by 399 constants.
    let mut raw_400 = String::from("pub const S: &str = r#\"\"/*\"#;\n");
    for i in 0..399 {
        raw_400.push_str(&format!("pub const C{i}: usize = {i};\n"));
    }

    let repo = TempRepo::new("raw-string-400");
    repo.write_file("src/raw.rs", &raw_400);
    repo.git(&["add", "src/raw.rs"]);
    repo.git(&["commit", "-m", "400 lines starting with raw string"]);

    let git_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        git_out.status.code(),
        Some(1),
        "400-line raw-string file must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&git_out.stdout),
        String::from_utf8_lossy(&git_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&git_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&git_out.stderr)
    );

    // Same 400-line probe via --stdin must also fail with 400 lines.
    let mut stdin_diff = String::from(
        "diff --git a/src/raw.rs b/src/raw.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/raw.rs\n@@ -0,0 +1,400 @@\n",
    );
    for line in raw_400.lines() {
        stdin_diff.push('+');
        stdin_diff.push_str(line);
        stdin_diff.push('\n');
    }
    let stdin_out = run_script_stdin(&["--stdin"], &stdin_diff);
    assert_eq!(
        stdin_out.status.code(),
        Some(1),
        "stdin raw-string 400-line probe must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_out.stdout),
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );

    // Additional Rust lexical constructs: 0-hash raw, multi-hash raw, br#, cr#,
    // multiline raw & normal strings, raw identifiers, lifetimes, char/byte literals, /*/.
    let lex_repo = TempRepo::new("rust-lexer-edge");
    lex_repo.write_file(
        "src/lex.rs",
        concat!(
            "pub const R0: &str = r\"/*\";\n",                            // 1
            "pub const R2: &str = r##\"\"# \"/*\" \"##;\n",               // 2
            "pub const BR: &[u8] = br#\"/*\"#;\n",                        // 3
            "pub const CR: &std::ffi::CStr = cr##\"\"/*\"##;\n",          // 4
            "pub const ML: &str = r#\"\n",                                // 5
            "/* inside multiline raw string\n",                           // 6
            "\n",                                                         // blank inside raw -> 0
            "// also inside raw string\n",                                // 7
            "\"#;\n",                                                     // 8
            "pub const NL: &str = \"hello \\\n",                          // 9
            "/* inside multiline normal string\n",                        // 10
            "\";\n",                                                      // 11
            "pub fn f<'a, 'de>(x: &'a str, _y: &'de str) -> &'a str {\n", // 12
            "    let r#type = '\"';\n",                                   // 13
            "    let bq = b'\"';\n",                                      // 14
            "    let esc = '\\\"';\n",                                    // 15
            "    let u = '\\u{22}';\n",                                   // 16
            "    let _ = (r#type, bq, esc, u);\n",                        // 17
            "    /*/\n", // unclosed block comment -> 0
            "    still inside block comment /* nested */\n", // 0
            "    */ x\n", // 18 (code after */)
            "}\n",       // 19
        ),
    );
    lex_repo.git(&["add", "src/lex.rs"]);
    lex_repo.git(&["commit", "-m", "lexical edge cases"]);

    let lex_out = run_script(lex_repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        lex_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&lex_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&lex_out.stdout);
    assert!(
        stdout.contains("19 non-test src/ lines added"),
        "expected 19 code lines, got stdout={stdout}"
    );
}

#[test]
fn comments_crossing_hunk_boundaries_and_existing_block_comments() {
    // 1. Reviewer's exact two-hunk block-comment probe: opener before unchanged line,
    // 398 comment body lines + closing delimiter after unchanged line -> 0 code lines.
    let repo = TempRepo::new("hunk-comment");
    repo.write_file("src/lib.rs", "pub fn existing() {}\n");
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "base"]);

    let mut wrapped = String::from("/*\npub fn existing() {}\n");
    for i in 0..398 {
        wrapped.push_str(&format!("comment body line {i}\n"));
    }
    wrapped.push_str("*/\n");
    repo.write_file("src/lib.rs", &wrapped);
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "wrap existing line in block comment"]);

    let out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "comment crossing hunk boundaries must pass; stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );

    // Zero-context two-hunk diff omits destination line 2:
    // - Outside the repository (blob unavailable), --stdin must fail closed (exit 2).
    // - Inside the repository (destination blob available), --stdin resolves and verifies
    //   the blob and counts 0 code lines.
    // - With context including line 2 (-U1), --stdin succeeds outside the repository too.
    let raw = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let raw_str = String::from_utf8_lossy(&raw.stdout);
    let stdin_outside = run_script_stdin(&["--stdin"], &raw_str);
    assert_eq!(
        stdin_outside.status.code(),
        Some(2),
        "partial --stdin diff omitting line 2 without blob must fail closed; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_outside.stdout),
        String::from_utf8_lossy(&stdin_outside.stderr)
    );
    let stdin_inside = run_script_stdin_in(Some(repo.path()), &["--stdin"], &raw_str);
    assert_eq!(
        stdin_inside.status.code(),
        Some(0),
        "repo-backed --stdin two-hunk block comment must pass; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_inside.stdout),
        String::from_utf8_lossy(&stdin_inside.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_inside.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&stdin_inside.stdout)
    );
    let full_ctx = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=1",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let stdin_ctx = run_script_stdin(&["--stdin"], &String::from_utf8_lossy(&full_ctx.stdout));
    assert_eq!(
        stdin_ctx.status.code(),
        Some(0),
        "full-context --stdin two-hunk block comment must pass; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_ctx.stdout),
        String::from_utf8_lossy(&stdin_ctx.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_ctx.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&stdin_ctx.stdout)
    );

    // 2. Additions inserted deep inside an existing block comment (far from /* and */).
    let mut existing_block = String::from("/*\n");
    for i in 0..20 {
        existing_block.push_str(&format!("existing comment {i}\n"));
    }
    let split_idx = existing_block.len();
    for i in 20..40 {
        existing_block.push_str(&format!("existing comment {i}\n"));
    }
    existing_block.push_str("*/\npub fn kept() {}\n");
    repo.write_file("src/existing_comment.rs", &existing_block);
    repo.git(&["add", "src/existing_comment.rs"]);
    repo.git(&["commit", "-m", "add existing block comment"]);

    let mut inserted = existing_block[..split_idx].to_string();
    for i in 0..400 {
        inserted.push_str(&format!("added comment body {i}\n"));
    }
    inserted.push_str(&existing_block[split_idx..]);
    repo.write_file("src/existing_comment.rs", &inserted);

    // Working-tree check before committing
    let wt_out = run_script(repo.path(), &["HEAD"]);
    assert_eq!(
        wt_out.status.code(),
        Some(0),
        "working-tree additions inside existing block comment must pass; stderr={}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&wt_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&wt_out.stdout)
    );

    // Committed check
    repo.git(&["add", "src/existing_comment.rs"]);
    repo.git(&["commit", "-m", "add lines inside existing block comment"]);
    let rev_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        rev_out.status.code(),
        Some(0),
        "committed additions inside existing block comment must pass; stderr={}",
        String::from_utf8_lossy(&rev_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rev_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&rev_out.stdout)
    );

    // 3. Opposite check: additions deep inside an existing multiline raw string ARE code,
    // even if those lines look like `//` or `/*` comments.
    let mut existing_raw = String::from("pub const DOC: &str = r#\"\n");
    for i in 0..20 {
        existing_raw.push_str(&format!("header {i}\n"));
    }
    let raw_split = existing_raw.len();
    for i in 20..40 {
        existing_raw.push_str(&format!("footer {i}\n"));
    }
    existing_raw.push_str("\"#;\n");
    repo.write_file("src/existing_raw.rs", &existing_raw);
    repo.git(&["add", "src/existing_raw.rs"]);
    repo.git(&["commit", "-m", "add existing multiline raw string"]);

    let mut raw_inserted = existing_raw[..raw_split].to_string();
    for i in 0..400 {
        raw_inserted.push_str(&format!("// not a comment {i}\n"));
    }
    raw_inserted.push_str(&existing_raw[raw_split..]);
    repo.write_file("src/existing_raw.rs", &raw_inserted);
    repo.git(&["add", "src/existing_raw.rs"]);
    repo.git(&["commit", "-m", "add 400 lines inside raw string"]);

    let raw_fail = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        raw_fail.status.code(),
        Some(1),
        "additions inside multiline raw string must be counted; stdout={}, stderr={}",
        String::from_utf8_lossy(&raw_fail.stdout),
        String::from_utf8_lossy(&raw_fail.stderr)
    );
    assert!(
        String::from_utf8_lossy(&raw_fail.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&raw_fail.stderr)
    );

    // 4. --stdin with unified context (-U3) where context line opens `/*` before added line.
    let ctx_diff = concat!(
        "diff --git a/src/ctx.rs b/src/ctx.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/src/ctx.rs\n",
        "+++ b/src/ctx.rs\n",
        "@@ -1,3 +1,4 @@\n",
        " /*\n",
        "+pub fn actually_a_comment() {}\n",
        " existing comment\n",
        " */\n",
    );
    let ctx_out = run_script_stdin(&["--stdin"], ctx_diff);
    assert_eq!(
        ctx_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&ctx_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ctx_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ctx_out.stdout)
    );
}

#[test]
fn rejects_truncated_headers_and_allows_complete_metadata_only_records() {
    let truncated_cases = [
        // Bare diff --git at EOF
        "diff --git a/src/lib.rs b/src/lib.rs\n",
        // diff --git + index at EOF (no patch)
        "diff --git a/src/lib.rs b/src/lib.rs\nindex 1234567..89abcde 100644\n",
        // Bare diff --git followed by another valid file record
        "diff --git a/src/a.rs b/src/a.rs\ndiff --git a/src/b.rs b/src/b.rs\n--- /dev/null\n+++ b/src/b.rs\n@@ -0,0 +1,1 @@\n+fn b() {}\n",
        // diff --git + index followed by another valid file record
        "diff --git a/src/a.rs b/src/a.rs\nindex 1234567..89abcde 100644\ndiff --git a/src/b.rs b/src/b.rs\n--- /dev/null\n+++ b/src/b.rs\n@@ -0,0 +1,1 @@\n+fn b() {}\n",
        // new file mode without index or patch
        "diff --git a/src/new.rs b/src/new.rs\nnew file mode 100644\n",
        // new file mode with non-empty blob hash and no patch
        "diff --git a/src/new.rs b/src/new.rs\nnew file mode 100644\nindex 0000000..1234567\n",
        // deleted file mode without index or patch
        "diff --git a/src/del.rs b/src/del.rs\ndeleted file mode 100644\n",
        // deleted file mode with non-empty blob hash and no patch
        "diff --git a/src/del.rs b/src/del.rs\ndeleted file mode 100644\nindex 1234567..0000000\n",
        // old mode without new mode
        "diff --git a/src/lib.rs b/src/lib.rs\nold mode 100644\n",
        // identical old mode and new mode
        "diff --git a/src/lib.rs b/src/lib.rs\nold mode 100644\nnew mode 100644\n",
        // mode change + index without patch
        "diff --git a/src/lib.rs b/src/lib.rs\nold mode 100644\nnew mode 100755\nindex 1234567..89abcde\n",
        // rename missing rename to
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 100%\nrename from src/a.rs\n",
        // non-100% rename without patch
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 80%\nrename from src/a.rs\nrename to src/b.rs\n",
        // dissimilarity index without patch
        "diff --git a/src/lib.rs b/src/lib.rs\nold mode 100644\nnew mode 100755\ndissimilarity index 50%\n",
    ];

    for (idx, bad) in truncated_cases.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "truncated case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Complete metadata-only records must still be accepted with 0 lines.
    let valid_metadata = concat!(
        "diff --git a/src/chmod.rs b/src/chmod.rs\n",
        "old mode 100644\n",
        "new mode 100755\n",
        "diff --git a/src/empty_new.rs b/src/empty_new.rs\n",
        "new file mode 100644\n",
        "index 0000000..e69de29\n",
        "diff --git a/src/empty_del.rs b/src/empty_del.rs\n",
        "deleted file mode 100644\n",
        "index e69de29..0000000\n",
        "diff --git a/src/a.rs b/src/b.rs\n",
        "similarity index 100%\n",
        "rename from src/a.rs\n",
        "rename to src/b.rs\n",
    );
    let ok = run_script_stdin(&["--stdin"], valid_metadata);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "valid metadata-only diff must pass; stderr={}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ok.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ok.stdout)
    );
}

#[test]
fn rejects_contradictory_paths_between_diff_header_and_body() {
    let contradictory_cases = [
        // Reviewer's exact probe: diff --git names b/src/lib.rs, +++ names b/docs/lib.rs
        "diff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/src/lib.rs\n+++ b/docs/lib.rs\n@@ -1,0 +2,1 @@\n+pub fn hidden() {}\n",
        // Contradictory --- source path
        "diff --git a/src/lib.rs b/src/lib.rs\nindex 1111111..2222222 100644\n--- a/docs/lib.rs\n+++ b/src/lib.rs\n@@ -1,0 +2,1 @@\n+pub fn x() {}\n",
        // Creation with mismatched +++ path
        "diff --git a/src/lib.rs b/src/lib.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/docs/lib.rs\n@@ -0,0 +1,1 @@\n+pub fn hidden() {}\n",
        // Differing diff --git paths without rename/copy headers
        "diff --git a/src/a.rs b/src/b.rs\n--- a/src/a.rs\n+++ b/src/b.rs\n@@ -1,0 +2,1 @@\n+pub fn x() {}\n",
        // rename from contradicts diff --git source
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 100%\nrename from src/other.rs\nrename to src/b.rs\n",
        // rename to contradicts diff --git destination
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 100%\nrename from src/a.rs\nrename to src/other.rs\n",
        // new file mode with non-/dev/null ---
        "diff --git a/src/lib.rs b/src/lib.rs\nnew file mode 100644\nindex 0000000..1234567\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // deleted file mode with non-/dev/null +++
        "diff --git a/src/lib.rs b/src/lib.rs\ndeleted file mode 100644\nindex 1234567..0000000\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +0,0 @@\n-pub fn x() {}\n",
        // Binary header destination contradicts diff --git
        "diff --git a/src/blob.bin b/src/blob.bin\nnew file mode 100644\nindex 0000000..1234567\nBinary files /dev/null and b/fixtures/blob.bin differ\n",
    ];

    for (idx, bad) in contradictory_cases.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "contradictory case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Legitimate creation, deletion, and counted-to-counted rename with edit pass accurately.
    let valid_patch = concat!(
        "diff --git a/src/created.rs b/src/created.rs\n",
        "new file mode 100644\n",
        "index 0000000..1234567\n",
        "--- /dev/null\n",
        "+++ b/src/created.rs\n",
        "@@ -0,0 +1,1 @@\n",
        "+pub fn created() {}\n",
        "diff --git a/src/removed.rs b/src/removed.rs\n",
        "deleted file mode 100644\n",
        "index 1234567..0000000\n",
        "--- a/src/removed.rs\n",
        "+++ /dev/null\n",
        "@@ -1,1 +0,0 @@\n",
        "-pub fn removed() {}\n",
        "diff --git a/src/old_mod.rs b/src/new_mod.rs\n",
        "similarity index 75%\n",
        "rename from src/old_mod.rs\n",
        "rename to src/new_mod.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/src/old_mod.rs\n",
        "+++ b/src/new_mod.rs\n",
        "@@ -1,1 +1,2 @@\n",
        " pub fn kept() {}\n",
        "+pub fn extra() {}\n",
    );
    let ok = run_script_stdin(&["--stdin"], valid_patch);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "valid creation/deletion/rename patch must pass; stderr={}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ok.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ok.stdout)
    );
}

#[test]
fn excluded_to_production_rename_and_copy_counted_as_additions() {
    let lines_400: String = (0..400)
        .map(|i| format!("pub const R{i}: usize = {i};\n"))
        .collect();

    let repo = TempRepo::new("excluded-rename");
    // Enable aggressive copy/rename detection to prove the script neutralizes it.
    repo.git(&["config", "diff.renames", "copies"]);

    repo.write_file("src/old/tests.rs", &lines_400);
    repo.write_file("src/tests.rs", &lines_400);
    repo.write_file("tests/helper.rs", &lines_400);
    repo.write_file("src/existing.rs", &lines_400);
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "seed excluded and counted files"]);

    // 1. 100% rename from src/old/tests.rs into src/new.rs must be counted as 400 additions.
    repo.git(&["mv", "src/old/tests.rs", "src/new.rs"]);
    let staged_out = run_script(repo.path(), &["HEAD"]);
    assert_eq!(
        staged_out.status.code(),
        Some(1),
        "staged excluded->production rename must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&staged_out.stdout),
        String::from_utf8_lossy(&staged_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&staged_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&staged_out.stderr)
    );

    repo.git(&["commit", "-m", "move src/old/tests.rs to src/new.rs"]);
    let committed_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        committed_out.status.code(),
        Some(1),
        "committed excluded->production rename must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&committed_out.stdout),
        String::from_utf8_lossy(&committed_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&committed_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&committed_out.stderr)
    );

    // 2. Rename from src/tests.rs into counted src/ must also count all 400 lines.
    repo.git(&["mv", "src/tests.rs", "src/from_root_tests.rs"]);
    repo.git(&["commit", "-m", "move src/tests.rs"]);
    let root_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(root_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&root_out.stderr).contains("400 non-test src/ lines added"));

    // 3. Rename from tests/helper.rs (outside src/) into counted src/ must count all 400 lines.
    repo.git(&["mv", "tests/helper.rs", "src/from_tests_dir.rs"]);
    repo.git(&["commit", "-m", "move tests/helper.rs"]);
    let ext_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(ext_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&ext_out.stderr).contains("400 non-test src/ lines added"));

    // 4. Copying an existing counted file into a new counted file under diff.renames=copies
    // must still count all 400 newly duplicated lines.
    repo.write_file("src/copied.rs", &lines_400);
    repo.git(&["add", "src/copied.rs"]);
    repo.git(&["commit", "-m", "copy existing counted file"]);
    let copy_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(copy_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&copy_out.stderr).contains("400 non-test src/ lines added"));

    // 5. Pure rename between two counted paths (src/existing.rs -> src/renamed.rs) adds 0 lines.
    repo.git(&["mv", "src/existing.rs", "src/renamed.rs"]);
    repo.git(&["commit", "-m", "rename counted file"]);
    let ren_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        ren_out.status.code(),
        Some(0),
        "counted->counted 100% rename should add 0 lines; stderr={}",
        String::from_utf8_lossy(&ren_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ren_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ren_out.stdout)
    );

    // 6. On --stdin, excluded->counted rename and copy into counted path must fail closed (exit 2).
    for sneaky in [
        "diff --git a/src/old/tests.rs b/src/new.rs\nsimilarity index 100%\nrename from src/old/tests.rs\nrename to src/new.rs\n",
        "diff --git a/tests/helper.rs b/src/helper.rs\nsimilarity index 100%\nrename from tests/helper.rs\nrename to src/helper.rs\n",
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 100%\ncopy from src/a.rs\ncopy to src/b.rs\n",
    ] {
        let out = run_script_stdin(&["--stdin"], sneaky);
        assert_eq!(
            out.status.code(),
            Some(2),
            "sneaky stdin rename/copy must fail closed; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn git_pathspec_env_vars_cannot_disable_gate() {
    let repo = TempRepo::new("pathspec-env");
    let big: String = (0..400)
        .map(|i| format!("pub const P{i}: usize = {i};\n"))
        .collect();
    repo.write_file("src/over.rs", &big);

    // Untracked check under GIT_LITERAL_PATHSPECS=1 must still reject 400 lines.
    let untracked_fail =
        run_script_with_env(repo.path(), &["HEAD"], &[("GIT_LITERAL_PATHSPECS", "1")]);
    assert_eq!(
        untracked_fail.status.code(),
        Some(1),
        "untracked 400 lines must fail under GIT_LITERAL_PATHSPECS=1; stdout={}, stderr={}",
        String::from_utf8_lossy(&untracked_fail.stdout),
        String::from_utf8_lossy(&untracked_fail.stderr)
    );
    assert!(
        String::from_utf8_lossy(&untracked_fail.stderr).contains("400 non-test src/ lines added")
    );

    repo.git(&["add", "src/over.rs"]);
    repo.git(&["commit", "-m", "add 400 lines"]);

    for (k, v) in [
        ("GIT_LITERAL_PATHSPECS", "1"),
        ("GIT_NOGLOB_PATHSPECS", "1"),
        ("GIT_GLOB_PATHSPECS", "1"),
        ("GIT_ICASE_PATHSPECS", "1"),
        ("GIT_EXTERNAL_DIFF", "false"),
        ("GIT_DIFF_OPTS", "-U5"),
    ] {
        let out = run_script_with_env(repo.path(), &["HEAD~1", "HEAD"], &[(k, v)]);
        assert_eq!(
            out.status.code(),
            Some(1),
            "400 lines must fail under {k}={v}; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("400 non-test src/ lines added"),
            "env {k}={v} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn directory_named_tests_rs_is_not_excluded() {
    let repo = TempRepo::new("tests-rs-dir");
    repo.write_file(
        "src/tests.rs/production.rs",
        "pub fn a() {}\npub fn b() {}\n",
    );
    repo.write_file("src/nested/tests.rs/production.rs", "pub fn c() {}\n");
    // Files actually named tests.rs remain excluded (even inside a tests.rs/ dir).
    repo.write_file("src/tests.rs/tests.rs", "fn unit_a() {}\n");
    repo.write_file("src/other/tests.rs", "fn unit_b() {}\n");

    // Untracked working tree check must count all 3 production lines.
    let wt_out = run_script(repo.path(), &["HEAD"]);
    assert_eq!(
        wt_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    let wt_stdout = String::from_utf8_lossy(&wt_out.stdout);
    assert!(
        wt_stdout.contains("src/tests.rs/production.rs: 2"),
        "stdout={wt_stdout}"
    );
    assert!(
        wt_stdout.contains("src/nested/tests.rs/production.rs: 1"),
        "stdout={wt_stdout}"
    );
    assert!(
        wt_stdout.contains("3 non-test src/ lines added"),
        "stdout={wt_stdout}"
    );

    // Committed check must also count all 3 production lines.
    repo.git(&["add", "."]);
    repo.git(&[
        "commit",
        "-m",
        "production files inside tests.rs directories",
    ]);
    let rev_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        rev_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&rev_out.stderr)
    );
    let rev_stdout = String::from_utf8_lossy(&rev_out.stdout);
    assert!(
        rev_stdout.contains("3 non-test src/ lines added"),
        "stdout={rev_stdout}"
    );

    // 400 lines inside src/tests.rs/production.rs must fail the cap.
    let big: String = (0..400)
        .map(|i| format!("pub const T{i}: usize = {i};\n"))
        .collect();
    repo.write_file("src/tests.rs/production.rs", &big);
    repo.git(&["add", "src/tests.rs/production.rs"]);
    repo.git(&["commit", "-m", "400 lines inside tests.rs dir"]);
    let over = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        over.status.code(),
        Some(1),
        "400 lines inside src/tests.rs/production.rs must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&over.stdout),
        String::from_utf8_lossy(&over.stderr)
    );
    assert!(String::from_utf8_lossy(&over.stderr).contains("400 non-test src/ lines added"));
}

#[test]
fn short_core_abbrev_handles_new_deleted_and_empty_files() {
    let repo = TempRepo::new("core-abbrev-5");
    repo.git(&["config", "core.abbrev", "5"]);

    repo.write_file("src/del.rs", "pub fn doomed() {}\n");
    repo.write_file("src/empty_del.rs", "");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "seed files to delete"]);

    // Delete both non-empty and empty files in one commit.
    fs::remove_file(repo.path().join("src/del.rs")).expect("remove del.rs");
    fs::remove_file(repo.path().join("src/empty_del.rs")).expect("remove empty_del.rs");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-m", "delete non-empty and empty files"]);
    let del_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        del_out.status.code(),
        Some(0),
        "deleting files under core.abbrev=5 must pass; stdout={}, stderr={}",
        String::from_utf8_lossy(&del_out.stdout),
        String::from_utf8_lossy(&del_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&del_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&del_out.stdout)
    );

    // Create both non-empty and empty files in the next commit.
    repo.write_file("src/new.rs", "pub fn one() {}\npub fn two() {}\n");
    repo.write_file("src/empty_new.rs", "");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "create non-empty and empty files"]);
    let new_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        new_out.status.code(),
        Some(0),
        "creating files under core.abbrev=5 must pass; stdout={}, stderr={}",
        String::from_utf8_lossy(&new_out.stdout),
        String::from_utf8_lossy(&new_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&new_out.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&new_out.stdout)
    );

    // Untracked empty and non-empty files under core.abbrev=5 also work.
    repo.write_file("src/untracked_empty.rs", "");
    repo.write_file("src/untracked_new.rs", "pub fn three() {}\n");
    let wt_out = run_script(repo.path(), &["HEAD"]);
    assert_eq!(
        wt_out.status.code(),
        Some(0),
        "untracked files under core.abbrev=5 must pass; stderr={}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&wt_out.stdout).contains("1 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&wt_out.stdout)
    );

    // Stdin diffs with 5-char abbreviated hashes also succeed.
    let short_stdin = concat!(
        "diff --git a/src/empty_new.rs b/src/empty_new.rs\n",
        "new file mode 100644\n",
        "index 00000..e69de\n",
        "diff --git a/src/empty_del.rs b/src/empty_del.rs\n",
        "deleted file mode 100644\n",
        "index e69de..00000\n",
        "diff --git a/src/new.rs b/src/new.rs\n",
        "new file mode 100644\n",
        "index 00000..f5702\n",
        "--- /dev/null\n",
        "+++ b/src/new.rs\n",
        "@@ -0,0 +1,1 @@\n",
        "+pub fn ok() {}\n",
        "diff --git a/src/del.rs b/src/del.rs\n",
        "deleted file mode 100644\n",
        "index f5702..00000\n",
        "--- a/src/del.rs\n",
        "+++ /dev/null\n",
        "@@ -1,1 +0,0 @@\n",
        "-pub fn bye() {}\n",
    );
    let stdin_out = run_script_stdin(&["--stdin"], short_stdin);
    assert_eq!(
        stdin_out.status.code(),
        Some(0),
        "stdin with core.abbrev=5 hashes must pass; stderr={}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_out.stdout).contains("1 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&stdin_out.stdout)
    );

    // Repository-backed --stdin diff generated under core.abbrev=5 also passes.
    let abbrev_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let abbrev_stdin = run_script_stdin_in(
        Some(repo.path()),
        &["--stdin"],
        &String::from_utf8_lossy(&abbrev_diff.stdout),
    );
    assert_eq!(
        abbrev_stdin.status.code(),
        Some(0),
        "repo-backed core.abbrev=5 stdin diff must pass; stderr={}",
        String::from_utf8_lossy(&abbrev_stdin.stderr)
    );
    assert!(
        String::from_utf8_lossy(&abbrev_stdin.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&abbrev_stdin.stdout)
    );
}

#[test]
fn rejects_malformed_and_impossible_hunk_ranges() {
    let bad_ranges = [
        // New file skipping lines 1..400
        "diff --git a/src/new.rs b/src/new.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +401 @@\n+pub fn x() {}\n",
        // New file with non-zero source start
        "diff --git a/src/new.rs b/src/new.rs\n--- /dev/null\n+++ b/src/new.rs\n@@ -1,0 +1,1 @@\n+pub fn x() {}\n",
        // New file with gap between hunks
        "diff --git a/src/new.rs b/src/new.rs\n--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +1,1 @@\n+pub fn a() {}\n@@ -0,0 +3,1 @@\n+pub fn c() {}\n",
        // Nonempty source range starting at line 0 (explicit count)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,1 +1,1 @@\n-pub fn old() {}\n+pub fn new() {}\n",
        // Nonempty source range starting at line 0 (implicit count 1)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0 +1 @@\n-pub fn old() {}\n+pub fn new() {}\n",
        // Nonempty destination range starting at line 0
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +0,1 @@\n-pub fn old() {}\n+pub fn new() {}\n",
        // Deleted file starting after line 1
        "diff --git a/src/del.rs b/src/del.rs\n--- a/src/del.rs\n+++ /dev/null\n@@ -2,1 +0,0 @@\n-pub fn old() {}\n",
        // Deleted file with non-zero destination start
        "diff --git a/src/del.rs b/src/del.rs\n--- a/src/del.rs\n+++ /dev/null\n@@ -1,1 +1,0 @@\n-pub fn old() {}\n",
        // Deleted file with gap between hunks
        "diff --git a/src/del.rs b/src/del.rs\n--- a/src/del.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-pub fn a() {}\n@@ -3,1 +0,0 @@\n-pub fn c() {}\n",
        // Inconsistent first-hunk source/destination offset (-1,0 implies 1 line before; +1,1 implies 0)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,0 +1,1 @@\n+pub fn a() {}\n",
        // Inconsistent first-hunk source/destination offset (-0,0 implies 0 before; +2,1 implies 1)
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +2,1 @@\n+pub fn a() {}\n",
        // Overlapping source ranges across two hunks
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n pub fn a() {}\n+pub fn b() {}\n-pub fn old_b() {}\n@@ -2,2 +2,2 @@\n pub fn b() {}\n+pub fn c() {}\n-pub fn old_c() {}\n",
        // Overlapping source range even when destination does not overlap
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n pub fn a() {}\n-pub fn old_b() {}\n+pub fn b() {}\n@@ -2,1 +3,1 @@\n-pub fn old_c() {}\n+pub fn c() {}\n",
        // Inconsistent cumulative line offset on second hunk
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,2 @@\n pub fn a() {}\n+pub fn b() {}\n@@ -3,1 +3,1 @@\n-pub fn c() {}\n+pub fn d() {}\n",
        // Out-of-order hunks
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -3,1 +3,1 @@\n-pub fn c() {}\n+pub fn d() {}\n@@ -1,1 +1,1 @@\n-pub fn a() {}\n+pub fn b() {}\n",
    ];

    for (idx, bad) in bad_ranges.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "malformed range case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn rejects_noncanonical_paths_including_400_line_dot_prefix() {
    let mut dot_400 = String::from(
        "diff --git a/./src/new.rs b/./src/new.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/./src/new.rs\n@@ -0,0 +1,400 @@\n",
    );
    for i in 0..400 {
        dot_400.push_str(&format!("+pub const N{i}: usize = {i};\n"));
    }
    let dot_out = run_script_stdin(&["--stdin"], &dot_400);
    assert_eq!(
        dot_out.status.code(),
        Some(2),
        "400-line a/./src/new.rs patch must fail closed with exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&dot_out.stdout),
        String::from_utf8_lossy(&dot_out.stderr)
    );

    let bad_paths = [
        // Dot inside path
        "diff --git a/src/./new.rs b/src/./new.rs\n--- /dev/null\n+++ b/src/./new.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Parent traversal into src/
        "diff --git a/docs/../src/new.rs b/docs/../src/new.rs\n--- /dev/null\n+++ b/docs/../src/new.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Absolute path
        "diff --git a//src/new.rs b//src/new.rs\n--- /dev/null\n+++ b//src/new.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Empty path segment
        "diff --git a/src//new.rs b/src//new.rs\n--- /dev/null\n+++ b/src//new.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Trailing slash
        "diff --git a/src/new.rs/ b/src/new.rs/\n--- /dev/null\n+++ b/src/new.rs/\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Backslash separator
        "diff --git a/src\\new.rs b/src\\new.rs\n--- /dev/null\n+++ b/src\\new.rs\n@@ -0,0 +1,1 @@\n+pub fn x() {}\n",
        // Metadata-only mode change with noncanonical path
        "diff --git a/./src/chmod.rs b/./src/chmod.rs\nold mode 100644\nnew mode 100755\n",
        // Metadata-only empty file with noncanonical path
        "diff --git a/./src/empty.rs b/./src/empty.rs\nnew file mode 100644\nindex 0000000..e69de29\n",
        // Metadata-only rename with noncanonical path
        "diff --git a/./src/a.rs b/./src/b.rs\nsimilarity index 100%\nrename from ./src/a.rs\nrename to ./src/b.rs\n",
    ];
    for (idx, bad) in bad_paths.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "noncanonical path case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn stdin_multiline_raw_string_with_omitted_opener_cannot_undercount() {
    let repo = TempRepo::new("stdin-raw-omitted");
    let mut existing_raw = String::from("pub const DOC: &str = r#\"\n");
    for i in 0..20 {
        existing_raw.push_str(&format!("header {i}\n"));
    }
    let split = existing_raw.len();
    for i in 20..40 {
        existing_raw.push_str(&format!("footer {i}\n"));
    }
    existing_raw.push_str("\"#;\n");
    repo.write_file("src/raw_ctx.rs", &existing_raw);
    repo.git(&["add", "src/raw_ctx.rs"]);
    repo.git(&["commit", "-m", "seed multiline raw string"]);

    let mut updated = existing_raw[..split].to_string();
    for i in 0..400 {
        updated.push_str(&format!("// looks like comment {i}\n"));
    }
    updated.push_str(&existing_raw[split..]);
    repo.write_file("src/raw_ctx.rs", &updated);
    repo.git(&["add", "src/raw_ctx.rs"]);
    repo.git(&["commit", "-m", "add 400 lines inside raw string"]);

    let zero_ctx = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let zero_ctx_str = String::from_utf8_lossy(&zero_ctx.stdout);

    // 1. Outside the repo (destination blob unavailable), partial zero-context --stdin
    //    must fail closed (exit 2) rather than silently counting 0 lines.
    let outside_out = run_script_stdin(&["--stdin"], &zero_ctx_str);
    assert_eq!(
        outside_out.status.code(),
        Some(2),
        "partial --stdin diff without blob must fail closed; stdout={}, stderr={}",
        String::from_utf8_lossy(&outside_out.stdout),
        String::from_utf8_lossy(&outside_out.stderr)
    );

    // 2. Inside the repo (destination blob resolvable and verified), --stdin lexes the
    //    full blob and fails the 400-line cap (exit 1).
    let inside_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &zero_ctx_str);
    assert_eq!(
        inside_out.status.code(),
        Some(1),
        "repo-backed --stdin raw-string probe must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&inside_out.stdout),
        String::from_utf8_lossy(&inside_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&inside_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&inside_out.stderr)
    );

    // 3. Tampering with an added line against the real blob inside the repo fails closed (exit 2).
    let tampered =
        zero_ctx_str.replacen("+// looks like comment 0\n", "+// tampered comment 0\n", 1);
    let tamper_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &tampered);
    assert_eq!(
        tamper_out.status.code(),
        Some(2),
        "tampered repo-backed --stdin diff must fail closed; stdout={}, stderr={}",
        String::from_utf8_lossy(&tamper_out.stdout),
        String::from_utf8_lossy(&tamper_out.stderr)
    );

    // 4. Full-context diff covering from line 1 counts all 400 lines even outside the repo.
    let full_ctx = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=100",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let full_out = run_script_stdin(&["--stdin"], &String::from_utf8_lossy(&full_ctx.stdout));
    assert_eq!(
        full_out.status.code(),
        Some(1),
        "full-context --stdin raw-string probe must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&full_out.stdout),
        String::from_utf8_lossy(&full_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&full_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&full_out.stderr)
    );
}

#[test]
fn rust_shebang_with_comment_delimiter_and_inner_attributes_regression() {
    // 1. Reviewer's exact probe: initial shebang containing `/*` followed by 400 public constants.
    let mut shebang_400 = String::from("#!/usr/bin/env rust-script /*\n");
    for i in 0..400 {
        shebang_400.push_str(&format!("pub const S{i}: usize = {i};\n"));
    }

    let repo = TempRepo::new("shebang-400");
    repo.write_file("src/script.rs", &shebang_400);
    repo.git(&["add", "src/script.rs"]);
    repo.git(&["commit", "-m", "shebang with block comment delimiter"]);

    let rev_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        rev_out.status.code(),
        Some(1),
        "shebang + 400 constants must fail cap in revision mode; stdout={}, stderr={}",
        String::from_utf8_lossy(&rev_out.stdout),
        String::from_utf8_lossy(&rev_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rev_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&rev_out.stderr)
    );

    // Same 400-line shebang probe via --stdin must also fail with 400 counted lines.
    let mut stdin_diff = String::from(
        "diff --git a/src/script.rs b/src/script.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/script.rs\n@@ -0,0 +1,401 @@\n",
    );
    for line in shebang_400.lines() {
        stdin_diff.push('+');
        stdin_diff.push_str(line);
        stdin_diff.push('\n');
    }
    let stdin_out = run_script_stdin(&["--stdin"], &stdin_diff);
    assert_eq!(
        stdin_out.status.code(),
        Some(1),
        "shebang + 400 constants must fail cap in stdin mode; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_out.stdout),
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );

    // 2. UTF-8 BOM before shebang with `/*` + 400 constants must also fail cap.
    let bom_repo = TempRepo::new("bom-shebang-400");
    bom_repo.write_file("src/bom.rs", &format!("\u{feff}{shebang_400}"));
    bom_repo.git(&["add", "src/bom.rs"]);
    bom_repo.git(&["commit", "-m", "BOM + shebang"]);
    let bom_out = run_script(bom_repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        bom_out.status.code(),
        Some(1),
        "BOM + shebang + 400 constants must fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&bom_out.stdout),
        String::from_utf8_lossy(&bom_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&bom_out.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&bom_out.stderr)
    );

    // 3. Inner attributes (#![...], #! [...], #!/*c*/[...], #!\n[...]) must be preserved as
    //    normal Rust tokens (counted, and trailing `/*` still opens a real block comment).
    let attr_repo = TempRepo::new("inner-attrs");
    attr_repo.write_file(
        "src/attr_direct.rs",
        concat!(
            "#![allow(dead_code)] /*\n", // 1 (inner attr + real block comment opener)
            "pub const COMMENTED_OUT: usize = 0;\n", // 0 (inside block comment)
            "*/\n",                      // 0
            "pub const REAL: usize = 1;\n", // 2
        ),
    );
    attr_repo.write_file(
        "src/attr_spaced.rs",
        "#! /* trivia */ [allow(dead_code)]\npub const SPACED: usize = 2;\n", // 2
    );
    attr_repo.write_file(
        "src/attr_multiline.rs",
        "#!\n[allow(dead_code)]\npub const MULTI: usize = 3;\n", // 3
    );
    attr_repo.git(&["add", "."]);
    attr_repo.git(&["commit", "-m", "inner attribute forms"]);

    let attr_out = run_script(attr_repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        attr_out.status.code(),
        Some(0),
        "inner attributes must pass cleanly; stdout={}, stderr={}",
        String::from_utf8_lossy(&attr_out.stdout),
        String::from_utf8_lossy(&attr_out.stderr)
    );
    let attr_stdout = String::from_utf8_lossy(&attr_out.stdout);
    assert!(
        attr_stdout.contains("src/attr_direct.rs: 2"),
        "stdout={attr_stdout}"
    );
    assert!(
        attr_stdout.contains("src/attr_spaced.rs: 2"),
        "stdout={attr_stdout}"
    );
    assert!(
        attr_stdout.contains("src/attr_multiline.rs: 3"),
        "stdout={attr_stdout}"
    );
    assert!(
        attr_stdout.contains("7 non-test src/ lines added"),
        "stdout={attr_stdout}"
    );
}

#[test]
fn rejects_invalid_modes_and_contradictory_extended_headers_regardless_of_order() {
    let empty_sha1 = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
    let empty_sha256 = "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813";
    let zero_sha1 = "0000000000000000000000000000000000000000";
    let zero_sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
    let nonempty_sha1 = "1111111111111111111111111111111111111111";

    let bad_cases = [
        // Reviewer's probe: unsupported modes 000000 / 777777.
        "diff --git a/src/a.rs b/src/a.rs\nold mode 000000\nnew mode 777777\n".to_string(),
        // Mode change to special type (Git splits type changes into delete+create).
        "diff --git a/src/a.rs b/src/a.rs\nold mode 100644\nnew mode 120000\n".to_string(),
        "diff --git a/docs/a.txt b/docs/a.txt\nold mode 120000\nnew mode 100644\n".to_string(),
        // Invalid new/deleted/index modes.
        "diff --git a/src/a.rs b/src/a.rs\nnew file mode 000000\nindex 0000000..e69de29\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\ndeleted file mode 777777\nindex e69de29..0000000\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100600\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        // Reviewer's probe: regular-file mode change accompanied by index mode 120000 (both orders).
        "diff --git a/src/a.rs b/src/a.rs\nold mode 100644\nnew mode 100755\nindex 1111111..2222222 120000\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 120000\nold mode 100644\nnew mode 100755\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        // Mode change with any index mode (even 100755) is invalid in Git diffs (both orders).
        "diff --git a/src/a.rs b/src/a.rs\nold mode 100644\nnew mode 100755\nindex 1111111..2222222 100755\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100755\nold mode 100644\nnew mode 100755\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        // Reversed order: index before new/deleted file mode with conflicting non-zero hashes.
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222\nnew file mode 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222\ndeleted file mode 100644\n--- a/src/a.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-fn a() {}\n"
            .to_string(),
        // Creation/deletion index carrying a trailing mode (both orders).
        "diff --git a/src/a.rs b/src/a.rs\nnew file mode 100644\nindex 0000000..1234567 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 0000000..1234567 100644\nnew file mode 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n"
            .to_string(),
        // Non-zero index with --- /dev/null or +++ /dev/null.
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-fn a() {}\n"
            .to_string(),
        // Zero hash without new/deleted file mode.
        "diff --git a/src/a.rs b/src/a.rs\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+fn a() {}\n"
            .to_string(),
        // Identical old and new hashes in index header.
        "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..1111111 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-fn a() {}\n+fn b() {}\n"
            .to_string(),
        // Reviewer's probe: new file claiming full empty-blob hash (SHA-1 and SHA-256) with nonempty hunk.
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nnew file mode 100644\nindex {zero_sha1}..{empty_sha1}\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+pub fn hidden() {{}}\n"
        ),
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nindex {zero_sha1}..{empty_sha1}\nnew file mode 100644\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+pub fn hidden() {{}}\n"
        ),
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nnew file mode 100644\nindex {zero_sha256}..{empty_sha256}\n--- /dev/null\n+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+pub fn hidden() {{}}\n"
        ),
        // Deleted file claiming full empty-blob hash with nonempty hunk.
        format!(
            "diff --git a/src/a.rs b/src/a.rs\ndeleted file mode 100644\nindex {empty_sha1}..{zero_sha1}\n--- a/src/a.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-pub fn gone() {{}}\n"
        ),
        // Modified file claiming full empty-blob destination hash while supplying destination lines.
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nindex {nonempty_sha1}..{empty_sha1} 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-pub fn a() {{}}\n+pub fn b() {{}}\n"
        ),
        // Modified file claiming full empty-blob source hash while supplying source lines.
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nindex {empty_sha1}..{nonempty_sha1} 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-pub fn a() {{}}\n+pub fn b() {{}}\n"
        ),
        // 100% similarity rename carrying a patch hunk.
        "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 100%\nrename from src/a.rs\nrename to src/b.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n+++ b/src/b.rs\n@@ -1,1 +1,2 @@\n pub fn a() {}\n+pub fn b() {}\n"
            .to_string(),
        // New file mode combined with similarity index (both orders).
        "diff --git a/src/a.rs b/src/a.rs\nnew file mode 100644\nsimilarity index 100%\nindex 0000000..e69de29\n"
            .to_string(),
        "diff --git a/src/a.rs b/src/a.rs\nsimilarity index 100%\nnew file mode 100644\nindex 0000000..e69de29\n"
            .to_string(),
    ];

    for (idx, bad) in bad_cases.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "contradictory metadata case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Legitimate mode-change-with-edit, empty->nonempty, and nonempty->empty diffs still pass.
    let valid_cases = format!(
        concat!(
            "diff --git a/src/chmod_edit.rs b/src/chmod_edit.rs\n",
            "old mode 100644\n",
            "new mode 100755\n",
            "index {nonempty_sha1}..2222222222222222222222222222222222222222\n",
            "--- a/src/chmod_edit.rs\n",
            "+++ b/src/chmod_edit.rs\n",
            "@@ -1,1 +1,2 @@\n",
            " pub fn a() {{}}\n",
            "+pub fn b() {{}}\n",
            "diff --git a/src/fill.rs b/src/fill.rs\n",
            "index {empty_sha1}..{nonempty_sha1} 100644\n",
            "--- a/src/fill.rs\n",
            "+++ b/src/fill.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub fn filled() {{}}\n",
            "diff --git a/src/empty_out.rs b/src/empty_out.rs\n",
            "index {nonempty_sha1}..{empty_sha1} 100644\n",
            "--- a/src/empty_out.rs\n",
            "+++ b/src/empty_out.rs\n",
            "@@ -1,1 +0,0 @@\n",
            "-pub fn removed() {{}}\n",
        ),
        nonempty_sha1 = nonempty_sha1,
        empty_sha1 = empty_sha1,
    );
    let ok = run_script_stdin(&["--stdin"], &valid_cases);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "valid mode-change/empty-transition diff must pass; stderr={}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ok.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ok.stdout)
    );
}

#[test]
fn rejects_duplicate_rename_sources_and_self_renames() {
    let bad_renames = [
        // Reviewer's exact probe: two 100% pure renames from src/a.rs to src/b.rs and src/c.rs.
        concat!(
            "diff --git a/src/a.rs b/src/b.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/b.rs\n",
            "diff --git a/src/a.rs b/src/c.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/c.rs\n",
        ),
        // Pure rename + edited rename reusing the same source.
        concat!(
            "diff --git a/src/a.rs b/src/b.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/b.rs\n",
            "diff --git a/src/a.rs b/src/c.rs\n",
            "similarity index 80%\n",
            "rename from src/a.rs\n",
            "rename to src/c.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/c.rs\n",
            "@@ -1,1 +1,2 @@\n",
            " pub fn a() {}\n",
            "+pub fn c() {}\n",
        ),
        // In-place edit of src/a.rs + pure rename from src/a.rs (disguised copy).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "old mode 100644\n",
            "new mode 100755\n",
            "diff --git a/src/a.rs b/src/b.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/b.rs\n",
        ),
        // Delete src/a.rs + pure rename from src/a.rs.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "deleted file mode 100644\n",
            "index 1234567..0000000\n",
            "--- a/src/a.rs\n",
            "+++ /dev/null\n",
            "@@ -1,1 +0,0 @@\n",
            "-pub fn a() {}\n",
            "diff --git a/src/a.rs b/src/b.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/b.rs\n",
        ),
        // Pure self-rename.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "similarity index 100%\n",
            "rename from src/a.rs\n",
            "rename to src/a.rs\n",
        ),
        // Edited self-rename.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "similarity index 80%\n",
            "rename from src/a.rs\n",
            "rename to src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,1 +1,2 @@\n",
            " pub fn a() {}\n",
            "+pub fn b() {}\n",
        ),
        // Self-copy outside src/.
        concat!(
            "diff --git a/fixtures/a.yaml b/fixtures/a.yaml\n",
            "similarity index 100%\n",
            "copy from fixtures/a.yaml\n",
            "copy to fixtures/a.yaml\n",
        ),
    ];

    for (idx, bad) in bad_renames.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "invalid rename case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Valid rename swap (a -> b and b -> a) and rename + create at vacated source must pass.
    let valid_swap = concat!(
        "diff --git a/src/a.rs b/src/b.rs\n",
        "similarity index 100%\n",
        "rename from src/a.rs\n",
        "rename to src/b.rs\n",
        "diff --git a/src/b.rs b/src/a.rs\n",
        "similarity index 100%\n",
        "rename from src/b.rs\n",
        "rename to src/a.rs\n",
    );
    let swap_out = run_script_stdin(&["--stdin"], valid_swap);
    assert_eq!(
        swap_out.status.code(),
        Some(0),
        "valid rename swap must pass; stderr={}",
        String::from_utf8_lossy(&swap_out.stderr)
    );

    let rename_and_create = concat!(
        "diff --git a/src/a.rs b/src/b.rs\n",
        "similarity index 100%\n",
        "rename from src/a.rs\n",
        "rename to src/b.rs\n",
        "diff --git a/src/a.rs b/src/a.rs\n",
        "new file mode 100644\n",
        "index 0000000..1234567\n",
        "--- /dev/null\n",
        "+++ b/src/a.rs\n",
        "@@ -0,0 +1,1 @@\n",
        "+pub fn fresh() {}\n",
    );
    let rc_out = run_script_stdin(&["--stdin"], rename_and_create);
    assert_eq!(
        rc_out.status.code(),
        Some(0),
        "rename + create at vacated source must pass; stderr={}",
        String::from_utf8_lossy(&rc_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rc_out.stdout).contains("1 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&rc_out.stdout)
    );
}

#[test]
fn temp_repo_isolates_from_inherited_git_repo_env_vars() {
    const CHILD_FLAG: &str = "ROUTEDIFF_LOC_DELTA_ISOLATION_CHILD";

    if std::env::var_os(CHILD_FLAG).is_some() {
        // Child process actually has caller's Git repository-selection env vars set.
        assert!(std::env::var_os("GIT_DIR").is_some());
        assert!(std::env::var_os("GIT_WORK_TREE").is_some());
        assert!(std::env::var_os("GIT_INDEX_FILE").is_some());

        let inner = TempRepo::new("isolation-inner");
        inner.git(&["config", "diff.noprefix", "true"]);
        inner.write_file(
            "src/isolated.rs",
            "pub fn one() {}\npub fn two() {}\npub fn three() {}\n",
        );
        inner.git(&["add", "src/isolated.rs"]);
        inner.git(&["commit", "-m", "commit in inner repo"]);

        let out = run_script_with_env(
            inner.path(),
            &["HEAD~1", "HEAD"],
            &[("GIT_LITERAL_PATHSPECS", "1")],
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "inner repo loc-delta failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("src/isolated.rs: 3"), "stdout={stdout}");
        assert!(
            stdout.contains("3 non-test src/ lines added"),
            "stdout={stdout}"
        );
        return;
    }

    // Parent: create disposable caller repository with a pre-staged uncommitted file.
    let caller = TempRepo::new("isolation-caller");
    let head_before =
        String::from_utf8(caller.git(&["rev-parse", "HEAD"]).stdout).expect("UTF-8 HEAD before");
    caller.write_file("staged.txt", "do not commit me\n");
    caller.git(&["add", "staged.txt"]);
    let status_before = String::from_utf8(caller.git(&["status", "--porcelain"]).stdout)
        .expect("UTF-8 status before");
    let config_before = String::from_utf8(caller.git(&["config", "--local", "--list"]).stdout)
        .expect("UTF-8 config before");
    assert_eq!(status_before, "A  staged.txt\n");

    let exe = std::env::current_exe().expect("current test binary path");
    let child = Command::new(exe)
        .args([
            "--exact",
            "temp_repo_isolates_from_inherited_git_repo_env_vars",
            "--nocapture",
        ])
        .env(CHILD_FLAG, "1")
        .env("GIT_DIR", caller.path().join(".git"))
        .env("GIT_WORK_TREE", caller.path())
        .env("GIT_INDEX_FILE", caller.path().join(".git/index"))
        .env("GIT_COMMON_DIR", caller.path().join(".git"))
        .env("GIT_OBJECT_DIRECTORY", caller.path().join(".git/objects"))
        .env("GIT_CONFIG", caller.path().join(".git/config"))
        .output()
        .expect("spawn isolation child test");
    assert!(
        child.status.success(),
        "isolation child test failed;\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );

    // Caller repository must be completely untouched: same HEAD, staged file still staged,
    // same local config, and no files leaked from the inner repository.
    let head_after =
        String::from_utf8(caller.git(&["rev-parse", "HEAD"]).stdout).expect("UTF-8 HEAD after");
    let status_after = String::from_utf8(caller.git(&["status", "--porcelain"]).stdout)
        .expect("UTF-8 status after");
    let config_after = String::from_utf8(caller.git(&["config", "--local", "--list"]).stdout)
        .expect("UTF-8 config after");

    assert_eq!(
        head_after, head_before,
        "caller repo HEAD was mutated by inner TempRepo!"
    );
    assert_eq!(
        status_after, status_before,
        "caller repo pre-staged index was mutated by inner TempRepo!"
    );
    assert_eq!(
        config_after, config_before,
        "caller repo local git config was mutated by inner TempRepo!"
    );
    assert!(!caller.path().join("src/isolated.rs").exists());
}

#[test]
fn rust_pattern_whitespace_shebang_and_inner_attribute_regression() {
    // 1. Both U+200E (LRM) and U+200F (RLM) are Rust Pattern_White_Space:
    //    `#!/*a*/\u{200e}[doc = r#"` and `#!/*a*/\u{200f}[doc = r#"` (as well as
    //    `#!\u{200e}[doc = r#"` and `#!\u{200f}[doc = r#"`) start inner attributes,
    //    not shebangs, so the multiline raw string containing `/*` is closed by `"#]`
    //    and all 403 lines (3 attribute lines + 400 constants) are counted.
    for (label, header) in [
        ("u200e-after-comment", "#!/*a*/\u{200e}[doc = r#\"\n"),
        ("u200f-after-comment", "#!/*a*/\u{200f}[doc = r#\"\n"),
        ("u200e-direct", "#!\u{200e}[doc = r#\"\n"),
        ("u200f-direct", "#!\u{200f}[doc = r#\"\n"),
    ] {
        let mut src = String::from(header);
        src.push_str("/*\n\"#]\n");
        for i in 0..400 {
            src.push_str(&format!("pub const C{i}: usize = {i};\n"));
        }

        let repo = TempRepo::new(label);
        repo.write_file("src/bidi_attr.rs", &src);

        // Worktree (untracked) full-destination path must fail with 403 counted lines.
        let wt_out = run_script(repo.path(), &["HEAD"]);
        assert_eq!(
            wt_out.status.code(),
            Some(1),
            "{label} worktree path must fail cap; stdout={}, stderr={}",
            String::from_utf8_lossy(&wt_out.stdout),
            String::from_utf8_lossy(&wt_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&wt_out.stderr).contains("403 non-test src/ lines added"),
            "{label} worktree stderr={}",
            String::from_utf8_lossy(&wt_out.stderr)
        );

        // Committed revision full-destination path must fail with 403 counted lines.
        repo.git(&["add", "src/bidi_attr.rs"]);
        repo.git(&["commit", "-m", "bidi whitespace inner attribute"]);
        let rev_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
        assert_eq!(
            rev_out.status.code(),
            Some(1),
            "{label} revision path must fail cap; stdout={}, stderr={}",
            String::from_utf8_lossy(&rev_out.stdout),
            String::from_utf8_lossy(&rev_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&rev_out.stderr).contains("403 non-test src/ lines added"),
            "{label} revision stderr={}",
            String::from_utf8_lossy(&rev_out.stderr)
        );

        // --stdin path must also fail with 403 counted lines.
        let mut stdin_diff = String::from(
            "diff --git a/src/bidi_attr.rs b/src/bidi_attr.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/bidi_attr.rs\n@@ -0,0 +1,403 @@\n",
        );
        for line in src.lines() {
            stdin_diff.push('+');
            stdin_diff.push_str(line);
            stdin_diff.push('\n');
        }
        let stdin_out = run_script_stdin(&["--stdin"], &stdin_diff);
        assert_eq!(
            stdin_out.status.code(),
            Some(1),
            "{label} stdin path must fail cap; stdout={}, stderr={}",
            String::from_utf8_lossy(&stdin_out.stdout),
            String::from_utf8_lossy(&stdin_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&stdin_out.stderr).contains("403 non-test src/ lines added"),
            "{label} stdin stderr={}",
            String::from_utf8_lossy(&stdin_out.stderr)
        );
    }

    // 2. U+200E / U+200F also act as Rust whitespace inside RustLexer (blank lines and
    //    token separation before raw strings).
    let ws_repo = TempRepo::new("bidi-lexer-ws");
    ws_repo.write_file(
        "src/bidi_ws.rs",
        concat!(
            "\u{200e}\n",
            "  \u{200f}  \n",
            "pub\u{200e}const\u{200f}S: &str = r#\"/*\"#;\n",
            "pub const AFTER: usize = 1;\n",
        ),
    );
    ws_repo.git(&["add", "src/bidi_ws.rs"]);
    ws_repo.git(&["commit", "-m", "bidi whitespace in lexer"]);
    let ws_out = run_script(ws_repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        ws_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&ws_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&ws_out.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&ws_out.stdout)
    );

    // 3. Control test: U+00A0 (NO-BREAK SPACE) is NOT in Rust's Pattern_White_Space,
    //    so `#!\u{00a0}[doc = r#"` and `#!/*a*/\u{00a0}[doc = r#"` are treated as shebangs
    //    per rustc_lexer (line 1 is stripped and does not open a raw string or count as code).
    for (label, header) in [
        ("nbsp-direct", "#!\u{00a0}[doc = r#\"\n"),
        ("nbsp-after-comment", "#!/*a*/\u{00a0}[doc = r#\"\n"),
    ] {
        let small_repo = TempRepo::new(&format!("{label}-small"));
        small_repo.write_file(
            "src/nbsp_small.rs",
            &format!("{header}pub const ONLY: usize = 1;\n"),
        );
        small_repo.git(&["add", "src/nbsp_small.rs"]);
        small_repo.git(&["commit", "-m", "nbsp shebang small"]);
        let small_out = run_script(small_repo.path(), &["HEAD~1", "HEAD"]);
        assert_eq!(
            small_out.status.code(),
            Some(0),
            "{label} small control must pass; stderr={}",
            String::from_utf8_lossy(&small_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&small_out.stdout).contains("1 non-test src/ lines added"),
            "{label} small stdout={}",
            String::from_utf8_lossy(&small_out.stdout)
        );

        let mut big = String::from(header);
        for i in 0..400 {
            big.push_str(&format!("pub const N{i}: usize = {i};\n"));
        }
        let big_repo = TempRepo::new(&format!("{label}-400"));
        big_repo.write_file("src/nbsp_big.rs", &big);
        big_repo.git(&["add", "src/nbsp_big.rs"]);
        big_repo.git(&["commit", "-m", "nbsp shebang 400"]);
        let big_out = run_script(big_repo.path(), &["HEAD~1", "HEAD"]);
        assert_eq!(
            big_out.status.code(),
            Some(1),
            "{label} 400-const control must fail cap; stdout={}, stderr={}",
            String::from_utf8_lossy(&big_out.stdout),
            String::from_utf8_lossy(&big_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&big_out.stderr).contains("400 non-test src/ lines added"),
            "{label} 400 stderr={}",
            String::from_utf8_lossy(&big_out.stderr)
        );

        let mut stdin_diff = String::from(
            "diff --git a/src/nbsp_big.rs b/src/nbsp_big.rs\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/src/nbsp_big.rs\n@@ -0,0 +1,401 @@\n",
        );
        for line in big.lines() {
            stdin_diff.push('+');
            stdin_diff.push_str(line);
            stdin_diff.push('\n');
        }
        let stdin_out = run_script_stdin(&["--stdin"], &stdin_diff);
        assert_eq!(
            stdin_out.status.code(),
            Some(1),
            "{label} stdin 400 control must fail cap; stdout={}, stderr={}",
            String::from_utf8_lossy(&stdin_out.stdout),
            String::from_utf8_lossy(&stdin_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&stdin_out.stderr).contains("400 non-test src/ lines added"),
            "{label} stdin stderr={}",
            String::from_utf8_lossy(&stdin_out.stderr)
        );
    }
}

#[test]
fn rejects_context_only_hunks_and_post_eof_no_newline_lines() {
    let malformed_cases = [
        // Reviewer's exact probe: context-only hunk at EOF with differing index hashes.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            " pub fn unchanged() {}\n",
        ),
        // Context-only hunk without index header at EOF.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            " pub fn unchanged() {}\n",
        ),
        // Context-only hunk with no-newline marker at EOF.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            " pub fn unchanged() {}\n",
            "\\ No newline at end of file\n",
        ),
        // Context-only hunk followed by another hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            " pub fn unchanged() {}\n",
            "@@ -2,0 +2,1 @@\n",
            "+pub fn added() {}\n",
        ),
        // Valid hunk followed by a context-only hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,1 +1,2 @@\n",
            " pub fn a() {}\n",
            "+pub fn b() {}\n",
            "@@ -5 +6 @@\n",
            " pub fn unchanged() {}\n",
        ),
        // Context-only hunk followed by another diff --git file.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            " pub fn unchanged() {}\n",
            "diff --git a/src/b.rs b/src/b.rs\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "--- /dev/null\n",
            "+++ b/src/b.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub fn b() {}\n",
        ),
        // Context-only hunk on an excluded path must still fail closed.
        concat!(
            "diff --git a/docs/a.md b/docs/a.md\n",
            "index 1111111..2222222 100644\n",
            "--- a/docs/a.md\n",
            "+++ b/docs/a.md\n",
            "@@ -1 +1 @@\n",
            " unchanged doc\n",
        ),
        // No-newline after + followed by more + lines in the same hunk (new file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "--- /dev/null\n",
            "+++ b/src/a.rs\n",
            "@@ -0,0 +1,2 @@\n",
            "+pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn b() {}\n",
        ),
        // No-newline after + followed by more + lines in the same hunk (modified file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,1 +1,2 @@\n",
            "-pub fn old() {}\n",
            "+pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn b() {}\n",
        ),
        // No-newline after + followed by another hunk with + lines (new file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "--- /dev/null\n",
            "+++ b/src/a.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "@@ -0,0 +2,1 @@\n",
            "+pub fn b() {}\n",
        ),
        // No-newline after + followed by another hunk with + lines (modified file, adjacent).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn a() {}\n",
            "+pub fn b() {}\n",
            "\\ No newline at end of file\n",
            "@@ -1,0 +2,1 @@\n",
            "+pub fn c() {}\n",
        ),
        // No-newline after + followed by another hunk with gap (modified file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn a() {}\n",
            "+pub fn b() {}\n",
            "\\ No newline at end of file\n",
            "@@ -3,1 +3,1 @@\n",
            "-pub fn c() {}\n",
            "+pub fn d() {}\n",
        ),
        // No-newline after + followed by context line in same hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-pub fn old() {}\n",
            "+pub fn new() {}\n",
            "\\ No newline at end of file\n",
            " pub fn tail() {}\n",
        ),
        // No-newline after - followed by more - lines in same hunk (deleted file).
        concat!(
            "diff --git a/src/del.rs b/src/del.rs\n",
            "deleted file mode 100644\n",
            "index 1234567..0000000\n",
            "--- a/src/del.rs\n",
            "+++ /dev/null\n",
            "@@ -1,2 +0,0 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "-pub fn b() {}\n",
        ),
        // No-newline after - followed by more - lines in same hunk (modified file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,1 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "-pub fn b() {}\n",
            "+pub fn c() {}\n",
        ),
        // No-newline after - followed by context line in same hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn b() {}\n",
            " pub fn tail() {}\n",
        ),
        // No-newline after - followed by another hunk consuming source lines (deleted file).
        concat!(
            "diff --git a/src/del.rs b/src/del.rs\n",
            "deleted file mode 100644\n",
            "index 1234567..0000000\n",
            "--- a/src/del.rs\n",
            "+++ /dev/null\n",
            "@@ -1,1 +0,0 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "@@ -2,1 +0,0 @@\n",
            "-pub fn b() {}\n",
        ),
        // No-newline after - followed by another hunk consuming source lines (modified file).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn a() {}\n",
            "@@ -2,1 +2,1 @@\n",
            "-pub fn b() {}\n",
            "+pub fn c() {}\n",
        ),
        // No-newline after - followed by another hunk skipping source lines (gap > 0).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn a() {}\n",
            "@@ -2,0 +3,1 @@\n",
            "+pub fn b() {}\n",
        ),
        // No-newline after context line followed by more lines in same hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,3 +1,3 @@\n",
            "-pub fn old() {}\n",
            "+pub fn new() {}\n",
            " pub fn mid() {}\n",
            "\\ No newline at end of file\n",
            " pub fn tail() {}\n",
        ),
        // No-newline after context line followed by + line in same hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,3 @@\n",
            "-pub fn old() {}\n",
            "+pub fn new() {}\n",
            " pub fn mid() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn extra() {}\n",
        ),
        // No-newline after context line followed by another hunk.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-pub fn old() {}\n",
            "+pub fn new() {}\n",
            " pub fn last() {}\n",
            "\\ No newline at end of file\n",
            "@@ -3,1 +3,1 @@\n",
            "-pub fn ghost() {}\n",
            "+pub fn ghost2() {}\n",
        ),
        // Consecutive duplicate no-newline markers (after +, after -, after context).
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "--- /dev/null\n",
            "+++ b/src/a.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "\\ No newline at end of file\n",
        ),
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn a() {}\n",
            "\\ No newline at end of file\n",
            "\\ No newline at end of file\n",
            "+pub fn a() {}\n",
        ),
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/a.rs\n",
            "+++ b/src/a.rs\n",
            "@@ -1,2 +1,2 @@\n",
            "-pub fn old() {}\n",
            "+pub fn new() {}\n",
            " pub fn last() {}\n",
            "\\ No newline at end of file\n",
            "\\ No newline at end of file\n",
        ),
        // No-newline marker immediately after hunk header.
        concat!(
            "diff --git a/src/a.rs b/src/a.rs\n",
            "new file mode 100644\n",
            "index 0000000..1234567\n",
            "--- /dev/null\n",
            "+++ b/src/a.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "\\ No newline at end of file\n",
            "+pub fn a() {}\n",
        ),
    ];

    for (idx, bad) in malformed_cases.iter().enumerate() {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "malformed context/EOF case {idx} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Valid no-newline cases must pass with exact line counts.
    let valid_cases: &[(&str, usize, &str)] = &[
        (
            "add-trailing-newline",
            1,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "index 1111111..2222222 100644\n",
                "--- a/src/a.rs\n",
                "+++ b/src/a.rs\n",
                "@@ -1 +1 @@\n",
                "-pub fn a() {}\n",
                "\\ No newline at end of file\n",
                "+pub fn a() {}\n",
            ),
        ),
        (
            "append-after-no-newline",
            2,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "index 1111111..2222222 100644\n",
                "--- a/src/a.rs\n",
                "+++ b/src/a.rs\n",
                "@@ -1 +1,2 @@\n",
                "-pub fn a() {}\n",
                "\\ No newline at end of file\n",
                "+pub fn a() {}\n",
                "+pub fn b() {}\n",
            ),
        ),
        (
            "both-sides-no-newline",
            1,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "index 1111111..2222222 100644\n",
                "--- a/src/a.rs\n",
                "+++ b/src/a.rs\n",
                "@@ -1 +1 @@\n",
                "-pub fn a() {}\n",
                "\\ No newline at end of file\n",
                "+pub fn b() {}\n",
                "\\ No newline at end of file\n",
            ),
        ),
        (
            "trailing-context-no-newline-with-change",
            1,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "index 1111111..2222222 100644\n",
                "--- a/src/a.rs\n",
                "+++ b/src/a.rs\n",
                "@@ -1,2 +1,2 @@\n",
                "-pub fn old() {}\n",
                "+pub fn new() {}\n",
                " pub fn last() {}\n",
                "\\ No newline at end of file\n",
            ),
        ),
        (
            "new-file-no-newline",
            2,
            concat!(
                "diff --git a/src/a.rs b/src/a.rs\n",
                "new file mode 100644\n",
                "index 0000000..1234567\n",
                "--- /dev/null\n",
                "+++ b/src/a.rs\n",
                "@@ -0,0 +1,2 @@\n",
                "+pub fn a() {}\n",
                "+pub fn b() {}\n",
                "\\ No newline at end of file\n",
            ),
        ),
        (
            "deleted-file-no-newline",
            0,
            concat!(
                "diff --git a/src/del.rs b/src/del.rs\n",
                "deleted file mode 100644\n",
                "index 1234567..0000000\n",
                "--- a/src/del.rs\n",
                "+++ /dev/null\n",
                "@@ -1,1 +0,0 @@\n",
                "-pub fn gone() {}\n",
                "\\ No newline at end of file\n",
            ),
        ),
    ];

    for (label, expected_count, patch) in valid_cases {
        let out = run_script_stdin(&["--stdin"], patch);
        assert_eq!(
            out.status.code(),
            Some(0),
            "valid no-newline case {label} must pass; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let expected_msg = format!("{expected_count} non-test src/ lines added");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains(&expected_msg),
            "case {label} expected '{expected_msg}', got stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // Verify full-destination verification of dst_eof against real repository blobs:
    // 1) genuine file without trailing newline succeeds in worktree and revision modes;
    // 2) tampered --stdin diff falsely adding `\ No newline at end of file` mid-file or
    //    on a newline-terminated blob fails closed with exit 2.
    let repo = TempRepo::new("no-newline-blob-verify");
    repo.write_file("src/nonl.rs", "pub fn a() {}\npub fn b() {}");
    let wt_nonl = run_script(repo.path(), &["HEAD"]);
    assert_eq!(
        wt_nonl.status.code(),
        Some(0),
        "worktree file without trailing newline must pass; stderr={}",
        String::from_utf8_lossy(&wt_nonl.stderr)
    );
    assert!(
        String::from_utf8_lossy(&wt_nonl.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&wt_nonl.stdout)
    );
    repo.git(&["add", "src/nonl.rs"]);
    repo.git(&["commit", "-m", "add file without trailing newline"]);
    let rev_nonl = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        rev_nonl.status.code(),
        Some(0),
        "committed file without trailing newline must pass; stderr={}",
        String::from_utf8_lossy(&rev_nonl.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rev_nonl.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&rev_nonl.stdout)
    );

    // Seed a 3-line newline-terminated file, then modify line 2 (mid-file) and line 3 (EOF).
    repo.write_file(
        "src/multi.rs",
        "pub fn l1() {}\npub fn l2() {}\npub fn l3() {}\n",
    );
    repo.git(&["add", "src/multi.rs"]);
    repo.git(&["commit", "-m", "seed multi.rs"]);

    repo.write_file(
        "src/multi.rs",
        "pub fn l1() {}\npub fn l2_mod() {}\npub fn l3() {}\n",
    );
    repo.git(&["add", "src/multi.rs"]);
    repo.git(&["commit", "-m", "modify line 2"]);
    let mid_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let mid_tampered = format!(
        "{}\\ No newline at end of file\n",
        String::from_utf8_lossy(&mid_diff.stdout)
    );
    let mid_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &mid_tampered);
    assert_eq!(
        mid_out.status.code(),
        Some(2),
        "false no-newline marker before blob EOF must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&mid_out.stdout),
        String::from_utf8_lossy(&mid_out.stderr)
    );

    repo.write_file(
        "src/multi.rs",
        "pub fn l1() {}\npub fn l2_mod() {}\npub fn l3_mod() {}\n",
    );
    repo.git(&["add", "src/multi.rs"]);
    repo.git(&["commit", "-m", "modify line 3"]);
    let end_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
    ]);
    let end_tampered = format!(
        "{}\\ No newline at end of file\n",
        String::from_utf8_lossy(&end_diff.stdout)
    );
    let end_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &end_tampered);
    assert_eq!(
        end_out.status.code(),
        Some(2),
        "false no-newline marker on newline-terminated blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&end_out.stdout),
        String::from_utf8_lossy(&end_out.stderr)
    );
}

#[test]
fn stdin_verifies_available_blob_even_for_continuous_prefix_from_line_one() {
    let repo = TempRepo::new("stdin-line1-blob-verify");

    // Seed a newline-terminated multi-line file where edits happen near line 1 while
    // trailing lines remain untouched (mirrors src/lib.rs with -U3).
    repo.write_file(
        "src/lib.rs",
        concat!(
            "//! header doc\n",
            "\n",
            "pub fn version() -> &'static str {\n",
            "    \"0.1.0\"\n",
            "}\n",
            "\n",
            "pub fn keep_a() -> usize { 1 }\n",
            "pub fn keep_b() -> usize { 2 }\n",
            "pub fn keep_c() -> usize { 3 }\n",
            "pub fn keep_d() -> usize { 4 }\n",
            "pub fn keep_e() -> usize { 5 }\n",
            "pub fn keep_f() -> usize { 6 }\n",
        ),
    );
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "seed lib.rs"]);

    repo.write_file(
        "src/lib.rs",
        concat!(
            "//! header doc\n",
            "\n",
            "pub mod model;\n",
            "pub const A: usize = 1;\n",
            "pub const B: usize = 2;\n",
            "pub const C: usize = 3;\n",
            "pub const D: usize = 4;\n",
            "\n",
            "pub fn version() -> &'static str {\n",
            "    \"0.1.0\"\n",
            "}\n",
            "\n",
            "pub fn keep_a() -> usize { 1 }\n",
            "pub fn keep_b() -> usize { 2 }\n",
            "pub fn keep_c() -> usize { 3 }\n",
            "pub fn keep_d() -> usize { 4 }\n",
            "pub fn keep_e() -> usize { 5 }\n",
            "pub fn keep_f() -> usize { 6 }\n",
        ),
    );
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "add 5 code lines near top"]);

    let old_blob = String::from_utf8(repo.git(&["rev-parse", "HEAD~1:src/lib.rs"]).stdout)
        .expect("UTF-8 old blob hash")
        .trim()
        .to_string();
    let new_blob = String::from_utf8(repo.git(&["rev-parse", "HEAD:src/lib.rs"]).stdout)
        .expect("UTF-8 new blob hash")
        .trim()
        .to_string();

    // Genuine -U3 diffs (both --full-index and abbreviated) start at line 1 and pass with 5 lines.
    for extra_args in [&["--full-index"][..], &[][..]] {
        let mut args = vec![
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        args.extend_from_slice(extra_args);
        args.extend_from_slice(&["HEAD~1", "HEAD", "--", "src/lib.rs"]);
        let diff_out = repo.git(&args);
        let diff_str = String::from_utf8_lossy(&diff_out.stdout);
        assert!(
            diff_str.contains("@@ -1,5 +1,11 @@"),
            "expected hunk starting at line 1 and ending before EOF, got:\n{diff_str}"
        );

        let ok_inside = run_script_stdin_in(Some(repo.path()), &["--stdin"], &diff_str);
        assert_eq!(
            ok_inside.status.code(),
            Some(0),
            "genuine -U3 diff inside repo must pass; stderr={}",
            String::from_utf8_lossy(&ok_inside.stderr)
        );
        assert!(
            String::from_utf8_lossy(&ok_inside.stdout).contains("5 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&ok_inside.stdout)
        );

        let ok_outside = run_script_stdin(&["--stdin"], &diff_str);
        assert_eq!(
            ok_outside.status.code(),
            Some(0),
            "genuine -U3 diff outside repo must pass; stderr={}",
            String::from_utf8_lossy(&ok_outside.stderr)
        );
        assert!(
            String::from_utf8_lossy(&ok_outside.stdout).contains("5 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&ok_outside.stdout)
        );

        // 1. Premature EOF marker appended to real -U3 diff starting at line 1 must fail closed (exit 2).
        let premature_eof = format!("{diff_str}\\ No newline at end of file\n");
        let prem_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &premature_eof);
        assert_eq!(
            prem_out.status.code(),
            Some(2),
            "premature EOF marker on repo-backed -U3 diff must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&prem_out.stdout),
            String::from_utf8_lossy(&prem_out.stderr)
        );
    }

    // 2. Shortened hunk starting at line 1 with real index header + premature EOF marker must exit 2.
    let shortened_with_eof = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index {old_blob}..{new_blob} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " //! header doc\n",
            " \n",
            "+pub mod model;\n",
            "\\ No newline at end of file\n",
        ),
        old_blob = old_blob,
        new_blob = new_blob,
    );
    let short_eof_inside =
        run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened_with_eof);
    assert_eq!(
        short_eof_inside.status.code(),
        Some(2),
        "shortened hunk with real index + false EOF must exit 2 inside repo; stdout={}, stderr={}",
        String::from_utf8_lossy(&short_eof_inside.stdout),
        String::from_utf8_lossy(&short_eof_inside.stderr)
    );

    // Same shortened patch outside the repo (blob unavailable) preserves standalone patch handling.
    let short_eof_outside = run_script_stdin(&["--stdin"], &shortened_with_eof);
    assert_eq!(
        short_eof_outside.status.code(),
        Some(0),
        "standalone patch when blob is unavailable must still pass; stderr={}",
        String::from_utf8_lossy(&short_eof_outside.stderr)
    );
    assert!(
        String::from_utf8_lossy(&short_eof_outside.stdout).contains("1 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&short_eof_outside.stdout)
    );

    // 3. Even when only the destination blob is available (fake old hash) with premature EOF, exit 2.
    let fake_old_premature = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index 1111111111111111111111111111111111111111..{new_blob} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " //! header doc\n",
            " \n",
            "+pub mod model;\n",
            "\\ No newline at end of file\n",
        ),
        new_blob = new_blob,
    );
    let fake_old_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &fake_old_premature);
    assert_eq!(
        fake_old_out.status.code(),
        Some(2),
        "premature EOF against available dst blob (even with unknown old hash) must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&fake_old_out.stdout),
        String::from_utf8_lossy(&fake_old_out.stderr)
    );

    // 4. Shortened hunk with real index hashes WITHOUT EOF marker also fails closed against repo blobs.
    let shortened_no_eof = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index {old_blob}..{new_blob} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " //! header doc\n",
            " \n",
            "+pub mod model;\n",
        ),
        old_blob = old_blob,
        new_blob = new_blob,
    );
    let short_no_eof_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened_no_eof);
    assert_eq!(
        short_no_eof_out.status.code(),
        Some(2),
        "shortened hunk contradicting available old/new blobs must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&short_no_eof_out.stdout),
        String::from_utf8_lossy(&short_no_eof_out.stderr)
    );

    // 5. Tampered context line at line 1 (`/*`) with real index header fails closed against repo blobs.
    let tampered_ctx_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
        "--",
        "src/lib.rs",
    ]);
    let tampered_ctx = String::from_utf8_lossy(&tampered_ctx_diff.stdout).replacen(
        " //! header doc\n",
        " /*\n",
        1,
    );
    let tampered_ctx_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &tampered_ctx);
    assert_eq!(
        tampered_ctx_out.status.code(),
        Some(2),
        "tampered line-1 context against real index blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&tampered_ctx_out.stdout),
        String::from_utf8_lossy(&tampered_ctx_out.stderr)
    );

    // 6. Tampered deletion-only hunk with real index header fails closed against repo blobs.
    let fake_del_only = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index {old_blob}..{new_blob} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,3 +1,2 @@\n",
            " //! header doc\n",
            "-\n",
            " pub fn version() -> &'static str {{\n",
        ),
        old_blob = old_blob,
        new_blob = new_blob,
    );
    let fake_del_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &fake_del_only);
    assert_eq!(
        fake_del_out.status.code(),
        Some(2),
        "forged deletion-only hunk contradicting real index blobs must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&fake_del_out.stdout),
        String::from_utf8_lossy(&fake_del_out.stderr)
    );

    // 7. False EOF marker on a newline-terminated blob with full-file diff starting at line 1 must exit 2.
    let full_ctx = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=100",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
        "--",
        "src/lib.rs",
    ]);
    let full_ctx_str = String::from_utf8_lossy(&full_ctx.stdout);
    let false_eof_full = format!("{full_ctx_str}\\ No newline at end of file\n");
    let false_eof_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &false_eof_full);
    assert_eq!(
        false_eof_out.status.code(),
        Some(2),
        "false no-newline marker at full blob EOF on newline-terminated blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&false_eof_out.stdout),
        String::from_utf8_lossy(&false_eof_out.stderr)
    );

    // 8. New file starting at line 1: false EOF on newline-terminated blob and truncated hunk both exit 2.
    repo.write_file(
        "src/fresh.rs",
        "pub const F1: usize = 1;\npub const F2: usize = 2;\npub const F3: usize = 3;\n",
    );
    repo.git(&["add", "src/fresh.rs"]);
    repo.git(&["commit", "-m", "add newline-terminated fresh.rs"]);
    let fresh_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
        "--",
        "src/fresh.rs",
    ]);
    let fresh_str = String::from_utf8_lossy(&fresh_diff.stdout);
    let fresh_ok = run_script_stdin_in(Some(repo.path()), &["--stdin"], &fresh_str);
    assert_eq!(
        fresh_ok.status.code(),
        Some(0),
        "genuine new-file diff inside repo must pass; stderr={}",
        String::from_utf8_lossy(&fresh_ok.stderr)
    );
    assert!(
        String::from_utf8_lossy(&fresh_ok.stdout).contains("3 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&fresh_ok.stdout)
    );

    let fresh_false_eof = format!("{fresh_str}\\ No newline at end of file\n");
    let fresh_eof_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &fresh_false_eof);
    assert_eq!(
        fresh_eof_out.status.code(),
        Some(2),
        "false no-newline marker on newline-terminated new file must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&fresh_eof_out.stdout),
        String::from_utf8_lossy(&fresh_eof_out.stderr)
    );

    let fresh_blob = String::from_utf8(repo.git(&["rev-parse", "HEAD:src/fresh.rs"]).stdout)
        .expect("UTF-8 fresh blob hash")
        .trim()
        .to_string();
    let fresh_truncated = format!(
        concat!(
            "diff --git a/src/fresh.rs b/src/fresh.rs\n",
            "new file mode 100644\n",
            "index 0000000000000000000000000000000000000000..{fresh_blob}\n",
            "--- /dev/null\n",
            "+++ b/src/fresh.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub const F1: usize = 1;\n",
        ),
        fresh_blob = fresh_blob,
    );
    let fresh_trunc_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &fresh_truncated);
    assert_eq!(
        fresh_trunc_out.status.code(),
        Some(2),
        "truncated new-file hunk against available blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&fresh_trunc_out.stdout),
        String::from_utf8_lossy(&fresh_trunc_out.stderr)
    );

    // 9. Genuine no-newline file starting at line 1 passes inside and outside repo;
    //    stripping its `\ No newline at end of file` marker fails closed inside repo.
    repo.write_file(
        "src/no_nl_top.rs",
        "pub const N1: usize = 1;\npub const N2: usize = 2;",
    );
    repo.git(&["add", "src/no_nl_top.rs"]);
    repo.git(&["commit", "-m", "add no-newline file"]);
    let nonl_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD~1",
        "HEAD",
        "--",
        "src/no_nl_top.rs",
    ]);
    let nonl_str = String::from_utf8_lossy(&nonl_diff.stdout);
    let nonl_ok_in = run_script_stdin_in(Some(repo.path()), &["--stdin"], &nonl_str);
    assert_eq!(
        nonl_ok_in.status.code(),
        Some(0),
        "genuine no-newline diff inside repo must pass; stderr={}",
        String::from_utf8_lossy(&nonl_ok_in.stderr)
    );
    assert!(
        String::from_utf8_lossy(&nonl_ok_in.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&nonl_ok_in.stdout)
    );
    let nonl_ok_out = run_script_stdin(&["--stdin"], &nonl_str);
    assert_eq!(
        nonl_ok_out.status.code(),
        Some(0),
        "genuine no-newline diff outside repo must pass; stderr={}",
        String::from_utf8_lossy(&nonl_ok_out.stderr)
    );

    let stripped_marker = nonl_str.replace("\\ No newline at end of file\n", "");
    assert_ne!(stripped_marker, nonl_str);
    let missing_eof_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &stripped_marker);
    assert_eq!(
        missing_eof_out.status.code(),
        Some(2),
        "missing no-newline marker on no-newline blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&missing_eof_out.stdout),
        String::from_utf8_lossy(&missing_eof_out.stderr)
    );
}

fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for offset in (0..msg.len()).step_by(64) {
        let chunk = &msg[offset..offset + 64];
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    format!(
        "{:08x}{:08x}{:08x}{:08x}{:08x}",
        h[0], h[1], h[2], h[3], h[4]
    )
}

fn git_sha1_blob_hex(content: &[u8]) -> String {
    let mut buf = format!("blob {}\0", content.len()).into_bytes();
    buf.extend_from_slice(content);
    sha1_hex(&buf)
}

fn write_git_blob(repo: &TempRepo, content: &[u8]) -> String {
    let mut cmd = Command::new("git");
    clear_git_repo_env(&mut cmd);
    let mut child = cmd
        .current_dir(repo.path())
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git hash-object");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(content)
        .expect("write blob");
    let out = child.wait_with_output().expect("wait git hash-object");
    assert!(
        out.status.success(),
        "git hash-object failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("UTF-8 blob hash")
        .trim()
        .to_string()
}

#[test]
fn stdin_fails_closed_on_git_errors_non_blob_ids_and_ambiguous_hashes() {
    let repo = TempRepo::new("stdin-git-errors-and-types");
    repo.write_file(
        "src/main.rs",
        concat!(
            "use std::process::ExitCode;\n",
            "\n",
            "fn main() -> ExitCode {\n",
            "    ExitCode::SUCCESS\n",
            "}\n",
        ),
    );
    repo.git(&["add", "src/main.rs"]);
    repo.git(&["commit", "-m", "add src/main.rs"]);
    repo.git(&["tag", "-a", "v0.1.0", "-m", "annotated release tag"]);

    let main_blob = String::from_utf8(repo.git(&["rev-parse", "HEAD:src/main.rs"]).stdout)
        .expect("UTF-8 main blob")
        .trim()
        .to_string();
    let head_commit = String::from_utf8(repo.git(&["rev-parse", "HEAD"]).stdout)
        .expect("UTF-8 head commit")
        .trim()
        .to_string();
    let src_tree = String::from_utf8(repo.git(&["rev-parse", "HEAD:src"]).stdout)
        .expect("UTF-8 src tree")
        .trim()
        .to_string();
    let tag_obj = String::from_utf8(repo.git(&["rev-parse", "v0.1.0"]).stdout)
        .expect("UTF-8 tag object")
        .trim()
        .to_string();

    // Shortened 1-line new-file patch retaining src/main.rs's full index header.
    let shortened_main = format!(
        concat!(
            "diff --git a/src/main.rs b/src/main.rs\n",
            "new file mode 100644\n",
            "index 0000000000000000000000000000000000000000..{main_blob}\n",
            "--- /dev/null\n",
            "+++ b/src/main.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+use std::process::ExitCode;\n",
        ),
        main_blob = main_blob,
    );

    // Baseline: shortened patch exits 2 inside repo.
    let normal_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened_main);
    assert_eq!(
        normal_out.status.code(),
        Some(2),
        "shortened new-file patch must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&normal_out.stdout),
        String::from_utf8_lossy(&normal_out.stderr)
    );

    // 1. Failing Git configurations inside a repo must fail closed (exit 2), never fall back
    //    silently to standalone mode.
    let bad_cfg_path = repo.path().join("bad-global.gitconfig");
    fs::write(&bad_cfg_path, "[broken\n").expect("write bad gitconfig");
    let bad_cfg_str = bad_cfg_path.to_str().expect("UTF-8 path");
    for (label, env_pair) in [
        ("GIT_CONFIG_COUNT=bogus", ("GIT_CONFIG_COUNT", "bogus")),
        (
            "GIT_CONFIG_PARAMETERS=unterminated",
            ("GIT_CONFIG_PARAMETERS", "'unterminated"),
        ),
        (
            "GIT_DIR=nonexistent",
            ("GIT_DIR", "/nonexistent/routediff-git-dir"),
        ),
        (
            "GIT_OBJECT_DIRECTORY=nonexistent",
            ("GIT_OBJECT_DIRECTORY", "/nonexistent/routediff-objects"),
        ),
        (
            "GIT_COMMON_DIR=nonexistent",
            ("GIT_COMMON_DIR", "/nonexistent/routediff-common"),
        ),
        (
            "GIT_CONFIG_GLOBAL=malformed",
            ("GIT_CONFIG_GLOBAL", bad_cfg_str),
        ),
        (
            "GIT_CONFIG_SYSTEM=malformed",
            ("GIT_CONFIG_SYSTEM", bad_cfg_str),
        ),
    ] {
        let out = run_script_stdin_in_with_env(
            Some(repo.path()),
            &["--stdin"],
            &shortened_main,
            &[env_pair],
        );
        assert_eq!(
            out.status.code(),
            Some(2),
            "{label} must exit 2 rather than disabling repo verification; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Corrupt .git/config in a disposable repo must also fail closed (exit 2).
    let corrupt_repo = TempRepo::new("stdin-corrupt-config");
    let cfg_path = corrupt_repo.path().join(".git/config");
    let mut cfg_contents = fs::read_to_string(&cfg_path).expect("read .git/config");
    cfg_contents.push_str("\n[corrupt\n");
    fs::write(&cfg_path, cfg_contents).expect("corrupt .git/config");
    let corrupt_out = run_script_stdin_in(Some(corrupt_repo.path()), &["--stdin"], &shortened_main);
    assert_eq!(
        corrupt_out.status.code(),
        Some(2),
        "corrupt .git/config must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&corrupt_out.stdout),
        String::from_utf8_lossy(&corrupt_out.stderr)
    );

    // 2. Non-blob object IDs (commit, tree, tag — both full and abbreviated) in index headers
    //    must fail closed (exit 2) on new, modified, deleted, and binary records.
    for (label, oid) in [
        ("head-commit-full", head_commit.as_str()),
        ("head-commit-short", &head_commit[..7]),
        ("src-tree-full", src_tree.as_str()),
        ("src-tree-short", &src_tree[..7]),
        ("annotated-tag-full", tag_obj.as_str()),
    ] {
        let new_file_patch = format!(
            concat!(
                "diff --git a/src/main.rs b/src/main.rs\n",
                "new file mode 100644\n",
                "index 0000000000000000000000000000000000000000..{oid}\n",
                "--- /dev/null\n",
                "+++ b/src/main.rs\n",
                "@@ -0,0 +1,1 @@\n",
                "+use std::process::ExitCode;\n",
            ),
            oid = oid,
        );
        let new_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &new_file_patch);
        assert_eq!(
            new_out.status.code(),
            Some(2),
            "new file with non-blob dst {label} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&new_out.stdout),
            String::from_utf8_lossy(&new_out.stderr)
        );

        let mod_old_patch = format!(
            concat!(
                "diff --git a/src/main.rs b/src/main.rs\n",
                "index {oid}..deadbeef11111111111111111111111111111111 100644\n",
                "--- a/src/main.rs\n",
                "+++ b/src/main.rs\n",
                "@@ -1,1 +1,2 @@\n",
                " use std::process::ExitCode;\n",
                "+pub const X: usize = 1;\n",
            ),
            oid = oid,
        );
        let mod_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &mod_old_patch);
        assert_eq!(
            mod_out.status.code(),
            Some(2),
            "modified file with non-blob src {label} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&mod_out.stdout),
            String::from_utf8_lossy(&mod_out.stderr)
        );

        let del_patch = format!(
            concat!(
                "diff --git a/src/main.rs b/src/main.rs\n",
                "deleted file mode 100644\n",
                "index {oid}..0000000000000000000000000000000000000000\n",
                "--- a/src/main.rs\n",
                "+++ /dev/null\n",
                "@@ -1,1 +0,0 @@\n",
                "-use std::process::ExitCode;\n",
            ),
            oid = oid,
        );
        let del_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &del_patch);
        assert_eq!(
            del_out.status.code(),
            Some(2),
            "deleted file with non-blob src {label} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&del_out.stdout),
            String::from_utf8_lossy(&del_out.stderr)
        );

        let bin_patch = format!(
            concat!(
                "diff --git a/fixtures/data.bin b/fixtures/data.bin\n",
                "new file mode 100644\n",
                "index 0000000000000000000000000000000000000000..{oid}\n",
                "Binary files /dev/null and b/fixtures/data.bin differ\n",
            ),
            oid = oid,
        );
        let bin_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &bin_patch);
        assert_eq!(
            bin_out.status.code(),
            Some(2),
            "binary record with non-blob dst {label} must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&bin_out.stdout),
            String::from_utf8_lossy(&bin_out.stderr)
        );
    }

    // 3. Ambiguous short object IDs (both blob+blob and commit+blob collisions) must exit 2.
    let commit_prefix = &head_commit[..4];
    let mut commit_colliding_blob = None;
    for i in 0u64..2_000_000 {
        let payload = format!("pub const COLLIDE_COMMIT_{i}: usize = {i};\n");
        if git_sha1_blob_hex(payload.as_bytes()).starts_with(commit_prefix) {
            commit_colliding_blob = Some(payload);
            break;
        }
    }
    let commit_colliding_blob = commit_colliding_blob.expect("find blob sharing commit 4-hex");
    let commit_col_oid = write_git_blob(&repo, commit_colliding_blob.as_bytes());
    assert!(commit_col_oid.starts_with(commit_prefix));

    let blob_prefix = &main_blob[..4];
    let mut blob_colliding_blob = None;
    for i in 0u64..2_000_000 {
        let payload = format!("pub const COLLIDE_BLOB_{i}: usize = {i};\n");
        let h = git_sha1_blob_hex(payload.as_bytes());
        if h.starts_with(blob_prefix) && h != main_blob {
            blob_colliding_blob = Some(payload);
            break;
        }
    }
    let blob_colliding_blob = blob_colliding_blob.expect("find blob sharing main_blob 4-hex");
    let blob_col_oid = write_git_blob(&repo, blob_colliding_blob.as_bytes());
    assert!(blob_col_oid.starts_with(blob_prefix));
    assert_ne!(blob_col_oid, main_blob);

    for (label, ambig) in [
        ("commit+blob-collision", commit_prefix),
        ("blob+blob-collision", blob_prefix),
    ] {
        let ambig_patch = format!(
            concat!(
                "diff --git a/src/ambig.rs b/src/ambig.rs\n",
                "new file mode 100644\n",
                "index 0000..{ambig}\n",
                "--- /dev/null\n",
                "+++ b/src/ambig.rs\n",
                "@@ -0,0 +1,1 @@\n",
                "+pub const A: usize = 1;\n",
            ),
            ambig = ambig,
        );
        let ambig_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &ambig_patch);
        assert_eq!(
            ambig_out.status.code(),
            Some(2),
            "ambiguous index hash ({label}: {ambig}) must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&ambig_out.stdout),
            String::from_utf8_lossy(&ambig_out.stderr)
        );
    }

    // 4. Hex-named branch refs must not fool object lookup:
    //    - a branch named after an unstored new file's 7-hex blob prefix does not falsely fail
    //      as a commit;
    //    - a branch matching `src/main.rs`'s 7-char blob prefix does not shadow the real blob.
    let unstored_ok_oid = git_sha1_blob_hex(b"pub fn ok() {}\n");
    let unstored_ok_prefix = &unstored_ok_oid[..7];
    repo.git(&["branch", unstored_ok_prefix]);
    repo.git(&["branch", &main_blob[..7]]);
    let hex_ref_missing = format!(
        concat!(
            "diff --git a/src/standalone.rs b/src/standalone.rs\n",
            "new file mode 100644\n",
            "index 0000000..{unstored_ok_prefix}\n",
            "--- /dev/null\n",
            "+++ b/src/standalone.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+pub fn ok() {{}}\n",
        ),
        unstored_ok_prefix = unstored_ok_prefix,
    );
    let hex_missing_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &hex_ref_missing);
    assert_eq!(
        hex_missing_out.status.code(),
        Some(0),
        "hex-named branch without matching object must not block unstored new-file patch; stderr={}",
        String::from_utf8_lossy(&hex_missing_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&hex_missing_out.stdout).contains("1 non-test src/ lines added")
    );

    let short_shadowed = format!(
        concat!(
            "diff --git a/src/main.rs b/src/main.rs\n",
            "new file mode 100644\n",
            "index 0000000..{prefix}\n",
            "--- /dev/null\n",
            "+++ b/src/main.rs\n",
            "@@ -0,0 +1,1 @@\n",
            "+use std::process::ExitCode;\n",
        ),
        prefix = &main_blob[..7],
    );
    let shadowed_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &short_shadowed);
    assert_eq!(
        shadowed_out.status.code(),
        Some(2),
        "shortened patch must still verify against real blob even with colliding branch name; stdout={}, stderr={}",
        String::from_utf8_lossy(&shadowed_out.stdout),
        String::from_utf8_lossy(&shadowed_out.stderr)
    );
}

#[test]
fn stdin_source_only_verification_and_reconstruction_regression() {
    let repo = TempRepo::new("stdin-source-only");
    repo.write_file(
        "src/lib.rs",
        concat!(
            "pub fn version() -> &'static str {\n",
            "    \"0.1.0\"\n",
            "}\n",
            "\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    #[test]\n",
            "    fn smoke_version() {\n",
            "        assert_eq!(super::version(), \"0.1.0\");\n",
            "    }\n",
            "}\n",
        ),
    );
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "seed src/lib.rs"]);

    let old_blob = String::from_utf8(repo.git(&["rev-parse", "HEAD:src/lib.rs"]).stdout)
        .expect("UTF-8 old blob")
        .trim()
        .to_string();

    // 1. Reviewer's exact unstaged-style probe: insert 400 constants after line 1 WITHOUT
    //    staging/committing so the destination blob is NOT stored in .git/objects.
    let mut updated_400 = String::from("pub fn version() -> &'static str {\n");
    for i in 0..400 {
        updated_400.push_str(&format!("pub const C{i}: usize = {i};\n"));
    }
    updated_400.push_str(concat!(
        "    \"0.1.0\"\n",
        "}\n",
        "\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    #[test]\n",
        "    fn smoke_version() {\n",
        "        assert_eq!(super::version(), \"0.1.0\");\n",
        "    }\n",
        "}\n",
    ));
    repo.write_file("src/lib.rs", &updated_400);

    let unstored_dst_oid = git_sha1_blob_hex(updated_400.as_bytes());
    let mut chk = Command::new("git");
    clear_git_repo_env(&mut chk);
    let chk_out = chk
        .current_dir(repo.path())
        .args(["cat-file", "-e", &unstored_dst_oid])
        .output()
        .expect("run git cat-file -e");
    assert!(
        !chk_out.status.success(),
        "destination blob must remain unstored for source-only test"
    );

    for extra_args in [&["--full-index"][..], &[][..]] {
        let mut args = vec![
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ];
        args.extend_from_slice(extra_args);
        args.extend_from_slice(&["HEAD", "--", "src/lib.rs"]);
        let unstaged = repo.git(&args);
        let unstaged_str = String::from_utf8_lossy(&unstaged.stdout);

        // Genuine unstaged 400-constant patch fails the cap (exit 1, 400 lines) inside and outside repo.
        let inside_ok = run_script_stdin_in(Some(repo.path()), &["--stdin"], &unstaged_str);
        assert_eq!(
            inside_ok.status.code(),
            Some(1),
            "genuine unstaged 400-line patch inside repo must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&inside_ok.stdout),
            String::from_utf8_lossy(&inside_ok.stderr)
        );
        assert!(
            String::from_utf8_lossy(&inside_ok.stderr).contains("400 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&inside_ok.stderr)
        );

        let outside_ok = run_script_stdin(&["--stdin"], &unstaged_str);
        assert_eq!(
            outside_ok.status.code(),
            Some(1),
            "standalone unstaged 400-line patch outside repo must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&outside_ok.stdout),
            String::from_utf8_lossy(&outside_ok.stderr)
        );
        assert!(
            String::from_utf8_lossy(&outside_ok.stderr).contains("400 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&outside_ok.stderr)
        );

        // Changing only the first context line to `/*` MUST fail closed (exit 2) against the
        // available source blob instead of exiting 0 with zero lines.
        let tampered_ctx =
            unstaged_str.replacen(" pub fn version() -> &'static str {\n", " /*\n", 1);
        assert_ne!(tampered_ctx, unstaged_str);
        let tampered_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &tampered_ctx);
        assert_eq!(
            tampered_out.status.code(),
            Some(2),
            "tampered context line against available source blob must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&tampered_out.stdout),
            String::from_utf8_lossy(&tampered_out.stderr)
        );

        // Standalone behavior is preserved when neither blob is available (outside repo).
        let standalone_ctx = run_script_stdin(&["--stdin"], &tampered_ctx);
        assert_eq!(
            standalone_ctx.status.code(),
            Some(0),
            "outside repo with neither blob available, standalone prefix fallback remains active; stderr={}",
            String::from_utf8_lossy(&standalone_ctx.stderr)
        );
    }

    // 2. Shortened unstaged patch (1 constant instead of 400) retaining the real source and
    //    unstored destination index header must fail closed (exit 2).
    let shortened_unstaged = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index {old_blob}..{unstored_dst_oid} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,4 +1,5 @@\n",
            " pub fn version() -> &'static str {{\n",
            "+pub const C0: usize = 0;\n",
            "     \"0.1.0\"\n",
            " }}\n",
            " \n",
        ),
        old_blob = old_blob,
        unstored_dst_oid = unstored_dst_oid,
    );
    let shortened_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened_unstaged);
    assert_eq!(
        shortened_out.status.code(),
        Some(2),
        "shortened unstaged patch contradicting unstored dst hash must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&shortened_out.stdout),
        String::from_utf8_lossy(&shortened_out.stderr)
    );

    // 3. Tampered removed line and false source EOF on unstaged patch must exit 2.
    let small_update = concat!(
        "pub fn version() -> &'static str {\n",
        "    \"0.2.0\"\n",
        "}\n",
        "\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    #[test]\n",
        "    fn smoke_version() {\n",
        "        assert_eq!(super::version(), \"0.1.0\");\n",
        "    }\n",
        "}\n",
    );
    repo.write_file("src/lib.rs", small_update);
    let small_diff = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/lib.rs",
    ]);
    let small_str = String::from_utf8_lossy(&small_diff.stdout);
    let small_ok_in = run_script_stdin_in(Some(repo.path()), &["--stdin"], &small_str);
    assert_eq!(
        small_ok_in.status.code(),
        Some(0),
        "valid small unstaged diff inside repo must pass; stderr={}",
        String::from_utf8_lossy(&small_ok_in.stderr)
    );
    assert!(String::from_utf8_lossy(&small_ok_in.stdout).contains("1 non-test src/ lines added"));

    let tampered_del = small_str.replacen("-    \"0.1.0\"\n", "-    \"0.9.9\"\n", 1);
    assert_ne!(tampered_del, small_str);
    let del_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &tampered_del);
    assert_eq!(
        del_out.status.code(),
        Some(2),
        "tampered removed line against source blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&del_out.stdout),
        String::from_utf8_lossy(&del_out.stderr)
    );

    let false_src_eof = small_str.replacen(
        "-    \"0.1.0\"\n",
        "-    \"0.1.0\"\n\\ No newline at end of file\n",
        1,
    );
    let src_eof_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &false_src_eof);
    assert_eq!(
        src_eof_out.status.code(),
        Some(2),
        "false source no-newline marker against source blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&src_eof_out.stdout),
        String::from_utf8_lossy(&src_eof_out.stderr)
    );

    // Identical blob specified with different prefix lengths (`old[..7]..old[..8]`) must exit 2.
    let same_oid_diff_len = format!(
        concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "index {short7}..{short8} 100644\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,1 +1,1 @@\n",
            "-pub fn version() -> &'static str {{\n",
            "+pub fn version() -> &'static str {{\n",
        ),
        short7 = &old_blob[..7],
        short8 = &old_blob[..8],
    );
    let same_oid_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &same_oid_diff_len);
    assert_eq!(
        same_oid_out.status.code(),
        Some(2),
        "index old/new resolving to same blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&same_oid_out.stdout),
        String::from_utf8_lossy(&same_oid_out.stderr)
    );

    // 4. Unstaged no-newline source file: genuine edit passes; stripping source EOF marker exits 2.
    repo.git(&["checkout", "--", "src/lib.rs"]);
    repo.write_file("src/nonl_src.rs", "pub fn a() {}\npub fn b() {}");
    repo.git(&["add", "src/nonl_src.rs"]);
    repo.git(&["commit", "-m", "add no-newline source"]);
    repo.write_file(
        "src/nonl_src.rs",
        "pub fn a() {}\npub fn b() {}\npub fn c() {}\n",
    );
    let nonl_unstaged = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/nonl_src.rs",
    ]);
    let nonl_str = String::from_utf8_lossy(&nonl_unstaged.stdout);
    let nonl_ok = run_script_stdin_in(Some(repo.path()), &["--stdin"], &nonl_str);
    assert_eq!(
        nonl_ok.status.code(),
        Some(0),
        "genuine unstaged edit to no-newline source blob must pass; stderr={}",
        String::from_utf8_lossy(&nonl_ok.stderr)
    );
    assert!(String::from_utf8_lossy(&nonl_ok.stdout).contains("2 non-test src/ lines added"));

    let stripped_src_eof = nonl_str.replace("\\ No newline at end of file\n", "");
    assert_ne!(stripped_src_eof, nonl_str);
    let stripped_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &stripped_src_eof);
    assert_eq!(
        stripped_out.status.code(),
        Some(2),
        "missing source no-newline marker against no-newline source blob must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&stripped_out.stdout),
        String::from_utf8_lossy(&stripped_out.stderr)
    );

    // 5. Partial -U0 unstaged diffs reconstruct the full destination from the available source blob:
    //    - 400 comment-like lines inserted deep inside a multiline raw string -> exit 1 (400 lines);
    //    - 400 code-like lines inserted deep inside a multiline block comment -> exit 0 (0 lines).
    let mut raw_base = String::from("pub const DOC: &str = r#\"\n");
    for i in 0..20 {
        raw_base.push_str(&format!("header {i}\n"));
    }
    let raw_split = raw_base.len();
    for i in 20..40 {
        raw_base.push_str(&format!("footer {i}\n"));
    }
    raw_base.push_str("\"#;\n");

    let mut cmt_base = String::from("/*\n");
    for i in 0..20 {
        cmt_base.push_str(&format!("header {i}\n"));
    }
    let cmt_split = cmt_base.len();
    for i in 20..40 {
        cmt_base.push_str(&format!("footer {i}\n"));
    }
    cmt_base.push_str("*/\npub fn kept() {}\n");

    repo.write_file("src/unstaged_raw.rs", &raw_base);
    repo.write_file("src/unstaged_cmt.rs", &cmt_base);
    repo.git(&["add", "src/unstaged_raw.rs", "src/unstaged_cmt.rs"]);
    repo.git(&[
        "commit",
        "-m",
        "seed multiline raw string and block comment",
    ]);

    let mut raw_edit = raw_base[..raw_split].to_string();
    for i in 0..400 {
        raw_edit.push_str(&format!("// raw line {i}\n"));
    }
    raw_edit.push_str(&raw_base[raw_split..]);
    repo.write_file("src/unstaged_raw.rs", &raw_edit);

    let raw_u0 = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/unstaged_raw.rs",
    ]);
    let raw_u0_str = String::from_utf8_lossy(&raw_u0.stdout);
    let raw_u0_in = run_script_stdin_in(Some(repo.path()), &["--stdin"], &raw_u0_str);
    assert_eq!(
        raw_u0_in.status.code(),
        Some(1),
        "unstaged -U0 diff inside raw string must reconstruct full dst and fail cap; stdout={}, stderr={}",
        String::from_utf8_lossy(&raw_u0_in.stdout),
        String::from_utf8_lossy(&raw_u0_in.stderr)
    );
    assert!(String::from_utf8_lossy(&raw_u0_in.stderr).contains("400 non-test src/ lines added"));

    // Outside repo, the same partial -U0 diff lacks line 1 and fails closed (exit 2).
    let raw_u0_out = run_script_stdin(&["--stdin"], &raw_u0_str);
    assert_eq!(raw_u0_out.status.code(), Some(2));

    let mut cmt_edit = cmt_base[..cmt_split].to_string();
    for i in 0..400 {
        cmt_edit.push_str(&format!("pub const COMMENTED_{i}: usize = {i};\n"));
    }
    cmt_edit.push_str(&cmt_base[cmt_split..]);
    repo.write_file("src/unstaged_cmt.rs", &cmt_edit);

    let cmt_u0 = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--unified=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/unstaged_cmt.rs",
    ]);
    let cmt_u0_in = run_script_stdin_in(
        Some(repo.path()),
        &["--stdin"],
        &String::from_utf8_lossy(&cmt_u0.stdout),
    );
    assert_eq!(
        cmt_u0_in.status.code(),
        Some(0),
        "unstaged -U0 diff inside block comment must reconstruct full dst and count 0; stderr={}",
        String::from_utf8_lossy(&cmt_u0_in.stderr)
    );
    assert!(String::from_utf8_lossy(&cmt_u0_in.stdout).contains("0 non-test src/ lines added"));

    // 6. SHA-256 repository also verifies unstaged source-only patches and catches tampered context.
    let s256_repo = TempRepo::new_sha256("stdin-source-only-sha256");
    s256_repo.write_file("src/s256.rs", "pub fn a() {}\npub fn b() {}\n");
    s256_repo.git(&["add", "src/s256.rs"]);
    s256_repo.git(&["commit", "-m", "seed sha256"]);

    s256_repo.write_file(
        "src/s256.rs",
        "pub fn a() {}\npub const X: usize = 1;\npub const Y: usize = 2;\npub fn b() {}\n",
    );
    let s256_diff = s256_repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/s256.rs",
    ]);
    let s256_str = String::from_utf8_lossy(&s256_diff.stdout);
    let s256_ok = run_script_stdin_in(Some(s256_repo.path()), &["--stdin"], &s256_str);
    assert_eq!(
        s256_ok.status.code(),
        Some(0),
        "valid SHA-256 unstaged diff must pass; stderr={}",
        String::from_utf8_lossy(&s256_ok.stderr)
    );
    assert!(String::from_utf8_lossy(&s256_ok.stdout).contains("2 non-test src/ lines added"));

    let s256_tampered = s256_str.replacen(" pub fn a() {}\n", " /*\n", 1);
    let s256_bad = run_script_stdin_in(Some(s256_repo.path()), &["--stdin"], &s256_tampered);
    assert_eq!(
        s256_bad.status.code(),
        Some(2),
        "tampered SHA-256 unstaged diff must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&s256_bad.stdout),
        String::from_utf8_lossy(&s256_bad.stderr)
    );

    let s256_short = s256_str
        .replacen("@@ -1,2 +1,4 @@", "@@ -1,2 +1,3 @@", 1)
        .replacen("+pub const Y: usize = 2;\n", "", 1);
    let s256_short_out = run_script_stdin_in(Some(s256_repo.path()), &["--stdin"], &s256_short);
    assert_eq!(
        s256_short_out.status.code(),
        Some(2),
        "shortened SHA-256 unstaged diff contradicting dst hash must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&s256_short_out.stdout),
        String::from_utf8_lossy(&s256_short_out.stderr)
    );
}

#[test]
fn stdin_fails_closed_on_missing_alternate_and_zero_exit_git_stderr() {
    let repo = TempRepo::new("stdin-missing-alternate");
    repo.write_file(
        "src/lib.rs",
        concat!(
            "pub fn version() -> &'static str {\n",
            "    \"0.1.0\"\n",
            "}\n",
        ),
    );
    repo.git(&["add", "src/lib.rs"]);
    repo.git(&["commit", "-m", "seed src/lib.rs"]);

    let mut updated_400 = String::from("pub fn version() -> &'static str {\n");
    for i in 0..400 {
        updated_400.push_str(&format!("pub const C{i}: usize = {i};\n"));
    }
    updated_400.push_str("    \"0.1.0\"\n}\n");
    repo.write_file("src/lib.rs", &updated_400);

    let unstaged = repo.git(&[
        "-c",
        "diff.noprefix=false",
        "diff",
        "--no-color",
        "--full-index",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "HEAD",
        "--",
        "src/lib.rs",
    ]);
    let unstaged_str = String::from_utf8_lossy(&unstaged.stdout);
    let tampered_ctx = unstaged_str.replacen(" pub fn version() -> &'static str {\n", " /*\n", 1);
    assert_ne!(tampered_ctx, unstaged_str);

    let empty_obj = repo.path().join("empty-objects");
    fs::create_dir_all(empty_obj.join("info")).expect("create empty object dir");
    let empty_obj_str = empty_obj.to_str().expect("UTF-8 empty_obj");
    let real_obj = repo.path().join(".git/objects");
    let real_obj_str = real_obj.to_str().expect("UTF-8 real_obj");
    let missing_alt = repo.path().join("nonexistent-alternate-objects");
    let missing_alt_str = missing_alt.to_str().expect("UTF-8 missing_alt");

    // 1. Control: empty object dir + valid alternate pointing to real .git/objects verifies
    //    both the genuine 400-line patch (exit 1) and the tampered `/*` context patch (exit 2).
    let valid_alt_env = [
        ("GIT_OBJECT_DIRECTORY", empty_obj_str),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", real_obj_str),
    ];
    let genuine_valid = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &unstaged_str,
        &valid_alt_env,
    );
    assert_eq!(
        genuine_valid.status.code(),
        Some(1),
        "genuine unstaged 400-line patch via valid alternate must exit 1; stdout={}, stderr={}",
        String::from_utf8_lossy(&genuine_valid.stdout),
        String::from_utf8_lossy(&genuine_valid.stderr)
    );
    assert!(
        String::from_utf8_lossy(&genuine_valid.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&genuine_valid.stderr)
    );

    let tampered_valid = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &tampered_ctx,
        &valid_alt_env,
    );
    assert_eq!(
        tampered_valid.status.code(),
        Some(2),
        "tampered source-only patch via valid alternate must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&tampered_valid.stdout),
        String::from_utf8_lossy(&tampered_valid.stderr)
    );

    // 2. Missing alternate via GIT_ALTERNATE_OBJECT_DIRECTORIES: Git emits stderr with exit 0;
    //    verifier must fail closed (exit 2) rather than passing the tampered patch with 0 lines.
    let broken_alt_env = [
        ("GIT_OBJECT_DIRECTORY", empty_obj_str),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", missing_alt_str),
    ];
    let tampered_broken_env = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &tampered_ctx,
        &broken_alt_env,
    );
    assert_eq!(
        tampered_broken_env.status.code(),
        Some(2),
        "missing GIT_ALTERNATE_OBJECT_DIRECTORIES must fail closed (exit 2) on tampered patch; stdout={}, stderr={}",
        String::from_utf8_lossy(&tampered_broken_env.stdout),
        String::from_utf8_lossy(&tampered_broken_env.stderr)
    );
    let genuine_broken_env = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &unstaged_str,
        &broken_alt_env,
    );
    assert_eq!(
        genuine_broken_env.status.code(),
        Some(2),
        "missing GIT_ALTERNATE_OBJECT_DIRECTORIES must fail closed (exit 2) on genuine patch too; stdout={}, stderr={}",
        String::from_utf8_lossy(&genuine_broken_env.stdout),
        String::from_utf8_lossy(&genuine_broken_env.stderr)
    );

    // 3. Missing alternate via objects/info/alternates file must also fail closed (exit 2).
    fs::write(
        empty_obj.join("info/alternates"),
        format!("{missing_alt_str}\n"),
    )
    .expect("write missing alternates file");
    let broken_alt_file_env = [("GIT_OBJECT_DIRECTORY", empty_obj_str)];
    let tampered_broken_file = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &tampered_ctx,
        &broken_alt_file_env,
    );
    assert_eq!(
        tampered_broken_file.status.code(),
        Some(2),
        "missing objects/info/alternates entry must fail closed (exit 2); stdout={}, stderr={}",
        String::from_utf8_lossy(&tampered_broken_file.stdout),
        String::from_utf8_lossy(&tampered_broken_file.stderr)
    );

    // 4. Corrupt packfile index where repository discovery succeeds cleanly (exit 0, empty stderr)
    //    but object lookup (`rev-parse --disambiguate`) emits `error: index file ... is too small`
    //    with exit 0 must also fail closed (exit 2).
    let pack_dir = empty_obj.join("pack");
    fs::create_dir_all(&pack_dir).expect("create pack dir");
    fs::remove_file(empty_obj.join("info/alternates")).expect("remove alternates file");
    fs::write(
        pack_dir.join("pack-0000000000000000000000000000000000000000.idx"),
        b"corrupt",
    )
    .expect("write corrupt idx");
    fs::write(
        pack_dir.join("pack-0000000000000000000000000000000000000000.pack"),
        b"corrupt",
    )
    .expect("write corrupt pack");
    let tampered_corrupt_pack = run_script_stdin_in_with_env(
        Some(repo.path()),
        &["--stdin"],
        &tampered_ctx,
        &[("GIT_OBJECT_DIRECTORY", empty_obj_str)],
    );
    assert_eq!(
        tampered_corrupt_pack.status.code(),
        Some(2),
        "corrupt packfile emitting stderr during exit-0 object lookup must fail closed (exit 2); stdout={}, stderr={}",
        String::from_utf8_lossy(&tampered_corrupt_pack.stdout),
        String::from_utf8_lossy(&tampered_corrupt_pack.stderr)
    );
}

#[test]
fn stdin_verifies_unstored_new_file_patches_in_sha1_and_sha256_and_preserves_standalone() {
    let mut body_400 = String::new();
    for i in 0..400 {
        body_400.push_str(&format!("pub const C{i}: usize = {i};\n"));
    }

    for (fmt_label, repo, expected_sha1) in [
        (
            "sha1",
            TempRepo::new("stdin-unstored-new-sha1"),
            Some("9907b003d748cec935b639988135cf3e0d791338"),
        ),
        (
            "sha256",
            TempRepo::new_sha256("stdin-unstored-new-sha256"),
            None,
        ),
    ] {
        repo.write_file("src/new400.rs", &body_400);
        // Intent-to-add keeps the new file blob unstored while letting `git diff` compute its OID.
        repo.git(&["add", "-N", "src/new400.rs"]);

        let full_diff = repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            "src/new400.rs",
        ]);
        let full_str = String::from_utf8_lossy(&full_diff.stdout).into_owned();
        let index_line = full_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("full index header in new-file diff");
        let (zero_oid, full_oid) = index_line
            .strip_prefix("index ")
            .expect("index prefix")
            .split_once("..")
            .expect("old..new");
        if let Some(expected) = expected_sha1 {
            assert_eq!(
                full_oid, expected,
                "SHA-1 400-constant new-file OID must match expected probe OID"
            );
        } else {
            assert_eq!(
                full_oid.len(),
                64,
                "SHA-256 new-file OID must be 64 hex chars: {full_oid}"
            );
        }

        // Confirm the destination blob is genuinely unstored in .git/objects.
        let mut chk = Command::new("git");
        clear_git_repo_env(&mut chk);
        let chk_out = chk
            .current_dir(repo.path())
            .args(["cat-file", "-e", full_oid])
            .output()
            .expect("run git cat-file -e");
        assert!(
            !chk_out.status.success(),
            "{fmt_label}: destination blob must remain unstored for this regression"
        );

        let abbrev_diff = repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            "src/new400.rs",
        ]);
        let abbrev_str = String::from_utf8_lossy(&abbrev_diff.stdout).into_owned();
        let abbrev_idx = abbrev_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("abbreviated index header");

        for (mode_label, patch_str, idx_hdr) in [
            ("full-index", full_str.as_str(), index_line),
            ("abbreviated-index", abbrev_str.as_str(), abbrev_idx),
        ] {
            // 1. Genuine unstored 400-constant new-file patch fails the cap (exit 1, 400 lines)
            //    both inside the repository and standalone outside any repository.
            let inside_genuine = run_script_stdin_in(Some(repo.path()), &["--stdin"], patch_str);
            assert_eq!(
                inside_genuine.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: genuine unstored 400-line new-file patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&inside_genuine.stdout),
                String::from_utf8_lossy(&inside_genuine.stderr)
            );
            assert!(
                String::from_utf8_lossy(&inside_genuine.stderr)
                    .contains("400 non-test src/ lines added"),
                "stderr={}",
                String::from_utf8_lossy(&inside_genuine.stderr)
            );

            let standalone_genuine = run_script_stdin(&["--stdin"], patch_str);
            assert_eq!(
                standalone_genuine.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: standalone 400-line new-file patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&standalone_genuine.stdout),
                String::from_utf8_lossy(&standalone_genuine.stderr)
            );

            // 2. Shortened 1-constant new-file patch retaining the 400-constant index header
            //    must exit 2 inside the repo, while preserving standalone handling outside.
            let shortened = format!(
                concat!(
                    "diff --git a/src/new400.rs b/src/new400.rs\n",
                    "new file mode 100644\n",
                    "{idx_hdr}\n",
                    "--- /dev/null\n",
                    "+++ b/src/new400.rs\n",
                    "@@ -0,0 +1,1 @@\n",
                    "+pub const C0: usize = 0;\n",
                ),
                idx_hdr = idx_hdr,
            );
            let inside_short = run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened);
            assert_eq!(
                inside_short.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: shortened unstored new-file patch contradicting dst OID must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&inside_short.stdout),
                String::from_utf8_lossy(&inside_short.stderr)
            );

            let standalone_short = run_script_stdin(&["--stdin"], &shortened);
            assert_eq!(
                standalone_short.status.code(),
                Some(0),
                "{fmt_label} {mode_label}: standalone mode without repository must preserve new-file handling; stderr={}",
                String::from_utf8_lossy(&standalone_short.stderr)
            );
            assert!(
                String::from_utf8_lossy(&standalone_short.stdout)
                    .contains("1 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&standalone_short.stdout)
            );
        }

        // 3. Spurious `\ No newline at end of file` on newline-terminated unstored new file exits 2.
        let spurious_eof = format!("{full_str}\\ No newline at end of file\n");
        let spurious_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &spurious_eof);
        assert_eq!(
            spurious_out.status.code(),
            Some(2),
            "{fmt_label}: spurious no-newline marker on unstored new file must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&spurious_out.stdout),
            String::from_utf8_lossy(&spurious_out.stderr)
        );

        // 4. Genuine unstored no-newline new file passes; stripping its EOF marker exits 2.
        repo.write_file(
            "src/nonl_new.rs",
            "pub const A: usize = 1;\npub const B: usize = 2;",
        );
        repo.git(&["add", "-N", "src/nonl_new.rs"]);
        let nonl_new_diff = repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            "src/nonl_new.rs",
        ]);
        let nonl_new_str = String::from_utf8_lossy(&nonl_new_diff.stdout);
        let nonl_ok = run_script_stdin_in(Some(repo.path()), &["--stdin"], &nonl_new_str);
        assert_eq!(
            nonl_ok.status.code(),
            Some(0),
            "{fmt_label}: genuine unstored no-newline new file must pass; stderr={}",
            String::from_utf8_lossy(&nonl_ok.stderr)
        );
        assert!(String::from_utf8_lossy(&nonl_ok.stdout).contains("2 non-test src/ lines added"));
        let nonl_stripped = nonl_new_str.replace("\\ No newline at end of file\n", "");
        assert_ne!(nonl_stripped, nonl_new_str);
        let nonl_bad = run_script_stdin_in(Some(repo.path()), &["--stdin"], &nonl_stripped);
        assert_eq!(
            nonl_bad.status.code(),
            Some(2),
            "{fmt_label}: stripped no-newline marker on unstored new file must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&nonl_bad.stdout),
            String::from_utf8_lossy(&nonl_bad.stderr)
        );

        // 5. Shortened unstored deleted-file patch retaining the 400-constant source OID exits 2.
        let shortened_del = format!(
            concat!(
                "diff --git a/src/gone400.rs b/src/gone400.rs\n",
                "deleted file mode 100644\n",
                "index {full_oid}..{zero_oid}\n",
                "--- a/src/gone400.rs\n",
                "+++ /dev/null\n",
                "@@ -1,1 +0,0 @@\n",
                "-pub const C0: usize = 0;\n",
            ),
            full_oid = full_oid,
            zero_oid = zero_oid,
        );
        let del_bad = run_script_stdin_in(Some(repo.path()), &["--stdin"], &shortened_del);
        assert_eq!(
            del_bad.status.code(),
            Some(2),
            "{fmt_label}: shortened unstored deleted-file patch contradicting src OID must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&del_bad.stdout),
            String::from_utf8_lossy(&del_bad.stderr)
        );

        // 6. Non-counted submodule new-file entry (`160000`) inside repo still passes cleanly.
        let sub_patch = format!(
            concat!(
                "diff --git a/vendor/sub b/vendor/sub\n",
                "new file mode 160000\n",
                "index {zero_oid}..{full_oid}\n",
                "--- /dev/null\n",
                "+++ b/vendor/sub\n",
                "@@ -0,0 +1 @@\n",
                "+Subproject commit {full_oid}\n",
            ),
            zero_oid = zero_oid,
            full_oid = full_oid,
        );
        let sub_ok = run_script_stdin_in(Some(repo.path()), &["--stdin"], &sub_patch);
        assert_eq!(
            sub_ok.status.code(),
            Some(0),
            "{fmt_label}: non-counted submodule new-file entry must pass; stderr={}",
            String::from_utf8_lossy(&sub_ok.stderr)
        );

        // 7. Destination-only verification: once `src/new400.rs` is stored, forging an unstored
        //    source OID to hide 399 of 400 lines must exit 2, while a genuine patch from an
        //    unstored source OID to the stored destination blob still verifies accurately.
        let stored_oid = write_git_blob(&repo, body_400.as_bytes());
        assert_eq!(stored_oid, full_oid);
        let fake_old_oid = "deadbeef".repeat(full_oid.len() / 8);
        let forged_dst_only = format!(
            concat!(
                "diff --git a/src/new400.rs b/src/new400.rs\n",
                "index {fake_old_oid}..{stored_oid} 100644\n",
                "--- a/src/new400.rs\n",
                "+++ b/src/new400.rs\n",
                "@@ -1,1 +1,1 @@\n",
                "-pub const FAKE: usize = 0;\n",
                "+pub const C0: usize = 0;\n",
            ),
            fake_old_oid = fake_old_oid,
            stored_oid = stored_oid,
        );
        let forged_dst_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &forged_dst_only);
        assert_eq!(
            forged_dst_out.status.code(),
            Some(2),
            "{fmt_label}: forged unstored source OID against stored dst blob must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&forged_dst_out.stdout),
            String::from_utf8_lossy(&forged_dst_out.stderr)
        );

        let unstored_prev_body = body_400.replacen(
            "pub const C0: usize = 0;\n",
            "pub const PREV0: usize = 0;\n",
            1,
        );
        let mut ho_cmd = Command::new("git");
        clear_git_repo_env(&mut ho_cmd);
        let mut ho_child = ho_cmd
            .current_dir(repo.path())
            .args(["hash-object", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn git hash-object");
        ho_child
            .stdin
            .take()
            .expect("stdin")
            .write_all(unstored_prev_body.as_bytes())
            .expect("write prev body");
        let ho_out = ho_child.wait_with_output().expect("wait git hash-object");
        assert!(ho_out.status.success());
        let genuine_unstored_old = String::from_utf8(ho_out.stdout)
            .expect("UTF-8 hash")
            .trim()
            .to_string();
        let genuine_dst_only = format!(
            concat!(
                "diff --git a/src/new400.rs b/src/new400.rs\n",
                "index {genuine_unstored_old}..{stored_oid} 100644\n",
                "--- a/src/new400.rs\n",
                "+++ b/src/new400.rs\n",
                "@@ -1,1 +1,1 @@\n",
                "-pub const PREV0: usize = 0;\n",
                "+pub const C0: usize = 0;\n",
            ),
            genuine_unstored_old = genuine_unstored_old,
            stored_oid = stored_oid,
        );
        let genuine_dst_out =
            run_script_stdin_in(Some(repo.path()), &["--stdin"], &genuine_dst_only);
        assert_eq!(
            genuine_dst_out.status.code(),
            Some(0),
            "{fmt_label}: genuine patch from unstored source OID to stored dst blob must pass; stderr={}",
            String::from_utf8_lossy(&genuine_dst_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&genuine_dst_out.stdout)
                .contains("1 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&genuine_dst_out.stdout)
        );
    }
}

fn hash_git_blob_unstored(repo: &TempRepo, content: &[u8]) -> String {
    let mut cmd = Command::new("git");
    clear_git_repo_env(&mut cmd);
    let mut child = cmd
        .current_dir(repo.path())
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git hash-object");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(content)
        .expect("write blob bytes");
    let out = child.wait_with_output().expect("wait git hash-object");
    assert!(
        out.status.success(),
        "git hash-object failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("UTF-8 blob hash")
        .trim()
        .to_string()
}

fn assert_blob_absent(repo: &TempRepo, oid: &str, label: &str) {
    let mut chk = Command::new("git");
    clear_git_repo_env(&mut chk);
    let chk_out = chk
        .current_dir(repo.path())
        .args(["cat-file", "-e", oid])
        .output()
        .expect("run git cat-file -e");
    assert!(
        !chk_out.status.success(),
        "{label}: blob {oid} must remain absent from target repository"
    );
}

#[test]
fn stdin_verifies_complete_modifications_with_neither_blob_stored() {
    let src_no_nl = "// header\npub fn kept() {}";
    let src_with_nl = "// header\npub fn kept() {}\n";

    let mut dst_no_nl = String::from("// header\n");
    let mut dst_with_nl = String::from("// header\n");
    for i in 0..400 {
        let line = format!("pub const C{i}: usize = {i};\n");
        dst_no_nl.push_str(&line);
        dst_with_nl.push_str(&line);
    }
    dst_no_nl.push_str("pub fn kept() {}");
    dst_with_nl.push_str("pub fn kept() {}\n");

    for (fmt_label, use_sha256, expected_sha1_pair) in [
        (
            "sha1",
            false,
            Some((
                "31438a0f1b8c0db72a05181b9ac8c3c6cf24b20b",
                "a04b310aee216320814739689f29d592ffe0861b",
            )),
        ),
        ("sha256", true, None),
    ] {
        // Use a separate generator repo to create real Git diffs, then verify them inside a
        // fresh target repo that stores NEITHER the source NOR the destination blob.
        let gen_repo = if use_sha256 {
            TempRepo::new_sha256("complete-mod-gen-sha256")
        } else {
            TempRepo::new("complete-mod-gen-sha1")
        };
        let target_repo = if use_sha256 {
            TempRepo::new_sha256("complete-mod-target-sha256")
        } else {
            TempRepo::new("complete-mod-target-sha1")
        };

        // 1. Reviewer's exact probe: both source and destination omit trailing newline, so the
        //    hunk starts at line 1 and ends with a context `\ No newline at end of file` marker.
        gen_repo.write_file("src/mod400.rs", src_no_nl);
        gen_repo.git(&["add", "src/mod400.rs"]);
        gen_repo.git(&["commit", "-m", "seed no-newline base"]);
        gen_repo.write_file("src/mod400.rs", &dst_no_nl);

        let full_ctx_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let full_ctx_str = String::from_utf8_lossy(&full_ctx_diff.stdout).into_owned();
        let abbrev_ctx_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let abbrev_ctx_str = String::from_utf8_lossy(&abbrev_ctx_diff.stdout).into_owned();

        let src_oid = hash_git_blob_unstored(&target_repo, src_no_nl.as_bytes());
        let dst_oid = hash_git_blob_unstored(&target_repo, dst_no_nl.as_bytes());
        if let Some((exp_src, exp_dst)) = expected_sha1_pair {
            assert_eq!(src_oid, exp_src);
            assert_eq!(dst_oid, exp_dst);
        } else {
            assert_eq!(src_oid.len(), 64);
            assert_eq!(dst_oid.len(), 64);
        }
        assert_blob_absent(&target_repo, &src_oid, fmt_label);
        assert_blob_absent(&target_repo, &dst_oid, fmt_label);

        let full_idx_line = full_ctx_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("full index line");
        let abbrev_idx_line = abbrev_ctx_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("abbreviated index line");

        for (mode_label, patch_str, idx_line) in [
            ("full-index", full_ctx_str.as_str(), full_idx_line),
            (
                "abbreviated-index",
                abbrev_ctx_str.as_str(),
                abbrev_idx_line,
            ),
        ] {
            // 1a. Genuine 400-constant complete patch fails the cap (exit 1, 400 lines) both
            //     inside the repo (neither blob stored) and standalone outside any repo.
            let inside_genuine =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], patch_str);
            assert_eq!(
                inside_genuine.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: genuine complete unstored modification must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&inside_genuine.stdout),
                String::from_utf8_lossy(&inside_genuine.stderr)
            );
            assert!(
                String::from_utf8_lossy(&inside_genuine.stderr)
                    .contains("400 non-test src/ lines added"),
                "stderr={}",
                String::from_utf8_lossy(&inside_genuine.stderr)
            );

            let standalone_genuine = run_script_stdin(&["--stdin"], patch_str);
            assert_eq!(
                standalone_genuine.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: standalone complete 400-line patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&standalone_genuine.stdout),
                String::from_utf8_lossy(&standalone_genuine.stderr)
            );
            assert!(
                String::from_utf8_lossy(&standalone_genuine.stderr)
                    .contains("400 non-test src/ lines added"),
                "stderr={}",
                String::from_utf8_lossy(&standalone_genuine.stderr)
            );

            // 1b. Tampering only the first context line to `/*` while keeping the original index
            //     header must exit 2 inside the repo, while preserving standalone behavior outside.
            let tampered_ctx = patch_str.replacen(" // header\n", " /*\n", 1);
            assert_ne!(tampered_ctx, patch_str);
            let inside_tampered =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &tampered_ctx);
            assert_eq!(
                inside_tampered.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: tampered context on complete unstored modification must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&inside_tampered.stdout),
                String::from_utf8_lossy(&inside_tampered.stderr)
            );

            let standalone_tampered = run_script_stdin(&["--stdin"], &tampered_ctx);
            assert_eq!(
                standalone_tampered.status.code(),
                Some(0),
                "{fmt_label} {mode_label}: standalone mode outside repo must preserve non-hash fallback; stderr={}",
                String::from_utf8_lossy(&standalone_tampered.stderr)
            );
            assert!(
                String::from_utf8_lossy(&standalone_tampered.stdout)
                    .contains("0 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&standalone_tampered.stdout)
            );

            // 1c. Shortening the hunk to 1 constant while keeping the original index header must
            //     exit 2 inside the repo, while preserving standalone behavior outside.
            let shortened = format!(
                concat!(
                    "diff --git a/src/mod400.rs b/src/mod400.rs\n",
                    "{idx_line}\n",
                    "--- a/src/mod400.rs\n",
                    "+++ b/src/mod400.rs\n",
                    "@@ -1,2 +1,3 @@\n",
                    " // header\n",
                    "+pub const C0: usize = 0;\n",
                    " pub fn kept() {{}}\n",
                    "\\ No newline at end of file\n",
                ),
                idx_line = idx_line,
            );
            let inside_short =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &shortened);
            assert_eq!(
                inside_short.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: shortened complete unstored modification must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&inside_short.stdout),
                String::from_utf8_lossy(&inside_short.stderr)
            );

            let standalone_short = run_script_stdin(&["--stdin"], &shortened);
            assert_eq!(
                standalone_short.status.code(),
                Some(0),
                "{fmt_label} {mode_label}: standalone shortened patch outside repo must pass; stderr={}",
                String::from_utf8_lossy(&standalone_short.stderr)
            );
            assert!(
                String::from_utf8_lossy(&standalone_short.stdout)
                    .contains("1 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&standalone_short.stdout)
            );
        }

        // 1d. Recomputing index_new to match a tampered `/*` destination while retaining the
        //     original index_old must still exit 2 via reconstruct_src_from_dst verification.
        let tampered_dst_body = dst_no_nl.replacen("// header\n", "/*\n", 1);
        let tampered_dst_oid = hash_git_blob_unstored(&target_repo, tampered_dst_body.as_bytes());
        assert_blob_absent(&target_repo, &tampered_dst_oid, fmt_label);
        let forged_dst_oid_patch = full_ctx_str
            .replacen(&dst_oid, &tampered_dst_oid, 1)
            .replacen(" // header\n", " /*\n", 1);
        let forged_src_check = run_script_stdin_in(
            Some(target_repo.path()),
            &["--stdin"],
            &forged_dst_oid_patch,
        );
        assert_eq!(
            forged_src_check.status.code(),
            Some(2),
            "{fmt_label}: matching forged dst OID with mismatched src OID must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&forged_src_check.stdout),
            String::from_utf8_lossy(&forged_src_check.stderr)
        );

        // 1e. Forged deletion-only complete modification retaining original index hashes exits 2.
        let forged_del_only = format!(
            concat!(
                "diff --git a/src/mod400.rs b/src/mod400.rs\n",
                "{full_idx_line}\n",
                "--- a/src/mod400.rs\n",
                "+++ b/src/mod400.rs\n",
                "@@ -1,2 +1,1 @@\n",
                "-// header\n",
                " pub fn kept() {{}}\n",
                "\\ No newline at end of file\n",
            ),
            full_idx_line = full_idx_line,
        );
        let del_only_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &forged_del_only);
        assert_eq!(
            del_only_out.status.code(),
            Some(2),
            "{fmt_label}: forged deletion-only complete modification must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&del_only_out.stdout),
            String::from_utf8_lossy(&del_only_out.stderr)
        );

        // 2. Source-EOF-only complete modification (source omits trailing newline, destination
        //    adds 400 constants AND adds a trailing newline so src_eof=true, dst_eof=false).
        gen_repo.write_file("src/mod400.rs", &dst_with_nl);
        let src_eof_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let src_eof_str = String::from_utf8_lossy(&src_eof_diff.stdout).into_owned();
        let dst_with_nl_oid = hash_git_blob_unstored(&target_repo, dst_with_nl.as_bytes());
        assert_blob_absent(&target_repo, &dst_with_nl_oid, fmt_label);

        let src_eof_genuine =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &src_eof_str);
        assert_eq!(
            src_eof_genuine.status.code(),
            Some(1),
            "{fmt_label}: genuine src-EOF-only 400-line patch must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&src_eof_genuine.stdout),
            String::from_utf8_lossy(&src_eof_genuine.stderr)
        );
        assert!(
            String::from_utf8_lossy(&src_eof_genuine.stderr)
                .contains("401 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&src_eof_genuine.stderr)
        );
        let src_eof_standalone = run_script_stdin(&["--stdin"], &src_eof_str);
        assert_eq!(
            src_eof_standalone.status.code(),
            Some(1),
            "{fmt_label}: standalone src-EOF-only patch must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&src_eof_standalone.stdout),
            String::from_utf8_lossy(&src_eof_standalone.stderr)
        );
        assert!(
            String::from_utf8_lossy(&src_eof_standalone.stderr)
                .contains("401 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&src_eof_standalone.stderr)
        );

        let src_eof_tampered_ctx = src_eof_str.replacen(" // header\n", " /*\n", 1);
        assert_ne!(src_eof_tampered_ctx, src_eof_str);
        let src_eof_ctx_out = run_script_stdin_in(
            Some(target_repo.path()),
            &["--stdin"],
            &src_eof_tampered_ctx,
        );
        assert_eq!(
            src_eof_ctx_out.status.code(),
            Some(2),
            "{fmt_label}: tampered context on src-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&src_eof_ctx_out.stdout),
            String::from_utf8_lossy(&src_eof_ctx_out.stderr)
        );

        let src_eof_tampered_del =
            src_eof_str.replacen("-pub fn kept() {}\n", "-pub fn tampered() {}\n", 1);
        assert_ne!(src_eof_tampered_del, src_eof_str);
        let src_eof_del_out = run_script_stdin_in(
            Some(target_repo.path()),
            &["--stdin"],
            &src_eof_tampered_del,
        );
        assert_eq!(
            src_eof_del_out.status.code(),
            Some(2),
            "{fmt_label}: tampered removed line on src-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&src_eof_del_out.stdout),
            String::from_utf8_lossy(&src_eof_del_out.stderr)
        );

        let src_eof_idx = src_eof_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("src-eof index line");
        let src_eof_short = format!(
            concat!(
                "diff --git a/src/mod400.rs b/src/mod400.rs\n",
                "{src_eof_idx}\n",
                "--- a/src/mod400.rs\n",
                "+++ b/src/mod400.rs\n",
                "@@ -1,2 +1,3 @@\n",
                " // header\n",
                "-pub fn kept() {{}}\n",
                "\\ No newline at end of file\n",
                "+pub const C0: usize = 0;\n",
                "+pub fn kept() {{}}\n",
            ),
            src_eof_idx = src_eof_idx,
        );
        let src_eof_short_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &src_eof_short);
        assert_eq!(
            src_eof_short_out.status.code(),
            Some(2),
            "{fmt_label}: shortened src-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&src_eof_short_out.stdout),
            String::from_utf8_lossy(&src_eof_short_out.stderr)
        );

        // 3. Destination-EOF-only complete modification (source ends with newline, destination
        //    inserts 400 constants AND removes trailing newline so dst_eof=true, src_eof=false).
        gen_repo.write_file("src/mod400_nl.rs", src_with_nl);
        gen_repo.git(&["add", "src/mod400_nl.rs"]);
        gen_repo.git(&["commit", "-m", "seed newline-terminated base"]);
        gen_repo.write_file("src/mod400_nl.rs", &dst_no_nl);
        let dst_eof_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400_nl.rs",
        ]);
        let dst_eof_str = String::from_utf8_lossy(&dst_eof_diff.stdout).into_owned();
        let src_with_nl_oid = hash_git_blob_unstored(&target_repo, src_with_nl.as_bytes());
        assert_blob_absent(&target_repo, &src_with_nl_oid, fmt_label);

        let dst_eof_genuine =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_eof_str);
        assert_eq!(
            dst_eof_genuine.status.code(),
            Some(1),
            "{fmt_label}: genuine dst-EOF-only 400-line patch must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&dst_eof_genuine.stdout),
            String::from_utf8_lossy(&dst_eof_genuine.stderr)
        );
        assert!(
            String::from_utf8_lossy(&dst_eof_genuine.stderr)
                .contains("401 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&dst_eof_genuine.stderr)
        );
        let dst_eof_standalone = run_script_stdin(&["--stdin"], &dst_eof_str);
        assert_eq!(
            dst_eof_standalone.status.code(),
            Some(1),
            "{fmt_label}: standalone dst-EOF-only patch must exit 1; stdout={}, stderr={}",
            String::from_utf8_lossy(&dst_eof_standalone.stdout),
            String::from_utf8_lossy(&dst_eof_standalone.stderr)
        );
        assert!(
            String::from_utf8_lossy(&dst_eof_standalone.stderr)
                .contains("401 non-test src/ lines added"),
            "stderr={}",
            String::from_utf8_lossy(&dst_eof_standalone.stderr)
        );

        let dst_eof_idx = dst_eof_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("dst-eof index line");
        let dst_eof_short = format!(
            concat!(
                "diff --git a/src/mod400_nl.rs b/src/mod400_nl.rs\n",
                "{dst_eof_idx}\n",
                "--- a/src/mod400_nl.rs\n",
                "+++ b/src/mod400_nl.rs\n",
                "@@ -1,2 +1,3 @@\n",
                " // header\n",
                "-pub fn kept() {{}}\n",
                "+pub const C0: usize = 0;\n",
                "+pub fn kept() {{}}\n",
                "\\ No newline at end of file\n",
            ),
            dst_eof_idx = dst_eof_idx,
        );
        let dst_eof_short_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_eof_short);
        assert_eq!(
            dst_eof_short_out.status.code(),
            Some(2),
            "{fmt_label}: shortened dst-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&dst_eof_short_out.stdout),
            String::from_utf8_lossy(&dst_eof_short_out.stderr)
        );

        let dst_eof_tampered = dst_eof_str.replacen(" // header\n", " /*\n", 1);
        let dst_eof_bad =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_eof_tampered);
        assert_eq!(
            dst_eof_bad.status.code(),
            Some(2),
            "{fmt_label}: tampered context on dst-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&dst_eof_bad.stdout),
            String::from_utf8_lossy(&dst_eof_bad.stderr)
        );

        let dst_eof_tampered_del =
            dst_eof_str.replacen("-pub fn kept() {}\n", "-pub fn tampered() {}\n", 1);
        let dst_eof_del_bad = run_script_stdin_in(
            Some(target_repo.path()),
            &["--stdin"],
            &dst_eof_tampered_del,
        );
        assert_eq!(
            dst_eof_del_bad.status.code(),
            Some(2),
            "{fmt_label}: tampered removed line on dst-EOF-only patch must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&dst_eof_del_bad.stdout),
            String::from_utf8_lossy(&dst_eof_del_bad.stderr)
        );

        // 4. No-op complete modification (identical src and dst bytes) exits 2 both inside repo
        //    and standalone.
        let noop_complete = concat!(
            "diff --git a/src/noop.rs b/src/noop.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/noop.rs\n",
            "+++ b/src/noop.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn kept() {}\n",
            "\\ No newline at end of file\n",
            "+pub fn kept() {}\n",
            "\\ No newline at end of file\n",
        );
        let noop_in = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], noop_complete);
        assert_eq!(
            noop_in.status.code(),
            Some(2),
            "{fmt_label}: no-op complete modification inside repo must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&noop_in.stdout),
            String::from_utf8_lossy(&noop_in.stderr)
        );
        let noop_out = run_script_stdin(&["--stdin"], noop_complete);
        assert_eq!(
            noop_out.status.code(),
            Some(2),
            "{fmt_label}: no-op complete modification standalone must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&noop_out.stdout),
            String::from_utf8_lossy(&noop_out.stderr)
        );
    }
}

#[test]
fn stdin_verifies_newline_terminated_modifications_with_neither_blob_stored() {
    let src_with_nl = "// header\npub fn kept() {}\n";
    let src_no_nl = "// header\npub fn kept() {}";

    let mut dst_with_nl = String::from("// header\n");
    let mut dst_no_nl = String::from("// header\n");
    for i in 0..400 {
        let line = format!("pub const C{i}: usize = {i};\n");
        dst_with_nl.push_str(&line);
        dst_no_nl.push_str(&line);
    }
    dst_with_nl.push_str("pub fn kept() {}\n");
    dst_no_nl.push_str("pub fn kept() {}");

    for (fmt_label, use_sha256, expected_sha1_triple) in [
        (
            "sha1",
            false,
            Some((
                "2536bf0d91f847afb3fb0b009a314bbd7fa8ec40",
                "5e92375eddba70b8872dcd4657c7efe76f6b9509",
                "13c089235bfa98bcefbc39fd0102dd59d872ff16",
            )),
        ),
        ("sha256", true, None),
    ] {
        let gen_repo = if use_sha256 {
            TempRepo::new_sha256("nl-mod-gen-sha256")
        } else {
            TempRepo::new("nl-mod-gen-sha1")
        };
        let target_repo = if use_sha256 {
            TempRepo::new_sha256("nl-mod-target-sha256")
        } else {
            TempRepo::new("nl-mod-target-sha1")
        };

        // 1. Reviewer's exact newline-terminated probe (neither blob stored in target_repo).
        gen_repo.write_file("src/mod400.rs", src_with_nl);
        gen_repo.git(&["add", "src/mod400.rs"]);
        gen_repo.git(&["commit", "-m", "seed newline-terminated base"]);
        gen_repo.write_file("src/mod400.rs", &dst_with_nl);

        let full_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--full-index",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let full_str = String::from_utf8_lossy(&full_diff.stdout).into_owned();
        let abbrev_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--abbrev=7",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let abbrev_str = String::from_utf8_lossy(&abbrev_diff.stdout).into_owned();
        let abbrev5_diff = gen_repo.git(&[
            "-c",
            "diff.noprefix=false",
            "-c",
            "core.abbrev=5",
            "diff",
            "--no-color",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
            "src/mod400.rs",
        ]);
        let abbrev5_str = String::from_utf8_lossy(&abbrev5_diff.stdout).into_owned();
        for patch in [&full_str, &abbrev_str, &abbrev5_str] {
            assert!(
                !patch.contains("\\ No newline at end of file"),
                "{fmt_label}: newline-terminated diff must not contain no-newline markers"
            );
        }

        let src_oid = hash_git_blob_unstored(&target_repo, src_with_nl.as_bytes());
        let dst_oid = hash_git_blob_unstored(&target_repo, dst_with_nl.as_bytes());
        let short_dst_oid = hash_git_blob_unstored(
            &target_repo,
            b"// header\npub const C0: usize = 0;\npub fn kept() {}\n",
        );
        if let Some((exp_src, exp_dst, exp_short_dst)) = expected_sha1_triple {
            assert_eq!(src_oid, exp_src);
            assert_eq!(dst_oid, exp_dst);
            assert_eq!(short_dst_oid, exp_short_dst);
            assert!(
                abbrev_str.contains("index 2536bf0..5e92375 100644\n"),
                "expected 7-char abbreviated index header, got:\n{abbrev_str}"
            );
            assert!(
                abbrev5_str.contains("index 2536b..5e923 100644\n"),
                "expected 5-char abbreviated index header, got:\n{abbrev5_str}"
            );
        } else {
            assert_eq!(src_oid.len(), 64);
            assert_eq!(dst_oid.len(), 64);
            assert_eq!(short_dst_oid.len(), 64);
        }
        assert_blob_absent(&target_repo, &src_oid, fmt_label);
        assert_blob_absent(&target_repo, &dst_oid, fmt_label);
        assert_blob_absent(&target_repo, &short_dst_oid, fmt_label);

        let tampered_dst_body = dst_with_nl.replacen("// header\n", "/*\n", 1);
        let tampered_dst_oid = hash_git_blob_unstored(&target_repo, tampered_dst_body.as_bytes());
        assert_blob_absent(&target_repo, &tampered_dst_oid, fmt_label);

        let full_idx_line = full_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("full index line");
        let abbrev_idx_line = abbrev_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("abbreviated index line");
        let abbrev5_idx_line = abbrev5_str
            .lines()
            .find(|l| l.starts_with("index "))
            .expect("5-char abbreviated index line");

        for (mode_label, genuine_str, idx_line) in [
            ("full-index", full_str.as_str(), full_idx_line),
            ("abbreviated-index", abbrev_str.as_str(), abbrev_idx_line),
            ("abbrev5-index", abbrev5_str.as_str(), abbrev5_idx_line),
        ] {
            let idx_pair = idx_line
                .strip_prefix("index ")
                .expect("index prefix")
                .split_whitespace()
                .next()
                .expect("index hash pair");
            let (idx_old_tok, idx_new_tok) = idx_pair.split_once("..").expect("old..new");
            assert!(src_oid.starts_with(idx_old_tok));
            assert!(dst_oid.starts_with(idx_new_tok));
            let tampered_dst_tok = &tampered_dst_oid[..idx_new_tok.len()];

            // 1a. Genuine 400-line patch fails the cap (exit 1, 400 lines) inside repo & standalone.
            let genuine_in =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], genuine_str);
            assert_eq!(
                genuine_in.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: genuine newline-terminated 400-line patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&genuine_in.stdout),
                String::from_utf8_lossy(&genuine_in.stderr)
            );
            assert!(
                String::from_utf8_lossy(&genuine_in.stderr)
                    .contains("400 non-test src/ lines added"),
                "stderr={}",
                String::from_utf8_lossy(&genuine_in.stderr)
            );

            let genuine_standalone = run_script_stdin(&["--stdin"], genuine_str);
            assert_eq!(
                genuine_standalone.status.code(),
                Some(1),
                "{fmt_label} {mode_label}: standalone newline-terminated 400-line patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&genuine_standalone.stdout),
                String::from_utf8_lossy(&genuine_standalone.stderr)
            );
            assert!(
                String::from_utf8_lossy(&genuine_standalone.stderr)
                    .contains("400 non-test src/ lines added"),
                "stderr={}",
                String::from_utf8_lossy(&genuine_standalone.stderr)
            );

            // 1b. Shortened 1-constant hunk retaining original index header must exit 2 inside
            //     target_repo while preserving standalone behavior outside any repo.
            let shortened = format!(
                concat!(
                    "diff --git a/src/mod400.rs b/src/mod400.rs\n",
                    "{idx_line}\n",
                    "--- a/src/mod400.rs\n",
                    "+++ b/src/mod400.rs\n",
                    "@@ -1,2 +1,3 @@\n",
                    " // header\n",
                    "+pub const C0: usize = 0;\n",
                    " pub fn kept() {{}}\n",
                ),
                idx_line = idx_line,
            );
            let short_in = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &shortened);
            assert_eq!(
                short_in.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: shortened newline-terminated patch must exit 2 inside repo; stdout={}, stderr={}",
                String::from_utf8_lossy(&short_in.stdout),
                String::from_utf8_lossy(&short_in.stderr)
            );
            let short_standalone = run_script_stdin(&["--stdin"], &shortened);
            assert_eq!(
                short_standalone.status.code(),
                Some(0),
                "{fmt_label} {mode_label}: standalone shortened patch outside repo must pass; stderr={}",
                String::from_utf8_lossy(&short_standalone.stderr)
            );
            assert!(
                String::from_utf8_lossy(&short_standalone.stdout)
                    .contains("1 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&short_standalone.stdout)
            );

            // 1c. Reviewer's block-comment alteration probe: replacing the first and last additions
            //     with `/*` and `*/` while retaining the original index header must exit 2 inside
            //     target_repo for both full and abbreviated index headers.
            let altered_comment = genuine_str
                .replacen("+pub const C0: usize = 0;\n", "+/*\n", 1)
                .replacen("+pub const C399: usize = 399;\n", "+*/\n", 1);
            assert_ne!(altered_comment, genuine_str);
            let altered_in =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &altered_comment);
            assert_eq!(
                altered_in.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: block-comment-altered additions retaining index hashes must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&altered_in.stdout),
                String::from_utf8_lossy(&altered_in.stderr)
            );
            let altered_standalone = run_script_stdin(&["--stdin"], &altered_comment);
            assert_eq!(
                altered_standalone.status.code(),
                Some(0),
                "{fmt_label} {mode_label}: standalone altered patch outside repo preserves non-hash fallback; stderr={}",
                String::from_utf8_lossy(&altered_standalone.stderr)
            );
            assert!(
                String::from_utf8_lossy(&altered_standalone.stdout)
                    .contains("0 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&altered_standalone.stdout)
            );

            // 1d. Recomputing index_new to match an altered `/*` destination while retaining the
            //     original index_old establishes the destination boundary and rejects mismatched source.
            let dst_boundary_forged_src = genuine_str
                .replacen(idx_new_tok, tampered_dst_tok, 1)
                .replacen(" // header\n", " /*\n", 1);
            let dst_boundary_out = run_script_stdin_in(
                Some(target_repo.path()),
                &["--stdin"],
                &dst_boundary_forged_src,
            );
            assert_eq!(
                dst_boundary_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: matching forged dst OID with mismatched src OID must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&dst_boundary_out.stdout),
                String::from_utf8_lossy(&dst_boundary_out.stderr)
            );

            // 1e. Forged deletion-only patch retaining original index hashes must exit 2 even
            //     though it has zero added lines.
            let forged_del_only = format!(
                concat!(
                    "diff --git a/src/mod400.rs b/src/mod400.rs\n",
                    "{idx_line}\n",
                    "--- a/src/mod400.rs\n",
                    "+++ b/src/mod400.rs\n",
                    "@@ -1,2 +1,1 @@\n",
                    "-// header\n",
                    " pub fn kept() {{}}\n",
                ),
                idx_line = idx_line,
            );
            let del_only_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &forged_del_only);
            assert_eq!(
                del_only_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: forged deletion-only newline-terminated patch must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&del_only_out.stdout),
                String::from_utf8_lossy(&del_only_out.stderr)
            );

            // 1f. Appending a fake trailing deletion or addition past an established source or
            //     destination EOF — whether in a separate (gapped or adjacent) hunk or folded
            //     directly into the preceding contiguous hunk — must exit 2.
            let gap_bypass = format!("{shortened}@@ -4,1 +4,0 @@\n-pub fn ghost() {{}}\n");
            let gap_bypass_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &gap_bypass);
            assert_eq!(
                gap_bypass_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: trailing gapped deletion hunk past established source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&gap_bypass_out.stdout),
                String::from_utf8_lossy(&gap_bypass_out.stderr)
            );

            let adj_bypass = format!("{shortened}@@ -3,1 +3,0 @@\n-pub fn ghost() {{}}\n");
            let adj_bypass_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &adj_bypass);
            assert_eq!(
                adj_bypass_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: trailing adjacent deletion hunk past established source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&adj_bypass_out.stdout),
                String::from_utf8_lossy(&adj_bypass_out.stderr)
            );

            let altered_adj_del =
                format!("{altered_comment}@@ -3,1 +402,0 @@\n-pub fn ghost() {{}}\n");
            let altered_adj_del_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &altered_adj_del);
            assert_eq!(
                altered_adj_del_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: altered patch with separate adjacent deletion past source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&altered_adj_del_out.stdout),
                String::from_utf8_lossy(&altered_adj_del_out.stderr)
            );

            // Reviewer's exact merged-hunk probe: comment-altered 400-constant hunk expanded to
            // `@@ -1,3 +1,402 @@` with `-pub fn ghost() {}` folded after the final context line.
            let altered_merged_del = format!(
                "{}-pub fn ghost() {{}}\n",
                altered_comment.replacen("@@ -1,2 +1,402 @@", "@@ -1,3 +1,402 @@", 1)
            );
            assert!(
                altered_merged_del.contains("@@ -1,3 +1,402 @@"),
                "expected merged hunk header"
            );
            let altered_merged_del_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &altered_merged_del);
            assert_eq!(
                altered_merged_del_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: altered patch with merged trailing deletion past source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&altered_merged_del_out.stdout),
                String::from_utf8_lossy(&altered_merged_del_out.stderr)
            );

            let shortened_merged_del = format!(
                "{}-pub fn ghost() {{}}\n",
                shortened.replacen("@@ -1,2 +1,3 @@", "@@ -1,3 +1,3 @@", 1)
            );
            let shortened_merged_del_out = run_script_stdin_in(
                Some(target_repo.path()),
                &["--stdin"],
                &shortened_merged_del,
            );
            assert_eq!(
                shortened_merged_del_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: shortened patch with merged trailing deletion past source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&shortened_merged_del_out.stdout),
                String::from_utf8_lossy(&shortened_merged_del_out.stderr)
            );

            let altered_merged_ctx = format!(
                "{} pub fn ghost() {{}}\n",
                altered_comment.replacen("@@ -1,2 +1,402 @@", "@@ -1,3 +1,403 @@", 1)
            );
            let altered_merged_ctx_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &altered_merged_ctx);
            assert_eq!(
                altered_merged_ctx_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: altered patch with merged trailing context past source EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&altered_merged_ctx_out.stdout),
                String::from_utf8_lossy(&altered_merged_ctx_out.stderr)
            );

            // Symmetric destination-EOF boundary probes (merged and separate trailing additions).
            let dst_merged_add = format!(
                "{}+pub fn ghost() {{}}\n",
                dst_boundary_forged_src.replacen("@@ -1,2 +1,402 @@", "@@ -1,2 +1,403 @@", 1)
            );
            let dst_merged_add_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_merged_add);
            assert_eq!(
                dst_merged_add_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: forged-src patch with merged trailing addition past destination EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&dst_merged_add_out.stdout),
                String::from_utf8_lossy(&dst_merged_add_out.stderr)
            );

            let dst_adj_add =
                format!("{dst_boundary_forged_src}@@ -2,0 +403,1 @@\n+pub fn ghost() {{}}\n");
            let dst_adj_add_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_adj_add);
            assert_eq!(
                dst_adj_add_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: forged-src patch with separate adjacent addition past destination EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&dst_adj_add_out.stdout),
                String::from_utf8_lossy(&dst_adj_add_out.stderr)
            );

            let dst_gap_add =
                format!("{dst_boundary_forged_src}@@ -4,0 +405,1 @@\n+pub fn ghost() {{}}\n");
            let dst_gap_add_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_gap_add);
            assert_eq!(
                dst_gap_add_out.status.code(),
                Some(2),
                "{fmt_label} {mode_label}: forged-src patch with separate gapped addition past destination EOF must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&dst_gap_add_out.stdout),
                String::from_utf8_lossy(&dst_gap_add_out.stderr)
            );
        }

        // 1g. Stripping `\ No newline at end of file` markers from unstored no-newline
        //     modifications (both-no-nl, src-only-no-nl, dst-only-no-nl, stripped+shortened, and
        //     stripped+merged-deletion) must exit 2 inside target_repo for both full and
        //     abbreviated index headers.
        gen_repo.write_file("src/nonl_both.rs", src_no_nl);
        gen_repo.git(&["add", "src/nonl_both.rs"]);
        gen_repo.git(&["commit", "-m", "seed no-nl base"]);
        gen_repo.write_file("src/nonl_both.rs", &dst_no_nl);
        for (idx_mode, extra_args) in [
            ("full-index", vec!["--full-index"]),
            ("abbreviated-index", vec!["--abbrev=7"]),
        ] {
            let mut diff_args = vec!["-c", "diff.noprefix=false", "diff", "--no-color"];
            diff_args.extend(extra_args.iter().copied());
            diff_args.extend([
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/nonl_both.rs",
            ]);
            let both_nonl_diff =
                String::from_utf8_lossy(&gen_repo.git(&diff_args).stdout).into_owned();
            let both_stripped = both_nonl_diff.replace("\\ No newline at end of file\n", "");
            assert_ne!(both_stripped, both_nonl_diff);
            let both_stripped_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &both_stripped);
            assert_eq!(
                both_stripped_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: stripped context no-newline marker must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&both_stripped_out.stdout),
                String::from_utf8_lossy(&both_stripped_out.stderr)
            );

            let both_stripped_merged_del = format!(
                "{}-pub fn ghost() {{}}\n",
                both_stripped
                    .replacen("@@ -1,2 +1,402 @@", "@@ -1,3 +1,402 @@", 1)
                    .replacen("+pub const C0: usize = 0;\n", "+/*\n", 1)
                    .replacen("+pub const C399: usize = 399;\n", "+*/\n", 1)
            );
            let both_smd_out = run_script_stdin_in(
                Some(target_repo.path()),
                &["--stdin"],
                &both_stripped_merged_del,
            );
            assert_eq!(
                both_smd_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: stripped no-newline + altered + merged trailing deletion must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&both_smd_out.stdout),
                String::from_utf8_lossy(&both_smd_out.stderr)
            );

            let both_idx = both_nonl_diff
                .lines()
                .find(|l| l.starts_with("index "))
                .expect("both no-nl index line");
            let both_stripped_short = format!(
                concat!(
                    "diff --git a/src/nonl_both.rs b/src/nonl_both.rs\n",
                    "{both_idx}\n",
                    "--- a/src/nonl_both.rs\n",
                    "+++ b/src/nonl_both.rs\n",
                    "@@ -1,2 +1,3 @@\n",
                    " // header\n",
                    "+pub const C0: usize = 0;\n",
                    " pub fn kept() {{}}\n",
                ),
                both_idx = both_idx,
            );
            let both_ss_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &both_stripped_short);
            assert_eq!(
                both_ss_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: stripped no-newline marker + shortened hunk must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&both_ss_out.stdout),
                String::from_utf8_lossy(&both_ss_out.stderr)
            );
        }

        // Source-only no-newline (destination adds trailing newline) with marker stripped.
        gen_repo.write_file("src/nonl_both.rs", &dst_with_nl);
        for (idx_mode, extra_args) in [
            ("full-index", vec!["--full-index"]),
            ("abbreviated-index", vec!["--abbrev=7"]),
        ] {
            let mut diff_args = vec!["-c", "diff.noprefix=false", "diff", "--no-color"];
            diff_args.extend(extra_args.iter().copied());
            diff_args.extend([
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/nonl_both.rs",
            ]);
            let src_nonl_diff =
                String::from_utf8_lossy(&gen_repo.git(&diff_args).stdout).into_owned();
            let src_stripped = src_nonl_diff.replace("\\ No newline at end of file\n", "");
            assert_ne!(src_stripped, src_nonl_diff);
            let src_stripped_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &src_stripped);
            assert_eq!(
                src_stripped_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: stripped source no-newline marker must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&src_stripped_out.stdout),
                String::from_utf8_lossy(&src_stripped_out.stderr)
            );
        }

        // Destination-only no-newline (source ends with newline) with marker stripped.
        gen_repo.write_file("src/mod400.rs", &dst_no_nl);
        for (idx_mode, extra_args) in [
            ("full-index", vec!["--full-index"]),
            ("abbreviated-index", vec!["--abbrev=7"]),
        ] {
            let mut diff_args = vec!["-c", "diff.noprefix=false", "diff", "--no-color"];
            diff_args.extend(extra_args.iter().copied());
            diff_args.extend([
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/mod400.rs",
            ]);
            let dst_nonl_diff =
                String::from_utf8_lossy(&gen_repo.git(&diff_args).stdout).into_owned();
            let dst_stripped = dst_nonl_diff.replace("\\ No newline at end of file\n", "");
            assert_ne!(dst_stripped, dst_nonl_diff);
            let dst_stripped_out =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &dst_stripped);
            assert_eq!(
                dst_stripped_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: stripped destination no-newline marker must exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&dst_stripped_out.stdout),
                String::from_utf8_lossy(&dst_stripped_out.stderr)
            );
        }

        // 1h. No-op newline-terminated modification exits 2 both inside repo and standalone.
        let noop_nl = concat!(
            "diff --git a/src/noop_nl.rs b/src/noop_nl.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/noop_nl.rs\n",
            "+++ b/src/noop_nl.rs\n",
            "@@ -1 +1 @@\n",
            "-pub fn kept() {}\n",
            "+pub fn kept() {}\n",
        );
        let noop_nl_in = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], noop_nl);
        assert_eq!(
            noop_nl_in.status.code(),
            Some(2),
            "{fmt_label}: no-op newline-terminated modification inside repo must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&noop_nl_in.stdout),
            String::from_utf8_lossy(&noop_nl_in.stderr)
        );
        let noop_nl_out = run_script_stdin(&["--stdin"], noop_nl);
        assert_eq!(
            noop_nl_out.status.code(),
            Some(2),
            "{fmt_label}: no-op newline-terminated modification standalone must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&noop_nl_out.stdout),
            String::from_utf8_lossy(&noop_nl_out.stderr)
        );

        // 2. Valid partial-diff behavior is retained when neither blob is stored in target_repo
        //    for both full-index and abbreviated-index headers: a longer file with trailing
        //    unchanged lines omitted by `-U3` (single-hunk, two-hunk with trailing deletion, and
        //    `-U0` top-of-file insertion) must still pass accurately.
        let mut long_base = String::from("// header\npub fn kept() {}\n");
        for i in 0..10 {
            long_base.push_str(&format!("pub fn tail_{i}() -> usize {{ {i} }}\n"));
        }
        let mut long_edit = String::from(
            "// header\npub const P0: usize = 0;\npub const P1: usize = 1;\npub fn kept() {}\n",
        );
        for i in 0..10 {
            long_edit.push_str(&format!("pub fn tail_{i}() -> usize {{ {i} }}\n"));
        }
        gen_repo.write_file("src/partial.rs", &long_base);
        gen_repo.git(&["add", "src/partial.rs"]);
        gen_repo.git(&["commit", "-m", "seed longer file for partial diff"]);
        gen_repo.write_file("src/partial.rs", &long_edit);

        let long_base_oid = hash_git_blob_unstored(&target_repo, long_base.as_bytes());
        let long_edit_oid = hash_git_blob_unstored(&target_repo, long_edit.as_bytes());
        assert_blob_absent(&target_repo, &long_base_oid, fmt_label);
        assert_blob_absent(&target_repo, &long_edit_oid, fmt_label);

        let long_two_hunk = long_edit.replacen("pub fn tail_9() -> usize { 9 }\n", "", 1);
        let top_insert = format!("pub const T0: usize = 0;\npub const T1: usize = 1;\n{long_base}");

        for (idx_mode, cfg_args, diff_flag) in [
            ("full-index", vec![], Some("--full-index")),
            ("abbreviated-index", vec![], Some("--abbrev=7")),
            ("abbrev5-index", vec!["-c", "core.abbrev=5"], None),
        ] {
            gen_repo.write_file("src/partial.rs", &long_edit);
            let mut u3_args = vec!["-c", "diff.noprefix=false"];
            u3_args.extend(cfg_args.iter().copied());
            u3_args.extend(["diff", "--no-color"]);
            if let Some(flag) = diff_flag {
                u3_args.push(flag);
            }
            u3_args.extend([
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/partial.rs",
            ]);
            let partial_u3 = String::from_utf8_lossy(&gen_repo.git(&u3_args).stdout).into_owned();
            assert!(
                partial_u3.contains("@@ -1,4 +1,6 @@"),
                "{fmt_label} {idx_mode}: expected partial -U3 hunk starting at line 1, got:\n{partial_u3}"
            );
            let partial_u3_in =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &partial_u3);
            assert_eq!(
                partial_u3_in.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: valid partial -U3 diff with neither blob stored must pass; stderr={}",
                String::from_utf8_lossy(&partial_u3_in.stderr)
            );
            assert!(
                String::from_utf8_lossy(&partial_u3_in.stdout)
                    .contains("2 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&partial_u3_in.stdout)
            );
            let partial_u3_standalone = run_script_stdin(&["--stdin"], &partial_u3);
            assert_eq!(
                partial_u3_standalone.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: standalone partial -U3 diff must pass; stderr={}",
                String::from_utf8_lossy(&partial_u3_standalone.stderr)
            );
            assert!(
                String::from_utf8_lossy(&partial_u3_standalone.stdout)
                    .contains("2 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&partial_u3_standalone.stdout)
            );

            // Two-hunk partial diff on the longer file (top insertion + trailing deletion after gap).
            gen_repo.write_file("src/partial.rs", &long_two_hunk);
            let mut two_args = vec!["-c", "diff.noprefix=false"];
            two_args.extend(cfg_args.iter().copied());
            two_args.extend(["diff", "--no-color"]);
            if let Some(flag) = diff_flag {
                two_args.push(flag);
            }
            two_args.extend([
                "--unified=1",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/partial.rs",
            ]);
            let two_hunk_diff =
                String::from_utf8_lossy(&gen_repo.git(&two_args).stdout).into_owned();
            let two_hunk_in =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &two_hunk_diff);
            assert_eq!(
                two_hunk_in.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: valid two-hunk partial diff with neither blob stored must pass; stderr={}",
                String::from_utf8_lossy(&two_hunk_in.stderr)
            );
            assert!(
                String::from_utf8_lossy(&two_hunk_in.stdout)
                    .contains("2 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&two_hunk_in.stdout)
            );

            // Top-of-file `-U0` insertion (`@@ -0,0 +1,2 @@`) on the longer file.
            gen_repo.write_file("src/partial.rs", &top_insert);
            let mut u0_args = vec!["-c", "diff.noprefix=false"];
            u0_args.extend(cfg_args.iter().copied());
            u0_args.extend(["diff", "--no-color"]);
            if let Some(flag) = diff_flag {
                u0_args.push(flag);
            }
            u0_args.extend([
                "--unified=0",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/partial.rs",
            ]);
            let top_u0_diff = String::from_utf8_lossy(&gen_repo.git(&u0_args).stdout).into_owned();
            assert!(
                top_u0_diff.contains("@@ -0,0 +1,2 @@"),
                "{fmt_label} {idx_mode}: expected @@ -0,0 +1,2 @@ hunk, got:\n{top_u0_diff}"
            );
            let top_u0_in =
                run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &top_u0_diff);
            assert_eq!(
                top_u0_in.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: valid -U0 top insertion on longer file with neither blob stored must pass; stderr={}",
                String::from_utf8_lossy(&top_u0_in.stderr)
            );
            assert!(
                String::from_utf8_lossy(&top_u0_in.stdout).contains("2 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&top_u0_in.stdout)
            );
        }
    }
}

#[test]
fn stdin_bounds_eof_prefix_verification_on_large_partial_patches() {
    let mut base_long = String::from("// header\n");
    for i in 0..20 {
        base_long.push_str(&format!("pub fn tail_{i}() -> usize {{ {i} }}\n"));
    }

    // 80-byte comment lines matching the reviewer's quadratic-runtime probe.
    let make_comment_block = |count: usize| -> String {
        let mut s = String::with_capacity(count * 81);
        for i in 0..count {
            let line = format!("// comment {i:05} {:x<63}\n", "");
            assert_eq!(line.len(), 81);
            s.push_str(&line);
        }
        s
    };

    let comments_8000 = make_comment_block(8_000);
    let large_insert_dst = format!(
        "// header\n{comments_8000}{}",
        &base_long["// header\n".len()..]
    );
    let top_u0_insert_dst = format!("{comments_8000}{base_long}");

    for (fmt_label, use_sha256) in [("sha1", false), ("sha256", true)] {
        let gen_repo = if use_sha256 {
            TempRepo::new_sha256("large-partial-gen-sha256")
        } else {
            TempRepo::new("large-partial-gen-sha1")
        };
        let target_repo = if use_sha256 {
            TempRepo::new_sha256("large-partial-target-sha256")
        } else {
            TempRepo::new("large-partial-target-sha1")
        };

        // 1. Large partial top-of-file insertion of 8,000 80-byte comment lines (-U3 and -U0)
        //    with neither blob stored must fail closed (exit 2) on the EOF-prefix budget rather
        //    than hashing quadratically.
        gen_repo.write_file("src/large_partial.rs", &base_long);
        gen_repo.git(&["add", "src/large_partial.rs"]);
        gen_repo.git(&["commit", "-m", "seed large partial base"]);

        let base_oid = hash_git_blob_unstored(&target_repo, base_long.as_bytes());
        let ins_oid = hash_git_blob_unstored(&target_repo, large_insert_dst.as_bytes());
        let u0_oid = hash_git_blob_unstored(&target_repo, top_u0_insert_dst.as_bytes());
        assert_blob_absent(&target_repo, &base_oid, fmt_label);
        assert_blob_absent(&target_repo, &ins_oid, fmt_label);
        assert_blob_absent(&target_repo, &u0_oid, fmt_label);

        gen_repo.write_file("src/large_partial.rs", &large_insert_dst);
        for (idx_mode, idx_flag) in [
            ("full-index", "--full-index"),
            ("abbrev7-index", "--abbrev=7"),
        ] {
            let u3_diff = String::from_utf8_lossy(
                &gen_repo
                    .git(&[
                        "-c",
                        "diff.noprefix=false",
                        "diff",
                        "--no-color",
                        idx_flag,
                        "--unified=3",
                        "--src-prefix=a/",
                        "--dst-prefix=b/",
                        "HEAD",
                        "--",
                        "src/large_partial.rs",
                    ])
                    .stdout,
            )
            .into_owned();
            assert!(
                u3_diff.contains("@@ -1,4 +1,8004 @@"),
                "{fmt_label} {idx_mode}: expected partial -U3 hunk, got header:\n{}",
                u3_diff.lines().take(10).collect::<Vec<_>>().join("\n")
            );

            let budget_out = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &u3_diff);
            assert_eq!(
                budget_out.status.code(),
                Some(2),
                "{fmt_label} {idx_mode}: 8000-line partial --stdin diff with neither blob stored must fail closed (exit 2); stdout={}, stderr={}",
                String::from_utf8_lossy(&budget_out.stdout),
                String::from_utf8_lossy(&budget_out.stderr)
            );
            assert!(
                String::from_utf8_lossy(&budget_out.stderr)
                    .contains("EOF-prefix verification budget"),
                "{fmt_label} {idx_mode}: expected budget diagnostic, stderr={}",
                String::from_utf8_lossy(&budget_out.stderr)
            );

            // The exact same patch succeeds in O(N) time when run in a repo holding the source
            // blob, or standalone outside any git repository.
            let stored_out = run_script_stdin_in(Some(gen_repo.path()), &["--stdin"], &u3_diff);
            assert_eq!(
                stored_out.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: 8000-line comment partial diff with stored source blob must pass; stderr={}",
                String::from_utf8_lossy(&stored_out.stderr)
            );
            assert!(
                String::from_utf8_lossy(&stored_out.stdout).contains("0 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&stored_out.stdout)
            );

            let standalone_out = run_script_stdin(&["--stdin"], &u3_diff);
            assert_eq!(
                standalone_out.status.code(),
                Some(0),
                "{fmt_label} {idx_mode}: standalone 8000-line comment partial diff must pass; stderr={}",
                String::from_utf8_lossy(&standalone_out.stderr)
            );
            assert!(
                String::from_utf8_lossy(&standalone_out.stdout)
                    .contains("0 non-test src/ lines added"),
                "stdout={}",
                String::from_utf8_lossy(&standalone_out.stdout)
            );
        }

        // Normal worktree mode is unaffected and counts 0 lines in linear time.
        let wt_out = run_script(gen_repo.path(), &["HEAD"]);
        assert_eq!(
            wt_out.status.code(),
            Some(0),
            "{fmt_label}: worktree mode on 8000-line comment edit must pass; stderr={}",
            String::from_utf8_lossy(&wt_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&wt_out.stdout).contains("0 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&wt_out.stdout)
        );

        // -U0 top-of-file insertion (`@@ -0,0 +1,8000 @@`) with neither blob stored also hits
        // the destination EOF-prefix verification budget cleanly.
        gen_repo.write_file("src/large_partial.rs", &top_u0_insert_dst);
        let u0_diff = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=0",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/large_partial.rs",
                ])
                .stdout,
        )
        .into_owned();
        assert!(u0_diff.contains("@@ -0,0 +1,8000 @@"));
        let u0_budget = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &u0_diff);
        assert_eq!(
            u0_budget.status.code(),
            Some(2),
            "{fmt_label}: -U0 8000-line top insertion with neither blob stored must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&u0_budget.stdout),
            String::from_utf8_lossy(&u0_budget.stderr)
        );
        assert!(
            String::from_utf8_lossy(&u0_budget.stderr).contains("EOF-prefix verification budget"),
            "stderr={}",
            String::from_utf8_lossy(&u0_budget.stderr)
        );

        // 2. A complete (non-partial) 8,000-line comment modification with neither blob stored
        //    is verified in O(N) via matches_blob_oid and still passes (exit 0, 0 counted lines).
        let complete_base = "// header\npub fn kept() {}\n";
        let complete_edit = format!("// header\n{comments_8000}pub fn kept() {{}}\n");
        gen_repo.write_file("src/large_complete.rs", complete_base);
        gen_repo.git(&["add", "src/large_complete.rs"]);
        gen_repo.git(&["commit", "-m", "seed large complete base"]);
        gen_repo.write_file("src/large_complete.rs", &complete_edit);
        let complete_diff = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=3",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/large_complete.rs",
                ])
                .stdout,
        )
        .into_owned();
        let complete_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &complete_diff);
        assert_eq!(
            complete_out.status.code(),
            Some(0),
            "{fmt_label}: complete 8000-line comment modification with neither blob stored must pass; stderr={}",
            String::from_utf8_lossy(&complete_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&complete_out.stdout).contains("0 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&complete_out.stdout)
        );

        // 3. Large source-side partial deletion (8,000 80-byte comments deleted at top of a
        //    longer file, neither blob stored) hits the source EOF-prefix verification budget.
        gen_repo.write_file("src/large_del.rs", &large_insert_dst);
        gen_repo.git(&["add", "src/large_del.rs"]);
        gen_repo.git(&["commit", "-m", "seed large deletion base"]);
        gen_repo.write_file("src/large_del.rs", &base_long);
        let del_diff = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=3",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/large_del.rs",
                ])
                .stdout,
        )
        .into_owned();
        let del_budget = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &del_diff);
        assert_eq!(
            del_budget.status.code(),
            Some(2),
            "{fmt_label}: 8000-line partial source deletion with neither blob stored must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&del_budget.stdout),
            String::from_utf8_lossy(&del_budget.stderr)
        );
        assert!(
            String::from_utf8_lossy(&del_budget.stderr)
                .contains("exhaustive source EOF-prefix verification budget"),
            "stderr={}",
            String::from_utf8_lossy(&del_budget.stderr)
        );

        // 4. Forged patches cannot bypass verification via large padding or past-budget EOF:
        //    (a) 2-line source padded with 8,000 fake deletions catches established EOF at line 2;
        //    (b) 8,000-line source + 400 altered constants (`/*..*/`) + 1 fake deletion fails
        //        closed on the budget rather than counting 0 lines.
        let mut consts_400 = String::new();
        for i in 0..400 {
            consts_400.push_str(&format!("pub const C{i}: usize = {i};\n"));
        }
        let small_src_padded_dst = format!("// header\n{consts_400}pub fn kept() {{}}\n");
        gen_repo.write_file("src/forged_small.rs", complete_base);
        gen_repo.git(&["add", "src/forged_small.rs"]);
        gen_repo.git(&["commit", "-m", "seed forged small base"]);
        gen_repo.write_file("src/forged_small.rs", &small_src_padded_dst);
        let forged_small_raw = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=3",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/forged_small.rs",
                ])
                .stdout,
        )
        .into_owned();
        let mut ghost_dels = String::new();
        for i in 0..8_000 {
            ghost_dels.push_str(&format!("-// ghost {i:05} {:x<64}\n", ""));
        }
        let forged_small_padded = format!(
            "{}{ghost_dels}",
            forged_small_raw
                .replacen("@@ -1,2 +1,402 @@", "@@ -1,8002 +1,402 @@", 1)
                .replacen("+pub const C0: usize = 0;\n", "+/*\n", 1)
                .replacen("+pub const C399: usize = 399;\n", "+*/\n", 1)
        );
        let forged_small_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &forged_small_padded);
        assert_eq!(
            forged_small_out.status.code(),
            Some(2),
            "{fmt_label}: 2-line source padded with 8000 fake deletions must exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&forged_small_out.stdout),
            String::from_utf8_lossy(&forged_small_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&forged_small_out.stderr)
                .contains("established source EOF at line 2"),
            "stderr={}",
            String::from_utf8_lossy(&forged_small_out.stderr)
        );

        let big_forged_src = format!("{comments_8000}pub fn kept() {{}}\n");
        let big_forged_dst = format!("{comments_8000}{consts_400}pub fn kept() {{}}\n");
        gen_repo.write_file("src/forged_big.rs", &big_forged_src);
        gen_repo.git(&["add", "src/forged_big.rs"]);
        gen_repo.git(&["commit", "-m", "seed forged big base"]);
        gen_repo.write_file("src/forged_big.rs", &big_forged_dst);
        let forged_big_raw = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=8005",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/forged_big.rs",
                ])
                .stdout,
        )
        .into_owned();
        let forged_big_merged = format!(
            "{}-pub fn ghost() {{}}\n",
            forged_big_raw
                .replacen("@@ -1,8001 +1,8401 @@", "@@ -1,8002 +1,8401 @@", 1)
                .replacen("+pub const C0: usize = 0;\n", "+/*\n", 1)
                .replacen("+pub const C399: usize = 399;\n", "+*/\n", 1)
        );
        assert!(forged_big_merged.contains("@@ -1,8002 +1,8401 @@"));
        let forged_big_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &forged_big_merged);
        assert_eq!(
            forged_big_out.status.code(),
            Some(2),
            "{fmt_label}: 8001-line forged patch with merged ghost deletion must fail closed (exit 2); stdout={}, stderr={}",
            String::from_utf8_lossy(&forged_big_out.stdout),
            String::from_utf8_lossy(&forged_big_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&forged_big_out.stderr)
                .contains("EOF-prefix verification budget"),
            "stderr={}",
            String::from_utf8_lossy(&forged_big_out.stderr)
        );

        // 5. Valid moderate partial patch well within budget still passes with exact counts.
        let comments_200 = make_comment_block(200);
        let mod_partial_dst = format!(
            "// header\n{comments_200}pub const M0: usize = 0;\npub const M1: usize = 1;\n{}",
            &base_long["// header\n".len()..]
        );
        gen_repo.write_file("src/mod_partial.rs", &base_long);
        gen_repo.git(&["add", "src/mod_partial.rs"]);
        gen_repo.git(&["commit", "-m", "seed moderate partial base"]);
        gen_repo.write_file("src/mod_partial.rs", &mod_partial_dst);
        let mod_partial_diff = String::from_utf8_lossy(
            &gen_repo
                .git(&[
                    "-c",
                    "diff.noprefix=false",
                    "diff",
                    "--no-color",
                    "--abbrev=7",
                    "--unified=3",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                    "HEAD",
                    "--",
                    "src/mod_partial.rs",
                ])
                .stdout,
        )
        .into_owned();
        let mod_partial_out =
            run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &mod_partial_diff);
        assert_eq!(
            mod_partial_out.status.code(),
            Some(0),
            "{fmt_label}: valid moderate partial diff within budget must pass; stderr={}",
            String::from_utf8_lossy(&mod_partial_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&mod_partial_out.stdout)
                .contains("2 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&mod_partial_out.stdout)
        );
    }

    // 6. Run-wide budget sharing and single-file / multi-file limit bounding (SHA-1):
    //    (a) 10,000 blank lines inserted at top of a longer file fail closed on the 32 MiB
    //        byte budget (at line 8,173 after 8,179 hashes);
    //    (b) multiple individually-under-budget partial files whose combined prefix work exceeds
    //        the 32 MiB run-wide byte budget fail closed on budget;
    //    (c) 16 vs. 17 partial files with 1,000 blank additions each exercise the 16,384
    //        run-wide hash-operation limit while remaining well below the 32 MiB byte budget.
    let gen_repo = TempRepo::new("large-partial-multi-gen");
    let target_repo = TempRepo::new("large-partial-multi-target");

    let blanks_10000 = "\n".repeat(10_000);
    let blank_dst = format!(
        "// header\n{blanks_10000}{}",
        &base_long["// header\n".len()..]
    );
    gen_repo.write_file("src/blanks.rs", &base_long);
    gen_repo.git(&["add", "src/blanks.rs"]);
    gen_repo.git(&["commit", "-m", "seed blanks base"]);
    gen_repo.write_file("src/blanks.rs", &blank_dst);
    let blank_diff = String::from_utf8_lossy(
        &gen_repo
            .git(&[
                "-c",
                "diff.noprefix=false",
                "diff",
                "--no-color",
                "--abbrev=7",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/blanks.rs",
            ])
            .stdout,
    )
    .into_owned();
    let blank_out = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &blank_diff);
    assert_eq!(
        blank_out.status.code(),
        Some(2),
        "10000-blank-line partial diff must fail closed on budget; stdout={}, stderr={}",
        String::from_utf8_lossy(&blank_out.stdout),
        String::from_utf8_lossy(&blank_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&blank_out.stderr).contains("EOF-prefix verification budget"),
        "stderr={}",
        String::from_utf8_lossy(&blank_out.stderr)
    );

    let comments_400 = make_comment_block(400);
    let multi_dst = format!(
        "// header\n{comments_400}{}",
        &base_long["// header\n".len()..]
    );
    for idx in 0..5 {
        let p = format!("src/multi_{idx}.rs");
        gen_repo.write_file(&p, &base_long);
    }
    gen_repo.git(&[
        "add",
        "src/multi_0.rs",
        "src/multi_1.rs",
        "src/multi_2.rs",
        "src/multi_3.rs",
        "src/multi_4.rs",
    ]);
    gen_repo.git(&["commit", "-m", "seed multi partial files"]);
    for idx in 0..5 {
        let p = format!("src/multi_{idx}.rs");
        gen_repo.write_file(&p, &multi_dst);
    }
    let single_multi = String::from_utf8_lossy(
        &gen_repo
            .git(&[
                "-c",
                "diff.noprefix=false",
                "diff",
                "--no-color",
                "--abbrev=7",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/multi_0.rs",
            ])
            .stdout,
    )
    .into_owned();
    let single_multi_out =
        run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &single_multi);
    assert_eq!(
        single_multi_out.status.code(),
        Some(0),
        "single 400-line 80-byte partial diff must pass under budget; stderr={}",
        String::from_utf8_lossy(&single_multi_out.stderr)
    );

    let combined_multi = String::from_utf8_lossy(
        &gen_repo
            .git(&[
                "-c",
                "diff.noprefix=false",
                "diff",
                "--no-color",
                "--abbrev=7",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
                "--",
                "src/multi_0.rs",
                "src/multi_1.rs",
                "src/multi_2.rs",
                "src/multi_3.rs",
                "src/multi_4.rs",
            ])
            .stdout,
    )
    .into_owned();
    let combined_multi_out =
        run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &combined_multi);
    assert_eq!(
        combined_multi_out.status.code(),
        Some(2),
        "combined multi-file partial diff exceeding run-wide budget must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&combined_multi_out.stdout),
        String::from_utf8_lossy(&combined_multi_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&combined_multi_out.stderr)
            .contains("EOF-prefix verification budget"),
        "stderr={}",
        String::from_utf8_lossy(&combined_multi_out.stderr)
    );

    let blanks_1000 = "\n".repeat(1_000);
    let op_limit_dst = format!(
        "// header\n{blanks_1000}{}",
        &base_long["// header\n".len()..]
    );
    let op_limit_paths: Vec<String> = (0..17)
        .map(|idx| format!("src/op_limit_{idx:02}.rs"))
        .collect();
    for p in &op_limit_paths {
        gen_repo.write_file(p, &base_long);
    }
    let mut add_args = vec!["add"];
    add_args.extend(op_limit_paths.iter().map(String::as_str));
    gen_repo.git(&add_args);
    gen_repo.git(&["commit", "-m", "seed op-limit partial files"]);
    for p in &op_limit_paths {
        gen_repo.write_file(p, &op_limit_dst);
    }

    let op_base_oid = hash_git_blob_unstored(&target_repo, base_long.as_bytes());
    let op_dst_oid = hash_git_blob_unstored(&target_repo, op_limit_dst.as_bytes());
    assert_blob_absent(&target_repo, &op_base_oid, "op-limit sha1 base");
    assert_blob_absent(&target_repo, &op_dst_oid, "op-limit sha1 dst");

    let build_op_limit_diff = |paths: &[String]| -> String {
        let mut args = vec![
            "-c",
            "diff.noprefix=false",
            "diff",
            "--no-color",
            "--abbrev=7",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        String::from_utf8_lossy(&gen_repo.git(&args).stdout).into_owned()
    };

    // Each file consumes 1,012 hashes (6 source + 1,006 destination) and 524,010 bytes (~0.50 MiB).
    // 16 files consume 16,192 hashes (<= 16,384) and ~8.00 MiB (<< 32 MiB) and must pass.
    let op_limit_16 = build_op_limit_diff(&op_limit_paths[..16]);
    assert_eq!(op_limit_16.matches("@@ -1,4 +1,1004 @@").count(), 16);
    let op_limit_16_out = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &op_limit_16);
    assert_eq!(
        op_limit_16_out.status.code(),
        Some(0),
        "16 partial files (16,192 hashes, ~8.00 MiB) must pass under both budgets; stderr={}",
        String::from_utf8_lossy(&op_limit_16_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&op_limit_16_out.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&op_limit_16_out.stdout)
    );

    // 17 files total only ~8.50 MiB uncapped (<< 32 MiB), so only the 16,384-hash limit triggers—
    // specifically on src/op_limit_16.rs at destination line 186
    // (16,192 + 6 source + 2 line-1 + 184 blank lines = 16,384 hashes used through line 185).
    let op_limit_17 = build_op_limit_diff(&op_limit_paths);
    assert_eq!(op_limit_17.matches("@@ -1,4 +1,1004 @@").count(), 17);
    let op_limit_17_out = run_script_stdin_in(Some(target_repo.path()), &["--stdin"], &op_limit_17);
    assert_eq!(
        op_limit_17_out.status.code(),
        Some(2),
        "17 partial files exceeding 16,384-hash op limit must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&op_limit_17_out.stdout),
        String::from_utf8_lossy(&op_limit_17_out.stderr)
    );
    let op_limit_17_stderr = String::from_utf8_lossy(&op_limit_17_out.stderr);
    assert!(
        op_limit_17_stderr.contains("src/op_limit_16.rs")
            && op_limit_17_stderr.contains("exhaustive destination EOF-prefix verification budget")
            && op_limit_17_stderr.contains("16384 hashes")
            && op_limit_17_stderr.contains("at line 186"),
        "expected 16384-hash op-limit failure at src/op_limit_16.rs line 186; stderr={op_limit_17_stderr}"
    );
}

#[test]
fn rejects_embedded_tabs_and_control_chars_in_unquoted_git_paths() {
    let repo = TempRepo::new("embedded-tab-path");

    let body_400: String = (0..400)
        .map(|i| format!("pub const PROD_{i}: usize = {i};\n"))
        .collect();
    let added_400: String = body_400.lines().map(|line| format!("+{line}\n")).collect();
    let blob_oid = hash_git_blob_unstored(&repo, body_400.as_bytes());
    let zero_oid = "0".repeat(blob_oid.len());

    // 1. Control: the ordinary 400-line new-file patch fails the cap (exit 1, 400 lines)
    //    both standalone and inside a repository, with or without a single trailing
    //    separator tab on the +++ header.
    for (label, plus_suffix) in [
        ("ordinary", ""),
        ("ordinary-with-single-trailing-tab", "\t"),
    ] {
        let ordinary_patch = format!(
            "diff --git a/src/production.rs b/src/production.rs\n\
             new file mode 100644\n\
             index {zero_oid}..{blob_oid}\n\
             --- /dev/null\n\
             +++ b/src/production.rs{plus_suffix}\n\
             @@ -0,0 +1,400 @@\n\
             {added_400}"
        );
        for (mode, out) in [
            (
                "standalone",
                run_script_stdin(&["--stdin"], &ordinary_patch),
            ),
            (
                "repo",
                run_script_stdin_in(Some(repo.path()), &["--stdin"], &ordinary_patch),
            ),
        ] {
            assert_eq!(
                out.status.code(),
                Some(1),
                "{label} ({mode}): ordinary 400-line patch must exit 1; stdout={}, stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("400 non-test src/ lines added"),
                "{label} ({mode}): stderr={}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    // 2. Reviewer's exact reproducer: 400-line new-file body and matching Git blob ID
    //    with `src/production.rs\tfoo/tests.rs` in both diff --git paths and +++ header
    //    must fail closed with exit 2 (never exit 0 with 0 lines), both standalone and
    //    inside a repository (even when the blob is stored in the repo).
    repo.write_file("src/production.rs", &body_400);
    repo.git(&["add", "src/production.rs"]);
    repo.git(&["commit", "-m", "store 400-line blob"]);

    let embedded_tab_both = format!(
        "diff --git a/src/production.rs\tfoo/tests.rs b/src/production.rs\tfoo/tests.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\tfoo/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let embedded_tab_plus_only = format!(
        "diff --git a/src/production.rs b/src/production.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\tfoo/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let embedded_tab_plus_and_trailing_tab = format!(
        "diff --git a/src/production.rs b/src/production.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\tfoo/tests.rs\t\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let double_trailing_tab = format!(
        "diff --git a/src/my file.rs b/src/my file.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/my file.rs\t\t\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let trailing_tab_in_diff_git = format!(
        "diff --git a/src/production.rs\t b/src/production.rs\t\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\t\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let embedded_tab_minus = concat!(
        "diff --git a/src/production.rs b/src/production.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/src/production.rs\tfoo/tests.rs\n",
        "+++ b/src/production.rs\n",
        "@@ -1,1 +1,2 @@\n",
        " pub fn kept() {}\n",
        "+pub fn added() {}\n",
    );
    let embedded_tab_rename = concat!(
        "diff --git a/src/a.rs b/src/b.rs\n",
        "similarity index 100%\n",
        "rename from src/a.rs\tfoo\n",
        "rename to src/b.rs\n",
    );
    let control_char_vtab = format!(
        "diff --git a/src/production.rs\x0bfoo/tests.rs b/src/production.rs\x0bfoo/tests.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\x0bfoo/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let control_char_esc = format!(
        "diff --git a/src/production.rs\x1bfoo/tests.rs b/src/production.rs\x1bfoo/tests.rs\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/production.rs\x1bfoo/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let unquoted_quote_char = format!(
        "diff --git a/src/\"production.rs\" b/src/\"production.rs\"\n\
         new file mode 100644\n\
         index {zero_oid}..{blob_oid}\n\
         --- /dev/null\n\
         +++ b/src/\"production.rs\"\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );

    for (label, malformed) in [
        ("embedded-tab-both", embedded_tab_both.as_str()),
        ("embedded-tab-plus-only", embedded_tab_plus_only.as_str()),
        (
            "embedded-tab-plus-and-trailing",
            embedded_tab_plus_and_trailing_tab.as_str(),
        ),
        ("double-trailing-tab", double_trailing_tab.as_str()),
        ("trailing-tab-diff-git", trailing_tab_in_diff_git.as_str()),
        ("embedded-tab-minus", embedded_tab_minus),
        ("embedded-tab-rename", embedded_tab_rename),
        ("control-char-vtab", control_char_vtab.as_str()),
        ("control-char-esc", control_char_esc.as_str()),
        ("unquoted-quote-char", unquoted_quote_char.as_str()),
    ] {
        for (mode, out) in [
            ("standalone", run_script_stdin(&["--stdin"], malformed)),
            (
                "repo",
                run_script_stdin_in(Some(repo.path()), &["--stdin"], malformed),
            ),
        ] {
            assert_eq!(
                out.status.code(),
                Some(2),
                "{label} ({mode}): malformed header must fail closed with exit 2; stdout={}, stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    // 3. Genuine Git diffs for filenames containing spaces emit a single trailing separator
    //    tab on --- and +++ headers; confirm both creation and modification continue to work.
    let space_repo = TempRepo::new("spaced-filename-trailing-tab");
    space_repo.write_file("src/my file.rs", "pub fn first() {}\npub fn second() {}\n");
    space_repo.git(&["add", "src/my file.rs"]);
    space_repo.git(&["commit", "-m", "add spaced file"]);

    let create_diff = String::from_utf8_lossy(
        &space_repo
            .git(&[
                "diff",
                "--no-color",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD~1",
                "HEAD",
            ])
            .stdout,
    )
    .into_owned();
    assert!(
        create_diff.contains("+++ b/src/my file.rs\t\n"),
        "expected git diff to emit trailing separator tab for spaced filename:\n{create_diff}"
    );
    for (mode, out) in [
        ("rev", run_script(space_repo.path(), &["HEAD~1", "HEAD"])),
        (
            "stdin-standalone",
            run_script_stdin(&["--stdin"], &create_diff),
        ),
        (
            "stdin-repo",
            run_script_stdin_in(Some(space_repo.path()), &["--stdin"], &create_diff),
        ),
    ] {
        assert_eq!(
            out.status.code(),
            Some(0),
            "spaced file create ({mode}) must exit 0; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("2 non-test src/ lines added"),
            "spaced file create ({mode}): stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    space_repo.write_file(
        "src/my file.rs",
        "pub fn first() {}\npub fn second() {}\npub fn third() {}\n",
    );
    let mod_diff = String::from_utf8_lossy(
        &space_repo
            .git(&[
                "diff",
                "--no-color",
                "--unified=3",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "HEAD",
            ])
            .stdout,
    )
    .into_owned();
    assert!(
        mod_diff.contains("--- a/src/my file.rs\t\n")
            && mod_diff.contains("+++ b/src/my file.rs\t\n"),
        "expected git diff to emit trailing separator tab on both --- and +++:\n{mod_diff}"
    );
    for (mode, out) in [
        ("worktree", run_script(space_repo.path(), &["HEAD"])),
        (
            "stdin-standalone",
            run_script_stdin(&["--stdin"], &mod_diff),
        ),
        (
            "stdin-repo",
            run_script_stdin_in(Some(space_repo.path()), &["--stdin"], &mod_diff),
        ),
    ] {
        assert_eq!(
            out.status.code(),
            Some(0),
            "spaced file edit ({mode}) must exit 0; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("1 non-test src/ lines added"),
            "spaced file edit ({mode}): stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn temp_repo_isolates_from_inherited_global_and_system_git_config() {
    const CHILD_FLAG: &str = "ROUTEDIFF_LOC_DELTA_CONFIG_ISOLATION_CHILD";

    if std::env::var_os(CHILD_FLAG).is_some() {
        // Child process inherits hostile global and system Git config settings.
        assert!(std::env::var_os("GIT_CONFIG_GLOBAL").is_some());
        assert!(std::env::var_os("GIT_CONFIG_SYSTEM").is_some());

        // Creating a TempRepo runs `git init` and `git commit`; if commit.gpgSign=true
        // with gpg.program=false leaked from global or system config, this would fail.
        let inner = TempRepo::new("config-isolation-inner");
        inner.write_file(
            "src/lib.rs",
            "pub fn first() -> i32 { 1 }\n\npub fn second() -> i32 { 2 }\n",
        );
        inner.git(&["add", "src/lib.rs"]);
        inner.git(&["commit", "-m", "add lib with blank line"]);

        inner.write_file(
            "src/lib.rs",
            "pub fn first() -> i32 { 1 }\n\npub fn second() -> i32 { 2 }\n\npub fn third() -> i32 {\n    3\n}\n",
        );

        // Raw `git diff -U3` must keep the leading space on empty context lines (proving
        // diff.suppressBlankEmpty=true did not leak) and keep standard a/ b/ prefixes
        // (proving diff.noprefix=true did not leak).
        let raw_diff = String::from_utf8(
            inner
                .git(&["diff", "--no-color", "--unified=3", "HEAD"])
                .stdout,
        )
        .expect("UTF-8 diff");
        assert!(
            raw_diff.contains("diff --git a/src/lib.rs b/src/lib.rs\n"),
            "global/system diff.noprefix leaked into TempRepo::git:\n{raw_diff}"
        );
        assert!(
            raw_diff.contains("\n \n"),
            "global/system diff.suppressBlankEmpty stripped empty context prefix:\n{raw_diff}"
        );

        let stdin_out = run_script_stdin_in(Some(inner.path()), &["--stdin"], &raw_diff);
        assert_eq!(
            stdin_out.status.code(),
            Some(0),
            "raw -U3 diff with blank context line must pass; stdout={}, stderr={}",
            String::from_utf8_lossy(&stdin_out.stdout),
            String::from_utf8_lossy(&stdin_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&stdin_out.stdout).contains("3 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&stdin_out.stdout)
        );

        let wt_out = run_script(inner.path(), &["HEAD"]);
        assert_eq!(
            wt_out.status.code(),
            Some(0),
            "worktree loc-delta must pass under hostile inherited config; stderr={}",
            String::from_utf8_lossy(&wt_out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&wt_out.stdout).contains("3 non-test src/ lines added"),
            "stdout={}",
            String::from_utf8_lossy(&wt_out.stdout)
        );

        // Explicit configuration-error overrides must still override the isolated defaults.
        let bad_cfg = inner.path().join("explicit-broken.gitconfig");
        fs::write(&bad_cfg, "[broken\n").expect("write broken gitconfig");
        let bad_cfg_str = bad_cfg.to_str().expect("UTF-8 path");
        for env_key in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
            let err_out = run_script_stdin_in_with_env(
                Some(inner.path()),
                &["--stdin"],
                &raw_diff,
                &[(env_key, bad_cfg_str)],
            );
            assert_eq!(
                err_out.status.code(),
                Some(2),
                "explicit {env_key} override must fail closed (exit 2); stdout={}, stderr={}",
                String::from_utf8_lossy(&err_out.stdout),
                String::from_utf8_lossy(&err_out.stderr)
            );
        }
        return;
    }

    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let host_dir = std::env::temp_dir().join(format!(
        "routediff-loc-delta-host-cfg-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&host_dir);
    let home_dir = host_dir.join("home");
    let xdg_dir = host_dir.join("xdg");
    fs::create_dir_all(&home_dir).expect("create fake HOME");
    fs::create_dir_all(xdg_dir.join("git")).expect("create fake XDG git dir");

    let hostile_cfg = concat!(
        "[diff]\n",
        "\tsuppressBlankEmpty = true\n",
        "\tnoprefix = true\n",
        "[commit]\n",
        "\tgpgSign = true\n",
        "[gpg]\n",
        "\tprogram = false\n",
    );
    let global_cfg = host_dir.join("global.gitconfig");
    let system_cfg = host_dir.join("system.gitconfig");
    fs::write(&global_cfg, hostile_cfg).expect("write hostile global gitconfig");
    fs::write(&system_cfg, hostile_cfg).expect("write hostile system gitconfig");
    fs::write(home_dir.join(".gitconfig"), hostile_cfg).expect("write hostile HOME/.gitconfig");
    fs::write(xdg_dir.join("git/config"), hostile_cfg).expect("write hostile XDG git/config");

    let exe = std::env::current_exe().expect("current test binary path");
    let child = Command::new(exe)
        .args([
            "--exact",
            "temp_repo_isolates_from_inherited_global_and_system_git_config",
            "--nocapture",
        ])
        .env(CHILD_FLAG, "1")
        .env("GIT_CONFIG_GLOBAL", &global_cfg)
        .env("GIT_CONFIG_SYSTEM", &system_cfg)
        .env("HOME", &home_dir)
        .env("XDG_CONFIG_HOME", &xdg_dir)
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .output()
        .expect("spawn config-isolation child test");
    let _ = fs::remove_dir_all(&host_dir);
    assert!(
        child.status.success(),
        "config-isolation child test failed;\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
fn bounds_resources_and_resolves_paths_with_repeated_b_separators() {
    // 1. Verify O(n) memory and post-resolution candidate/header disposal across
    //    repeated ` b/` separators using tracemalloc directly on the script's parser.
    //    In particular, check the reviewer's exact probe (10 mode-change records with
    //    256 repetitions of `foo b/` per path) and an 8x larger probe (2048 repetitions)
    //    so quadratic O(n^2) growth would blow past the linear bounds.
    let mem_probe = r#"
import pathlib, sys, tracemalloc, types

script_path = pathlib.Path(sys.argv[1])
script = script_path.read_text(encoding="utf-8")
py_code = script.split("<<'PY'\n", 1)[1].rsplit("\nPY", 1)[0]
py_code = py_code.rsplit("\nsys.exit(main())", 1)[0]
mod = types.ModuleType("loc_delta_parser")
exec(compile(py_code, str(script_path), "exec"), mod.__dict__)

def measure(diff_text: str, expected_records: int):
    diff_bytes = diff_text.encode("utf-8")
    tracemalloc.start()
    try:
        records = mod.parse_diff(diff_bytes, "stdin")
        current, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()
    assert len(records) == expected_records, f"expected {expected_records} records, got {len(records)}"
    assert all(r.header is None for r in records), "finished records must discard DiffGitHeader"
    return len(diff_bytes), current, peak

def build_mode_diff(reps: int) -> str:
    parts = []
    for i in range(10):
        p = "src/" + ("foo b/" * reps) + f"f{i}.rs"
        parts.append(f"diff --git a/{p} b/{p}\nold mode 100644\nnew mode 100755\n")
    return "".join(parts)

size_256, cur_256, peak_256 = measure(build_mode_diff(256), 10)
size_2048, cur_2048, peak_2048 = measure(build_mode_diff(2048), 10)

assert peak_256 < size_256 * 8 + 131072, f"reps=256 peak too high: {peak_256} for {size_256}B diff"
assert peak_2048 < size_2048 * 8 + 131072, f"reps=2048 peak too high: {peak_2048} for {size_2048}B diff"
assert cur_256 < size_256 + 131072, f"reps=256 retained too high: {cur_256} for {size_256}B diff"
assert cur_2048 < size_2048 + 131072, f"reps=2048 retained too high: {cur_2048} for {size_2048}B diff"
assert peak_2048 < peak_256 * 12, f"superlinear peak growth: 256->{peak_256}, 2048->{peak_2048}"

# Also verify linear peak memory and discarded headers for empty-new, rename, text, and binary.
reps = 512
empty_new = "".join(
    f"diff --git a/src/{'foo b/' * reps}e{i}.rs b/src/{'foo b/' * reps}e{i}.rs\n"
    f"new file mode 100644\nindex 0000000..e69de29\n"
    for i in range(10)
)
renames = "".join(
    f"diff --git a/src/{'foo b/' * reps}a{i}.rs b/src/{'foo b/' * reps}b{i}.rs\n"
    f"similarity index 100%\n"
    f"rename from src/{'foo b/' * reps}a{i}.rs\n"
    f"rename to src/{'foo b/' * reps}b{i}.rs\n"
    for i in range(10)
)
texts = "".join(
    f"diff --git a/src/{'foo b/' * reps}t{i}.rs b/src/{'foo b/' * reps}t{i}.rs\n"
    f"new file mode 100644\nindex 0000000..1234567\n--- /dev/null\n"
    f"+++ b/src/{'foo b/' * reps}t{i}.rs\t\n@@ -0,0 +1,1 @@\n+pub const X: usize = {i};\n"
    for i in range(10)
)
binaries = "".join(
    f"diff --git a/fixtures/{'foo b/' * reps}b{i}.bin b/fixtures/{'foo b/' * reps}b{i}.bin\n"
    f"new file mode 100644\nindex 0000000..1234567\n"
    f"Binary files /dev/null and b/fixtures/{'foo b/' * reps}b{i}.bin differ\n"
    for i in range(10)
)
for label, payload in [
    ("empty_new", empty_new),
    ("renames", renames),
    ("texts", texts),
    ("binaries", binaries),
]:
    sz, cur, pk = measure(payload, 10)
    assert pk < sz * 8 + 131072, f"{label} peak too high: {pk} for {sz}B diff"
    assert cur < sz * 2 + 131072, f"{label} retained too high: {cur} for {sz}B diff"
"#;

    let py_out = Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(mem_probe)
        .arg(script_path())
        .output()
        .expect("run python3 memory probe");
    assert!(
        py_out.status.success(),
        "repeated ` b/` memory bound probe failed;\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&py_out.stdout),
        String::from_utf8_lossy(&py_out.stderr)
    );

    // 2. End-to-end execution through `scripts/loc-delta.sh --stdin` for large repeated
    //    ` b/` paths across mode-change, empty-new, rename, binary, and 400-line counted files.
    let rep_2048 = "foo b/".repeat(2048);
    let mut mode_2048 = String::new();
    for i in 0..10 {
        let p = format!("src/{rep_2048}m{i}.rs");
        mode_2048.push_str(&format!(
            "diff --git a/{p} b/{p}\nold mode 100644\nnew mode 100755\n"
        ));
    }
    let out_mode = run_script_stdin(&["--stdin"], &mode_2048);
    assert_eq!(
        out_mode.status.code(),
        Some(0),
        "10 mode-change records with 2048 `foo b/` reps must exit 0; stdout={}, stderr={}",
        String::from_utf8_lossy(&out_mode.stdout),
        String::from_utf8_lossy(&out_mode.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out_mode.stdout).contains("0 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&out_mode.stdout)
    );

    let rep_512 = "foo b/".repeat(512);
    let prod_path = format!("src/{rep_512}prod.rs");
    let added_400: String = (0..400)
        .map(|i| format!("+pub const P_{i}: usize = {i};\n"))
        .collect();
    let new_400_repeated = format!(
        "diff --git a/{prod_path} b/{prod_path}\n\
         new file mode 100644\n\
         index 0000000..1234567\n\
         --- /dev/null\n\
         +++ b/{prod_path}\t\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let out_400 = run_script_stdin(&["--stdin"], &new_400_repeated);
    assert_eq!(
        out_400.status.code(),
        Some(1),
        "400-line counted file with 512 `foo b/` reps must fail cap (exit 1); stdout={}, stderr={}",
        String::from_utf8_lossy(&out_400.stdout),
        String::from_utf8_lossy(&out_400.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out_400.stderr).contains("400 non-test src/ lines added"),
        "stderr={}",
        String::from_utf8_lossy(&out_400.stderr)
    );

    // An uncounted symlink outside src/ whose name contains ` b/src/` must not be falsely
    // rejected due to an unused bogus split candidate, while a counted symlink under src/
    // with ` b/` in its path must still be rejected.
    let uncounted_symlink = concat!(
        "diff --git a/docs/foo b/src/bar.rs b/docs/foo b/src/bar.rs\n",
        "index 1111111..2222222 120000\n",
        "--- a/docs/foo b/src/bar.rs\t\n",
        "+++ b/docs/foo b/src/bar.rs\t\n",
        "@@ -1,1 +1,1 @@\n",
        "-old-target\n",
        "+new-target\n",
    );
    let out_uncounted_link = run_script_stdin(&["--stdin"], uncounted_symlink);
    assert_eq!(
        out_uncounted_link.status.code(),
        Some(0),
        "uncounted symlink containing ` b/src/` must exit 0; stdout={}, stderr={}",
        String::from_utf8_lossy(&out_uncounted_link.stdout),
        String::from_utf8_lossy(&out_uncounted_link.stderr)
    );

    let counted_symlink = concat!(
        "diff --git a/src/foo b/bar.rs b/src/foo b/bar.rs\n",
        "index 1111111..2222222 120000\n",
        "--- a/src/foo b/bar.rs\t\n",
        "+++ b/src/foo b/bar.rs\t\n",
        "@@ -1,1 +1,1 @@\n",
        "-old-target\n",
        "+new-target\n",
    );
    let out_counted_link = run_script_stdin(&["--stdin"], counted_symlink);
    assert_eq!(
        out_counted_link.status.code(),
        Some(2),
        "counted symlink containing ` b/` must exit 2; stdout={}, stderr={}",
        String::from_utf8_lossy(&out_counted_link.stdout),
        String::from_utf8_lossy(&out_counted_link.stderr)
    );

    // 3. Fail-closed checks on duplicate, mismatched, spoofed, and noncanonical repeated ` b/` paths.
    let dup_mode = format!(
        "diff --git a/{prod_path} b/{prod_path}\nold mode 100644\nnew mode 100755\n\
         diff --git a/{prod_path} b/{prod_path}\nold mode 100644\nnew mode 100755\n"
    );
    let differing_mode = format!(
        "diff --git a/{prod_path} b/src/{rep_512}foo b/prod.rs\nold mode 100644\nnew mode 100755\n"
    );
    let spoofed_tests_rs = format!(
        "diff --git a/src/foo b/src/tests.rs b/src/foo b/src/tests.rs\n\
         new file mode 100644\n\
         index 0000000..1234567\n\
         --- /dev/null\n\
         +++ b/src/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let spoofed_diff_without_rename = format!(
        "diff --git a/src/foo b/src/tests.rs b/src/foo b/src/tests.rs\n\
         index 1111111..2222222 100644\n\
         --- a/src/foo b/src/tests.rs b/src/foo\t\n\
         +++ b/src/tests.rs\n\
         @@ -0,0 +1,400 @@\n\
         {added_400}"
    );
    let mismatched_ambiguous_rename = concat!(
        "diff --git a/src/foo b/bar b/baz.rs\n",
        "similarity index 100%\n",
        "rename from src/foo\n",
        "rename to baz.rs\n",
    );
    let dotdot_in_repeated = format!(
        "diff --git a/src/{rep_512}../prod.rs b/src/{rep_512}../prod.rs\n\
         old mode 100644\nnew mode 100755\n"
    );
    let dot_before_sep_only =
        "diff --git a/src/.. b/prod.rs\nold mode 100644\nnew mode 100755\n".to_string();

    for (label, bad) in [
        ("duplicate-mode", dup_mode.as_str()),
        ("differing-mode", differing_mode.as_str()),
        ("spoofed-tests-rs", spoofed_tests_rs.as_str()),
        (
            "spoofed-diff-without-rename",
            spoofed_diff_without_rename.as_str(),
        ),
        ("mismatched-ambiguous-rename", mismatched_ambiguous_rename),
        ("dotdot-in-repeated", dotdot_in_repeated.as_str()),
        ("dot-before-sep-only", dot_before_sep_only.as_str()),
    ] {
        let out = run_script_stdin(&["--stdin"], bad);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{label} must fail closed with exit 2; stdout={}, stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 4. Real Git repository test with ` b/` in a tracked counted filename.
    let repo = TempRepo::new("path-with-b-sep");
    repo.write_file(
        "src/foo b/bar.rs",
        "pub fn one() -> i32 { 1 }\npub fn two() -> i32 { 2 }\n",
    );
    repo.git(&["add", "src/foo b/bar.rs"]);
    repo.git(&["commit", "-m", "add file with b/ in path"]);

    let rev_out = run_script(repo.path(), &["HEAD~1", "HEAD"]);
    assert_eq!(
        rev_out.status.code(),
        Some(0),
        "real repo file containing ` b/` must exit 0; stdout={}, stderr={}",
        String::from_utf8_lossy(&rev_out.stdout),
        String::from_utf8_lossy(&rev_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rev_out.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&rev_out.stdout)
    );

    let git_diff = String::from_utf8(
        repo.git(&[
            "diff",
            "--no-color",
            "--unified=0",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD~1",
            "HEAD",
        ])
        .stdout,
    )
    .expect("UTF-8 git diff");
    let stdin_out = run_script_stdin_in(Some(repo.path()), &["--stdin"], &git_diff);
    assert_eq!(
        stdin_out.status.code(),
        Some(0),
        "stdin diff for file containing ` b/` must exit 0; stdout={}, stderr={}",
        String::from_utf8_lossy(&stdin_out.stdout),
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stdin_out.stdout).contains("2 non-test src/ lines added"),
        "stdout={}",
        String::from_utf8_lossy(&stdin_out.stdout)
    );
}
