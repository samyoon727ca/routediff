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

for arg in "${ARGS[@]+"${ARGS[@]}"}"; do
  if [ -z "$arg" ] || [[ "$arg" == -* ]]; then
    printf 'loc-delta: error: invalid revision argument: %s\n' "$arg" >&2
    exit 2
  fi
done

command -v python3 >/dev/null 2>&1 || {
  printf '%s\n' "loc-delta: error: python3 is required" >&2
  exit 2
}

TMP_DIFF="$(mktemp)"
TMP_UNTRACKED="$(mktemp)"
cleanup() {
  rm -f "$TMP_DIFF" "$TMP_UNTRACKED"
}
trap cleanup EXIT

DST_MODE="stdin"
DST_REV=""
REPO_ROOT=""

# Neutralize inherited Git pathspec/diff settings that could disable matching or alter output.
unset GIT_LITERAL_PATHSPECS \
  GIT_GLOB_PATHSPECS \
  GIT_NOGLOB_PATHSPECS \
  GIT_ICASE_PATHSPECS \
  GIT_EXTERNAL_DIFF \
  GIT_DIFF_OPTS \
  GIT_TEXTCONV

if [ "$USE_STDIN" -eq 1 ]; then
  cat > "$TMP_DIFF"
else
  REPO_ROOT="$(git --no-pager rev-parse --show-toplevel)" || {
    printf '%s\n' "loc-delta: error: not inside a git repository" >&2
    exit 2
  }
  cd "$REPO_ROOT"

  GIT_DIFF=(
    git
    --no-pager
    -c diff.noprefix=false
    -c diff.mnemonicPrefix=false
    -c diff.colorMoved=no
    -c diff.relative=false
    -c core.quotepath=false
    -c diff.renames=true
    -c diff.suppressBlankEmpty=false
    -c diff.interHunkContext=0
    diff
    --no-ext-diff
    --no-color
    --no-textconv
    --full-index
    --submodule=short
    --unified=0
    --src-prefix=a/
    --dst-prefix=b/
  )

  # Restrict to counted paths before rename detection so moves from excluded
  # paths (e.g. src/**/tests.rs, tests/) into counted src/ are measured as additions.
  # Use glob magic so only files named tests.rs are excluded (not directories named tests.rs/).
  COUNTED_PATHSPECS=(
    ':(top)src/'
    ':(top,exclude,glob)src/**/tests.rs'
  )

  verify_tree() {
    local rev="$1"
    if [ -z "$rev" ] || [[ "$rev" == -* ]] || ! git --no-pager rev-parse --verify "${rev}^{tree}" >/dev/null 2>&1; then
      printf 'loc-delta: error: invalid git revision: %s\n' "$rev" >&2
      exit 2
    fi
  }

  INCLUDE_UNTRACKED=0
  if [ "${#ARGS[@]}" -eq 2 ]; then
    verify_tree "${ARGS[0]}"
    verify_tree "${ARGS[1]}"
    "${GIT_DIFF[@]}" "${ARGS[0]}" "${ARGS[1]}" -- "${COUNTED_PATHSPECS[@]}" > "$TMP_DIFF"
    DST_MODE="rev"
    DST_REV="${ARGS[1]}"
  elif [ "${#ARGS[@]}" -eq 1 ]; then
    SPEC="${ARGS[0]}"
    if [[ "$SPEC" == *...* ]]; then
      LEFT="${SPEC%%...*}"
      RIGHT="${SPEC#*...}"
      if [[ "$RIGHT" == *..* ]]; then
        printf 'loc-delta: error: malformed revision range: %s\n' "$SPEC" >&2
        exit 2
      fi
      [ -n "$LEFT" ] || LEFT="HEAD"
      [ -n "$RIGHT" ] || RIGHT="HEAD"
      verify_tree "$LEFT"
      verify_tree "$RIGHT"
      MERGE_BASE="$(git --no-pager merge-base "$LEFT" "$RIGHT")" || {
        printf 'loc-delta: error: unable to compute merge-base for: %s\n' "$SPEC" >&2
        exit 2
      }
      "${GIT_DIFF[@]}" "$MERGE_BASE" "$RIGHT" -- "${COUNTED_PATHSPECS[@]}" > "$TMP_DIFF"
      DST_MODE="rev"
      DST_REV="$RIGHT"
    elif [[ "$SPEC" == *..* ]]; then
      LEFT="${SPEC%%..*}"
      RIGHT="${SPEC#*..}"
      if [[ "$RIGHT" == *..* ]]; then
        printf 'loc-delta: error: malformed revision range: %s\n' "$SPEC" >&2
        exit 2
      fi
      [ -n "$LEFT" ] || LEFT="HEAD"
      [ -n "$RIGHT" ] || RIGHT="HEAD"
      verify_tree "$LEFT"
      verify_tree "$RIGHT"
      "${GIT_DIFF[@]}" "$LEFT" "$RIGHT" -- "${COUNTED_PATHSPECS[@]}" > "$TMP_DIFF"
      DST_MODE="rev"
      DST_REV="$RIGHT"
    else
      verify_tree "$SPEC"
      "${GIT_DIFF[@]}" "$SPEC" -- "${COUNTED_PATHSPECS[@]}" > "$TMP_DIFF"
      DST_MODE="worktree"
      INCLUDE_UNTRACKED=1
    fi
  else
    BASE=""
    if [ -n "${LOC_DELTA_BASE:-}" ]; then
      BASE="$LOC_DELTA_BASE"
    elif git --no-pager rev-parse --verify origin/main >/dev/null 2>&1; then
      BASE="$(git --no-pager merge-base origin/main HEAD)"
    elif git --no-pager rev-parse --verify main >/dev/null 2>&1; then
      BASE="$(git --no-pager merge-base main HEAD)"
    elif git --no-pager rev-parse --verify HEAD~1 >/dev/null 2>&1; then
      BASE="$(git --no-pager rev-parse --verify HEAD~1)"
    else
      printf '%s\n' "loc-delta: error: unable to resolve base revision (pass <base> or set LOC_DELTA_BASE)" >&2
      exit 2
    fi
    verify_tree "$BASE"
    "${GIT_DIFF[@]}" "$BASE" -- "${COUNTED_PATHSPECS[@]}" > "$TMP_DIFF"
    DST_MODE="worktree"
    INCLUDE_UNTRACKED=1
  fi

  if [ "$INCLUDE_UNTRACKED" -eq 1 ]; then
    git --no-pager ls-files -z --others --exclude-standard -- "${COUNTED_PATHSPECS[@]}" > "$TMP_UNTRACKED"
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

python3 - "$TMP_DIFF" "$LIMIT" "$DST_MODE" "$DST_REV" "$REPO_ROOT" <<'PY'
import hashlib
import os
import re
import subprocess
import sys
from typing import Dict, List, Optional, Tuple

EMPTY_BLOB_SHA1 = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
EMPTY_BLOB_SHA256 = "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
HEX_DIGITS = set("0123456789abcdefABCDEF")
# Rust Reference §2.2 / rustc_lexer::is_whitespace (Unicode Pattern_White_Space).
RUST_WHITESPACE = frozenset("\t\n\x0b\x0c\r \x85\u200e\u200f\u2028\u2029")
VALID_GIT_MODES = frozenset({"100644", "100755", "120000", "160000"})
REGULAR_GIT_MODES = frozenset({"100644", "100755"})
MAX_EOF_PREFIX_HASH_BYTES = 32 * 1024 * 1024
MAX_EOF_PREFIX_HASH_OPS = 16384

RE_OLD_MODE = re.compile(r"^old mode ([0-7]{6})$")
RE_NEW_MODE = re.compile(r"^new mode ([0-7]{6})$")
RE_NEW_FILE_MODE = re.compile(r"^new file mode ([0-7]{6})$")
RE_DEL_FILE_MODE = re.compile(r"^deleted file mode ([0-7]{6})$")
RE_SIMILARITY = re.compile(r"^similarity index ([0-9]+)%$")
RE_DISSIMILARITY = re.compile(r"^dissimilarity index ([0-9]+)%$")
RE_RENAME_FROM = re.compile(r"^rename from (.+)$")
RE_RENAME_TO = re.compile(r"^rename to (.+)$")
RE_COPY_FROM = re.compile(r"^copy from (.+)$")
RE_COPY_TO = re.compile(r"^copy to (.+)$")
RE_INDEX = re.compile(r"^index ([0-9a-f]+)\.\.([0-9a-f]+)(?: ([0-7]{6}))?$")
RE_HUNK = re.compile(r"^@@ -([0-9]+)(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@(?: .*)?$")
RE_INVALID_GIT_PATH_CHAR = re.compile(r'[\x00-\x1f\x7f"\\]')


class ParseError(Exception):
    def __init__(self, line_no: int, message: str) -> None:
        super().__init__(message)
        self.line_no = line_no
        self.message = message


def fail(line_no: int, msg: str) -> None:
    raise ParseError(line_no, msg)


def is_valid_git_path(path: str) -> bool:
    if not path or path.startswith("/") or RE_INVALID_GIT_PATH_CHAR.search(path):
        return False
    return all(part not in ("", ".", "..") for part in path.split("/"))


def validate_git_path(line_no: int, path: str, label: str) -> str:
    if not is_valid_git_path(path):
        fail(line_no, f"invalid or noncanonical path in {label}: {path}")
    return path


def is_counted_path(path: str) -> bool:
    if not is_valid_git_path(path):
        return False
    if not path.startswith("src/"):
        return False
    if path == "src/tests.rs" or path.endswith("/tests.rs"):
        return False
    return True


def is_all_zeros(hex_str: str) -> bool:
    return 4 <= len(hex_str) <= len(EMPTY_BLOB_SHA256) and set(hex_str) == {"0"}


def is_empty_blob_hash(hex_str: str, require_full: bool = False) -> bool:
    if require_full:
        return hex_str in (EMPTY_BLOB_SHA1, EMPTY_BLOB_SHA256)
    return (
        (4 <= len(hex_str) <= len(EMPTY_BLOB_SHA1) and EMPTY_BLOB_SHA1.startswith(hex_str))
        or (4 <= len(hex_str) <= len(EMPTY_BLOB_SHA256) and EMPTY_BLOB_SHA256.startswith(hex_str))
    )


def split_git_lines(data: bytes) -> List[bytes]:
    if not data:
        return []
    lines = data.split(b"\n")
    if lines and lines[-1] == b"":
        lines.pop()
    return lines


def strip_single_trailing_tab(s: str) -> str:
    return s[:-1] if s.endswith("\t") else s


