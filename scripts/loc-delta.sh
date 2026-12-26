#!/usr/bin/env bash
set -euo pipefail

LIMIT=400
USE_STDIN=0
ARGS=()

usage() {
  printf '%s\n' "usage: scripts/loc-delta.sh [--limit N] [--stdin] [<base> [<head>]]" >&2
  exit 2
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --limit)
      [ "$#" -ge 2 ] || usage
      LIMIT="$2"
      shift 2
      ;;
    --stdin)
      USE_STDIN=1
      shift
      ;;
    --help|-h)
      usage
      ;;
    --)
      shift
      while [ "$#" -gt 0 ]; do
        ARGS+=("$1")
        shift
      done
      ;;
    -*)
      printf 'loc-delta: error: unknown option: %s\n' "$1" >&2
      exit 2
      ;;
    *)
      ARGS+=("$1")
      shift
      ;;
  esac
done

if ! printf '%s' "$LIMIT" | grep -Eq '^[1-9][0-9]*$'; then
  printf 'loc-delta: error: invalid --limit value: %s\n' "$LIMIT" >&2
  exit 2
fi

if [ "$USE_STDIN" -eq 1 ] && [ "${#ARGS[@]}" -gt 0 ]; then
  printf '%s\n' "loc-delta: error: --stdin cannot be combined with revision arguments" >&2
  exit 2
fi

if [ "${#ARGS[@]}" -gt 2 ]; then
  printf '%s\n' "loc-delta: error: expected at most two revision arguments" >&2
  exit 2
fi

TMP_DIFF="$(mktemp)"
TMP_UNTRACKED="$(mktemp)"
cleanup() {
  rm -f "$TMP_DIFF" "$TMP_UNTRACKED"
}
trap cleanup EXIT

if [ "$USE_STDIN" -eq 1 ]; then
  cat > "$TMP_DIFF"
else
  REPO_ROOT="$(git rev-parse --show-toplevel)" || {
    printf '%s\n' "loc-delta: error: not inside a git repository" >&2
    exit 2
  }
  cd "$REPO_ROOT"

  GIT_DIFF=(
    git
    -c diff.noprefix=false
    -c diff.mnemonicPrefix=false
    -c diff.colorMoved=no
    -c diff.relative=false
    -c core.quotepath=false
    diff
    --no-ext-diff
    --no-color
    --unified=0
    --src-prefix=a/
    --dst-prefix=b/
  )

  INCLUDE_UNTRACKED=0
  if [ "${#ARGS[@]}" -eq 2 ]; then
    "${GIT_DIFF[@]}" "${ARGS[0]}" "${ARGS[1]}" -- > "$TMP_DIFF"
  elif [ "${#ARGS[@]}" -eq 1 ]; then
    if [[ "${ARGS[0]}" == *..* ]]; then
      "${GIT_DIFF[@]}" "${ARGS[0]}" -- > "$TMP_DIFF"
    else
      "${GIT_DIFF[@]}" "${ARGS[0]}" -- > "$TMP_DIFF"
      INCLUDE_UNTRACKED=1
    fi
  else
    BASE=""
    if [ -n "${LOC_DELTA_BASE:-}" ]; then
      BASE="$LOC_DELTA_BASE"
    elif git rev-parse --verify origin/main >/dev/null 2>&1; then
      BASE="$(git merge-base origin/main HEAD)"
    elif git rev-parse --verify main >/dev/null 2>&1; then
      BASE="$(git merge-base main HEAD)"
    elif git rev-parse --verify HEAD~1 >/dev/null 2>&1; then
      BASE="$(git rev-parse --verify HEAD~1)"
    else
      printf '%s\n' "loc-delta: error: unable to resolve base revision (pass <base> or set LOC_DELTA_BASE)" >&2
      exit 2
    fi
    "${GIT_DIFF[@]}" "$BASE" -- > "$TMP_DIFF"
    INCLUDE_UNTRACKED=1
  fi

  if [ "$INCLUDE_UNTRACKED" -eq 1 ]; then
    git ls-files -z --others --exclude-standard -- src/ > "$TMP_UNTRACKED"
    while IFS= read -r -d '' untracked; do
      set +e
      "${GIT_DIFF[@]}" --no-index -- /dev/null "$untracked" >> "$TMP_DIFF"
      rc=$?
      set -e
      if [ "$rc" -ne 0 ] && [ "$rc" -ne 1 ]; then
        printf 'loc-delta: error: git diff --no-index failed (exit %d) for %s\n' "$rc" "$untracked" >&2
        exit 2
      fi
    done < "$TMP_UNTRACKED"
  fi
