# Load the same user profile as tmux's default login shell.
if [[ -r /etc/profile ]]; then . /etc/profile; fi
for __ab_profile in ~/.bash_profile ~/.bash_login ~/.profile; do
    if [[ -r $__ab_profile ]]; then . "$__ab_profile"; break; fi
done
unset __ab_profile

HISTFILE=$AB_TERMINAL_DIR/history
history -c
history -r "$HISTFILE" 2>/dev/null
shopt -s histappend

__ab_save_terminal() {
    local status=$?
    builtin history -a
    if [[ $PWD != "${__ab_last_directory-}" ]]; then
        if printf '%s' "$PWD" > "$AB_TERMINAL_DIR/cwd.tmp" &&
            command mv -f -- "$AB_TERMINAL_DIR/cwd.tmp" "$AB_TERMINAL_DIR/cwd"; then
            __ab_last_directory=$PWD
        fi
    fi
    return "$status"
}

# DEBUG runs before execution, including for a command that never returns
# to a prompt. Leave a user-installed debugger in control of its own trap.
if [[ -z $(trap -p DEBUG) ]]; then
    trap '__ab_save_terminal || :' DEBUG
fi
PROMPT_COMMAND+=(__ab_save_terminal)