class RustLexer:
    """Line-by-line Rust lexical classifier tracking block comments, strings,
    raw strings (r/br/cr with arbitrary # delimiters), and char/byte literals."""

    def __init__(self) -> None:
        self.block_depth: int = 0
        self.in_str: bool = False
        self.raw_hashes: Optional[int] = None

    @staticmethod
    def _is_ident_char(ch: str) -> bool:
        return ch == "_" or ch.isalnum()

    @staticmethod
    def _match_raw_string_start(s: str, i: int, n: int) -> Optional[Tuple[int, int]]:
        if s[i] == "r":
            j = i + 1
        elif i + 1 < n and s[i : i + 2] in ("br", "cr"):
            j = i + 2
        else:
            return None
        hashes = 0
        while j < n and s[j] == "#":
            hashes += 1
            j += 1
        if j < n and s[j] == '"':
            return (j + 1, hashes)
        return None

    @staticmethod
    def _match_char_literal(s: str, i: int, n: int, is_byte: bool) -> Optional[int]:
        if i + 2 >= n:
            return None
        nxt = s[i + 1]
        if nxt == "'":
            return None
        if nxt == "\\":
            if i + 3 >= n:
                return None
            esc = s[i + 2]
            if esc in ("'", '"', "\\", "n", "r", "t", "0"):
                return i + 4 if s[i + 3] == "'" else None
            if esc == "x":
                if (
                    i + 5 < n
                    and s[i + 3] in HEX_DIGITS
                    and s[i + 4] in HEX_DIGITS
                    and s[i + 5] == "'"
                ):
                    return i + 6
                return None
            if esc == "u" and not is_byte:
                if i + 4 < n and s[i + 3] == "{" and s[i + 4] != "_":
                    j = i + 4
                    hex_count = 0
                    while j < n and s[j] != "}":
                        if s[j] in HEX_DIGITS:
                            hex_count += 1
                        elif s[j] != "_":
                            return None
                        j += 1
                    if 1 <= hex_count <= 6 and j + 1 < n and s[j] == "}" and s[j + 1] == "'":
                        return j + 2
                return None
            return None
        return i + 3 if s[i + 2] == "'" else None

    def feed_line(self, line: str) -> bool:
        if line.endswith("\r"):
            line = line[:-1]
        n = len(line)
        i = 0
        has_code = False
        prev_ident = False

        while i < n:
            if self.block_depth > 0:
                if i + 1 < n and line[i] == "/" and line[i + 1] == "*":
                    self.block_depth += 1
                    i += 2
                elif i + 1 < n and line[i] == "*" and line[i + 1] == "/":
                    self.block_depth -= 1
                    i += 2
                else:
                    i += 1
                prev_ident = False
                continue

            if self.raw_hashes is not None:
                ch = line[i]
                if ch not in RUST_WHITESPACE:
                    has_code = True
                if ch == '"':
                    h = self.raw_hashes
                    if i + h < n and line[i + 1 : i + 1 + h] == "#" * h:
                        self.raw_hashes = None
                        i += 1 + h
                        prev_ident = False
                        continue
                i += 1
                prev_ident = False
                continue

            if self.in_str:
                ch = line[i]
                if ch not in RUST_WHITESPACE:
                    has_code = True
                if ch == "\\":
                    i += 2 if i + 1 < n else 1
                elif ch == '"':
                    self.in_str = False
                    i += 1
                else:
                    i += 1
                prev_ident = False
                continue

            ch = line[i]
            if ch in RUST_WHITESPACE:
                i += 1
                prev_ident = False
                continue

            if i + 1 < n and ch == "/" and line[i + 1] == "/":
                break

            if i + 1 < n and ch == "/" and line[i + 1] == "*":
                self.block_depth = 1
                i += 2
                prev_ident = False
                continue

            if not prev_ident:
                raw_match = self._match_raw_string_start(line, i, n)
                if raw_match is not None:
                    end_idx, hashes = raw_match
                    has_code = True
                    self.raw_hashes = hashes
                    i = end_idx
                    prev_ident = False
                    continue

                if ch in ("b", "c") and i + 1 < n and line[i + 1] == '"':
                    has_code = True
                    self.in_str = True
                    i += 2
                    prev_ident = False
                    continue

                if ch == "b" and i + 1 < n and line[i + 1] == "'":
                    char_end = self._match_char_literal(line, i + 1, n, is_byte=True)
                    if char_end is not None:
                        has_code = True
                        i = char_end
                        prev_ident = False
                        continue

            if ch == '"':
                has_code = True
                self.in_str = True
                i += 1
                prev_ident = False
                continue

            if ch == "'":
                has_code = True
                char_end = self._match_char_literal(line, i, n, is_byte=False)
                i = char_end if char_end is not None else i + 1
                prev_ident = False
                continue

            has_code = True
            prev_ident = self._is_ident_char(ch)
            i += 1

        return has_code


def classify_initial_shebang(lines: List[str], complete: bool) -> str:
    """Matches rustc_lexer::strip_shebang after optional leading UTF-8 BOM.

    Returns:
      - "yes": line 0 is a Rust shebang (ignored by rustc before tokenization)
      - "no": line 0 is not a shebang (including inner attributes like #![...])
      - "unknown": partial prefix ended in trivia after #! before deciding
    """
    if not lines or not lines[0].startswith("#!"):
        return "no"
    text = "\n".join(lines)
    n = len(text)
    i = 2
    while i < n:
        ch = text[i]
        if ch in RUST_WHITESPACE:
            i += 1
            continue
        if i + 1 < n and ch == "/" and text[i + 1] == "/":
            # Doc line comments (//! and /// not followed by /) are tokens, not trivia.
            if i + 2 < n and text[i + 2] == "!":
                return "yes"
            if i + 2 < n and text[i + 2] == "/" and (i + 3 >= n or text[i + 3] != "/"):
                return "yes"
            nl = text.find("\n", i + 2)
            i = n if nl == -1 else nl + 1
            continue
        if i + 1 < n and ch == "/" and text[i + 1] == "*":
            # Doc block comments (/*! and /** not followed by * or /) are tokens, not trivia.
            if i + 2 < n and text[i + 2] == "!":
                return "yes"
            if i + 2 < n and text[i + 2] == "*":
                if i + 3 >= n or text[i + 3] not in ("*", "/"):
                    return "yes"
            depth = 1
            j = i + 2
            while j < n and depth > 0:
                if j + 1 < n and text[j] == "/" and text[j + 1] == "*":
                    depth += 1
                    j += 2
                elif j + 1 < n and text[j] == "*" and text[j + 1] == "/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            if depth > 0:
                return "yes" if complete else "unknown"
            i = j
            continue
        return "no" if ch == "[" else "yes"
    return "yes" if complete else "unknown"


def lex_rust_lines(raw_lines: List[bytes], complete: bool) -> Optional[List[bool]]:
    if not raw_lines:
        return []
    lines = [raw.decode("utf-8", errors="surrogateescape") for raw in raw_lines]
    if lines[0].startswith("\ufeff"):
        lines[0] = lines[0][1:]
    shebang = classify_initial_shebang(lines, complete)
    if shebang == "unknown":
        return None
    lexer = RustLexer()
    if shebang == "yes":
        return [False] + [lexer.feed_line(line) for line in lines[1:]]
    return [lexer.feed_line(line) for line in lines]


def is_valid_split_at(body: str, idx: int) -> bool:
    """Return True iff splitting a segment-validated `diff --git a/<body>` body at
    offset `idx` (where `body[idx : idx + 3] == " b/"`) yields valid git paths."""
    if idx <= 0 or idx + 3 >= len(body) or body[idx : idx + 3] != " b/":
        return False
    prev = body[idx - 1]
    if prev == "/":
        return False
    if prev == ".":
        if idx == 1 or body[idx - 2] == "/":
            return False
        if body[idx - 2] == "." and (idx == 2 or body[idx - 3] == "/"):
            return False
    return True


class DiffGitHeader:
    """Compact linear-memory representation of `diff --git a/<body>`.

    Ambiguous ` b/` splits are resolved lazily by offset into `body` using
    subsequent headers or the unique same-path midpoint, avoiding O(n^2)
    candidate copying and retention.
    """

    __slots__ = ("body", "resolved_idx")

    def __init__(self, body: str, resolved_idx: Optional[int]) -> None:
        self.body = body
        self.resolved_idx = resolved_idx

    def is_resolved(self) -> bool:
        return self.resolved_idx is not None

    def pair(self) -> Tuple[str, str]:
        assert self.resolved_idx is not None
        idx = self.resolved_idx
        return (self.body[:idx], self.body[idx + 3 :])

    def resolve_same_path(self) -> Optional[str]:
        body = self.body
        n = len(body)
        if n < 5 or (n - 3) % 2 != 0:
            return None
        mid = (n - 3) // 2
        if self.resolved_idx is not None and self.resolved_idx != mid:
            return None
        if not is_valid_split_at(body, mid):
            return None
        src = body[:mid]
        if src != body[mid + 3 :]:
            return None
        self.resolved_idx = mid
        return src

    def resolve_src(self, path: str) -> bool:
        body = self.body
        idx = len(path)
        if self.resolved_idx is not None and self.resolved_idx != idx:
            return False
        if not is_valid_split_at(body, idx):
            return False
        if not body.startswith(path):
            return False
        self.resolved_idx = idx
        return True

    def resolve_dst(self, path: str) -> bool:
        body = self.body
        idx = len(body) - len(path) - 3
        if self.resolved_idx is not None and self.resolved_idx != idx:
            return False
        if not is_valid_split_at(body, idx):
            return False
        if not body.endswith(path):
            return False
        self.resolved_idx = idx
        return True


def parse_diff_git_header(line_no: int, line: str) -> DiffGitHeader:
    if not line.startswith("diff --git "):
        fail(line_no, f"malformed diff --git header (missing a/ or b/ prefix): {line}")
    rest = line[len("diff --git ") :]
    if not rest.startswith("a/"):
        fail(line_no, f"malformed diff --git header (missing a/ prefix): {line}")
    body = rest[2:]
    if not body or RE_INVALID_GIT_PATH_CHAR.search(body):
        fail(line_no, f"malformed or noncanonical diff --git header: {line}")
    # Single linear O(len(body)) pass validates all '/'-separated segments and
    # checks whether a unique or ambiguous valid ` b/` split offset exists.
    n = len(body)
    first_valid_idx: Optional[int] = None
    ambiguous = False
    seg_start = 0
    while True:
        slash = body.find("/", seg_start)
        seg_end = n if slash == -1 else slash
        seg_len = seg_end - seg_start
        if seg_len == 0:
            fail(line_no, f"malformed or noncanonical diff --git header: {line}")
        if seg_len == 1 and body[seg_start] == ".":
            fail(line_no, f"malformed or noncanonical diff --git header: {line}")
        if seg_len == 2 and body[seg_start:seg_end] == "..":
            fail(line_no, f"malformed or noncanonical diff --git header: {line}")
        if slash != -1 and seg_len >= 2 and body[slash - 2 : slash] == " b":
            split_idx = slash - 2
            prefix_len = split_idx - seg_start
            is_valid_prefix = (
                prefix_len > 0
                and not (prefix_len == 1 and body[seg_start] == ".")
                and not (prefix_len == 2 and body[seg_start:split_idx] == "..")
            )
            if is_valid_prefix and slash + 1 < n:
                if first_valid_idx is None:
                    first_valid_idx = split_idx
                else:
                    ambiguous = True
        if slash == -1:
            break
        seg_start = slash + 1
    if first_valid_idx is None:
        fail(line_no, f"malformed or noncanonical diff --git header: {line}")
    return DiffGitHeader(body, None if ambiguous else first_valid_idx)


class FileRecord:
    def __init__(self, start_line: int, header: DiffGitHeader) -> None:
        self.start_line = start_line
        self.header: Optional[DiffGitHeader] = header
        self.state = "FILE_HEADER"
        self.old_mode: Optional[str] = None
        self.new_mode: Optional[str] = None
        self.new_file_mode: Optional[str] = None
        self.deleted_file_mode: Optional[str] = None
        self.index_old: Optional[str] = None
        self.index_new: Optional[str] = None
        self.index_mode: Optional[str] = None
        self.similarity: Optional[int] = None
        self.dissimilarity: Optional[int] = None
        self.rename_from: Optional[str] = None
        self.rename_to: Optional[str] = None
        self.copy_from: Optional[str] = None
        self.copy_to: Optional[str] = None
        self.src_path: Optional[str] = None
        self.dst_path: Optional[str] = None
        self.dst_deleted: bool = False
        self.counted: bool = False
        self.old_rem: int = 0
        self.new_rem: int = 0
        self.dst_line: int = 0
        self.old_after: int = 0
        self.new_after: int = 0
        self.hunk_count: int = 0
        self.last_hunk_kind: Optional[str] = None
        self.hunk_has_change: bool = False
        self.src_eof: bool = False
        self.dst_eof: bool = False
        self.added_lines: List[Tuple[int, bytes]] = []
        self.dst_seen: Dict[int, bytes] = {}
        self.hunks: List[Tuple[int, int, int, int, List[Tuple[str, bytes]]]] = []

    def effective_dst_mode(self) -> Optional[str]:
        return self.new_file_mode or self.new_mode or self.index_mode


