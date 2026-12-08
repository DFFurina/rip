# rip

**rip**: a Rust port of pip — install, uninstall, freeze, download and inspect Python packages from a single native binary, with pip's command surface kept intact.

[![CI](https://github.com/DFFurina/rip/actions/workflows/ci.yml/badge.svg)](https://github.com/DFFurina/rip/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/rip-pip.svg)](https://pypi.org/project/rip-pip/)
[![crates.io](https://img.shields.io/crates/v/rip.svg)](https://crates.io/crates/rip)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Python](https://img.shields.io/badge/python-3.8%2B-blue.svg)](https://www.python.org/)

`rip` reimplements pip in Rust and keeps the interface identical on purpose: same subcommand names, same option names, same `ERROR:` message shape, same environment variables. The PyPI distribution is `rip-pip` (the name `rip` is taken on PyPI), the Python package is `rip_cli`, and `python -m rip_cli` works the same way `python -m pip` does.

## Features

- **pip-compatible CLI**: `rip <command> [options]`, with commands and flags grouped exactly like pip's `--help` output.
- **PEP 440 engine**: `Version` / `Specifier` / `SpecifierSet` with epochs, pre/post/dev releases, local version labels, `~=`, `==1.4.*` and `===`.
- **PEP 503 index client**: works against the simple repository API with `--index-url`, `--extra-index-url`, `--find-links` and `--no-index`.
- **Wheel installer**: zip/deflate extraction, `*.dist-info/RECORD` bookkeeping, uninstall driven by RECORD.
- **Requirements files**: `-r`, `-c`, comments and blank lines, editable `-e` entries, per-requirement hashes with `--require-hashes`.
- **Introspection**: `list`, `show`, `freeze`, `check`, `index versions`, `cache`, `config`, `debug`, `hash`.
- **Environment compatibility**: every `PIP_*` variable has a `RIP_*` counterpart with the same name suffix and the same precedence — command line beats environment, environment beats config file.
- **No Python needed to run the CLI**; the optional wheel adds the `rip_cli` module plus a `rip` console script for interpreter-bound installs.
- **Windows launcher**: `build.rs` compiles `launcher/launcher.rs` into a small launcher exe that is appended to generated console scripts and forwards argv to the target interpreter.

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
  install      Install packages.
  download     Download packages.
  uninstall    Uninstall packages.
  freeze       Output installed packages in requirements format.
  inspect      Inspect the python environment.
  list         List installed packages.
  show         Show information about installed packages.
  check        Verify installed packages have compatible dependencies.
  config       Manage local and global configuration.
  cache        Inspect and manage rip's wheel cache.
  index        Inspect information available from package indexes.
  wheel        Build wheels from your requirements.
  hash         Compute hashes of package archives.
  completion   A helper command used for command completion.
  debug        Show information useful for debugging.
  help         Show help for commands.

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

## Compatibility

| pip command | rip | status |
| --- | --- | --- |
| `pip install` | `rip install` | ✅ |
| `pip uninstall` | `rip uninstall` | ✅ |
| `pip list` | `rip list` | ✅ |
| `pip show` | `rip show` | ✅ |
| `pip freeze` | `rip freeze` | ✅ |
| `pip check` | `rip check` | ⚠️ |
| `pip inspect` | `rip inspect` | ⚠️ |
| `pip download` | `rip download` | ✅ |
| `pip wheel` | `rip wheel` | ⚠️ |
| `pip hash` | `rip hash` | ✅ |
| `pip index versions` | `rip index versions` | ✅ |
| `pip cache` | `rip cache` | ⚠️ |
| `pip config` | `rip config` | ⚠️ |
| `pip debug` | `rip debug` | ⚠️ |
| `pip completion` | `rip completion` | ⚠️ |
| `pip help` | `rip help` | ✅ |
| `pip search` | `rip search` | ➖ |
| `pip lock` | `rip lock` | ❌ |

Per-option status for the full command surface, the global options, the `install` options and the environment-variable mapping lives in **[docs/COMPAT.md](docs/COMPAT.md)**.

## Requirements

- **Python 3.8+** when installing through the wheel or targeting an interpreter.
- **Platforms**: Windows 10+ x86_64, Linux x86_64 (glibc), macOS x86_64.
- **Build from source**: Rust 1.75 or newer; on Windows the build also needs `rustc` on `PATH` for the launcher step in `build.rs`.

## Known limitations

- `search` talks to the XML-RPC search API, which PyPI disabled; it only works against indexes that still serve it.
- `lock` (PEP 751) is not implemented.
- VCS requirements (`git+https://...`) and source builds are not implemented: sdists, `pyproject.toml` build backends and `--no-build-isolation` are rejected with an error instead of being silently skipped.
- `--user`, `--root` and `--prefix` are parsed, but the install target is the active interpreter's site-packages or the directory given by `-t/--target`.
- No keyring integration, no truststore backend, no self version check.
- `pip config edit` (external editor) is not implemented; `list`, `get`, `set`, `unset` and `debug` are.

## Development

```bash
cargo build
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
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