fi

awk -v limit="$LIMIT" -v "sq='" '
function fail(msg) {
  printf "loc-delta: error: line %d: %s\n", NR, msg > "/dev/stderr"
  had_error = 1
  exit 2
}

function is_counted_path(path) {
  if (path !~ /^src\//) {
    return 0
  }
  if (path ~ /^src\/(.*\/)?tests\.rs$/) {
    return 0
  }
  return 1
}

function parse_hunk(line,    parts, old_spec, new_spec, old_p, new_p) {
  if (line !~ /^@@ -[0-9]+(,[0-9]+)? \+[0-9]+(,[0-9]+)? @@/) {
    fail("malformed hunk header: " line)
  }
  split(line, parts, " ")
  if (parts[1] != "@@" || parts[4] != "@@") {
    fail("malformed hunk header delimiters: " line)
  }
  old_spec = substr(parts[2], 2)
  new_spec = substr(parts[3], 2)
  if (split(old_spec, old_p, ",") == 2) {
    old_rem = old_p[2] + 0
  } else {
    old_rem = 1
  }
  if (split(new_spec, new_p, ",") == 2) {
    new_rem = new_p[2] + 0
  } else {
    new_rem = 1
  }
  in_block = 0
}

function is_code_line(s,    n, i, ch, two, has_code, in_str) {
  sub(/\r$/, "", s)
  n = length(s)
  has_code = 0
  in_str = 0
  i = 1
  while (i <= n) {
    ch = substr(s, i, 1)
    two = (i < n) ? substr(s, i, 2) : ""
    if (in_block > 0) {
      if (two == "/*") {
        in_block++
        i += 2
      } else if (two == "*/") {
        in_block--
        i += 2
      } else {
        i++
      }
    } else if (in_str) {
      has_code = 1
      if (ch == "\\" && i < n) {
        i += 2
      } else if (ch == "\"") {
        in_str = 0
        i++
      } else {
        i++
      }
    } else {
      if (ch == " " || ch == "\t") {
        i++
      } else if (two == "//") {
        break
      } else if (two == "/*") {
        in_block++
        i += 2
      } else if (substr(s, i, 3) == sq "\"" sq) {
        has_code = 1
        i += 3
      } else if (substr(s, i, 4) == sq "\\\"" sq) {
        has_code = 1
        i += 4
      } else if (ch == "\"") {
        has_code = 1
        in_str = 1
        i++
      } else {
        has_code = 1
        i++
      }
    }
  }
  return has_code
}

function start_file(line) {
  if (line !~ /^diff --git a\/.+ b\/.+$/) {
    fail("malformed diff --git header (missing a/ or b/ prefix): " line)
  }
  state = "FILE_HEADER"
  counted = 0
  dst_deleted = 0
  src_is_null = 0
  dst_path = ""
  in_block = 0
  old_rem = 0
  new_rem = 0
}

BEGIN {
  state = "OUTSIDE"
  total = 0
  had_error = 0
  old_rem = 0
  new_rem = 0
  in_block = 0
}

