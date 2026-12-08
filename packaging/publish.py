#!/usr/bin/env python3
"""把 wheel 上传到 PyPI，只用标准库的 multipart 表单。

用法: python packaging/publish.py --dist dist --dry-run
"""

import argparse
import base64
import hashlib
import os
import sys
import time
import urllib.error
import urllib.request
import uuid

HOSTS = {
    "pypi": "pypi.org",
    "testpypi": "test.pypi.org",
}
URLS = {
    "pypi": "https://upload.pypi.org/legacy/",
    "testpypi": "https://test.pypi.org/legacy/",
}


def parse_args(argv):
    """解析命令行参数。"""
    p = argparse.ArgumentParser(prog="publish.py")
    p.add_argument("--dist", default="dist")
    p.add_argument("--file", default=None)
    p.add_argument("--repo", choices=sorted(URLS), default="pypi")
    p.add_argument("--token", default=None)
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--timeout", type=float, default=60.0)
    return p.parse_args(argv)


def pick_whl(args):
    """定位要上传的 wheel 文件。"""
    if args.file:
        return os.path.abspath(args.file)
    d = args.dist
    if not os.path.isdir(d):
        return None
    ws = [os.path.join(d, n) for n in sorted(os.listdir(d)) if n.endswith(".whl")]
    return os.path.abspath(ws[-1]) if ws else None


def parse_name(whl):
    """从 wheel 文件名解析 name/version。"""
    stem = os.path.basename(whl)
    if stem.endswith(".whl"):
        stem = stem[:-4]
    parts = stem.split("-")
    if len(parts) < 2:
        raise ValueError("bad wheel filename: %s" % os.path.basename(whl))
    return parts[0].replace("_", "-"), parts[1]


def field(bd, name, value):
    """拼一个普通表单字段。"""
    return ("--%s\r\nContent-Disposition: form-data; name=\"%s\"\r\n\r\n%s\r\n"
            % (bd, name, value)).encode("utf-8")


def file_field(bd, name, fname, data):
    """拼一个文件表单字段。"""
    head = ("--%s\r\nContent-Disposition: form-data; name=\"%s\"; filename=\"%s\"\r\n"
            "Content-Type: application/octet-stream\r\n\r\n" % (bd, name, fname))
    return head.encode("utf-8") + data + b"\r\n"


def build_body(fields, whl, data, bd):
    """拼完整 multipart body。"""
    body = b""
    for k, v in fields:
        body += field(bd, k, v)
    body += file_field(bd, "content", os.path.basename(whl), data)
    body += ("--%s--\r\n" % bd).encode("utf-8")
    return body


def meta(whl, data):
    """算出上传需要的 md5/sha256 与 name/version。"""
    name, ver = parse_name(whl)
    fields = [
        (":action", "file_upload"),
        ("protocol_version", "1"),
        ("metadata_version", "2.1"),
        ("name", name),
        ("version", ver),
        ("filetype", "bdist_wheel"),
        ("pyversion", "py3"),
        ("sha256_digest", hashlib.sha256(data).hexdigest()),
        ("md5_digest", hashlib.md5(data).hexdigest()),
    ]
    return name, ver, fields


def post(url, body, bd, token, timeout):
    """发一次 multipart POST，返回 (status, text)。"""
    req = urllib.request.Request(url, data=body, method="POST")
    req.add_header("Content-Type", "multipart/form-data; boundary=%s" % bd)
    req.add_header("Authorization", "Basic " + base64.b64encode(
        ("__token__:%s" % token).encode("utf-8")).decode("ascii"))
    req.add_header("Content-Length", str(len(body)))
    req.add_header("User-Agent", "rip-packaging/0.1")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.status, r.read().decode("utf-8", "replace")


def upload(url, body, bd, token, timeout, tries=3):
    """带重试的上传，返回 (ok, 状态码, 正文, 错误)。"""
    for i in range(tries):
        try:
            st, txt = post(url, body, bd, token, timeout)
            return st in (200, 201), st, txt, ""
        except urllib.error.HTTPError as e:
            txt = e.read().decode("utf-8", "replace") if e.fp else ""
            return False, e.code, txt, ""
        except Exception as e:
            if i == tries - 1:
                return False, 0, "", repr(e)
            wait = 2 * (i + 1)
            print("network error: %r, retry in %ds" % (e, wait))
            time.sleep(wait)
    return False, 0, "", "retries exhausted"


def main(argv):
    """主流程。"""
    args = parse_args(argv)
    whl = pick_whl(args)
    if not whl or not os.path.exists(whl):
        print("no wheel found (--dist %s / --file %s)" % (args.dist, args.file))
        return 1
    with open(whl, "rb") as f:
        data = f.read()
    name, ver, fields = meta(whl, data)
    print("wheel: %s (%d bytes)" % (whl, len(data)))
    print("repo: %s -> %s" % (args.repo, URLS[args.repo]))

    if args.dry_run:
        for k, v in fields:
            print("%s: %s" % (k, v))
        print("content: %s (%d bytes)" % (os.path.basename(whl), len(data)))
        print("DRY RUN: %s %s, nothing sent" % (name, ver))
        return 0

    token = args.token or os.environ.get("PYPI_TOKEN")
    if not token:
        print("no token: pass --token or set PYPI_TOKEN")
        return 1

    bd = "----ripemd%s" % uuid.uuid4().hex
    body = build_body(fields, whl, data, bd)
    ok, st, txt, err = upload(URLS[args.repo], body, bd, token, args.timeout)
    if ok:
        print("UPLOADED: %s %s" % (name, ver))
        print("https://%s/project/%s/%s/" % (HOSTS[args.repo], name, ver))
        return 0
    if err:
        print("UPLOAD FAILED: %s" % err)
    else:
        print("status: %d" % st)
        print(txt)
        print("UPLOAD FAILED: HTTP %d" % st)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
