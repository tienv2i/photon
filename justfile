# Photon Image Suite — Per-App Build, Install, Install-Dev & Verification Entrypoint

_default:
    @just --list

# List registered applications, selective Cargo packages, binaries, and per-app config paths
apps:
    python3 scripts/app.py list

# Scaffold a new 6-crate L3 application under crates/apps/<name>
new-app name *args:
    python3 scripts/app.py new {{name}} {{args}}

# Build a single app in debug mode (app: viewer | manager | editor | all)
build app="viewer" *args:
    python3 scripts/app.py build {{app}} {{args}}

# Build a single app in optimized release mode (app: viewer | manager | editor | all)
build-release app="viewer" *args:
    python3 scripts/app.py build {{app}} --release {{args}}

# Build headless + CLI only for an app (0% GUI crates compiled! Add `--release` only when requested)
build-headless app="viewer" *args:
    python3 scripts/app.py build {{app}} --role headless {{args}}

# Build lightweight CLI controller only for an app
build-cli app="viewer" *args:
    python3 scripts/app.py build {{app}} --role cli {{args}}

# Build unified L1 Code Mode MCP gateway (`photon-mcp`, 0% GUI/decoder/L3 deps)
build-mcp *args:
    cargo build -p fw-mcp --bin photon-mcp {{args}}

# Run tests selectively for an app (or all)
test app="all" *args:
    python3 scripts/app.py test {{app}} {{args}}

# Run an app binary (gui | headless | cli) forwarding trailing arguments
run app="viewer" *args:
    python3 scripts/app.py run {{app}} {{args}}

# Fast dev workflow: build debug and run in isolated dev profile
dev app="viewer" *args:
    python3 scripts/app.py dev {{app}} {{args}}

# Build release and install Prod channel for <app> into PREFIX (default: /usr/local)
install app="viewer" *args:
    python3 scripts/app.py install {{app}} {{args}}

# Build release and install Prod channel for <app> into ~/.local (no sudo)
install-user app="viewer" *args:
    python3 scripts/app.py install {{app}} --user {{args}}

# Fast incremental side-by-side Dev install (-dev) for <app> into ~/.local (no sudo, preserves Prod)
install-dev app="viewer" *args:
    python3 scripts/app.py install-dev {{app}} {{args}}

# Instant re-stage of -dev wrapper & .Dev.desktop without running cargo build (~25 ms)
relink-dev app="viewer" *args:
    python3 scripts/app.py install-dev {{app}} --skip-build {{args}}

# Uninstall Prod channel for <app> from PREFIX (default: /usr/local)
uninstall app="viewer" *args:
    python3 scripts/app.py uninstall {{app}} {{args}}

# Uninstall Prod channel for <app> from ~/.local
uninstall-user app="viewer" *args:
    python3 scripts/app.py uninstall {{app}} --user {{args}}

# Uninstall side-by-side Dev channel (-dev) for <app> from ~/.local
uninstall-dev app="viewer" *args:
    python3 scripts/app.py uninstall-dev {{app}} {{args}}

# Show resolved per-app config.json and ui_state.json paths for Viewer
config-path profile="prod":
    cargo run -q -p viewer-cli -- --profile {{profile}} --pretty config path

# Increment workspace phase version by +1 step (0.1.x-dev -> 0.2.0-dev -> ... -> 0.9.9-dev -> 0.1.0-alpha -> 0.1.0-beta; never 1.0)
bump-phase *args:
    python3 scripts/bump_version.py {{args}}

# Package release binaries into Linux formats (deb, rpm, arch, appimage, flatpak, tarball, or all)
package-linux formats="deb,rpm,arch,tarball" *args:
    python3 scripts/package_linux.py --formats {{formats}} {{args}}

# Run all L3 architectural dependency gates, formatting, clippy, and unit/integration tests
check:
    python3 scripts/check_deps.py
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
