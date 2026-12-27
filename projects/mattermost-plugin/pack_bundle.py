#!/usr/bin/env python3
"""Pack the plugin dist folder into a Mattermost .tar.gz bundle with correct POSIX modes.

Mattermost forks server/dist/plugin-linux-amd64; on Windows the file has no POSIX
executable bit, so the tar entry must be written with mode 0755 explicitly.
"""
import io
import os
import sys
import tarfile


def main() -> int:
    if len(sys.argv) != 4:
        print("usage: pack_bundle.py <dist_root> <plugin_id> <output.tar.gz>", file=sys.stderr)
        return 2
    dist_root, plugin_id, output = sys.argv[1], sys.argv[2], sys.argv[3]
    pkg_dir = os.path.join(dist_root, plugin_id)
    if not os.path.isdir(pkg_dir):
        print(f"missing package dir: {pkg_dir}", file=sys.stderr)
        return 1
    if os.path.exists(output):
        os.remove(output)
    with tarfile.open(output, "w:gz", format=tarfile.PAX_FORMAT) as tar:
        for root, dirs, files in os.walk(pkg_dir):
            dirs.sort()
            files.sort()
            rel_root = os.path.relpath(root, dist_root).replace("\\", "/")
            info_dir = tarfile.TarInfo(rel_root)
            info_dir.type = tarfile.DIRTYPE
            info_dir.mode = 0o755
            info_dir.mtime = 0
            tar.addfile(info_dir)
            for name in files:
                full = os.path.join(root, name)
                rel = os.path.relpath(full, dist_root).replace("\\", "/")
                with open(full, "rb") as fh:
                    data = fh.read()
                info = tarfile.TarInfo(rel)
                info.size = len(data)
                info.mtime = 0
                if "/server/dist/" in rel and not rel.endswith(".exe"):
                    info.mode = 0o755
                else:
                    info.mode = 0o644
                tar.addfile(info, io.BytesIO(data))
    print(f"[pack] {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