def validate_extended_headers(line_no: int, rec: FileRecord) -> None:
    if rec.old_mode is not None and rec.old_mode not in REGULAR_GIT_MODES:
        fail(line_no, f"unsupported old mode: {rec.old_mode}")
    if rec.new_mode is not None and rec.new_mode not in REGULAR_GIT_MODES:
        fail(line_no, f"unsupported new mode: {rec.new_mode}")
    if rec.new_file_mode is not None and rec.new_file_mode not in VALID_GIT_MODES:
        fail(line_no, f"unsupported new file mode: {rec.new_file_mode}")
    if rec.deleted_file_mode is not None and rec.deleted_file_mode not in VALID_GIT_MODES:
        fail(line_no, f"unsupported deleted file mode: {rec.deleted_file_mode}")
    if rec.index_mode is not None and rec.index_mode not in VALID_GIT_MODES:
        fail(line_no, f"unsupported index mode: {rec.index_mode}")

    if (rec.old_mode is None) != (rec.new_mode is None):
        fail(line_no, "incomplete mode change header (missing old mode or new mode)")
    if rec.old_mode is not None and rec.old_mode == rec.new_mode:
        fail(line_no, f"identical old mode and new mode: {rec.old_mode}")
    if (rec.rename_from is None) != (rec.rename_to is None):
        fail(line_no, "incomplete rename header (missing rename from or rename to)")
    if (rec.copy_from is None) != (rec.copy_to is None):
        fail(line_no, "incomplete copy header (missing copy from or copy to)")
    if rec.rename_from is not None and rec.copy_from is not None:
        fail(line_no, "conflicting rename and copy headers in same diff record")
    if rec.rename_from is not None and rec.rename_from == rec.rename_to:
        fail(line_no, f"invalid self-rename header: {rec.rename_from}")
    if rec.copy_from is not None and rec.copy_from == rec.copy_to:
        fail(line_no, f"invalid self-copy header: {rec.copy_from}")

    if rec.new_file_mode is not None and rec.deleted_file_mode is not None:
        fail(line_no, "conflicting new file mode and deleted file mode headers")
    if rec.new_file_mode is not None and any(
        x is not None
        for x in (
            rec.old_mode,
            rec.new_mode,
            rec.rename_from,
            rec.copy_from,
            rec.similarity,
            rec.dissimilarity,
        )
    ):
        fail(line_no, "conflicting extended headers with new file mode")
    if rec.deleted_file_mode is not None and any(
        x is not None
        for x in (
            rec.old_mode,
            rec.new_mode,
            rec.rename_from,
            rec.copy_from,
            rec.similarity,
            rec.dissimilarity,
        )
    ):
        fail(line_no, "conflicting extended headers with deleted file mode")

    if rec.similarity is not None and rec.rename_from is None and rec.copy_from is None:
        fail(line_no, "similarity index without rename or copy headers")
    if (rec.rename_from is not None or rec.copy_from is not None) and rec.similarity is None:
        fail(line_no, "rename or copy header missing similarity index")
    if rec.dissimilarity is not None and (
        rec.rename_from is not None or rec.copy_from is not None
    ):
        fail(line_no, "conflicting dissimilarity index with rename or copy headers")

    if rec.index_old is not None:
        assert rec.index_new is not None
        old_zero = is_all_zeros(rec.index_old)
        new_zero = is_all_zeros(rec.index_new)
        if old_zero and new_zero:
            fail(line_no, "index header cannot have all-zero old and new hashes")
        if rec.index_old == rec.index_new:
            fail(line_no, f"index header has identical old and new hashes: {rec.index_old}")
        if rec.new_file_mode is not None:
            if not old_zero or new_zero:
                fail(line_no, "new file mode requires index 0000.....<nonzero>")
            if rec.index_mode is not None:
                fail(line_no, f"new file index must not specify a mode: {rec.index_mode}")
        elif rec.deleted_file_mode is not None:
            if not new_zero or old_zero:
                fail(line_no, "deleted file mode requires index <nonzero>..0000...")
            if rec.index_mode is not None:
                fail(line_no, f"deleted file index must not specify a mode: {rec.index_mode}")
        else:
            if old_zero:
                fail(line_no, "zero old hash in index header without new file mode")
            if new_zero:
                fail(line_no, "zero new hash in index header without deleted file mode")
            if rec.old_mode is not None:
                if rec.index_mode is not None:
                    fail(
                        line_no,
                        f"mode change ({rec.old_mode} -> {rec.new_mode}) conflicts with index mode {rec.index_mode}",
                    )
            elif rec.index_mode is None:
                fail(
                    line_no,
                    "index header missing file mode for modification without mode change",
                )
        if rec.similarity == 100:
            fail(line_no, "100% similarity rename/copy cannot carry a differing index header")

    if rec.rename_from is not None and rec.rename_to is not None:
        if is_counted_path(rec.rename_to) and not is_counted_path(rec.rename_from):
            fail(
                line_no,
                f"rename from excluded path into counted src/ path: {rec.rename_from} -> {rec.rename_to}",
            )
    if rec.copy_from is not None and rec.copy_to is not None:
        if is_counted_path(rec.copy_to):
            fail(
                line_no,
                f"copy into counted src/ path cannot be measured safely: {rec.copy_from} -> {rec.copy_to}",
            )
    eff_mode = rec.effective_dst_mode()
    if eff_mode in ("120000", "160000") and rec.deleted_file_mode is None:
        assert rec.header is not None
        if rec.header.is_resolved():
            _, resolved_dst = rec.header.pair()
            if is_counted_path(resolved_dst):
                fail(
                    line_no,
                    f"unsupported special file mode {eff_mode} under counted src/ path",
                )
        elif rec.rename_from is None and rec.copy_from is None:
            same_path = rec.header.resolve_same_path()
            if same_path is not None and is_counted_path(same_path):
                fail(
                    line_no,
                    f"unsupported special file mode {eff_mode} under counted src/ path",
                )


def consume_no_newline_marker(line_no: int, rec: FileRecord) -> None:
    if rec.last_hunk_kind == "-":
        if rec.src_eof or rec.old_rem != 0:
            fail(line_no, "unexpected source no-newline marker before source EOF")
        rec.src_eof = True
    elif rec.last_hunk_kind == "+":
        if rec.dst_eof or rec.new_rem != 0:
            fail(line_no, "unexpected destination no-newline marker before destination EOF")
        rec.dst_eof = True
    elif rec.last_hunk_kind == " ":
        if rec.src_eof or rec.dst_eof or rec.old_rem != 0 or rec.new_rem != 0:
            fail(line_no, "unexpected context no-newline marker before EOF")
        rec.src_eof = True
        rec.dst_eof = True
    else:
        fail(line_no, "unexpected no-newline marker in diff hunk")
    rec.last_hunk_kind = "\\"


def parse_hunk(line_no: int, line: str, rec: FileRecord) -> None:
    if rec.hunk_count > 0 and not rec.hunk_has_change:
        fail(line_no, "context-only diff hunk contains no additions or deletions")
    m = RE_HUNK.match(line)
    if not m:
        fail(line_no, f"malformed hunk header: {line}")
    old_start = int(m.group(1))
    old_count = int(m.group(2)) if m.group(2) is not None else 1
    new_start = int(m.group(3))
    new_count = int(m.group(4)) if m.group(4) is not None else 1
    if old_count == 0 and new_count == 0:
        fail(line_no, f"empty hunk header: {line}")
    if old_count > 0 and old_start < 1:
        fail(line_no, f"invalid source start line in hunk header: {line}")
    if new_count > 0 and new_start < 1:
        fail(line_no, f"invalid destination start line in hunk header: {line}")

    if rec.src_path == "/dev/null":
        if rec.dst_eof:
            fail(line_no, f"unexpected hunk after destination no-newline EOF: {line}")
        if old_start != 0 or old_count != 0:
            fail(line_no, f"new file hunk must have -0,0 source range: {line}")
        if new_count == 0 or new_start != rec.new_after + 1:
            fail(
                line_no,
                f"new file hunk must cover destination continuously from line 1: {line}",
            )
        rec.old_after = 0
        rec.new_after = new_start + new_count - 1
    elif rec.dst_deleted:
        if rec.src_eof:
            fail(line_no, f"unexpected hunk after source no-newline EOF: {line}")
        if new_start != 0 or new_count != 0:
            fail(line_no, f"deleted file hunk must have +0,0 destination range: {line}")
        if old_count == 0 or old_start != rec.old_after + 1:
            fail(
                line_no,
                f"deleted file hunk must cover source continuously from line 1: {line}",
            )
        rec.old_after = old_start + old_count - 1
        rec.new_after = 0
    else:
        old_before = old_start - 1 if old_count > 0 else old_start
        new_before = new_start - 1 if new_count > 0 else new_start
        gap_old = old_before - rec.old_after
        gap_new = new_before - rec.new_after
        if gap_old != gap_new:
            fail(line_no, f"inconsistent source/destination hunk offset: {line}")
        if gap_old < 0:
            fail(line_no, f"overlapping or out-of-order hunk header: {line}")
        if rec.src_eof and (old_count > 0 or gap_old > 0):
            fail(line_no, f"hunk extends past source no-newline EOF: {line}")
        if rec.dst_eof and (new_count > 0 or gap_new > 0):
            fail(line_no, f"hunk extends past destination no-newline EOF: {line}")
        rec.old_after = old_before + old_count
        rec.new_after = new_before + new_count

    rec.hunk_count += 1
    rec.old_rem = old_count
    rec.new_rem = new_count
    rec.dst_line = new_start
    rec.last_hunk_kind = None
    rec.hunk_has_change = False
    rec.hunks.append((old_start, old_count, new_start, new_count, []))


def match_binary_line(line_no: int, line: str, rec: FileRecord) -> Tuple[str, str]:
    prefix = "Binary files "
    suffix = " differ"
    if not (line.startswith(prefix) and line.endswith(suffix)):
        fail(line_no, f"malformed binary diff line: {line}")
    body = line[len(prefix) : -len(suffix)]
    assert rec.header is not None
    if rec.rename_from is not None or rec.copy_from is not None:
        if not rec.header.is_resolved():
            fail(line_no, f"binary diff paths or metadata contradict diff headers: {line}")
        s, d = rec.header.pair()
    else:
        same_path = rec.header.resolve_same_path()
        if same_path is None:
            fail(line_no, f"binary diff paths or metadata contradict diff headers: {line}")
        s = d = same_path

    # Creation
    if (
        body == f"/dev/null and b/{d}"
        and s == d
        and rec.deleted_file_mode is None
        and rec.rename_from is None
        and rec.copy_from is None
        and rec.old_mode is None
        and rec.similarity is None
        and rec.dissimilarity is None
        and rec.index_mode is None
        and (
            rec.index_old is None
            or (
                is_all_zeros(rec.index_old)
                and rec.index_new is not None
                and not is_empty_blob_hash(rec.index_new, require_full=True)
            )
        )
    ):
        return ("/dev/null", d)
    # Deletion
    if (
        body == f"a/{s} and /dev/null"
        and s == d
        and rec.new_file_mode is None
        and rec.rename_from is None
        and rec.copy_from is None
        and rec.old_mode is None
        and rec.similarity is None
        and rec.dissimilarity is None
        and rec.index_mode is None
        and (
            rec.index_new is None
            or (
                is_all_zeros(rec.index_new)
                and rec.index_old is not None
                and not is_empty_blob_hash(rec.index_old, require_full=True)
            )
        )
    ):
        return (s, "/dev/null")
    # Modification / rename / copy
    if (
        body == f"a/{s} and b/{d}"
        and rec.new_file_mode is None
        and rec.deleted_file_mode is None
        and rec.similarity != 100
        and (
            rec.index_old is None
            or (
                not is_all_zeros(rec.index_old)
                and rec.index_new is not None
                and not is_all_zeros(rec.index_new)
            )
        )
        and (s == d or rec.rename_from is not None or rec.copy_from is not None)
    ):
        return (s, d)
    fail(line_no, f"binary diff paths or metadata contradict diff headers: {line}")


