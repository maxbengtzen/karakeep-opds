#!/bin/sh
# Releases a version: scripts/release.sh patch | minor | major | X.Y.Z
#
# Checks that the working tree is clean and that CHANGELOG.md has something under Unreleased, runs
# the tests, writes the new version to VERSION and to the image tag in README.md, moves Unreleased
# to the version and creates the commit "chore(release): vX.Y.Z" with an annotated tag. Then push
# with `git push --follow-tags`.
set -eu
cd "$(dirname "$0")/.."

fail() {
	echo "release: $*" >&2
	exit 1
}

[ $# -eq 1 ] || fail "usage: scripts/release.sh patch | minor | major | X.Y.Z"
[ -z "$(git status --porcelain)" ] || fail "the working tree is not clean"

current=$(cat VERSION)
IFS=. read -r major minor patch <<EOV
$current
EOV
case "$1" in
patch) next="$major.$minor.$((patch + 1))" ;;
minor) next="$major.$((minor + 1)).0" ;;
major) next="$((major + 1)).0.0" ;;
*)
	echo "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail "unknown version: $1"
	next=$1
	;;
esac
! git rev-parse -q --verify "refs/tags/v$next" >/dev/null || fail "tag v$next already exists"

scripts/changelog.sh check
# The tests run with the new version in VERSION, since the version is compiled into the binary.
# They run in the Dockerfile's test target (fmt, clippy and the tests), with the same Rust as CI.
printf '%s\n' "$next" >VERSION
docker build --target test . || { git checkout -q -- VERSION; fail "the tests failed"; }

# The compose example in the README names the version to run.
image='ghcr\.io/maxbengtzen/karakeep-opds:'
grep -q "$image$current\$" README.md || { git checkout -q -- VERSION; fail "README.md does not name image version $current"; }
sed -i "s|\($image\)$current\$|\1$next|" README.md

scripts/changelog.sh release "$next"
git add VERSION CHANGELOG.md README.md
git commit -q -m "chore(release): v$next"
git tag -a "v$next" -m "chore(release): v$next"
echo "release: v$next created ($current → $next). Push with: git push --follow-tags"
