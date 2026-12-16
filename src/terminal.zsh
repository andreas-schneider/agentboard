__ab_shared_histfile=${HISTFILE:-$HOME/.zsh_history}
HISTFILE=$AB_TERMINAL_DIR/history
(( SAVEHIST > 0 )) || SAVEHIST=10000
(( HISTSIZE >= SAVEHIST )) || HISTSIZE=$SAVEHIST
unsetopt SHARE_HISTORY INC_APPEND_HISTORY_TIME
setopt INC_APPEND_HISTORY
fc -R "$__ab_shared_histfile" 2>/dev/null
fc -R "$HISTFILE" 2>/dev/null

autoload -Uz add-zsh-hook
__ab_mirror_history() {
    # zshaddhistory receives the complete command, including its final newline.
    if [[ $HISTFILE != $__ab_shared_histfile ]]; then
        print -rn -- "$1" >> "$__ab_shared_histfile"
    fi
    return 0
}
add-zsh-hook zshaddhistory __ab_mirror_history
__ab_save_directory() {
    if [[ $PWD != ${__ab_last_directory-} ]]; then
        printf '%s' "$PWD" > "$AB_TERMINAL_DIR/cwd.tmp" &&
            command mv -f -- "$AB_TERMINAL_DIR/cwd.tmp" "$AB_TERMINAL_DIR/cwd" &&
            typeset -g __ab_last_directory=$PWD
    fi
}
add-zsh-hook precmd __ab_save_directory
add-zsh-hook chpwd __ab_save_directory