def finish_file(
    line_no: int,
    rec: FileRecord,
    records: List[FileRecord],
    seen_srcs: set,
    seen_dsts: set,
    dst_mode: str,
) -> None:
    if rec.state == "IN_HUNK":
        if rec.old_rem != 0 or rec.new_rem != 0:
            fail(
                line_no,
                f"truncated diff hunk (old_rem={rec.old_rem} new_rem={rec.new_rem})",
            )
        if not rec.hunk_has_change:
            fail(line_no, "context-only diff hunk contains no additions or deletions")
        if rec.src_path == "/dev/null":
            if rec.new_after == 0:
                fail(line_no, "new file patch has zero destination lines")
            if rec.index_new is not None and is_empty_blob_hash(rec.index_new, require_full=True):
                fail(line_no, "new file with full empty-blob hash cannot have a nonempty patch")
        elif rec.dst_deleted:
            if rec.old_after == 0:
                fail(line_no, "deleted file patch has zero source lines")
            if rec.index_old is not None and is_empty_blob_hash(rec.index_old, require_full=True):
                fail(
                    line_no,
                    "deleted file with full empty-blob hash cannot have a nonempty patch",
                )
        else:
            if (
                rec.index_old is not None
                and is_empty_blob_hash(rec.index_old, require_full=True)
                and rec.old_after > 0
            ):
                fail(line_no, "file with full empty-blob old hash cannot have source lines in patch")
            if (
                rec.index_new is not None
                and is_empty_blob_hash(rec.index_new, require_full=True)
                and rec.new_after > 0
            ):
                fail(
                    line_no,
                    "file with full empty-blob new hash cannot have destination lines in patch",
                )
        consumed_src = (
            None
            if (rec.copy_from is not None or rec.src_path in (None, "/dev/null"))
            else rec.src_path
        )
        if consumed_src is not None:
            if consumed_src in seen_srcs:
                fail(line_no, f"duplicate source path in diff: {consumed_src}")
            seen_srcs.add(consumed_src)
        if not rec.dst_deleted and rec.dst_path is not None:
            if rec.dst_path in seen_dsts:
                fail(line_no, f"duplicate destination path in diff: {rec.dst_path}")
            seen_dsts.add(rec.dst_path)
        rec.header = None
        records.append(rec)
        return

    if rec.state == "AFTER_BINARY":
        consumed_src = (
            None
            if (rec.copy_from is not None or rec.src_path in (None, "/dev/null"))
            else rec.src_path
        )
        if consumed_src is not None:
            if consumed_src in seen_srcs:
                fail(line_no, f"duplicate source path in diff: {consumed_src}")
            seen_srcs.add(consumed_src)
        if not rec.dst_deleted and rec.dst_path is not None:
            if rec.dst_path in seen_dsts:
                fail(line_no, f"duplicate destination path in diff: {rec.dst_path}")
            seen_dsts.add(rec.dst_path)
        rec.header = None
        records.append(rec)
        return

    if rec.state == "FILE_HEADER":
        validate_extended_headers(line_no, rec)
        if rec.dissimilarity is not None:
            fail(line_no, "incomplete diff file record (dissimilarity index without patch)")
        assert rec.header is not None

        is_pure_rename = (
            rec.similarity == 100
            and rec.rename_from is not None
            and rec.rename_to is not None
            and rec.rename_from != rec.rename_to
            and rec.index_old is None
            and rec.header.is_resolved()
        )
        is_pure_copy = (
            rec.similarity == 100
            and rec.copy_from is not None
            and rec.copy_to is not None
            and rec.copy_from != rec.copy_to
            and rec.index_old is None
            and rec.header.is_resolved()
        )
        same_path: Optional[str] = None
        if not is_pure_rename and not is_pure_copy:
            same_path = rec.header.resolve_same_path()

        is_mode_only = (
            rec.old_mode is not None
            and rec.new_mode is not None
            and rec.old_mode != rec.new_mode
            and rec.index_old is None
            and rec.rename_from is None
            and rec.copy_from is None
            and same_path is not None
        )
        require_full = dst_mode != "stdin"
        is_empty_new = (
            rec.new_file_mode in REGULAR_GIT_MODES
            and rec.index_old is not None
            and rec.index_new is not None
            and is_all_zeros(rec.index_old)
            and is_empty_blob_hash(rec.index_new, require_full=require_full)
            and same_path is not None
        )
        is_empty_del = (
            rec.deleted_file_mode in REGULAR_GIT_MODES
            and rec.index_old is not None
            and rec.index_new is not None
            and is_empty_blob_hash(rec.index_old, require_full=require_full)
            and is_all_zeros(rec.index_new)
            and same_path is not None
        )
        if is_mode_only or is_pure_rename or is_pure_copy or is_empty_new or is_empty_del:
            consumed_src = (
                rec.rename_from
                if is_pure_rename
                else None
                if (is_pure_copy or is_empty_new)
                else same_path
            )
            if consumed_src is not None:
                if consumed_src in seen_srcs:
                    fail(line_no, f"duplicate source path in diff: {consumed_src}")
                seen_srcs.add(consumed_src)
            if not is_empty_del:
                meta_dst = (
                    rec.rename_to
                    if is_pure_rename
                    else rec.copy_to
                    if is_pure_copy
                    else same_path
                )
                assert meta_dst is not None
                if meta_dst in seen_dsts:
                    fail(line_no, f"duplicate destination path in diff: {meta_dst}")
                seen_dsts.add(meta_dst)
            rec.header = None
            records.append(rec)
            return
        fail(line_no, "incomplete diff file record (missing patch or complete metadata-only change)")

    fail(line_no, f"truncated diff (state={rec.state})")


