#!/usr/bin/env python3
"""Rewrite history so each law file lives in a small directory.

Streams `git fast-export --no-data --show-original-ids` on stdin and writes
fast-import on stdout. Blob ids are reused. The basename is unchanged; the
directory comes from the enactment date in the name, matching `shard_path`
in src/api/text.rs.

    git fast-export --no-data --show-original-ids refs/remotes/origin/history \
      | python3 scripts/rewrite_history_shards.py \
          --stats target/shard-rewrite/stats.txt \
          --oids target/shard-rewrite/original-oids.txt \
      | git fast-import --export-marks=target/shard-rewrite/import-marks.txt

After that map exists:

    python3 scripts/rewrite_history_shards.py replay-provisional \
      --oids target/shard-rewrite/original-oids.txt \
      --marks target/shard-rewrite/import-marks.txt
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT_FILES = {".gitignore", "commit-index.tsv", "NOTICE"}
NEW_HISTORY_REF = b"refs/heads/history-sharded"
OLD_HISTORY_REFS = (
    b"refs/remotes/origin/history",
    b"refs/heads/history",
)


CONSTITUTION_STEM = "costituzione-0-del-00-00-0"


def shard_path(basename: str) -> str:
    """Keep in step with `shard_path` in src/api/text.rs."""
    if basename in ROOT_FILES:
        return basename
    stem = basename.split(".", 1)[0]
    if stem == CONSTITUTION_STEM:
        return f"by-date/constitution/{basename}"
    del_at = stem.rfind("-del-")
    if del_at != -1:
        bits = stem[del_at + len("-del-") :].split("-")
        if (
            len(bits) == 3
            and len(bits[0]) == 2
            and len(bits[1]) == 2
            and len(bits[2]) == 4
            and bits[0].isdigit()
            and bits[1].isdigit()
            and bits[2].isdigit()
        ):
            year, month = bits[2], bits[1]
            return f"by-date/{year}/{month}/{basename}"
    prefix = basename[:2] or "_"
    if basename.endswith(".decaduto"):
        return f"expired-by-code/{prefix}/{basename}"
    return f"by-date/undated/{prefix}/{basename}"


def relayout_path(path: str) -> str:
    """Move an already-sharded path onto the constitution / expired layout."""
    if not path.startswith("by-code/"):
        return path
    rest = path[len("by-code/") :]
    base = rest.split("/", 1)[-1]
    if base.split(".", 1)[0] == CONSTITUTION_STEM:
        return f"by-date/constitution/{base}"
    return "expired-by-code/" + rest


def git_unquote(raw: bytes) -> str:
    if len(raw) >= 2 and raw.startswith(b'"') and raw.endswith(b'"'):
        inner = raw[1:-1]
        out = bytearray()
        i = 0
        while i < len(inner):
            if inner[i] == ord("\\") and i + 1 < len(inner):
                nxt = inner[i + 1]
                if nxt in b'"\\':
                    out.append(nxt)
                    i += 2
                elif chr(nxt).isdigit():
                    octal = inner[i + 1 : i + 4]
                    out.append(int(octal, 8))
                    i += 4
                else:
                    out.append(nxt)
                    i += 2
            else:
                out.append(inner[i])
                i += 1
        return out.decode("utf-8")
    return raw.decode("utf-8")


def git_quote(path: str) -> bytes:
    raw = path.encode("utf-8")
    if all(32 < b < 127 and b not in b'"\\' for b in raw):
        return raw
    quoted = bytearray(b'"')
    for b in raw:
        if b in b'"\\':
            quoted.extend(b"\\" + bytes([b]))
        elif 32 < b < 127:
            quoted.append(b)
        else:
            quoted.extend(f"\\{b:03o}".encode("ascii"))
    quoted.append(ord('"'))
    return bytes(quoted)


class TreeWidth:
    def __init__(self) -> None:
        self.files: set[str] = set()
        self.file_count: dict[str, int] = {}
        self.children: dict[str, set[str]] = {}
        self.max_width = 0
        self.max_dir = ""

    def _bump(self, directory: str) -> None:
        width = self.file_count.get(directory, 0) + len(self.children.get(directory, ()))
        if width > self.max_width:
            self.max_width = width
            self.max_dir = directory or "(root)"

    def _link(self, path: str) -> None:
        parent = ""
        for part in path.split("/")[:-1]:
            self.children.setdefault(parent, set()).add(part)
            self._bump(parent)
            parent = part if not parent else f"{parent}/{part}"

    def _unlink_empty(self, path: str) -> None:
        parts = path.split("/")[:-1]
        while parts:
            directory = "/".join(parts)
            name = parts[-1]
            parent = "/".join(parts[:-1])
            if self.file_count.get(directory, 0) or self.children.get(directory):
                break
            kids = self.children.get(parent)
            if kids:
                kids.discard(name)
                if not kids:
                    self.children.pop(parent, None)
            parts.pop()

    def add(self, path: str) -> None:
        if path in self.files:
            return
        self.files.add(path)
        parent = path.rsplit("/", 1)[0] if "/" in path else ""
        self.file_count[parent] = self.file_count.get(parent, 0) + 1
        self._link(path)
        self._bump(parent)

    def remove(self, path: str) -> None:
        if path not in self.files:
            return
        self.files.remove(path)
        parent = path.rsplit("/", 1)[0] if "/" in path else ""
        self.file_count[parent] = self.file_count.get(parent, 0) - 1
        if self.file_count[parent] <= 0:
            self.file_count.pop(parent, None)
        self._unlink_empty(path)


def rewrite_ref(line: bytes) -> bytes:
    for old in OLD_HISTORY_REFS:
        if old in line:
            return line.replace(old, NEW_HISTORY_REF)
    return line


def rewrite_path_token(raw: bytes) -> bytes:
    return git_quote(shard_path(git_unquote(raw)))


def rewrite_command(line: bytes, width: TreeWidth) -> bytes:
    if line.startswith(b"commit ") or line.startswith(b"reset "):
        return rewrite_ref(line)
    if line.startswith(b"M "):
        # M SP mode SP dataref SP path
        try:
            mode, dataref, path = line[2:].rstrip(b"\n").split(b" ", 2)
        except ValueError:
            return line
        new_path = rewrite_path_token(path)
        width.add(git_unquote(new_path))
        return b"M " + mode + b" " + dataref + b" " + new_path + b"\n"
    if line.startswith(b"D "):
        path = line[2:].rstrip(b"\n")
        new_path = rewrite_path_token(path)
        width.remove(git_unquote(new_path))
        return b"D " + new_path + b"\n"
    if line.startswith((b"C ", b"R ")):
        raise SystemExit(f"unexpected copy/rename command: {line[:120]!r}")
    if line.startswith(b"deleteall"):
        width.files.clear()
        width.file_count.clear()
        width.children.clear()
    return line


def transform(src, dst, oid_out, stats_path: Path | None) -> None:
    width = TreeWidth()
    commits = 0
    pending_mark: bytes | None = None
    while True:
        line = src.readline()
        if not line:
            break
        if line.startswith(b"data "):
            count = int(line.split()[1])
            payload = src.read(count)
            if len(payload) != count:
                raise SystemExit(f"short data block: wanted {count}, got {len(payload)}")
            dst.write(line)
            dst.write(payload)
            continue
        if line.startswith(b"mark "):
            pending_mark = line.split()[1]
        elif line.startswith(b"original-oid ") and pending_mark is not None:
            oid_out.write(pending_mark + b" " + line.split()[1] + b"\n")
            pending_mark = None
        elif line.startswith(b"commit "):
            commits += 1
            if commits % 20000 == 0:
                print(f"rewrote {commits} commits, max tree {width.max_width}", file=sys.stderr)
        rewritten = rewrite_command(line, width)
        dst.write(rewritten)
    summary = (
        f"commits {commits}\n"
        f"max_tree_entries {width.max_width}\n"
        f"max_tree_dir {width.max_dir}\n"
        f"tip_files {len(width.files)}\n"
    )
    print(summary, file=sys.stderr, end="")
    if stats_path is not None:
        stats_path.parent.mkdir(parents=True, exist_ok=True)
        stats_path.write_text(summary)


IDENT_RE = re.compile(
    rb"^(author|committer|tagger) (.*) <([^<>]*)> -?\d+ [+-]\d{4}$"
)


def rewrite_epoch_line(line: bytes) -> bytes:
    """Force author, committer, and tagger dates to the unix epoch.

    Applied only outside `data` blocks, so a commit message that mentions a
    date is left as it is. Refs land under refs/epoch/ until they are checked.
    """
    if line.startswith((b"commit ", b"reset ")) and b"refs/heads/" in line:
        return line.replace(b"refs/heads/", b"refs/epoch/", 1)
    match = IDENT_RE.match(line.rstrip(b"\n"))
    if match is None:
        return line
    kind, name, email = match.group(1), match.group(2), match.group(3)
    return kind + b" " + name + b" <" + email + b"> 0 +0000\n"


def rewrite_relayout_line(line: bytes) -> bytes:
    if line.startswith((b"commit ", b"reset ")) and b"refs/heads/" in line:
        return line.replace(b"refs/heads/", b"refs/layout/", 1)
    if line.startswith(b"M "):
        try:
            mode, dataref, path = line[2:].rstrip(b"\n").split(b" ", 2)
        except ValueError:
            return line
        new_path = git_quote(relayout_path(git_unquote(path)))
        return b"M " + mode + b" " + dataref + b" " + new_path + b"\n"
    if line.startswith(b"D "):
        path = line[2:].rstrip(b"\n")
        return b"D " + git_quote(relayout_path(git_unquote(path))) + b"\n"
    if line.startswith((b"C ", b"R ")):
        raise SystemExit(f"unexpected copy/rename command: {line[:120]!r}")
    return line


def relayout(src, dst) -> None:
    commits = 0
    while True:
        line = src.readline()
        if not line:
            break
        if line.startswith(b"data "):
            count = int(line.split()[1])
            payload = src.read(count)
            if len(payload) != count:
                raise SystemExit(f"short data block: wanted {count}, got {len(payload)}")
            dst.write(line)
            dst.write(payload)
            continue
        if line.startswith(b"commit "):
            commits += 1
            if commits % 20000 == 0:
                print(f"relayout {commits} commits", file=sys.stderr)
        dst.write(rewrite_relayout_line(line))
    print(f"commits {commits}", file=sys.stderr)


def epoch_dates(src, dst) -> None:
    commits = 0
    idents = 0
    while True:
        line = src.readline()
        if not line:
            break
        if line.startswith(b"data "):
            count = int(line.split()[1])
            payload = src.read(count)
            if len(payload) != count:
                raise SystemExit(f"short data block: wanted {count}, got {len(payload)}")
            dst.write(line)
            dst.write(payload)
            continue
        if line.startswith(b"commit "):
            commits += 1
            if commits % 20000 == 0:
                print(f"epoch-dated {commits} commits", file=sys.stderr)
        rewritten = rewrite_epoch_line(line)
        if rewritten != line and line.startswith((b"author ", b"committer ", b"tagger ")):
            idents += 1
        dst.write(rewritten)
    print(f"commits {commits}\nident_lines {idents}", file=sys.stderr)


def load_oid_map(oids: Path, marks: Path) -> dict[str, str]:
    mark_to_old: dict[str, str] = {}
    for line in oids.read_text().splitlines():
        mark, sha = line.split()
        mark_to_old[mark] = sha
    old_to_new: dict[str, str] = {}
    for line in marks.read_text().splitlines():
        mark, sha = line.split()
        old = mark_to_old.get(mark)
        if old:
            old_to_new[old] = sha
    return old_to_new


def git(*args: str, input: bytes | None = None) -> bytes:
    proc = subprocess.run(
        ["git", *args],
        check=True,
        input=input,
        stdout=subprocess.PIPE,
    )
    return proc.stdout


def replay_provisional(oids: Path, marks: Path) -> None:
    old_to_new = load_oid_map(oids, marks)
    refs = git(
        "for-each-ref",
        "--format=%(refname)",
        "refs/remotes/origin/dl",
        "refs/remotes/origin/dlcps",
        "refs/remotes/origin/rdl",
        "refs/remotes/origin/dll",
    ).decode().split()
    if not refs:
        raise SystemExit("no provisional refs")
    chunks: list[bytes] = []
    for ref in refs:
        tip = git("rev-parse", ref).decode().strip()
        parent = git("rev-parse", f"{tip}^").decode().strip()
        new_parent = old_to_new.get(parent)
        if not new_parent:
            raise SystemExit(f"{ref} parent {parent} is not on rewritten history")
        header = git(
            "log",
            "-1",
            "--date=raw",
            "--format=%an%x1f%ae%x1f%ad%x1f%cn%x1f%ce%x1f%cd",
            tip,
        ).decode()
        name_a, email_a, _date_a, name_c, email_c, _date_c = (
            part.strip() for part in header.split("\x1f")
        )
        message = git("log", "-1", "--format=%B", tip)
        local = ref.removeprefix("refs/remotes/origin/")
        diff = git("diff-tree", "-r", "--raw", "--no-abbrev", "-z", parent, tip)
        body = bytearray()
        body.extend(f"commit refs/heads/{local}\n".encode())
        # Git cannot store dates before 1970. The whole corpus uses the epoch.
        body.extend(
            f"author {name_a} <{email_a}> 0 +0000\ncommitter {name_c} <{email_c}> 0 +0000\n".encode()
        )
        body.extend(f"data {len(message)}\n".encode())
        body.extend(message)
        body.extend(f"from {new_parent}\n".encode())
        body.extend(diff_to_commands(diff))
        chunks.append(bytes(body))
        print(f"replay {local} onto {new_parent[:12]}", file=sys.stderr)
    git("fast-import", "--done", input=b"".join(chunks) + b"done\n")
    print(f"replayed {len(chunks)} provisional branches", file=sys.stderr)


def diff_to_commands(diff: bytes) -> bytes:
    """Translate `git diff-tree -z --raw` into fast-import file commands."""
    out = bytearray()
    i = 0
    while i < len(diff):
        end = diff.find(b"\0", i)
        if end == -1:
            break
        meta = diff[i:end]
        i = end + 1
        end = diff.find(b"\0", i)
        if end == -1:
            break
        path = diff[i:end].decode("utf-8")
        i = end + 1
        # :oldmode newmode oldsha newsha status
        parts = meta.split()
        if len(parts) < 5:
            continue
        status = parts[4].decode()
        new_sha = parts[3].decode()
        code = status[0]
        if code in {"R", "C"}:
            end = diff.find(b"\0", i)
            if end == -1:
                break
            new_name = diff[i:end].decode("utf-8")
            i = end + 1
            out.extend(b"D " + git_quote(shard_path(path)) + b"\n")
            out.extend(b"M 100644 " + new_sha.encode() + b" " + git_quote(shard_path(new_name)) + b"\n")
            continue
        sharded = git_quote(shard_path(path))
        if code == "D":
            out.extend(b"D " + sharded + b"\n")
        elif code in {"A", "M", "T"}:
            mode = parts[1].decode()
            out.extend(b"M " + mode.encode() + b" " + new_sha.encode() + b" " + sharded + b"\n")
    return bytes(out)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("command", nargs="?", default="transform")
    parser.add_argument("--stats", type=Path)
    parser.add_argument("--oids", type=Path)
    parser.add_argument("--marks", type=Path)
    args = parser.parse_args()
    if args.command == "relayout":
        relayout(sys.stdin.buffer, sys.stdout.buffer)
        return
    if args.command == "epoch-dates":
        epoch_dates(sys.stdin.buffer, sys.stdout.buffer)
        return
    if args.command == "replay-provisional":
        if not args.oids or not args.marks:
            raise SystemExit("replay-provisional needs --oids and --marks")
        replay_provisional(args.oids, args.marks)
        return
    if args.command != "transform":
        raise SystemExit(f"unknown command {args.command}")
    oid_path = args.oids
    if oid_path is None:
        raise SystemExit("transform needs --oids")
    oid_path.parent.mkdir(parents=True, exist_ok=True)
    with oid_path.open("wb") as oid_out:
        transform(sys.stdin.buffer, sys.stdout.buffer, oid_out, args.stats)


if __name__ == "__main__":
    main()
