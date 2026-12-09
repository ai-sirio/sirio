# shellcheck shell=bash
# Sourced by the E2E scripts that run the app's binaries; never run. The caller sets ROOT (the checkout) first.
#
# The rule they share: no binary runs in place from a cargo target directory, where the next build replaces it
# under the run. A script runs either the copies that --bin-dir names or copies it makes itself of what it
# builds, and a --bin-dir that is, or reaches into, a cargo target directory is refused.
#
# Sourcing sets TARGET_DIR: CARGO_TARGET_DIR or $ROOT/rust/target, made absolute. Cargo runs from $ROOT/rust and
# reads a relative CARGO_TARGET_DIR there, so that is where a relative one is anchored.
#
#   in_cargo_target PATH
#       Succeeds when PATH's real path (every symlink and ../ resolved) lies in a cargo target directory: this
#       checkout's, TARGET_DIR, or any directory holding the CACHEDIR.TAG cargo writes (another checkout's build).
#   check_bin_dir DIR NAME...
#       For --bin-dir: sets BIN_DIR to DIR's real path, or prints "refused: ..." and exits 2 when DIR is not a
#       directory, is or lies in a cargo target directory, or does not hold a regular executable file for each
#       NAME that itself resolves outside one. Call it before the script creates or removes anything.
#   build_and_copy [--no-build] NAME=DEST...
#       Builds each NAME (sirio, sirioctl, sirio-host or scroll_drag_probe) from $ROOT/rust with 4 jobs and copies
#       what it built to DEST (parent directories made), all in ONE hold of the machine's cargo lock, so that a
#       build of another session cannot replace one binary between the build and the copy of another. The lock is
#       ~/.cache/sirio-wt/.cargo.lock, the file `flock` takes for every build here; the caller must not hold it
#       already (a nested flock on the same file hangs). --no-build only copies what the target directory holds.

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/rust/target}"
case "$TARGET_DIR" in /*) ;; *) TARGET_DIR="$ROOT/rust/$TARGET_DIR" ;; esac

in_cargo_target() { # PATH
  local real dir target
  real=$(realpath -m -- "$1") || return 0
  for target in "$ROOT/rust/target" "$TARGET_DIR"; do
    target=$(realpath -m -- "$target") || continue
    case "$real" in "$target"|"$target"/*) return 0 ;; esac
  done
  dir=$real
  while :; do
    if [ -f "$dir/CACHEDIR.TAG" ] && grep -q 'created by cargo' "$dir/CACHEDIR.TAG" 2>/dev/null; then
      return 0
    fi
    [ "$dir" != / ] || break
    dir=$(dirname -- "$dir")
  done
  return 1
}

check_bin_dir() { # DIR NAME...
  local dir=$1 name
  shift
  [ -d "$dir" ] || { echo "refused: --bin-dir $dir is not a directory" >&2; exit 2; }
  BIN_DIR=$(cd "$dir" && pwd -P)
  if in_cargo_target "$BIN_DIR"; then
    echo "refused: --bin-dir $BIN_DIR is, or lies in, a cargo target directory: copy the binaries out of it and pass the copy" >&2
    exit 2
  fi
  for name in "$@"; do
    { [ -f "$BIN_DIR/$name" ] && [ -x "$BIN_DIR/$name" ]; } || { echo "refused: no executable file $name in $BIN_DIR" >&2; exit 2; }
    if in_cargo_target "$BIN_DIR/$name"; then
      echo "refused: $BIN_DIR/$name resolves into a cargo target directory: pass a copy" >&2
      exit 2
    fi
  done
}

build_and_copy() { # [--no-build] NAME=DEST...
  local build=1 spec name dest src
  local -a args
  if [ "${1:-}" = --no-build ]; then build=0; shift; fi
  mkdir -p "$HOME/.cache/sirio-wt"
  (
    # errexit is off inside a subshell that is the left side of ||, so every step says so itself.
    exec 9>>"$HOME/.cache/sirio-wt/.cargo.lock" || exit 1
    flock 9 || exit 1
    for spec in "$@"; do
      name=${spec%%=*}
      case "$name" in
        sirio) args=(-p sirio --bin sirio) ;;
        sirioctl) args=(-p sirio_control --bin sirioctl) ;;
        sirio-host) args=(-p sirio_host --bin sirio-host) ;;
        scroll_drag_probe) args=(-p sirio_ui --example scroll_drag_probe) ;;
        *) echo "build_and_copy: no build is known for $name" >&2; exit 1 ;;
      esac
      [ "$build" -eq 0 ] || {
        echo "building $name"
        # fd 9 is closed for cargo: a daemon it starts (sccache's server) must not keep the lock.
        (cd "$ROOT/rust" && CARGO_BUILD_JOBS=4 cargo build --quiet "${args[@]}" 9>&-) || exit 1
      }
    done
    for spec in "$@"; do
      name=${spec%%=*}
      dest=${spec#*=}
      case "$name" in scroll_drag_probe) src="$TARGET_DIR/debug/examples/$name" ;; *) src="$TARGET_DIR/debug/$name" ;; esac
      [ -f "$src" ] && [ -x "$src" ] || { echo "build_and_copy: no $src" >&2; exit 1; }
      mkdir -p "$(dirname -- "$dest")" || exit 1
      cp "$src" "$dest" || exit 1
      echo "copied $name: $src -> $dest"
    done
  )
}