def parse_diff(diff_bytes: bytes, dst_mode: str) -> List[FileRecord]:
    records: List[FileRecord] = []
    seen_srcs: set = set()
    seen_dsts: set = set()
    rec: Optional[FileRecord] = None
    raw_lines = split_git_lines(diff_bytes)

    for line_no, raw_line in enumerate(raw_lines, start=1):
        line = raw_line.decode("utf-8", errors="surrogateescape")

        if rec is None:
            rec = FileRecord(line_no, parse_diff_git_header(line_no, line))
            continue

        if rec.state == "FILE_HEADER":
            if line.startswith("diff --git "):
                finish_file(line_no, rec, records, seen_srcs, seen_dsts, dst_mode)
                rec = FileRecord(line_no, parse_diff_git_header(line_no, line))
                continue

            m = RE_OLD_MODE.match(line)
            if m:
                if rec.old_mode is not None or rec.new_file_mode is not None or rec.deleted_file_mode is not None:
                    fail(line_no, f"conflicting or duplicate old mode header: {line}")
                if m.group(1) not in REGULAR_GIT_MODES:
                    fail(line_no, f"unsupported old mode header: {line}")
                rec.old_mode = m.group(1)
                continue

            m = RE_NEW_MODE.match(line)
            if m:
                if rec.old_mode is None or rec.new_mode is not None or rec.new_file_mode is not None or rec.deleted_file_mode is not None:
                    fail(line_no, f"conflicting or duplicate new mode header: {line}")
                if m.group(1) not in REGULAR_GIT_MODES:
                    fail(line_no, f"unsupported new mode header: {line}")
                rec.new_mode = m.group(1)
                continue

            m = RE_NEW_FILE_MODE.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.old_mode,
                        rec.new_mode,
                        rec.rename_from,
                        rec.rename_to,
                        rec.copy_from,
                        rec.copy_to,
                        rec.similarity,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate new file mode header: {line}")
                if m.group(1) not in VALID_GIT_MODES:
                    fail(line_no, f"unsupported new file mode header: {line}")
                assert rec.header is not None
                if rec.header.resolve_same_path() is None:
                    fail(line_no, f"new file mode contradicts differing diff --git paths: {line}")
                rec.new_file_mode = m.group(1)
                continue

            m = RE_DEL_FILE_MODE.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.old_mode,
                        rec.new_mode,
                        rec.rename_from,
                        rec.rename_to,
                        rec.copy_from,
                        rec.copy_to,
                        rec.similarity,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate deleted file mode header: {line}")
                if m.group(1) not in VALID_GIT_MODES:
                    fail(line_no, f"unsupported deleted file mode header: {line}")
                assert rec.header is not None
                if rec.header.resolve_same_path() is None:
                    fail(line_no, f"deleted file mode contradicts differing diff --git paths: {line}")
                rec.deleted_file_mode = m.group(1)
                continue

            m = RE_SIMILARITY.match(line)
            if m:
                val = int(m.group(1))
                if (
                    rec.similarity is not None
                    or rec.dissimilarity is not None
                    or rec.new_file_mode is not None
                    or rec.deleted_file_mode is not None
                    or val > 100
                ):
                    fail(line_no, f"invalid or duplicate similarity index header: {line}")
                rec.similarity = val
                continue

            m = RE_DISSIMILARITY.match(line)
            if m:
                val = int(m.group(1))
                if (
                    rec.similarity is not None
                    or rec.dissimilarity is not None
                    or rec.new_file_mode is not None
                    or rec.deleted_file_mode is not None
                    or rec.rename_from is not None
                    or rec.copy_from is not None
                    or val > 100
                ):
                    fail(line_no, f"invalid or duplicate dissimilarity index header: {line}")
                rec.dissimilarity = val
                continue

            m = RE_RENAME_FROM.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.rename_from,
                        rec.copy_from,
                        rec.copy_to,
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate rename from header: {line}")
                path = validate_git_path(line_no, m.group(1), "rename from")
                assert rec.header is not None
                if not rec.header.resolve_src(path):
                    fail(line_no, f"rename from contradicts diff --git header: {line}")
                rec.rename_from = path
                continue

            m = RE_RENAME_TO.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.rename_to,
                        rec.copy_from,
                        rec.copy_to,
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate rename to header: {line}")
                path = validate_git_path(line_no, m.group(1), "rename to")
                assert rec.header is not None
                if not rec.header.resolve_dst(path):
                    fail(line_no, f"rename to contradicts diff --git header: {line}")
                rec.rename_to = path
                continue

            m = RE_COPY_FROM.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.copy_from,
                        rec.rename_from,
                        rec.rename_to,
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate copy from header: {line}")
                path = validate_git_path(line_no, m.group(1), "copy from")
                assert rec.header is not None
                if not rec.header.resolve_src(path):
                    fail(line_no, f"copy from contradicts diff --git header: {line}")
                rec.copy_from = path
                continue

            m = RE_COPY_TO.match(line)
            if m:
                if any(
                    x is not None
                    for x in (
                        rec.copy_to,
                        rec.rename_from,
                        rec.rename_to,
                        rec.new_file_mode,
                        rec.deleted_file_mode,
                        rec.dissimilarity,
                    )
                ):
                    fail(line_no, f"conflicting or duplicate copy to header: {line}")
                path = validate_git_path(line_no, m.group(1), "copy to")
                assert rec.header is not None
                if not rec.header.resolve_dst(path):
                    fail(line_no, f"copy to contradicts diff --git header: {line}")
                rec.copy_to = path
                continue

            m = RE_INDEX.match(line)
            if m:
                if rec.index_old is not None:
                    fail(line_no, f"duplicate index header: {line}")
                old_h, new_h, mode_h = m.group(1), m.group(2), m.group(3)
                if dst_mode != "stdin":
                    valid_lens = (len(EMPTY_BLOB_SHA1), len(EMPTY_BLOB_SHA256))
                    if (
                        len(old_h) not in valid_lens
                        or len(new_h) not in valid_lens
                        or len(old_h) != len(new_h)
                    ):
                        fail(line_no, f"unexpected object hash length in index header: {line}")
                elif (
                    len(old_h) < 4
                    or len(new_h) < 4
                    or len(old_h) > len(EMPTY_BLOB_SHA256)
                    or len(new_h) > len(EMPTY_BLOB_SHA256)
                ):
                    fail(line_no, f"invalid object hash length in index header: {line}")
                if mode_h is not None and mode_h not in VALID_GIT_MODES:
                    fail(line_no, f"unsupported mode in index header: {line}")
                rec.index_old = old_h
                rec.index_new = new_h
                rec.index_mode = mode_h
                continue

            if line.startswith("--- "):
                validate_extended_headers(line_no, rec)
                if rec.similarity == 100:
                    fail(line_no, "100% similarity rename/copy cannot carry a text patch")
                src_hdr = strip_single_trailing_tab(line[4:])
                if src_hdr == "/dev/null":
                    if any(
                        x is not None
                        for x in (
                            rec.deleted_file_mode,
                            rec.rename_from,
                            rec.copy_from,
                            rec.old_mode,
                            rec.new_mode,
                            rec.similarity,
                            rec.dissimilarity,
                            rec.index_mode,
                        )
                    ):
                        fail(line_no, f"--- /dev/null contradicts extended headers: {line}")
                    if rec.index_old is not None and not is_all_zeros(rec.index_old):
                        fail(line_no, f"--- /dev/null contradicts non-zero index old hash: {line}")
                    if rec.index_new is not None and is_empty_blob_hash(
                        rec.index_new, require_full=True
                    ):
                        fail(line_no, "new file with full empty-blob hash cannot have a text patch")
                    assert rec.header is not None
                    if rec.header.resolve_same_path() is None:
                        fail(line_no, f"--- /dev/null contradicts differing diff --git paths: {line}")
                    rec.src_path = "/dev/null"
                elif src_hdr.startswith("a/") and len(src_hdr) > 2:
                    if rec.new_file_mode is not None:
                        fail(line_no, f"new file mode requires --- /dev/null, got: {line}")
                    src_p = validate_git_path(line_no, src_hdr[2:], "--- header")
                    assert rec.header is not None
                    if not rec.header.resolve_src(src_p):
                        fail(line_no, f"--- source path contradicts diff --git header: {line}")
                    rec.src_path = src_p
                else:
                    fail(line_no, f"malformed --- header: {line}")
                rec.state = "EXPECT_PLUS"
                continue

            if line.startswith("Binary files ") and line.endswith(" differ"):
                validate_extended_headers(line_no, rec)
                bin_src, bin_dst = match_binary_line(line_no, line, rec)
                rec.header = None
                rec.src_path = bin_src
                if bin_dst == "/dev/null":
                    rec.dst_path = "/dev/null"
                    rec.dst_deleted = True
                else:
                    validate_git_path(line_no, bin_dst, "binary diff header")
                    if is_counted_path(bin_dst):
                        fail(line_no, f"binary file under counted src/ path: {bin_dst}")
                    rec.dst_path = bin_dst
                    rec.dst_deleted = False
                rec.state = "AFTER_BINARY"
                continue

            fail(line_no, f"unexpected diff file header: {line}")

        if rec.state == "AFTER_BINARY":
            if line.startswith("diff --git "):
                finish_file(line_no, rec, records, seen_srcs, seen_dsts, dst_mode)
                rec = FileRecord(line_no, parse_diff_git_header(line_no, line))
                continue
            fail(line_no, f"unexpected line after binary diff entry: {line}")

        if rec.state == "EXPECT_PLUS":
            if not line.startswith("+++ "):
                fail(line_no, f"expected +++ b/<path> or +++ /dev/null header, got: {line}")
            dst_hdr = strip_single_trailing_tab(line[4:])
            if dst_hdr == "/dev/null":
                if rec.src_path == "/dev/null":
                    fail(line_no, "invalid diff header: both --- and +++ are /dev/null")
                if any(
                    x is not None
                    for x in (
                        rec.new_file_mode,
                        rec.rename_from,
                        rec.copy_from,
                        rec.old_mode,
                        rec.new_mode,
                        rec.similarity,
                        rec.dissimilarity,
                        rec.index_mode,
                    )
                ):
                    fail(line_no, f"+++ /dev/null contradicts extended headers: {line}")
                if rec.index_new is not None and not is_all_zeros(rec.index_new):
                    fail(line_no, f"+++ /dev/null contradicts non-zero index new hash: {line}")
                if rec.index_old is not None and is_empty_blob_hash(
                    rec.index_old, require_full=True
                ):
                    fail(line_no, "deleted file with full empty-blob hash cannot have a text patch")
                assert rec.header is not None
                if rec.header.resolve_same_path() is None:
                    fail(line_no, f"+++ /dev/null contradicts diff --git header: {line}")
                rec.header = None
                rec.dst_path = "/dev/null"
                rec.dst_deleted = True
                rec.counted = False
            elif dst_hdr.startswith("b/") and len(dst_hdr) > 2:
                if rec.deleted_file_mode is not None:
                    fail(line_no, f"deleted file mode requires +++ /dev/null, got: {line}")
                dst_p = validate_git_path(line_no, dst_hdr[2:], "+++ header")
                assert rec.header is not None
                if not rec.header.resolve_dst(dst_p):
                    fail(line_no, f"+++ destination path contradicts diff --git header: {line}")
                hdr_src, hdr_dst = rec.header.pair()
                if hdr_src != hdr_dst and rec.rename_from is None and rec.copy_from is None:
                    fail(line_no, "diff --git paths differ without rename or copy headers")
                rec.header = None
                rec.dst_path = dst_p
                rec.dst_deleted = False
                rec.counted = is_counted_path(dst_p)
                if rec.counted and rec.effective_dst_mode() in ("120000", "160000"):
                    fail(
                        line_no,
                        f"unsupported special file mode {rec.effective_dst_mode()} under counted src/ path: {dst_p}",
                    )
            else:
                fail(line_no, f"expected +++ b/<path> or +++ /dev/null header, got: {line}")
            rec.state = "EXPECT_HUNK"
            continue

        if rec.state == "EXPECT_HUNK":
            parse_hunk(line_no, line, rec)
            rec.state = "IN_HUNK"
            continue

        if rec.state == "IN_HUNK":
            if rec.old_rem > 0 or rec.new_rem > 0:
                if raw_line == b"\\ No newline at end of file":
                    consume_no_newline_marker(line_no, rec)
                    continue
                if not raw_line:
                    fail(line_no, "unexpected empty line inside diff hunk")
                prefix = raw_line[:1]
                payload = raw_line[1:]
                if prefix == b"+":
                    if rec.dst_deleted:
                        fail(line_no, "unexpected added line in deleted file")
                    if rec.dst_eof:
                        fail(line_no, "unexpected added line after destination no-newline EOF")
                    rec.new_rem -= 1
                    if rec.new_rem < 0:
                        fail(line_no, "hunk added-line count exceeded header")
                    if rec.counted:
                        rec.added_lines.append((rec.dst_line, payload))
                        rec.dst_seen[rec.dst_line] = payload
                    rec.hunks[-1][4].append(("+", payload))
                    rec.dst_line += 1
                    rec.last_hunk_kind = "+"
                    rec.hunk_has_change = True
                    continue
                if prefix == b"-":
                    if rec.src_eof:
                        fail(line_no, "unexpected removed line after source no-newline EOF")
                    rec.old_rem -= 1
                    if rec.old_rem < 0:
                        fail(line_no, "hunk removed-line count exceeded header")
                    rec.hunks[-1][4].append(("-", payload))
                    rec.last_hunk_kind = "-"
                    rec.hunk_has_change = True
                    continue
                if prefix == b" ":
                    if rec.src_eof or rec.dst_eof:
                        fail(line_no, "unexpected context line after no-newline EOF")
                    rec.old_rem -= 1
                    rec.new_rem -= 1
                    if rec.old_rem < 0 or rec.new_rem < 0:
                        fail(line_no, "hunk context-line count exceeded header")
                    if rec.counted:
                        rec.dst_seen[rec.dst_line] = payload
                    rec.hunks[-1][4].append((" ", payload))
                    rec.dst_line += 1
                    rec.last_hunk_kind = " "
                    continue
                fail(line_no, f"unexpected line inside diff hunk: {line}")

            if raw_line == b"\\ No newline at end of file":
                consume_no_newline_marker(line_no, rec)
                continue
            if line.startswith("@@ "):
                parse_hunk(line_no, line, rec)
                continue
            if line.startswith("diff --git "):
                finish_file(line_no, rec, records, seen_srcs, seen_dsts, dst_mode)
                rec = FileRecord(line_no, parse_diff_git_header(line_no, line))
                continue
            fail(line_no, f"unexpected line after completed diff hunk: {line}")

        fail(line_no, f"internal parser state error: {rec.state}")

    if rec is not None:
        finish_file(len(raw_lines), rec, records, seen_srcs, seen_dsts, dst_mode)

    return records


def git_env() -> Dict[str, str]:
    env = os.environ.copy()
    for key in list(env):
        if key.startswith("GIT_TRACE"):
            env.pop(key, None)
    env["LC_ALL"] = "C"
    env["LANGUAGE"] = "C"
    env["LANG"] = "C"
    return env


def check_git_clean(proc: subprocess.CompletedProcess, action: str) -> None:
    if proc.returncode != 0:
        err = proc.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{action} failed (exit {proc.returncode}): {err}")
    if proc.stderr:
        err = proc.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{action} reported diagnostics: {err or repr(proc.stderr)}")


def load_destination_bytes(dst_mode: str, dst_rev: str, repo_root: str, dst_path: str) -> bytes:
    if dst_mode == "rev":
        try:
            proc = subprocess.run(
                ["git", "--no-pager", "cat-file", "blob", f"{dst_rev}:{dst_path}"],
                cwd=repo_root,
                capture_output=True,
                env=git_env(),
            )
        except OSError as e:
            raise RuntimeError(
                f"failed to execute git cat-file blob {dst_rev}:{dst_path}: {e}"
            )
        check_git_clean(proc, f"git cat-file blob {dst_rev}:{dst_path}")
        return proc.stdout
    if dst_mode == "worktree":
        parts = dst_path.split("/")
        if not is_valid_git_path(dst_path):
            raise RuntimeError(f"unsafe destination path: {dst_path}")
        cur = repo_root
        for part in parts:
            cur = os.path.join(cur, part)
            if os.path.islink(cur):
                raise RuntimeError(f"symlink under counted src/ path is not supported: {dst_path}")
        full = cur
        src_real = os.path.realpath(os.path.join(repo_root, "src"))
        full_real = os.path.realpath(full)
        if not full_real.startswith(src_real + os.sep):
            raise RuntimeError(f"destination path escapes src/: {dst_path}")
        if not os.path.isfile(full):
            raise RuntimeError(f"destination file missing from working tree: {dst_path}")
        with open(full, "rb") as f:
            return f.read()
    raise RuntimeError(f"unsupported destination mode: {dst_mode}")


