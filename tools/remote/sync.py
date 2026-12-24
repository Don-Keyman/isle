"""Mirror a tar into a directory, rewriting only files whose bytes changed.

Unchanged files keep their mtime (cargo skips them); changed files get the
local clock's mtime, so a difference between the clocks of two PCs can never hide an edit.
usage: sync.py <tar> <dest>
"""
import os, sys, tarfile

tar_path, dest = sys.argv[1], sys.argv[2]
os.makedirs(dest, exist_ok=True)
wanted, changed = set(), 0
with tarfile.open(tar_path) as tar:
    for m in tar:
        if not m.isfile():
            continue
        rel = os.path.normpath(m.name)
        if rel.startswith("..") or os.path.isabs(rel):
            raise SystemExit(f"refusing path outside dest: {m.name}")
        wanted.add(rel.lower())
        data = tar.extractfile(m).read()
        path = os.path.join(dest, rel)
        try:
            with open(path, "rb") as f:
                if f.read() == data:
                    continue
        except FileNotFoundError:
            pass
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)
        changed += 1
removed = 0
for base, dirs, files in os.walk(dest):
    dirs[:] = [d for d in dirs if d not in (".git", "target")]
    for name in files:
        rel = os.path.relpath(os.path.join(base, name), dest)
        if rel.lower() not in wanted:
            os.remove(os.path.join(base, name))
            removed += 1
os.remove(tar_path)
print(f"sync: {changed} written, {removed} removed, {len(wanted)} total")