{
  if (state == "OUTSIDE") {
    start_file($0)
    next
  }

  if (state == "FILE_HEADER") {
    if ($0 ~ /^diff --git /) {
      start_file($0)
      next
    }
    if ($0 ~ /^(old|new|deleted file|new file) mode [0-7]+$/ ||
        $0 ~ /^(copy|rename) (from|to) .+$/ ||
        $0 ~ /^(similarity|dissimilarity) index [0-9]+%$/ ||
        $0 ~ /^index [0-9a-f]+\.\.[0-9a-f]+( [0-7]+)?$/) {
      next
    }
    if ($0 ~ /^--- (a\/.+|\/dev\/null)$/) {
      src_is_null = ($0 == "--- /dev/null") ? 1 : 0
      state = "EXPECT_PLUS"
      next
    }
    if ($0 ~ /^Binary files (a\/.+|\/dev\/null) and (b\/.+|\/dev\/null) differ$/) {
      bin_dst = $0
      sub(/^Binary files (a\/.+|\/dev\/null) and /, "", bin_dst)
      sub(/ differ$/, "", bin_dst)
      if (bin_dst ~ /^b\// && is_counted_path(substr(bin_dst, 3))) {
        fail("binary file under counted src/ path: " substr(bin_dst, 3))
      }
      state = "AFTER_BINARY"
      next
    }
    fail("unexpected diff file header: " $0)
  }

  if (state == "AFTER_BINARY") {
    if ($0 ~ /^diff --git /) {
      start_file($0)
      next
    }
    fail("unexpected line after binary diff entry: " $0)
  }

  if (state == "EXPECT_PLUS") {
    if ($0 !~ /^\+\+\+ (b\/.+|\/dev\/null)$/) {
      fail("expected +++ b/<path> or +++ /dev/null header, got: " $0)
    }
    if ($0 == "+++ /dev/null") {
      if (src_is_null) {
        fail("invalid diff header: both --- and +++ are /dev/null")
      }
      dst_path = "/dev/null"
      dst_deleted = 1
      counted = 0
    } else {
      dst_path = substr($0, 7)
      dst_deleted = 0
      counted = is_counted_path(dst_path)
    }
    state = "EXPECT_HUNK"
    next
  }

  if (state == "EXPECT_HUNK") {
    parse_hunk($0)
    state = "IN_HUNK"
    next
  }

  if (state == "IN_HUNK") {
    if (old_rem > 0 || new_rem > 0) {
      if ($0 == "\\ No newline at end of file") {
        next
      }
      prefix = substr($0, 1, 1)
      if (prefix == "+") {
        if (dst_deleted) {
          fail("unexpected added line in deleted file")
        }
        new_rem--
        if (new_rem < 0) {
          fail("hunk added-line count exceeded header")
        }
        if (counted && is_code_line(substr($0, 2))) {
          total++
          file_counts[dst_path]++
        }
        next
      }
      if (prefix == "-") {
        old_rem--
        if (old_rem < 0) {
          fail("hunk removed-line count exceeded header")
        }
        next
      }
      if (prefix == " ") {
        old_rem--
        new_rem--
        if (old_rem < 0 || new_rem < 0) {
          fail("hunk context-line count exceeded header")
        }
        next
      }
      fail("unexpected line inside diff hunk: " $0)
    }

    if ($0 == "\\ No newline at end of file") {
      next
    }
    if ($0 ~ /^@@ /) {
      parse_hunk($0)
      next
    }
    if ($0 ~ /^diff --git /) {
      start_file($0)
      next
    }
    fail("unexpected line after completed diff hunk: " $0)
  }

  fail("internal parser state error: " state)
}

END {
  if (had_error) {
    exit 2
  }
  if (state == "EXPECT_PLUS" || state == "EXPECT_HUNK" ||
      (state == "IN_HUNK" && (old_rem != 0 || new_rem != 0))) {
    printf "loc-delta: error: truncated diff (state=%s old_rem=%d new_rem=%d)\n", state, old_rem, new_rem > "/dev/stderr"
    exit 2
  }

  n_files = 0
  for (f in file_counts) {
    n_files++
    sorted[n_files] = f
  }
  for (i = 1; i <= n_files; i++) {
    for (j = i + 1; j <= n_files; j++) {
      if (sorted[i] > sorted[j]) {
        tmp = sorted[i]
        sorted[i] = sorted[j]
        sorted[j] = tmp
      }
    }
  }
  for (i = 1; i <= n_files; i++) {
    printf "  %s: %d\n", sorted[i], file_counts[sorted[i]]
  }

  if (total >= limit) {
    printf "loc-delta: FAIL — %d non-test src/ lines added (limit: < %d)\n", total, limit > "/dev/stderr"
    exit 1
  }
  printf "loc-delta: OK — %d non-test src/ lines added (limit: < %d)\n", total, limit
}
' "$TMP_DIFF"
