#!/usr/bin/env bash
# Exercise the opt-in Make recipe without building or downloading either project.
set -euo pipefail

sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
repo="$sandbox/simulator"
git init --quiet "$repo"
git -C "$repo" -c user.name=fixture -c user.email=fixture@example.invalid \
    -c commit.gpgSign=false commit --quiet --allow-empty -m fixture
revision=$(git -C "$repo" rev-parse HEAD)
export CARGO_TARGET_DIR="$sandbox/custom target"

cat >"$sandbox/cargo" <<'STUB'
#!/usr/bin/env bash
set -eu
case "$1" in
    build)
        echo '{"reason":"compiler-artifact","target":{"name":"other"},"executable":"/other"}'
        if [[ $mode != missing ]]; then
            printf '{"reason":"compiler-artifact","target":{"name":"vk","kind":["bin"]},"executable":"%s/debug/vk"}\n' "$CARGO_TARGET_DIR"
        fi
        if [[ $mode == failed ]]; then exit 1; fi
        ;;
    run)
        printf '%s\n' "${!#}" >"$record"
        ;;
    *) exit 2 ;;
esac
STUB
chmod +x "$sandbox/cargo"
export record="$sandbox/observed"
export mode=success
run_fixture() {
    make --no-print-directory test-rentaneko CARGO="$sandbox/cargo" \
        RENTANEKO_DIR="$repo" RENTANEKO_REV="$revision"
}
run_fixture
if [[ $(cat "$record") != "$CARGO_TARGET_DIR/debug/vk" ]]; then
    echo 'Rentaneko received a stale or guessed executable path' >&2
    exit 1
fi
rm "$record"
for mode in missing failed; do
    if run_fixture || [[ -e $record ]]; then
        echo "Simulator must not run when build is $mode" >&2
        exit 1
    fi
done
