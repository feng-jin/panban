# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_panban_global_optspecs
    string join \n profile= json timeout= source= h/help V/version
end

function __fish_panban_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_panban_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_panban_using_subcommand
    set -l cmd (__fish_panban_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c panban -n "__fish_panban_needs_command" -l profile -r -F
complete -c panban -n "__fish_panban_needs_command" -l timeout -r
complete -c panban -n "__fish_panban_needs_command" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_needs_command" -l json
complete -c panban -n "__fish_panban_needs_command" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_needs_command" -s V -l version -d 'Print version'
complete -c panban -n "__fish_panban_needs_command" -f -a "list"
complete -c panban -n "__fish_panban_needs_command" -f -a "quote"
complete -c panban -n "__fish_panban_needs_command" -f -a "search"
complete -c panban -n "__fish_panban_needs_command" -f -a "intraday"
complete -c panban -n "__fish_panban_needs_command" -f -a "kline"
complete -c panban -n "__fish_panban_needs_command" -f -a "add"
complete -c panban -n "__fish_panban_needs_command" -f -a "remove"
complete -c panban -n "__fish_panban_needs_command" -f -a "move"
complete -c panban -n "__fish_panban_needs_command" -f -a "settings"
complete -c panban -n "__fish_panban_needs_command" -f -a "health"
complete -c panban -n "__fish_panban_needs_command" -f -a "capabilities"
complete -c panban -n "__fish_panban_needs_command" -f -a "version"
complete -c panban -n "__fish_panban_needs_command" -f -a "migrate"
complete -c panban -n "__fish_panban_needs_command" -f -a "completions"
complete -c panban -n "__fish_panban_needs_command" -f -a "manpage"
complete -c panban -n "__fish_panban_needs_command" -f -a "daemon"
complete -c panban -n "__fish_panban_needs_command" -f -a "tui"
complete -c panban -n "__fish_panban_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand list" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand list" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand list" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand list" -l json
complete -c panban -n "__fish_panban_using_subcommand list" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand quote" -l max-age-ms -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l interval-ms -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand quote" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand quote" -l watch
complete -c panban -n "__fish_panban_using_subcommand quote" -l jsonl
complete -c panban -n "__fish_panban_using_subcommand quote" -l fresh
complete -c panban -n "__fish_panban_using_subcommand quote" -l json
complete -c panban -n "__fish_panban_using_subcommand quote" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand search" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand search" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand search" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand search" -l json
complete -c panban -n "__fish_panban_using_subcommand search" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand intraday" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand intraday" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand intraday" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand intraday" -l json
complete -c panban -n "__fish_panban_using_subcommand intraday" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand kline" -l days -r
complete -c panban -n "__fish_panban_using_subcommand kline" -l adjustment -r -f -a "none\t''
forward\t''
backward\t''"
complete -c panban -n "__fish_panban_using_subcommand kline" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand kline" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand kline" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand kline" -l json
complete -c panban -n "__fish_panban_using_subcommand kline" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand add" -l name -r
complete -c panban -n "__fish_panban_using_subcommand add" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand add" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand add" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand add" -l yes
complete -c panban -n "__fish_panban_using_subcommand add" -l json
complete -c panban -n "__fish_panban_using_subcommand add" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand remove" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand remove" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand remove" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand remove" -l yes
complete -c panban -n "__fish_panban_using_subcommand remove" -l json
complete -c panban -n "__fish_panban_using_subcommand remove" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand move" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand move" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand move" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand move" -l json
complete -c panban -n "__fish_panban_using_subcommand move" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l json
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "get"
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "set-source"
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "set-refresh"
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l json
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l json
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l json
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "get"
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "set-source"
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "set-refresh"
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand health" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand health" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand health" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand health" -l json
complete -c panban -n "__fish_panban_using_subcommand health" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l json
complete -c panban -n "__fish_panban_using_subcommand capabilities" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand version" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand version" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand version" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand version" -l json
complete -c panban -n "__fish_panban_using_subcommand version" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand migrate" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand migrate" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand migrate" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand migrate" -l dry-run
complete -c panban -n "__fish_panban_using_subcommand migrate" -l json
complete -c panban -n "__fish_panban_using_subcommand migrate" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand completions" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand completions" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand completions" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand completions" -l json
complete -c panban -n "__fish_panban_using_subcommand completions" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand manpage" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand manpage" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand manpage" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand manpage" -l json
complete -c panban -n "__fish_panban_using_subcommand manpage" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "run"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "start"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "stop"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "status"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "restart"
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l json
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "run"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "start"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "stop"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "status"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "restart"
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand tui" -l profile -r -F
complete -c panban -n "__fish_panban_using_subcommand tui" -l timeout -r
complete -c panban -n "__fish_panban_using_subcommand tui" -l source -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand tui" -l json
complete -c panban -n "__fish_panban_using_subcommand tui" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "list"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "quote"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "search"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "intraday"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "kline"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "add"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "remove"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "move"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "settings"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "health"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "capabilities"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "version"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "migrate"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "completions"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "manpage"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "daemon"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "tui"
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version migrate completions manpage daemon tui help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "get"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "set-source"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "set-refresh"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "run"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "start"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "stop"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "status"
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "restart"
