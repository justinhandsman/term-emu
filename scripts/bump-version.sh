#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION_FILE="$ROOT_DIR/VERSION"
CARGO_TOML="$ROOT_DIR/Cargo.toml"
INFO_PLIST="$ROOT_DIR/macos/Info.plist"

MODE="micro"
EXPLICIT_VERSION=""
DRY_RUN=0

usage() {
  cat <<EOF
Usage: $(basename "$0") [--micro|--minor|--major|--set X.Y.ZZ] [--dry-run]

Increments TermEmu's version by +0.0.01 by default (hundredths patch:
0.1.7 -> 0.1.71 -> 0.1.72 ... -> 0.1.99 -> 0.2.00 -> 0.2.01) and syncs:
  - VERSION (exact display/release version used by CURRENT_VERSION)
  - Cargo.toml (valid SemVer without leading zeros)
  - Cargo.lock (via cargo metadata --offline)
  - macos/Info.plist (CFBundleShortVersionString + incremented CFBundleVersion)

Options:
  --micro        Increment by +0.0.01 (default)
  --minor        Increment minor (e.g. 0.1.71 -> 0.2.00)
  --major        Increment major (e.g. 0.1.71 -> 1.0.00)
  --set VERSION  Set an explicit version (e.g. 0.1.71 or 0.2.00)
  --dry-run      Print the computed next version without modifying files
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --micro) MODE="micro"; shift ;;
    --minor) MODE="minor"; shift ;;
    --major) MODE="major"; shift ;;
    --set)
      [[ $# -ge 2 ]] || { echo "Missing argument for --set" >&2; exit 1; }
      MODE="set"
      EXPLICIT_VERSION="$2"
      shift 2
      ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 1 ;;
  esac
done

if [[ ! -f "$VERSION_FILE" ]]; then
  echo "VERSION file not found at $VERSION_FILE" >&2
  exit 1
fi

CURRENT="$(tr -d '[:space:]' < "$VERSION_FILE")"
CURRENT="${CURRENT#v}"
CURRENT="${CURRENT#V}"

parse_version() {
  local raw="${1#v}"
  raw="${raw#V}"
  if [[ ! "$raw" =~ ^([0-9]+)\.([0-9]+)(\.([0-9]+))?$ ]]; then
    echo "Invalid version format: '$1' (expected X.Y.ZZ)" >&2
    exit 1
  fi
  PARSED_MAJOR="${BASH_REMATCH[1]}"
  PARSED_MINOR="${BASH_REMATCH[2]}"
  local patch_str="${BASH_REMATCH[4]:-00}"
  if [[ "${#patch_str}" -eq 1 ]]; then
    PARSED_HUNDREDTHS=$((10#$patch_str * 10))
  elif [[ "${#patch_str}" -eq 2 ]]; then
    PARSED_HUNDREDTHS=$((10#$patch_str))
  else
    echo "Patch component must be 1 or 2 digits: '$1'" >&2
    exit 1
  fi
}

parse_version "$CURRENT"
CUR_MAJOR=$PARSED_MAJOR
CUR_MINOR=$PARSED_MINOR
CUR_HUNDREDTHS=$PARSED_HUNDREDTHS

case "$MODE" in
  micro)
    NEXT_MAJOR=$CUR_MAJOR
    NEXT_MINOR=$CUR_MINOR
    NEXT_HUNDREDTHS=$((CUR_HUNDREDTHS + 1))
    if [[ "$NEXT_HUNDREDTHS" -ge 100 ]]; then
      NEXT_MINOR=$((NEXT_MINOR + 1))
      NEXT_HUNDREDTHS=0
    fi
    ;;
  minor)
    NEXT_MAJOR=$CUR_MAJOR
    NEXT_MINOR=$((CUR_MINOR + 1))
    NEXT_HUNDREDTHS=0
    ;;
  major)
    NEXT_MAJOR=$((CUR_MAJOR + 1))
    NEXT_MINOR=0
    NEXT_HUNDREDTHS=0
    ;;
  set)
    parse_version "$EXPLICIT_VERSION"
    NEXT_MAJOR=$PARSED_MAJOR
    NEXT_MINOR=$PARSED_MINOR
    NEXT_HUNDREDTHS=$PARSED_HUNDREDTHS
    ;;
esac

NEXT_VERSION="$(printf '%d.%d.%02d' "$NEXT_MAJOR" "$NEXT_MINOR" "$NEXT_HUNDREDTHS")"
CARGO_SEMVER="$(printf '%d.%d.%d' "$NEXT_MAJOR" "$NEXT_MINOR" "$NEXT_HUNDREDTHS")"

CUR_BUILD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$INFO_PLIST" 2>/dev/null || echo "0")"
if [[ ! "$CUR_BUILD" =~ ^[0-9]+$ ]]; then
  CUR_BUILD=0
fi
NEXT_BUILD=$((CUR_BUILD + 1))

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "Current:  $CURRENT (build $CUR_BUILD)"
  echo "Next:     $NEXT_VERSION (build $NEXT_BUILD)"
  echo "Cargo:    $CARGO_SEMVER"
  exit 0
fi

printf '%s\n' "$NEXT_VERSION" > "$VERSION_FILE"

perl -0777 -i -pe 's/(\[workspace\.package\]\nversion = ")[^"]+(")/${1}'"$CARGO_SEMVER"'${2}/' "$CARGO_TOML"

/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $NEXT_VERSION" "$INFO_PLIST"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $NEXT_BUILD" "$INFO_PLIST"

cargo metadata --manifest-path "$CARGO_TOML" --offline --format-version 1 >/dev/null

echo "Bumped TermEmu version: $CURRENT -> $NEXT_VERSION (Cargo: $CARGO_SEMVER, build: $NEXT_BUILD)"