def verify_dst_bytes(rec: FileRecord, dst_bytes: bytes, source_desc: str) -> List[bytes]:
    dst_lines = split_git_lines(dst_bytes)
    if rec.new_after > len(dst_lines):
        raise RuntimeError(
            f"hunk destination end {rec.new_after} out of range for {source_desc} ({len(dst_lines)} lines)"
        )
    if rec.src_path == "/dev/null" and rec.new_after != len(dst_lines):
        raise RuntimeError(
            f"new file hunk destination end {rec.new_after} does not match "
            f"{source_desc} length ({len(dst_lines)} lines)"
        )
    if rec.dst_eof:
        if rec.new_after != len(dst_lines):
            raise RuntimeError(
                f"no-newline EOF marker at destination line {rec.new_after} does not match "
                f"{source_desc} length ({len(dst_lines)} lines)"
            )
        if not dst_bytes or dst_bytes.endswith(b"\n"):
            raise RuntimeError(
                f"no-newline EOF marker contradicts trailing newline in {source_desc}"
            )
    saw_last_dst = False
    for _, _, new_start, _, ops in rec.hunks:
        lineno = new_start
        for kind, payload in ops:
            if kind in ("+", " "):
                if lineno < 1 or lineno > len(dst_lines):
                    raise RuntimeError(
                        f"destination line {lineno} out of range for {source_desc} ({len(dst_lines)} lines)"
                    )
                if dst_lines[lineno - 1] != payload:
                    raise RuntimeError(f"diff content mismatch at {source_desc}:{lineno}")
                if lineno == len(dst_lines):
                    saw_last_dst = True
                lineno += 1
    if not rec.dst_eof and saw_last_dst and dst_bytes and not dst_bytes.endswith(b"\n"):
        raise RuntimeError(
            f"missing no-newline EOF marker at destination line {len(dst_lines)} for {source_desc}"
        )
    return dst_lines


def reconstruct_dst_from_src(
    rec: FileRecord, src_bytes: bytes, source_desc: str
) -> bytes:
    src_lines = split_git_lines(src_bytes)
    src_no_nl = bool(src_bytes) and not src_bytes.endswith(b"\n")
    out_lines: List[bytes] = []
    src_pos = 0
    dst_pos = 0

    for old_start, old_count, new_start, new_count, ops in rec.hunks:
        old_before = old_start - 1 if old_count > 0 else old_start
        new_before = new_start - 1 if new_count > 0 else new_start
        gap = old_before - src_pos
        if gap < 0 or gap != new_before - dst_pos:
            raise RuntimeError(f"inconsistent hunk offset while verifying {source_desc}")
        if src_pos + gap > len(src_lines):
            raise RuntimeError(
                f"hunk source range out of bounds for {source_desc} ({len(src_lines)} source lines)"
            )
        out_lines.extend(src_lines[src_pos : src_pos + gap])
        src_pos += gap
        dst_pos += gap
        for kind, payload in ops:
            if kind == "-":
                if src_pos >= len(src_lines) or src_lines[src_pos] != payload:
                    raise RuntimeError(
                        f"source line mismatch at line {src_pos + 1} while verifying {source_desc}"
                    )
                src_pos += 1
            elif kind == " ":
                if src_pos >= len(src_lines) or src_lines[src_pos] != payload:
                    raise RuntimeError(
                        f"context line mismatch at source line {src_pos + 1} while verifying {source_desc}"
                    )
                out_lines.append(payload)
                src_pos += 1
                dst_pos += 1
            elif kind == "+":
                out_lines.append(payload)
                dst_pos += 1

    if src_pos > len(src_lines):
        raise RuntimeError(
            f"patch source end {src_pos} out of range for {source_desc} ({len(src_lines)} source lines)"
        )
    tail_count = len(src_lines) - src_pos
    if rec.src_eof and tail_count > 0:
        raise RuntimeError(
            f"source no-newline EOF marker at line {src_pos} does not match "
            f"{source_desc} source length ({len(src_lines)} lines)"
        )
    if rec.dst_eof and tail_count > 0:
        raise RuntimeError(
            f"destination no-newline EOF marker precedes {tail_count} unchanged trailing line(s) in {source_desc}"
        )
    if tail_count == 0 and rec.src_eof != src_no_nl:
        raise RuntimeError(
            f"source no-newline EOF state contradicts source blob trailing newline in {source_desc}"
        )
    if tail_count > 0:
        out_lines.extend(src_lines[src_pos:])

    if not out_lines:
        if rec.dst_eof:
            raise RuntimeError(f"no-newline EOF marker on empty destination in {source_desc}")
        return b""
    dst_no_nl = src_no_nl if tail_count > 0 else rec.dst_eof
    return b"\n".join(out_lines) + (b"" if dst_no_nl else b"\n")


def git_blob_oid(data: bytes, obj_format: str) -> str:
    hasher = hashlib.sha256() if obj_format == "sha256" else hashlib.sha1()
    hasher.update(f"blob {len(data)}\0".encode("ascii"))
    hasher.update(data)
    return hasher.hexdigest()


def verify_and_lex_lines(rec: FileRecord, dst_bytes: bytes, source_desc: str) -> int:
    dst_lines = verify_dst_bytes(rec, dst_bytes, source_desc)
    if not rec.added_lines:
        return 0
    code_flags = lex_rust_lines(dst_lines, complete=True)
    assert code_flags is not None
    return sum(1 for lineno, _ in rec.added_lines if code_flags[lineno - 1])


def is_repo_empty_blob_hash(hex_str: str, repo_obj_format: Optional[str]) -> bool:
    if repo_obj_format == "sha1":
        return hex_str == EMPTY_BLOB_SHA1
    if repo_obj_format == "sha256":
        return hex_str == EMPTY_BLOB_SHA256
    return hex_str in (EMPTY_BLOB_SHA1, EMPTY_BLOB_SHA256)


def reconstruct_src_from_dst(
    rec: FileRecord, dst_bytes: bytes, source_desc: str
) -> bytes:
    dst_lines = split_git_lines(dst_bytes)
    dst_no_nl = bool(dst_bytes) and not dst_bytes.endswith(b"\n")
    out_lines: List[bytes] = []
    src_pos = 0
    dst_pos = 0

    for old_start, old_count, new_start, new_count, ops in rec.hunks:
        old_before = old_start - 1 if old_count > 0 else old_start
        new_before = new_start - 1 if new_count > 0 else new_start
        gap = new_before - dst_pos
        if gap < 0 or gap != old_before - src_pos:
            raise RuntimeError(f"inconsistent hunk offset while verifying {source_desc}")
        if dst_pos + gap > len(dst_lines):
            raise RuntimeError(
                f"hunk destination range out of bounds for {source_desc} ({len(dst_lines)} destination lines)"
            )
        out_lines.extend(dst_lines[dst_pos : dst_pos + gap])
        src_pos += gap
        dst_pos += gap
        for kind, payload in ops:
            if kind == "+":
                if dst_pos >= len(dst_lines) or dst_lines[dst_pos] != payload:
                    raise RuntimeError(
                        f"destination line mismatch at line {dst_pos + 1} while verifying {source_desc}"
                    )
                dst_pos += 1
            elif kind == " ":
                if dst_pos >= len(dst_lines) or dst_lines[dst_pos] != payload:
                    raise RuntimeError(
                        f"context line mismatch at destination line {dst_pos + 1} while verifying {source_desc}"
                    )
                out_lines.append(payload)
                src_pos += 1
                dst_pos += 1
            elif kind == "-":
                out_lines.append(payload)
                src_pos += 1

    if dst_pos > len(dst_lines):
        raise RuntimeError(
            f"patch destination end {dst_pos} out of range for {source_desc} ({len(dst_lines)} destination lines)"
        )
    tail_count = len(dst_lines) - dst_pos
    if rec.dst_eof and tail_count > 0:
        raise RuntimeError(
            f"destination no-newline EOF marker at line {dst_pos} does not match "
            f"{source_desc} destination length ({len(dst_lines)} lines)"
        )
    if rec.src_eof and tail_count > 0:
        raise RuntimeError(
            f"source no-newline EOF marker precedes {tail_count} unchanged trailing line(s) in {source_desc}"
        )
    if tail_count == 0 and rec.dst_eof != dst_no_nl:
        raise RuntimeError(
            f"destination no-newline EOF state contradicts destination blob trailing newline in {source_desc}"
        )
    if tail_count > 0:
        out_lines.extend(dst_lines[dst_pos:])

    if not out_lines:
        if rec.src_eof:
            raise RuntimeError(f"no-newline EOF marker on empty source in {source_desc}")
        return b""
    src_no_nl = dst_no_nl if tail_count > 0 else rec.src_eof
    reconstructed = b"\n".join(out_lines) + (b"" if src_no_nl else b"\n")
    if src_no_nl and (not reconstructed or reconstructed.endswith(b"\n")):
        raise RuntimeError(
            f"source no-newline EOF marker contradicts trailing newline in {source_desc}"
        )
    return reconstructed


def reconstruct_contiguous_from_hunks(
    rec: FileRecord,
) -> Optional[Tuple[List[bytes], List[bytes], bool]]:
    if not rec.hunks:
        return None
    src_pos = 0
    dst_pos = 0
    src_lines: List[bytes] = []
    dst_lines: List[bytes] = []
    for idx, (old_start, old_count, new_start, new_count, ops) in enumerate(rec.hunks):
        old_before = old_start - 1 if old_count > 0 else old_start
        new_before = new_start - 1 if new_count > 0 else new_start
        if old_before != src_pos or new_before != dst_pos:
            if idx == 0:
                return None
            return (src_lines, dst_lines, False)
        for kind, payload in ops:
            if kind == "+":
                dst_lines.append(payload)
                dst_pos += 1
            elif kind == " ":
                src_lines.append(payload)
                dst_lines.append(payload)
                src_pos += 1
                dst_pos += 1
            elif kind == "-":
                src_lines.append(payload)
                src_pos += 1
    if src_pos != rec.old_after or dst_pos != rec.new_after:
        raise RuntimeError(f"internal hunk accounting mismatch for {rec.dst_path}")
    return (src_lines, dst_lines, True)


def is_valid_blob_oid_prefix(expected_oid: Optional[str], repo_obj_format: str) -> bool:
    if expected_oid is None or is_all_zeros(expected_oid):
        return False
    full_oid_len = (
        len(EMPTY_BLOB_SHA256) if repo_obj_format == "sha256" else len(EMPTY_BLOB_SHA1)
    )
    return 4 <= len(expected_oid) <= full_oid_len


def matches_blob_oid(
    lines: List[bytes], expected_oid: Optional[str], repo_obj_format: str
) -> Optional[str]:
    if not is_valid_blob_oid_prefix(expected_oid, repo_obj_format):
        return None
    assert expected_oid is not None
    nl_bytes = (b"\n".join(lines) + b"\n") if lines else b""
    if git_blob_oid(nl_bytes, repo_obj_format).startswith(expected_oid):
        return "nl"
    if (
        lines
        and lines[-1] != b""
        and git_blob_oid(b"\n".join(lines), repo_obj_format).startswith(expected_oid)
    ):
        return "no_nl"
    return None


class EofPrefixBudget:
    def __init__(
        self,
        max_bytes: int = MAX_EOF_PREFIX_HASH_BYTES,
        max_ops: int = MAX_EOF_PREFIX_HASH_OPS,
    ) -> None:
        self.max_bytes = max_bytes
        self.max_ops = max_ops
        self.used_bytes = 0
        self.used_ops = 0

    def consume(self, byte_count: int, op_count: int) -> bool:
        if (
            self.used_bytes + byte_count > self.max_bytes
            or self.used_ops + op_count > self.max_ops
        ):
            return False
        self.used_bytes += byte_count
        self.used_ops += op_count
        return True


