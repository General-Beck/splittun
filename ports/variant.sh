# Sourced by both package builders. Never reuse a desktop binary for CLI.
case "$variant" in
    desktop) package=splittun; features=() ;;
    cli) package=splittun-cli; features=(--no-default-features) ;;
    *) echo 'Expected desktop or cli' >&2; exit 2 ;;
esac
