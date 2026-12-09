
_sofi_complete() {
    local i command= config=0 manifest=0 last_option=0 word candidate path prefix
    local -a replies=()
    for ((i = 1; i < COMP_CWORD; i++)); do
        word=${COMP_WORDS[i]}
        if [[ -z $command ]]; then
            case "$word" in
                -*) continue ;;
                gen|generate) command=$word ;;
                *) break ;;
            esac
        elif [[ $word == -* ]]; then
            last_option=$i
            case "$word" in
                --config|--config=*) config=$i ;;
                --manifest|--manifest=*) manifest=$i ;;
            esac
        fi
    done

    _sofi "$@"
    (( manifest || config )) || return 0
    [[ $3 == --config ]] && return 0
    for candidate in "${COMPREPLY[@]}"; do
        case "$candidate" in
            --config|--manifest) continue ;;
            -o|--output|--types|--only|--except|--rename|--strip-prefix|--loader|--layout|--backend|--meta|--serde|--tokens)
                (( config )) && continue ;;
        esac
        if (( last_option != manifest )) || [[ $candidate == -* && $3 != --manifest ]]; then
            replies+=("$candidate")
        fi
    done

    if (( last_option == manifest )) && [[ $2 != -* ]]; then
        # Readline can pass an unfinished quoted or backslash-escaped path.
        prefix=${2#\"}
        prefix=${prefix#\'}
        prefix=${prefix//\\ / }
        for path in "$prefix"*; do
            [[ -e $path || -L $path ]] || continue
            [[ $path == -* ]] && path=./$path
            for ((i = manifest + 1; i < COMP_CWORD; i++)); do
                [[ ${COMP_WORDS[i]} == "$path" ]] && continue 2
            done
            replies+=("$path")
        done
        if (( BASH_VERSINFO[0] >= 4 )); then
            compopt -o filenames
        fi
    fi
    COMPREPLY=("${replies[@]}")
    return 0
}

if (( BASH_VERSINFO[0] > 4 || BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4 )); then
    complete -F _sofi_complete -o nosort -o bashdefault -o default sofi
elif (( BASH_VERSINFO[0] == 3 )); then
    complete -F _sofi_complete -o filenames -o bashdefault -o default sofi
else
    complete -F _sofi_complete -o bashdefault -o default sofi
fi
