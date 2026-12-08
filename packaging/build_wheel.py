#!/usr/bin/env python3
"""构建 rip-pip wheel：cargo 编译 rip.exe，组装 wheel 树并做本地自检。

用法: python packaging/build_wheel.py --version 0.1.0 --out dist
"""

import argparse
import base64
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

INIT_TPL = '''"""rip 的 Python 包装层。"""

import os
import sysconfig

__version__ = "{ver}"


def binary_path():
    """返回同环境 Scripts 目录下 rip.exe 的绝对路径。"""
    cands = []
    try:
        cands.append(sysconfig.get_path("scripts"))
    except (KeyError, ValueError):
        pass
    for sch in ("nt_user", "nt", "posix_user"):
        try:
            cands.append(sysconfig.get_path("scripts", scheme=sch))
        except (KeyError, ValueError):
            continue
    for sc in cands:
        if sc:
            p = os.path.join(sc, "rip.exe")
            if os.path.exists(p):
                return p
    return os.path.join(cands[0] if cands else "", "rip.exe")
'''

MAIN_TPL = '''"""python -m rip_cli 入口。"""

import os
import subprocess
import sys

from . import binary_path


def main():
    """定位 rip.exe 并透传参数，返回退出码。"""
    exe = binary_path()
    if not os.path.exists(exe):
        sys.stderr.write("rip binary not found: %s\\n" % exe)
        return 1
    if os.name == "nt":
        return subprocess.call([exe] + sys.argv[1:])
    os.execv(exe, [exe] + sys.argv[1:])


if __name__ == "__main__":
    sys.exit(main())
'''

META_TPL = """Metadata-Version: 2.1
Name: {dist}
Version: {ver}
Summary: A Rust port of pip - install, uninstall, freeze and inspect Python packages
Author: DFFurina (Bee)
License: MIT
Requires-Python: >=3.8
Project-URL: Homepage, https://github.com/DFFurina/rip
Project-URL: Repository, https://github.com/DFFurina/rip
Project-URL: Issues, https://github.com/DFFurina/rip/issues
Classifier: Development Status :: 3 - Alpha
Classifier: Environment :: Console
Classifier: Intended Audience :: Developers
Classifier: License :: OSI Approved :: MIT License
Classifier: Operating System :: Microsoft :: Windows
Classifier: Programming Language :: Python :: 3
Classifier: Programming Language :: Rust
Classifier: Topic :: Software Development :: Build Tools
Description-Content-Type: text/markdown
Platform: win_amd64

{long}
"""

WHEEL_TPL = """Wheel-Version: 1.0
Generator: rip-packaging 0.1
Root-Is-Purelib: false
Tag: {tag}

"""

EP_TXT = "[console_scripts]\n"

FALLBACK_DESC = "# rip\n\nA Rust port of pip.\n"


def parse_args(argv):
    """解析命令行参数。"""
    p = argparse.ArgumentParser(prog="build_wheel.py")
    p.add_argument("--version", default="0.1.0")
    p.add_argument("--dist-name", default="rip-pip")
    p.add_argument("--profile", default="release")
    p.add_argument("--out", default="dist")
    p.add_argument("--target-dir", default=None)
    p.add_argument("--skip-build", action="store_true")
    p.add_argument("--tag", default="py3-none-win_amd64")
    return p.parse_args(argv)


def prof_dir(profile):
    """cargo profile 名到产物目录名。"""
    return "debug" if profile == "dev" else profile


def run_build(args, tgt):
    """调 cargo 编译 rip，失败时打印输出尾部。"""
    cmd = ["cargo", "build", "--profile", args.profile, "--bin", "rip",
           "--target-dir", tgt]
    print("+ " + " ".join(cmd))
    r = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True,
                       errors="replace")
    if r.stdout:
        print(r.stdout.rstrip())
    if r.returncode != 0:
        tail = (r.stderr or "").strip().splitlines()
        print("\n".join(tail[-40:]))
        print("cargo build failed with exit code %d" % r.returncode)
        return False
    if r.stderr:
        print(r.stderr.rstrip())
    return True


