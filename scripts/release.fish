#!/usr/bin/env fish
# Build, test, audit and validate a Linux release on this computer.
# Usage: fish scripts/release.fish 0.1.0-alpha [--publish]
# Without --publish nothing is tagged or uploaded.
argparse 'publish' 'help' -- $argv
or exit 2

if set -q _flag_help
    echo 'Usage: fish scripts/release.fish VERSION [--publish]'
    echo 'Example: fish scripts/release.fish 0.1.0-alpha'
    echo '         fish scripts/release.fish 0.1.0-alpha --publish'
    exit 0
end

if test (count $argv) -ne 1
    echo 'release: supply exactly one version, without leading v' >&2
    exit 2
end

set -l release_version $argv[1]
if not string match -rq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' -- $release_version
    echo "release: invalid version: $release_version" >&2
    exit 2
end

for tool in git cargo rustc bash strip tar sha256sum
    if not command -sq $tool
        echo "release: missing tool: $tool" >&2
        exit 1
    end
end

set -l script_dir (path resolve (dirname (status filename)))
set -l repo_dir (path resolve "$script_dir/..")
cd "$repo_dir"
or exit 1

if test (git branch --show-current) != unbound-compat
    echo 'release: check out unbound-compat first' >&2
    exit 1
end

set -l dirty (git status --porcelain --untracked-files=no)
if test (count $dirty) -gt 0
    echo 'release: tracked files are modified; commit or restore them before building a release' >&2
    git status --short
    exit 1
end

set -l tag "v$release_version"
set -l commit (git rev-parse HEAD)
set -l remote_repo robzombie91/unbound
set -l origin (git remote get-url origin)
if not string match -rq '(^|[:/])robzombie91/unbound(\.git)?$' -- "$origin"
    echo "release: unexpected origin: $origin" >&2
    exit 1
end

if set -q _flag_publish
    if not command -sq gh
        echo 'release: publishing requires GitHub CLI (gh)' >&2
        exit 1
    end
    gh auth status >/dev/null
    or begin
        echo 'release: gh is not authenticated; run gh auth login' >&2
        exit 1
    end

    set -l remote_head (git ls-remote origin refs/heads/unbound-compat | string split -f1 \t)
    if test -z "$remote_head"; or test "$remote_head" != "$commit"
        echo 'release: local HEAD does not match GitHub unbound-compat; sync before publishing' >&2
        exit 1
    end
    if git rev-parse -q --verify "refs/tags/$tag" >/dev/null
        echo "release: local tag already exists: $tag" >&2
        exit 1
    end
    set -l remote_tag (git ls-remote --tags origin "refs/tags/$tag")
    if test -n "$remote_tag"
        echo "release: remote tag already exists: $tag" >&2
        exit 1
    end
    if gh release view "$tag" --repo "$remote_repo" >/dev/null 2>&1
        echo "release: GitHub Release already exists: $tag" >&2
        exit 1
    end
end

echo "Release source: $commit"
echo 'Running workspace tests...'
cargo test --locked --workspace
or exit 1

echo 'Building optimized release binaries...'
# Remap machine-specific paths in the binaries; the release audit refuses
# packages containing local home or checkout paths. Cargo fingerprints include
# RUSTFLAGS, so this may require one clean release-profile compilation.
set -l cargo_home (path resolve "$HOME/.cargo")
set -l rustup_home (path resolve "$HOME/.rustup")
set -lx RUSTFLAGS (string join ' ' -- \
    "--remap-path-prefix=$repo_dir=/src" \
    "--remap-path-prefix=$cargo_home=/cargo" \
    "--remap-path-prefix=$rustup_home=/rustup" \
    "--remap-path-prefix=$HOME=/build-home")
cargo build --release --locked -p recomp -p gba-launcher
or exit 1

set -lx VERSION $release_version
set -lx BINDIR "$repo_dir/target/release"
set -lx OUTDIR "$repo_dir/dist"
set -lx AUDIT_FORBIDDEN (string join \n -- "$HOME" "$repo_dir")

echo 'Packaging...'
set -l archive (bash scripts/package-linux-release.sh)
or exit 1

echo 'Auditing...'
bash scripts/audit-release.sh "$archive"
or exit 1

echo 'Validating extracted package...'
bash scripts/validate-release.sh "$archive"
or exit 1

echo "Validated release archive: $archive"
if not set -q _flag_publish
    echo 'Local dry run complete. Nothing was tagged, pushed or published.'
    echo "To publish this exact commit, run: fish scripts/release.fish $release_version --publish"
    exit 0
end

# Do not create the tag until all build, audit and validation gates have passed.
echo "Creating and pushing tag $tag..."
git tag -a "$tag" -m "$tag"
or exit 1
git push origin "refs/tags/$tag:refs/tags/$tag"
or begin
    echo 'release: tag push failed; local tag remains for inspection' >&2
    exit 1
end

set -l notes "Linux x86-64 launcher and matching runtime, built locally from commit $commit. No game data included. Requires a C compiler named cc; see INSTALL.md inside the archive."
set -l options --repo "$remote_repo" --verify-tag --title "$tag" --notes "$notes"
if string match -q '*-*' -- "$release_version"
    set -a options --prerelease
end
echo 'Publishing validated archive and checksum...'
gh release create "$tag" "$archive" "$archive.sha256" $options
or begin
    echo "release: tag $tag was pushed, but release publication failed; inspect the tag before retrying" >&2
    exit 1
end
echo "Published $tag"
