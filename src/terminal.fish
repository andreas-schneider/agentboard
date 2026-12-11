set -g fish_history $AB_FISH_HISTORY
function __ab_save_directory --on-variable PWD
    printf '%s' "$PWD" > "$AB_TERMINAL_DIR/cwd.tmp"
    and command mv -f -- "$AB_TERMINAL_DIR/cwd.tmp" "$AB_TERMINAL_DIR/cwd"
end
__ab_save_directory