def raise_eof_prefix_budget_exceeded(
    dst_path: str,
    side: str,
    line_count: int,
    expected_oid: str,
    budget: EofPrefixBudget,
) -> None:
    raise RuntimeError(
        f"partial --stdin diff for {dst_path} exceeds exhaustive {side} EOF-prefix "
        f"verification budget ({budget.max_bytes} bytes / {budget.max_ops} hashes) "
        f"at line {line_count} ({expected_oid}); run in a repository containing the "
        f"source or destination blob or provide a complete patch"
    )


def find_established_eof_prefix(
    lines: List[bytes],
    limit_exclusive: int,
    expected_oid: Optional[str],
    repo_obj_format: str,
    budget: EofPrefixBudget,
    dst_path: str,
    side: str,
) -> Optional[int]:
    if not is_valid_blob_oid_prefix(expected_oid, repo_obj_format):
        return None
    assert expected_oid is not None
    max_prefix = min(len(lines), limit_exclusive - 1)
    if max_prefix < 0:
        return None
    hash_fn = hashlib.sha256 if repo_obj_format == "sha256" else hashlib.sha1
    empty_oid = EMPTY_BLOB_SHA256 if repo_obj_format == "sha256" else EMPTY_BLOB_SHA1
    if empty_oid.startswith(expected_oid):
        return 0
    buf = bytearray()
    for line_count in range(1, max_prefix + 1):
        line = lines[line_count - 1]
        next_len = len(buf) + (1 if line_count > 1 else 0) + len(line)
        nl_header = f"blob {next_len + 1}\0".encode("ascii")
        if not budget.consume(len(nl_header) + next_len + 1, 1):
            raise_eof_prefix_budget_exceeded(
                dst_path, side, line_count, expected_oid, budget
            )
        if line_count > 1:
            buf.append(10)
        buf.extend(line)
        h_nl = hash_fn(nl_header)
        h_nl.update(buf)
        h_nl.update(b"\n")
        if h_nl.hexdigest().startswith(expected_oid):
            return line_count
        if line != b"":
            no_nl_header = f"blob {next_len}\0".encode("ascii")
            if not budget.consume(len(no_nl_header) + next_len, 1):
                raise_eof_prefix_budget_exceeded(
                    dst_path, side, line_count, expected_oid, budget
                )
            h_no_nl = hash_fn(no_nl_header)
            h_no_nl.update(buf)
            if h_no_nl.hexdigest().startswith(expected_oid):
                return line_count
    return None


def verify_complete_patch_and_count(
    rec: FileRecord,
    complete_dst: bytes,
    repo_obj_format: Optional[str],
    is_submodule: bool,
) -> int:
    if rec.index_old is not None and rec.index_new is not None:
        source_desc = f"{rec.dst_path} (complete patch {rec.index_old}..{rec.index_new})"
    else:
        source_desc = f"{rec.dst_path} (complete patch)"
    dst_lines = verify_dst_bytes(rec, complete_dst, source_desc)
    reconstructed_src = reconstruct_src_from_dst(rec, complete_dst, source_desc)
    if reconstructed_src == complete_dst:
        raise RuntimeError(f"patch hunks leave file unchanged for {source_desc}")
    if repo_obj_format is not None and not is_submodule:
        actual_dst_oid = git_blob_oid(complete_dst, repo_obj_format)
        actual_src_oid = git_blob_oid(reconstructed_src, repo_obj_format)
        if rec.index_new is not None and not is_all_zeros(rec.index_new):
            if not actual_dst_oid.startswith(rec.index_new):
                raise RuntimeError(
                    f"reconstructed destination blob hash {actual_dst_oid} does not match "
                    f"index destination hash {rec.index_new} for {source_desc}"
                )
        if rec.index_old is not None and not is_all_zeros(rec.index_old):
            if not actual_src_oid.startswith(rec.index_old):
                raise RuntimeError(
                    f"reconstructed source blob hash {actual_src_oid} does not match "
                    f"index source hash {rec.index_old} for {source_desc}"
                )
    if not rec.counted or not rec.added_lines:
        return 0
    code_flags = lex_rust_lines(dst_lines, complete=True)
    assert code_flags is not None
    return sum(1 for lineno, _ in rec.added_lines if code_flags[lineno - 1])


def detect_git_repo() -> Optional[str]:
    """Return the repository object format ('sha1' or 'sha256') if inside a
    valid Git repository, or None only for genuine standalone operation outside
    any Git repository. Any Git execution, configuration, diagnostic, or
    repository error raises RuntimeError (exit 2)."""
    try:
        proc = subprocess.run(
            ["git", "--no-pager", "rev-parse", "--git-dir", "--show-object-format"],
            capture_output=True,
            env=git_env(),
        )
    except OSError as e:
        raise RuntimeError(f"failed to execute git for repository discovery: {e}")

    if proc.returncode == 0:
        check_git_clean(proc, "git repository discovery")
        lines = proc.stdout.decode("utf-8", errors="surrogateescape").splitlines()
        if len(lines) < 2 or not lines[0] or lines[-1] not in ("sha1", "sha256"):
            raise RuntimeError(
                f"unexpected output from git rev-parse --git-dir --show-object-format: {proc.stdout!r}"
            )
        return lines[-1]

    err_text = proc.stderr.decode("utf-8", errors="replace")
    err_lines = [line for line in err_text.splitlines() if line]
    explicit_repo_env = any(
        k in os.environ
        for k in (
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_WORK_TREE",
        )
    )
    if proc.returncode == 128 and not explicit_repo_env and proc.stdout == b"":
        if err_lines == [
            "fatal: not a git repository (or any of the parent directories): .git"
        ]:
            return None
        if (
            len(err_lines) == 2
            and err_lines[0].startswith(
                "fatal: not a git repository (or any parent up to mount point "
            )
            and err_lines[0].endswith(")")
            and err_lines[1]
            == "Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set)."
        ):
            return None

    err = err_text.strip()
    raise RuntimeError(f"git repository discovery failed (exit {proc.returncode}): {err}")


def load_stdin_blob(
    blob_hash: str,
    in_git_repo: bool,
    cache: Dict[str, Optional[Tuple[str, bytes]]],
) -> Optional[Tuple[str, bytes]]:
    if not in_git_repo:
        return None
    if blob_hash in cache:
        return cache[blob_hash]
    env = git_env()
    try:
        d_proc = subprocess.run(
            ["git", "--no-pager", "rev-parse", f"--disambiguate={blob_hash}"],
            capture_output=True,
            env=env,
        )
    except OSError as e:
        raise RuntimeError(f"failed to execute git for object lookup ({blob_hash}): {e}")
    check_git_clean(d_proc, f"git object lookup for {blob_hash}")
    matches = [
        line
        for line in d_proc.stdout.decode("utf-8", errors="replace").splitlines()
        if line
    ]
    if not matches:
        cache[blob_hash] = None
        return None
    if len(matches) > 1:
        raise RuntimeError(
            f"ambiguous git object ID {blob_hash} ({len(matches)} matching objects)"
        )
    full_oid = matches[0]
    if not full_oid.startswith(blob_hash):
        raise RuntimeError(
            f"unexpected git object match {full_oid} for index hash {blob_hash}"
        )

    try:
        t_proc = subprocess.run(
            ["git", "--no-pager", "cat-file", "-t", full_oid],
            capture_output=True,
            env=env,
        )
    except OSError as e:
        raise RuntimeError(f"failed to execute git cat-file -t ({full_oid}): {e}")
    check_git_clean(t_proc, f"git cat-file -t for {blob_hash} ({full_oid})")
    obj_type = t_proc.stdout.decode("utf-8", errors="replace").strip()
    if obj_type != "blob":
        raise RuntimeError(
            f"index object ID {blob_hash} resolves to {obj_type} ({full_oid}), expected blob"
        )

    try:
        b_proc = subprocess.run(
            ["git", "--no-pager", "cat-file", "blob", full_oid],
            capture_output=True,
            env=env,
        )
    except OSError as e:
        raise RuntimeError(f"failed to execute git cat-file blob ({full_oid}): {e}")
    check_git_clean(b_proc, f"git cat-file blob for {blob_hash} ({full_oid})")
    result = (full_oid, b_proc.stdout)
    cache[blob_hash] = result
    return result