def b64_sha(data):
    """urlsafe base64 去掉 padding 的 sha256。"""
    return base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode("ascii")


def readme_text():
    """读仓库 README.md，缺失时返回占位文本。"""
    for n in ("README.md", "readme.md", "README.rst"):
        p = os.path.join(ROOT, n)
        if os.path.exists(p):
            with open(p, "r", encoding="utf-8", errors="replace") as f:
                return f.read()
    return FALLBACK_DESC


def stage(tmp, args, exe):
    """在 tmp 下组装 wheel 树，返回 (data_dir, info_dir)。"""
    du = args.dist_name.replace("-", "_")
    data_dir = "%s-%s.data" % (du, args.version)
    info_dir = "%s-%s.dist-info" % (du, args.version)

    pkg = os.path.join(tmp, "rip_cli")
    os.makedirs(pkg)
    with open(os.path.join(pkg, "__init__.py"), "w", encoding="utf-8", newline="\n") as f:
        f.write(INIT_TPL.format(ver=args.version))
    with open(os.path.join(pkg, "__main__.py"), "w", encoding="utf-8", newline="\n") as f:
        f.write(MAIN_TPL)

    scr = os.path.join(tmp, data_dir, "scripts")
    os.makedirs(scr)
    shutil.copyfile(exe, os.path.join(scr, "rip.exe"))

    inf = os.path.join(tmp, info_dir)
    os.makedirs(inf)
    with open(os.path.join(inf, "METADATA"), "w", encoding="utf-8", newline="\n") as f:
        f.write(META_TPL.format(dist=args.dist_name, ver=args.version, long=readme_text()))
    with open(os.path.join(inf, "WHEEL"), "w", encoding="utf-8", newline="\n") as f:
        f.write(WHEEL_TPL.format(tag=args.tag))
    with open(os.path.join(inf, "entry_points.txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(EP_TXT)
    return data_dir, info_dir


def collect(tmp, data_dir, info_dir):
    """按 rip_cli / .data / .dist-info 顺序收集条目，返回 [(arcname, bytes)]。"""
    groups = [["rip_cli"], [data_dir], [info_dir]]
    out = []
    for g in groups:
        for top in g:
            base = os.path.join(tmp, top)
            for dp, _dn, fns in os.walk(base):
                for fn in sorted(fns):
                    full = os.path.join(dp, fn)
                    arc = os.path.relpath(full, tmp).replace(os.sep, "/")
                    if arc.endswith("/RECORD"):
                        continue
                    with open(full, "rb") as f:
                        out.append((arc, f.read()))
    return out


def make_record(items, info_dir):
    """生成 RECORD 内容，RECORD 自身一行留空。"""
    lines = []
    for arc, data in items:
        lines.append("%s,sha256=%s,%d" % (arc, b64_sha(data), len(data)))
    lines.append("%s/RECORD,," % info_dir)
    return ("\n".join(lines) + "\n").encode("utf-8")


def zip_add(zf, arc, data):
    """以固定时间戳写入一个条目。"""
    zi = zipfile.ZipInfo(arc, (1980, 1, 1, 0, 0, 0))
    zi.compress_type = zipfile.ZIP_DEFLATED
    zi.external_attr = 0o644 << 16
    zf.writestr(zi, data)


def pack(whl, items, info_dir):
    """打包 wheel 并返回条目总数。"""
    os.makedirs(os.path.dirname(whl), exist_ok=True)
    rec = make_record(items, info_dir)
    with zipfile.ZipFile(whl, "w", zipfile.ZIP_DEFLATED) as zf:
        for arc, data in items:
            zip_add(zf, arc, data)
        zip_add(zf, "%s/RECORD" % info_dir, rec)
    return len(items) + 1


def verify(whl, args, info_dir):
    """重开 zip 自检，返回 (ok, 原因)。"""
    try:
        zf = zipfile.ZipFile(whl)
    except Exception as e:
        return False, "cannot reopen wheel: %r" % (e,)
    with zf:
        names = zf.namelist()
        if len(names) != len(set(names)):
            return False, "duplicate entries in wheel"
        for n in names:
            if n.startswith("/") or "\\" in n:
                return False, "bad entry name: %s" % n
            try:
                zf.read(n)
            except Exception as e:
                return False, "unreadable entry %s: %r" % (n, e)
        for need in ("rip_cli/__init__.py", "rip_cli/__main__.py",
                     "%s/scripts/rip.exe" % info_dir.replace(".dist-info", ".data"),
                     "%s/METADATA" % info_dir, "%s/WHEEL" % info_dir,
                     "%s/entry_points.txt" % info_dir, "%s/RECORD" % info_dir):
            if need not in names:
                return False, "missing entry: %s" % need
        meta = zf.read("%s/METADATA" % info_dir).decode("utf-8")
        head = {}
        for line in meta.split("\n\n", 1)[0].splitlines():
            if ":" in line:
                k, v = line.split(":", 1)
                head.setdefault(k.strip(), v.strip())
        if head.get("Metadata-Version") != "2.1":
            return False, "METADATA Metadata-Version wrong"
        if head.get("Name") != args.dist_name:
            return False, "METADATA Name=%r" % head.get("Name")
        if head.get("Version") != args.version:
            return False, "METADATA Version=%r" % head.get("Version")
        exe = "%s/scripts/rip.exe" % info_dir.replace(".dist-info", ".data")
        if len(zf.read(exe)) == 0:
            return False, "binary is empty"
        rec = zf.read("%s/RECORD" % info_dir).decode("utf-8")
        covered = set()
        self_line = 0
        for line in rec.splitlines():
            if not line.strip():
                continue
            parts = line.split(",")
            covered.add(parts[0])
            if parts[0] == "%s/RECORD" % info_dir:
                self_line += 1
                if len(parts) > 1 and (parts[1] or parts[2]):
                    return False, "RECORD self line has hash/size"
                continue
            if len(parts) < 3 or not parts[1] or not parts[2]:
                return False, "RECORD line incomplete: %s" % line
            blob = zf.read(parts[0])
            if parts[1] != "sha256=" + b64_sha(blob):
                return False, "RECORD hash mismatch: %s" % parts[0]
            if parts[2] != str(len(blob)):
                return False, "RECORD size mismatch: %s" % parts[0]
        if self_line != 1:
            return False, "RECORD self line count=%d" % self_line
        if covered != set(names):
            miss = set(names) - covered
            extra = covered - set(names)
            return False, "RECORD mismatch miss=%s extra=%s" % (sorted(miss), sorted(extra))
    return True, ""


def main(argv):
    """主流程。"""
    args = parse_args(argv)
    tgt = args.target_dir or os.path.join(ROOT, "target")
    tgt = os.path.abspath(tgt)
    out = args.out if os.path.isabs(args.out) else os.path.join(ROOT, args.out)

    if not args.skip_build:
        if not run_build(args, tgt):
            return 1

    exe = os.path.join(tgt, prof_dir(args.profile), "rip.exe")
    if not os.path.exists(exe) or os.path.getsize(exe) == 0:
        print("binary not found or empty: %s" % exe)
        print("hint: 先 cargo build，或放一个 rip.exe 后加 --skip-build")
        return 1
    print("binary: %s (%d bytes)" % (exe, os.path.getsize(exe)))

    du = args.dist_name.replace("-", "_")
    whl = os.path.join(out, "%s-%s-%s.whl" % (du, args.version, args.tag))

    tmp = tempfile.mkdtemp(prefix="ripwheel-")
    try:
        data_dir, info_dir = stage(tmp, args, exe)
        items = collect(tmp, data_dir, info_dir)
        cnt = pack(whl, items, info_dir)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    ok, why = verify(whl, args, info_dir)
    if not ok:
        print("SELF-CHECK FAILED: %s" % why)
        return 1
    print(os.path.abspath(whl))
    print("entries: %d" % cnt)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
