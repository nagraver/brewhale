_brewhale() { COMPREPLY=( $(compgen -W 'up down status' -- "${COMP_WORDS[COMP_CWORD]}") ); }
complete -F _brewhale brewhale