def count_stdin_record(
    rec: FileRecord,
    repo_obj_format: Optional[str],
    blob_cache: Dict[str, Optional[Tuple[str, bytes]]],
    eof_prefix_budget: EofPrefixBudget,
) -> int:
    in_git_repo = repo_obj_format is not None
    if repo_obj_format is not None:
        max_oid_len = (
            len(EMPTY_BLOB_SHA256) if repo_obj_format == "sha256" else len(EMPTY_BLOB_SHA1)
        )
        if rec.index_old is not None and len(rec.index_old) > max_oid_len:
            raise RuntimeError(
                f"index old hash {rec.index_old} exceeds {repo_obj_format} OID length ({max_oid_len})"
            )
        if rec.index_new is not None and len(rec.index_new) > max_oid_len:
            raise RuntimeError(
                f"index new hash {rec.index_new} exceeds {repo_obj_format} OID length ({max_oid_len})"
            )

    if rec.state == "FILE_HEADER":
        expected_empty = (
            EMPTY_BLOB_SHA256
            if repo_obj_format == "sha256"
            else EMPTY_BLOB_SHA1
            if repo_obj_format == "sha1"
            else None
        )
        if (
            rec.new_file_mode is not None
            and rec.index_new is not None
            and not is_all_zeros(rec.index_new)
        ):
            if expected_empty is not None and not expected_empty.startswith(rec.index_new):
                raise RuntimeError(
                    f"empty new file index hash {rec.index_new} does not match "
                    f"{repo_obj_format} empty blob {expected_empty}"
                )
            dst_entry = load_stdin_blob(rec.index_new, in_git_repo, blob_cache)
            if dst_entry is not None and dst_entry[1] != b"":
                raise RuntimeError(
                    f"empty new file index hash {rec.index_new} resolves to non-empty blob"
                )
        if (
            rec.deleted_file_mode is not None
            and rec.index_old is not None
            and not is_all_zeros(rec.index_old)
        ):
            if expected_empty is not None and not expected_empty.startswith(rec.index_old):
                raise RuntimeError(
                    f"empty deleted file index hash {rec.index_old} does not match "
                    f"{repo_obj_format} empty blob {expected_empty}"
                )
            src_entry = load_stdin_blob(rec.index_old, in_git_repo, blob_cache)
            if src_entry is not None and src_entry[1] != b"":
                raise RuntimeError(
                    f"empty deleted file index hash {rec.index_old} resolves to non-empty blob"
                )
        return 0

    if rec.state == "AFTER_BINARY":
        src_entry: Optional[Tuple[str, bytes]] = None
        dst_entry: Optional[Tuple[str, bytes]] = None
        if rec.index_old is not None and not is_all_zeros(rec.index_old):
            src_entry = load_stdin_blob(rec.index_old, in_git_repo, blob_cache)
        if rec.index_new is not None and not is_all_zeros(rec.index_new):
            dst_entry = load_stdin_blob(rec.index_new, in_git_repo, blob_cache)
        if src_entry is not None and dst_entry is not None and (
            src_entry[0] == dst_entry[0] or src_entry[1] == dst_entry[1]
        ):
            raise RuntimeError(f"binary diff blobs are identical for {rec.dst_path}")
        if rec.src_path == "/dev/null" and dst_entry is not None and dst_entry[1] == b"":
            raise RuntimeError(f"binary new file resolves to empty blob for {rec.dst_path}")
        if rec.dst_deleted and src_entry is not None and src_entry[1] == b"":
            raise RuntimeError(f"binary deleted file resolves to empty blob for {rec.src_path}")
        return 0

    if rec.state != "IN_HUNK":
        return 0

    if rec.dst_deleted:
        if (
            rec.deleted_file_mode != "160000"
            and rec.index_old is not None
            and not is_all_zeros(rec.index_old)
        ):
            src_entry = load_stdin_blob(rec.index_old, in_git_repo, blob_cache)
            src_blob = src_entry[1] if src_entry is not None else None
            if src_blob is None and is_repo_empty_blob_hash(rec.index_old, repo_obj_format):
                src_blob = b""
            if src_blob is not None:
                source_desc = f"{rec.src_path} (blob {rec.index_old})"
                reconstructed = reconstruct_dst_from_src(rec, src_blob, source_desc)
                if reconstructed != b"":
                    raise RuntimeError(
                        f"patch hunks do not reconstruct empty destination for {source_desc}"
                    )
            elif repo_obj_format is not None:
                source_desc = f"{rec.src_path} (deleted file {rec.index_old})"
                reconstructed_src = reconstruct_src_from_dst(rec, b"", source_desc)
                actual_oid = git_blob_oid(reconstructed_src, repo_obj_format)
                if not actual_oid.startswith(rec.index_old):
                    raise RuntimeError(
                        f"reconstructed deleted source blob hash {actual_oid} does not match "
                        f"index source hash {rec.index_old} for {source_desc}"
                    )
        return 0

    assert rec.dst_path is not None
    is_submodule = rec.effective_dst_mode() == "160000"

    dst_entry = None
    dst_blob: Optional[bytes] = None
    if (
        not is_submodule
        and rec.index_new is not None
        and not is_all_zeros(rec.index_new)
    ):
        dst_entry = load_stdin_blob(rec.index_new, in_git_repo, blob_cache)
        if dst_entry is not None:
            dst_blob = dst_entry[1]
        elif is_repo_empty_blob_hash(rec.index_new, repo_obj_format):
            dst_blob = b""

    src_entry = None
    src_blob: Optional[bytes] = None
    if rec.src_path == "/dev/null":
        src_blob = b""
    elif (
        not is_submodule
        and rec.index_old is not None
        and not is_all_zeros(rec.index_old)
    ):
        src_entry = load_stdin_blob(rec.index_old, in_git_repo, blob_cache)
        if src_entry is not None:
            src_blob = src_entry[1]
        elif is_repo_empty_blob_hash(rec.index_old, repo_obj_format):
            src_blob = b""

    if src_entry is not None and dst_entry is not None and src_entry[0] == dst_entry[0]:
        raise RuntimeError(
            f"index old and new hashes resolve to the same blob {src_entry[0]} for {rec.dst_path}"
        )

    if dst_blob is not None:
        source_desc = f"{rec.dst_path} (blob {rec.index_new})"
        if src_blob is not None:
            reconstructed = reconstruct_dst_from_src(rec, src_blob, source_desc)
            if reconstructed != dst_blob:
                raise RuntimeError(
                    f"patch hunks do not reconstruct destination blob for {source_desc}"
                )
        elif repo_obj_format is not None and not is_submodule:
            reconstructed_src = reconstruct_src_from_dst(rec, dst_blob, source_desc)
            actual_src_oid = git_blob_oid(reconstructed_src, repo_obj_format)
            expected_dst_oid = (
                dst_entry[0]
                if dst_entry is not None
                else (EMPTY_BLOB_SHA256 if repo_obj_format == "sha256" else EMPTY_BLOB_SHA1)
            )
            if actual_src_oid == expected_dst_oid:
                raise RuntimeError(
                    f"patch hunks leave destination blob {expected_dst_oid} unchanged for {source_desc}"
                )
            if rec.index_old is not None and not is_all_zeros(rec.index_old):
                if not actual_src_oid.startswith(rec.index_old):
                    raise RuntimeError(
                        f"reconstructed source blob hash {actual_src_oid} does not match "
                        f"index source hash {rec.index_old} for {source_desc}"
                    )
        dst_lines = verify_dst_bytes(rec, dst_blob, source_desc)
        if not rec.counted or not rec.added_lines:
            return 0
        code_flags = lex_rust_lines(dst_lines, complete=True)
        assert code_flags is not None
        return sum(1 for lineno, _ in rec.added_lines if code_flags[lineno - 1])

    if src_blob is not None:
        if rec.src_path == "/dev/null":
            source_desc = (
                f"{rec.dst_path} (new file {rec.index_new})"
                if rec.index_new is not None
                else f"{rec.dst_path} (new file)"
            )
        else:
            source_desc = f"{rec.dst_path} (from source blob {rec.index_old})"
        reconstructed = reconstruct_dst_from_src(rec, src_blob, source_desc)
        if repo_obj_format is not None:
            actual_oid = git_blob_oid(reconstructed, repo_obj_format)
            if rec.src_path != "/dev/null":
                expected_src_oid = (
                    src_entry[0]
                    if src_entry is not None
                    else (EMPTY_BLOB_SHA256 if repo_obj_format == "sha256" else EMPTY_BLOB_SHA1)
                )
                if actual_oid == expected_src_oid:
                    raise RuntimeError(
                        f"patch hunks leave source blob {expected_src_oid} unchanged for {source_desc}"
                    )
            if not is_submodule and rec.index_new is not None and not is_all_zeros(rec.index_new):
                if not actual_oid.startswith(rec.index_new):
                    raise RuntimeError(
                        f"reconstructed destination blob hash {actual_oid} does not match "
                        f"index destination hash {rec.index_new} for {source_desc}"
                    )
        dst_lines = verify_dst_bytes(rec, reconstructed, source_desc)
        if not rec.counted or not rec.added_lines:
            return 0
        code_flags = lex_rust_lines(dst_lines, complete=True)
        assert code_flags is not None
        return sum(1 for lineno, _ in rec.added_lines if code_flags[lineno - 1])

    contiguous = reconstruct_contiguous_from_hunks(rec)
    if contiguous is not None:
        src_lines, dst_lines, all_contiguous = contiguous
        if all_contiguous:
            if rec.dst_eof or rec.src_eof:
                if not dst_lines:
                    if rec.dst_eof:
                        raise RuntimeError(
                            f"no-newline EOF marker on empty destination in {rec.dst_path}"
                        )
                    complete_dst = b""
                else:
                    complete_dst = b"\n".join(dst_lines) + (
                        b"" if rec.dst_eof else b"\n"
                    )
                return verify_complete_patch_and_count(
                    rec, complete_dst, repo_obj_format, is_submodule
                )

            if src_lines == dst_lines:
                raise RuntimeError(
                    f"patch hunks leave file unchanged for {rec.dst_path}"
                )

            if repo_obj_format is not None and not is_submodule:
                src_match = matches_blob_oid(
                    src_lines, rec.index_old, repo_obj_format
                )
                dst_match = matches_blob_oid(
                    dst_lines, rec.index_new, repo_obj_format
                )
                if src_match == "nl" and dst_match == "nl":
                    cand_dst_nl = (b"\n".join(dst_lines) + b"\n") if dst_lines else b""
                    return verify_complete_patch_and_count(
                        rec, cand_dst_nl, repo_obj_format, is_submodule
                    )
                if src_match == "no_nl":
                    raise RuntimeError(
                        f"missing source no-newline EOF marker for {rec.dst_path} ({rec.index_old})"
                    )
                if dst_match == "no_nl":
                    raise RuntimeError(
                        f"missing destination no-newline EOF marker for {rec.dst_path} ({rec.index_new})"
                    )
                if src_match == "nl" or dst_match == "nl":
                    cand_dst_nl = (b"\n".join(dst_lines) + b"\n") if dst_lines else b""
                    return verify_complete_patch_and_count(
                        rec, cand_dst_nl, repo_obj_format, is_submodule
                    )

        if repo_obj_format is not None and not is_submodule:
            src_eof_line = find_established_eof_prefix(
                src_lines,
                rec.old_after,
                rec.index_old,
                repo_obj_format,
                eof_prefix_budget,
                rec.dst_path,
                "source",
            )
            if src_eof_line is not None:
                raise RuntimeError(
                    f"hunk extends past established source EOF at line {src_eof_line} "
                    f"for {rec.dst_path} ({rec.index_old})"
                )
            dst_eof_line = find_established_eof_prefix(
                dst_lines,
                rec.new_after,
                rec.index_new,
                repo_obj_format,
                eof_prefix_budget,
                rec.dst_path,
                "destination",
            )
            if dst_eof_line is not None:
                raise RuntimeError(
                    f"hunk extends past established destination EOF at line {dst_eof_line} "
                    f"for {rec.dst_path} ({rec.index_new})"
                )

    if not rec.counted or not rec.added_lines:
        return 0

    max_added = max(lineno for lineno, _ in rec.added_lines)
    if all(n in rec.dst_seen for n in range(1, max_added + 1)):
        end = max_added
        while end + 1 in rec.dst_seen:
            end += 1
        prefix_lines = [rec.dst_seen[n] for n in range(1, end + 1)]
        code_flags = lex_rust_lines(prefix_lines, complete=False)
        if code_flags is not None:
            return sum(1 for lineno, _ in rec.added_lines if code_flags[lineno - 1])

    missing = next((n for n in range(1, max_added + 1) if n not in rec.dst_seen), None)
    if missing is None:
        raise RuntimeError(
            f"partial --stdin diff for {rec.dst_path} has ambiguous initial #! header "
            f"(provide full destination file or run in a repository containing the destination blob)"
        )
    raise RuntimeError(
        f"partial --stdin diff for {rec.dst_path} omits destination line {missing} "
        f"before added line {max_added}, so lexical state cannot be established "
        f"(provide full context from line 1 or run in a repository containing the destination blob)"
    )


def count_record_in_full_file(rec: FileRecord, dst_mode: str, dst_rev: str, repo_root: str) -> int:
    assert rec.dst_path is not None
    data = load_destination_bytes(dst_mode, dst_rev, repo_root, rec.dst_path)
    return verify_and_lex_lines(rec, data, rec.dst_path)


def main() -> int:
    diff_path, limit_str, dst_mode, dst_rev, repo_root = sys.argv[1:6]
    limit = int(limit_str)

    try:
        with open(diff_path, "rb") as f:
            diff_bytes = f.read()
        records = parse_diff(diff_bytes, dst_mode)
    except ParseError as e:
        sys.stderr.write(f"loc-delta: error: line {e.line_no}: {e.message}\n")
        return 2

    file_counts: Dict[str, int] = {}
    total = 0
    blob_cache: Dict[str, Optional[Tuple[str, bytes]]] = {}
    eof_prefix_budget = EofPrefixBudget()
    try:
        repo_obj_format = detect_git_repo() if dst_mode == "stdin" else None
        for rec in records:
            if dst_mode == "stdin":
                count = count_stdin_record(
                    rec, repo_obj_format, blob_cache, eof_prefix_budget
                )
            else:
                if (
                    not rec.counted
                    or rec.dst_deleted
                    or rec.dst_path is None
                    or rec.state != "IN_HUNK"
                ):
                    continue
                count = count_record_in_full_file(rec, dst_mode, dst_rev, repo_root)
            if count > 0:
                assert rec.dst_path is not None
                file_counts[rec.dst_path] = file_counts.get(rec.dst_path, 0) + count
                total += count
    except RuntimeError as e:
        sys.stderr.write(f"loc-delta: error: {e}\n")
        return 2

    for path in sorted(file_counts):
        sys.stdout.write(f"  {path}: {file_counts[path]}\n")

    if total >= limit:
        sys.stderr.write(
            f"loc-delta: FAIL — {total} non-test src/ lines added (limit: < {limit})\n"
        )
        return 1
    sys.stdout.write(
        f"loc-delta: OK — {total} non-test src/ lines added (limit: < {limit})\n"
    )
    return 0


sys.exit(main())
PY
