#!/usr/bin/env bash
# Measures added non-blank, non-comment lines under src/, excluding src/**/tests.rs,
# per CHARTER.md ("M1 delivery plan"). Exits non-zero when the total is >= 400.
set -euo pipefail

LIMIT=400

if [ $# -gt 2 ]; then
  echo "Usage: $0 [<base-ref> [<head-ref>]]" >&2
  exit 64
fi

cd "$(git rev-parse --show-toplevel)"
EMPTY_TREE="4b825dc642cb6eb9a060e54bf8d69288f1904902"

if [ $# -eq 2 ]; then
  BASE="$1"
  HEAD_REF="$2"
  MODE="range"
elif [ $# -eq 1 ]; then
  BASE="$1"
  HEAD_REF=""
  MODE="worktree"
else
  MODE="worktree"
  HEAD_REF=""
  if [ -n "${GITHUB_BASE_REF:-}" ] && git rev-parse --verify "origin/${GITHUB_BASE_REF}" >/dev/null 2>&1; then
    BASE="$(git merge-base "origin/${GITHUB_BASE_REF}" HEAD)"
    HEAD_REF="HEAD"
    MODE="range"
  elif git rev-parse --verify origin/main >/dev/null 2>&1; then
    BASE="$(git merge-base origin/main HEAD)"
    if [ "$BASE" = "$(git rev-parse HEAD)" ] \
      && git diff --quiet -- src/ \
      && git diff --cached --quiet -- src/ \
      && [ -z "$(git ls-files --others --exclude-standard -- src/)" ]; then
      if git rev-parse --verify HEAD~1 >/dev/null 2>&1; then
        BASE="HEAD~1"
        HEAD_REF="HEAD"
        MODE="range"
      fi
    fi
  elif git rev-parse --verify main >/dev/null 2>&1; then
    BASE="$(git merge-base main HEAD)"
  elif git rev-parse --verify HEAD~1 >/dev/null 2>&1; then
    BASE="HEAD~1"
  else
    BASE="$EMPTY_TREE"
  fi
fi

python3 - "$MODE" "$BASE" "$HEAD_REF" "$LIMIT" <<'PY'
import os
import re
import subprocess
import sys

mode, base, head_ref, limit_str = sys.argv[1:5]
limit = int(limit_str)


def is_counted_path(path: str) -> bool:
    if not path.startswith("src/"):
        return False
    if path == "src/tests.rs" or path.endswith("/tests.rs"):
        return False
    return True


def is_ident_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


def try_raw_string_start(line: str, i: int):
    if i > 0 and is_ident_char(line[i - 1]):
        return None
    n = len(line)
    j = i
    if line[j] in ("b", "c") and j + 1 < n and line[j + 1] == "r":
        j += 2
    elif line[j] == "r":
        j += 1
    else:
        return None
    hashes = 0
    while j < n and line[j] == "#":
        hashes += 1
        j += 1
    if j < n and line[j] == '"':
        return (hashes, j + 1)
    return None


def code_lines(text: str) -> set:
    result = set()
    block_depth = 0
    in_string = False
    raw_hashes = None

    for lineno, line in enumerate(text.splitlines(), start=1):
        i = 0
        n = len(line)
        has_code = False

        while i < n:
            if in_string:
                ch = line[i]
                if not ch.isspace():
                    has_code = True
                if ch == "\\":
                    i += 2
                    continue
                if ch == '"':
                    in_string = False
                i += 1
            elif raw_hashes is not None:
                ch = line[i]
                if not ch.isspace():
                    has_code = True
                if ch == '"':
                    end_marker = '"' + ("#" * raw_hashes)
                    if line.startswith(end_marker, i):
                        i += len(end_marker)
                        raw_hashes = None
                        continue
                i += 1
            elif block_depth > 0:
                if line.startswith("/*", i):
                    block_depth += 1
                    i += 2
                elif line.startswith("*/", i):
                    block_depth -= 1
                    i += 2
                else:
                    i += 1
            else:
                ch = line[i]
                if ch.isspace():
                    i += 1
                    continue
                if line.startswith("//", i):
                    break
                if line.startswith("/*", i):
                    block_depth += 1
                    i += 2
                    continue
                raw = try_raw_string_start(line, i)
                if raw is not None:
                    raw_hashes, i = raw
                    has_code = True
                    continue
                if ch == '"':
                    in_string = True
                    has_code = True
                    i += 1
                    continue
                if ch == "'":
                    has_code = True
                    if i + 1 < n and line[i + 1] == "\\":
                        j = i + 3
                        while j < n and line[j] != "'":
                            j += 1
                        i = j + 1 if j < n else n
                        continue
                    if i + 2 < n and line[i + 2] == "'":
                        i += 3
                        continue
                    i += 1
                    continue
                has_code = True
                i += 1

        if has_code:
            result.add(lineno)

    return result


diff_cmd = [
    "git",
    "-c",
    "core.quotePath=false",
    "diff",
    "--unified=0",
    "--no-ext-diff",
    "--no-color",
    base,
]
if mode == "range":
    diff_cmd.append(head_ref)
diff_cmd.extend(["--", "src/"])

diff_out = subprocess.check_output(diff_cmd, text=True, errors="replace")

added_by_file: dict[str, set[int]] = {}
current_file = None
in_header = False
hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")

for line in diff_out.splitlines():
    if line.startswith("diff --git "):
        in_header = True
        current_file = None
    elif in_header and line.startswith("+++ "):
        target = line[4:]
        if target == "/dev/null":
            current_file = None
        elif target.startswith("b/"):
            path = target[2:]
            current_file = path if is_counted_path(path) else None
        else:
            current_file = None
    elif line.startswith("@@ "):
        in_header = False
        if current_file is not None:
            m = hunk_re.match(line)
            if m:
                start = int(m.group(1))
                count = 1 if m.group(2) is None else int(m.group(2))
                if count > 0:
                    added_by_file.setdefault(current_file, set()).update(
                        range(start, start + count)
                    )

if mode == "worktree":
    untracked_raw = subprocess.check_output(
        [
            "git",
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            "src/",
        ]
    )
    for raw_path in untracked_raw.split(b"\0"):
        if not raw_path:
            continue
        path = raw_path.decode("utf-8", errors="surrogateescape")
        if is_counted_path(path) and os.path.isfile(path):
            with open(path, "r", encoding="utf-8", errors="replace") as fh:
                line_count = len(fh.read().splitlines())
            if line_count > 0:
                added_by_file.setdefault(path, set()).update(range(1, line_count + 1))

total = 0
for path in sorted(added_by_file):
    added_lines = added_by_file[path]
    if not added_lines:
        continue
    if mode == "range":
        content = subprocess.check_output(
            ["git", "show", f"{head_ref}:{path}"], text=True, errors="replace"
        )
    else:
        if not os.path.isfile(path):
            continue
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            content = fh.read()
    counted = len(added_lines & code_lines(content))
    total += counted
    print(f"  {counted:4d}  {path}")

range_desc = f"{base}..{head_ref}" if mode == "range" else f"{base}..WORKTREE"
print(f"loc-delta ({range_desc}): {total} non-test src/ lines added (limit: < {limit})")

if total >= limit:
    print(f"FAIL: {total} >= {limit}", file=sys.stderr)
    sys.exit(1)
PY
