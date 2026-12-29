"""Seed a marked synthetic library only into the disposable runner's new profile."""
import hashlib
import os
from pathlib import Path
import sqlite3
import sys

if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
    raise SystemExit("Hosted test only")
db = Path(os.environ["APPDATA"]) / "com.clanceypang.aiimagemanager.public" / "app.db"
mode, path = sys.argv[1:]
root = Path(path).resolve()
assert root.is_relative_to(Path(os.environ["RUNNER_TEMP"]).resolve())
assert (root / "_docs/test.txt").is_file()
assert db.is_file()
photo = root / "sample.png"
digest = hashlib.sha256(photo.read_bytes()).hexdigest()
with sqlite3.connect(db) as conn:
    assert conn.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    if mode == "seed":
        assert not conn.execute("SELECT id FROM roots").fetchall()
        conn.execute("INSERT INTO roots (id,path,label,enabled,created_at) VALUES (1,?,'fixture',1,0)", (str(root),))
        conn.execute("""INSERT INTO assets (root_id,rel_path,path,folder,filename,ext,size,mtime,width,height,
                       content_hash,status,added_at,rating)
                     VALUES (1,'sample.png',?,'','sample.png','png',?,0,64,48,?,'active',0,4)""",
                     (str(photo), photo.stat().st_size, digest))
    assert conn.execute("SELECT path,enabled FROM roots").fetchall() == [(str(root), 1)]
    assert conn.execute("SELECT path,rating,content_hash FROM assets").fetchall() == [(str(photo), 4, digest)]
print("Verified synthetic database and photo", mode)
