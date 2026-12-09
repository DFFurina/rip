# rip

**rip**: a Rust port of pip — install, uninstall, freeze, download and inspect Python packages from a single native binary, with pip's command surface kept intact.

[![CI](https://github.com/DFFurina/rip/actions/workflows/ci.yml/badge.svg)](https://github.com/DFFurina/rip/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/rip-pip.svg)](https://pypi.org/project/rip-pip/)
[![crates.io](https://img.shields.io/crates/v/rip.svg)](https://crates.io/crates/rip)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Python](https://img.shields.io/badge/python-3.8%2B-blue.svg)](https://www.python.org/)

`rip` reimplements pip in Rust and keeps the interface identical on purpose: same subcommand names, same option names, same `ERROR:` message shape, same environment variables. The PyPI distribution is `rip-pip` (the name `rip` is taken on PyPI), the Python package is `rip_cli`, and `python -m rip_cli` works the same way `python -m pip` does.

Current version: **0.4.0**; release notes live in [CHANGELOG.md](CHANGELOG.md).

## Features

- **pip-compatible CLI**: `rip <command> [options]`, with commands and flags grouped exactly like pip's `--help` output. The option surface is aligned with pip one for one: every option `pip install` accepts (66 of them) is accepted, and the other subcommands follow the same option names and semantics.
- **PEP 440 engine**: `Version` / `Specifier` / `SpecifierSet` with epochs, pre/post/dev releases, local version labels, `~=`, `==1.4.*` and `===`.
- **PEP 503 index client**: works against the simple repository API with `--index-url`, `--extra-index-url`, `--find-links` and `--no-index`.
- **Wheel installer**: zip/deflate extraction, `*.dist-info/RECORD` bookkeeping, uninstall driven by RECORD.
- **Requirements files**: `-r`, `-c`, comments and blank lines, editable `-e` entries, per-requirement hashes with `--require-hashes`.
- **Editable installs and VCS requirements**: `-e <dir>` builds through PEP 660 `build_editable` (a backend without it falls back to a regular wheel and a WARNING), `git+http/https/ssh/git/file` requirements accept `@rev`, `#egg=` and `#subdirectory=` in `install`, `-e`, `-r` files and `wheel`, and both write a PEP 610 `direct_url.json` (`archive_info` / `dir_info` / `vcs_info`) that `rip freeze` and `rip list --editable` read back.
- **Introspection**: `list`, `show`, `freeze`, `check`, `index versions`, `cache`, `config`, `debug`, `hash`.
- **Environment compatibility**: every `PIP_*` variable has a `RIP_*` counterpart with the same name suffix and the same precedence — command line beats environment, environment beats config file.
- **No Python needed to run the CLI**; the optional wheel adds the `rip_cli` module plus a `rip` console script for interpreter-bound installs.
- **Windows launcher**: `build.rs` compiles `launcher/launcher.rs` into a small launcher exe that is appended to generated console scripts and forwards argv to the target interpreter.
- **Parallel downloads (rip extension)**: global `-j, --jobs <N>` sets the number of concurrent downloads (default **8**, `RIP_JOBS` as fallback, command line wins); `--single-thread` (alias `--no-parallel-downloads`) goes back to one file at a time, same as `-j 1`. `install` / `download` / `wheel` fetch multiple files at once, and a single file of **4 MiB or more** on a `Range`-capable server is split into `min(jobs, ceil(size/1MiB))` parts. Any failure (non-206, size mismatch, no `Range`, hash mismatch) falls back to a single stream and leaves no temporary files behind; `-v` prints `  Using N parallel downloads` or `  Using single-threaded downloads`.
- **Index mirror management (rip extension)**: `rip mirror` keeps named mirrors — `list`, `add`, `remove`, `enable`, `disable`, `use`, `test`, `current` — with six built-in sources (`pypi`, `tsinghua`, `aliyun`, `ustc`, `tencent`, `huawei`). A mirror that times out only prints `WARNING: <url>: <reason>` and the remaining mirrors keep serving; only an all-mirror failure reports `ERROR: all indexes failed`. The store lives in `<config_dir>/rip/mirrors.json` and can be relocated with `RIP_MIRRORS_FILE` (full path) or `RIP_CONFIG_DIR` (directory).

## Install

**PyPI wheel** (Python 3.8+):

```bash
pip install rip-pip
rip --version
python -m rip_cli --version
```

**From source** (Rust 1.75+):

```bash
cargo install --path .
rip --version
```

**GitHub Release**: download the archive for your platform from the [releases page](https://github.com/DFFurina/rip/releases), unpack it, and put `rip` (or `rip.exe`) on `PATH`:

```text
rip-x86_64-pc-windows-msvc.zip
rip-x86_64-unknown-linux-gnu.tar.gz
rip-x86_64-apple-darwin.tar.gz
```

## Usage

```text
Usage:
  rip <command> [options]

Commands:
  install      Install packages
  lock         Lock packages and their dependencies (PEP 751)
  download     Download packages
  uninstall    Uninstall packages
  freeze       Output installed packages in requirements format
  inspect      Inspect the Python environment
  list         List installed packages
  show         Show information about one or more installed packages
  check        Verify installed packages have compatible dependencies
  config       Manage local and global configuration
  search       Search PyPI for packages
  cache        Inspect and manage rip's wheel cache
  index        Inspect information available from package indexes
  wheel        Build wheels from your requirements
  hash         Compute hashes of package archives
  mirror       Manage package index mirrors
  completion   A helper command used for command completion
  debug        Show information useful for debugging
  help         Show help for commands

General Options:
  -h, --help                     Show help.
  -v, --verbose                  Give more output, additive up to 3 times.
  -q, --quiet                    Give less output, additive up to 3 times.
  --version                      Show the version and exit.
  --isolated                     Ignore environment variables and user configuration.
  --require-virtualenv           Only run inside a virtual environment.
  --proxy <proxy>                Proxy in scheme://[user:passwd@]host:port form.
  --timeout <sec>                Socket timeout, default 15 seconds.
  --retries <retries>            Max attempts to establish a new HTTP connection, default 5.
  --cache-dir <dir>              Store the cache data in <dir>.
  --no-cache-dir                 Disable the cache.
  --mirror <name>                Force a named mirror from 'rip mirror list' (rip extension).
  --no-mirror-auto               Use only the primary index (rip extension).
  -j, --jobs <N>                 Number of parallel download jobs, default 8 (rip extension).
  --single-thread                Download one file at a time, same as --jobs 1 (rip extension).
  --no-color                     Suppress colored output.
```

**Environment management**:

```bash
rip install requests
rip install 'flask>=3.0,<4.0' 'requests==2.32.3'
rip uninstall requests
rip list --outdated --format=columns
rip show --files requests
```

**Repeatable installs**:

```bash
rip install -r requirements.txt
rip freeze > requirements.txt
rip install -r requirements.txt --require-hashes
rip install --dry-run --quiet --report - -r requirements.txt
```

**Indexes and offline installs**:

```bash
rip install --index-url https://mirror.example.com/simple requests
rip install --no-index --find-links=./wheels requests
rip index versions --json requests
rip download -d wheels/ requests
```

**Cache, config, hashes**:

```bash
rip cache dir
rip cache purge
rip config set global.index-url https://mirror.example.com/simple
rip config list
rip hash wheels/requests-2.32.3-py3-none-any.whl
```

**Environment variables**:

```bash
RIP_INDEX_URL=https://mirror.example.com/simple rip install requests
RIP_NO_CACHE_DIR=1 rip install -U requests
RIP_REQUIRE_VIRTUALENV=true rip install requests
```

**Parallel downloads and mirrors**:

```bash
rip install -j 16 -r requirements.txt
rip install --single-thread requests
rip download -d wheels/ --jobs 4 requests
rip mirror list
rip mirror add corp https://mirror.corp.example.com/simple --priority 5
rip mirror use tsinghua
rip mirror test --rounds 3
rip mirror current
rip install --mirror aliyun requests
rip install --no-mirror-auto requests
RIP_JOBS=4 RIP_MIRROR=ustc rip install requests
```

## Compatibility

| pip command | rip | status |
| --- | --- | --- |
| `pip install` | `rip install` | ✅ |
| `pip uninstall` | `rip uninstall` | ✅ |
| `pip list` | `rip list` | ✅ |
| `pip show` | `rip show` | ✅ |
| `pip freeze` | `rip freeze` | ✅ |
| `pip check` | `rip check` | ✅ |
| `pip inspect` | `rip inspect` | ✅ |
| `pip download` | `rip download` | ✅ |
| `pip wheel` | `rip wheel` | ⚠️ |
| `pip hash` | `rip hash` | ✅ |
| `pip index versions` | `rip index versions` | ✅ |
| `pip cache` | `rip cache` | ⚠️ |
| `pip config` | `rip config` | ⚠️ |
| `pip debug` | `rip debug` | ✅ |
| `pip completion` | `rip completion` | ⚠️ |
| `pip help` | `rip help` | ✅ |
| `pip search` | `rip search` | ➖ |
| `pip lock` | `rip lock` | ✅ |
| （pip 无对应命令） | `rip mirror` | ➕ |

`➕` marks a rip extension with no pip equivalent: the `mirror` command plus the global options `-j, --jobs`, `--single-thread`, `--mirror` and `--no-mirror-auto`.

Per-option status for the full command surface, the global options, the `install` options and the environment-variable mapping lives in **[docs/COMPAT.md](docs/COMPAT.md)**.

## Requirements

- **Python 3.8+** when installing through the wheel or targeting an interpreter.
- **Platforms**: Windows 10+ x86_64, Linux x86_64 (glibc), macOS x86_64.
- **Build from source**: Rust 1.75 or newer; on Windows the build also needs `rustc` on `PATH` for the launcher step in `build.rs`.

## Known limitations

- `--log <path>` timestamps every diagnostic line it writes; the file carries the stderr diagnostics and errors (each command logs a start and an exit-status line) but not the stdout tables that `list`/`freeze`/`inspect` print, and the timestamp separator is a space where pip 24.2 writes `T`.
- `index versions` keeps at most the newest 40 candidates per package, so a package with a long release history lists fewer versions than pip reports.
- `search` talks to the XML-RPC search API, which PyPI disabled; it only works against indexes that still serve it.
- `lock` writes a single-environment `pylock.toml`: only the file actually selected for the current interpreter is recorded, so no extra sdist entry for a version that also has wheels. Keys are written in PEP 751 order.
- `inspect` matches pip's field surface (`metadata` / `metadata_location` / `installer` / `requested` / `direct_url` plus the eleven `environment` markers). Two differences remain: JSON object keys are emitted in sorted order rather than pip's insertion order, and a legacy editable install without a `direct_url.json` gets no synthesised `direct_url` entry. The top-level `metadata_version` pip 24.2 does not emit is not emitted either; it lives in `metadata.metadata_version`.
- Editable VCS installs keep their clone in `<cache>/src/<name>` (Windows: `%LOCALAPPDATA%\rip\src\<name>`) instead of pip's `<venv>/src/<name>`; `freeze` reads the git remote of that clone to print the `-e git+...` line.
- `download` is a no-op for local directories and `git+` inputs.
- `--user`, `--root` and `--prefix` are parsed, but the install target is the active interpreter's site-packages or the directory given by `-t/--target`.
- `--keyring-provider auto|disabled|subprocess|import` looks credentials up with the `keyring` CLI. Only an explicit `--keyring-provider` triggers the lookup (the default `auto` never probes, so no command gains an extra index request), the keyring service is the credential-free index URL with a trailing slash followed by the netloc, and the username comes from the index URL, then `RIP_KEYRING_USERNAME`, then `PIP_KEYRING_USERNAME`, then `__token__`. `import` runs the CLI instead of importing `keyring` in-process. Credentials travel as URL userinfo, so warning lines about that index print them.
- No self version check. `--cert` and `--client-cert` are handed to the TLS backend (an extra PEM CA bundle and a client certificate chain); `--trusted-host` skips the certificate chain check for the named hosts. A path that cannot be read only prints `WARNING: ignoring TLS options: ...` and falls back to the default trust configuration.
- Parallel downloads only pay off when the link or the server allows it: on a ~1.7 MB/s connection `numpy` (12.6 MB) took the same wall time in parallel and single-thread mode (7.2s vs 7.2s); chunked transfers help under high latency or per-connection throttling. Parallelising several packages does help: `requests` with 5 packages finished in 3.4s.

## Development

Release gates; CI runs the same checks:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

End-to-end suite (Windows PowerShell), report written to `tests/e2e/report.md`:

```powershell
powershell -ExecutionPolicy Bypass -File tests/e2e/run_e2e.ps1
```

The same suite runs in CI. `.github/workflows/ci.yml` executes `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo build --release`, `cargo test` and a smoke test (`rip --version`, `rip list --help`) on Ubuntu, Windows and macOS. Tag pushes matching `v*` build the three platform archives, attach them to the GitHub Release, and publish the wheel built by `packaging/build_wheel.py` to PyPI.

## Acknowledgements

Thanks to the projects that made this port possible:

- **pypa/pip**: the reference implementation; command surface, option names, resolution rules and message wording all follow it.
- **packaging**: PEP 440 version semantics, specifier handling and the PEP 503 simple index model that both pip and rip implement.
- **PyPI**: the index this tool talks to, and the source of truth for distribution metadata.
- **PyPA**: the specifications (PEP 440, 503, 508, 517, 518, 751) that define the behaviour being ported.
- **Rust crates**: `clap`, `ureq`, `zip`, `serde`, `serde_json`, `sha2`, `regex`, `url`, `dirs`, `tempfile`, `anyhow`, `csv`.
- **Codetea TEAM** and everyone who tested the early builds.

## License

MIT — see [LICENSE](LICENSE). Copyright (c) 2026 DFFurina (Bee).
