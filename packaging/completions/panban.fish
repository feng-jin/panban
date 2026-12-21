# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_panban_global_optspecs
    string join \n profile= json timeout= h/help V/version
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

complete -c panban -n "__fish_panban_needs_command" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_needs_command" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_needs_command" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_needs_command" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c panban -n "__fish_panban_needs_command" -s V -l version -d 'Print version'
complete -c panban -n "__fish_panban_needs_command" -f -a "list" -d '列出自选股，保持当前显示顺序'
complete -c panban -n "__fish_panban_needs_command" -f -a "quote" -d '查询一只或多只股票的最新行情，也可持续订阅'
complete -c panban -n "__fish_panban_needs_command" -f -a "search" -d '按股票名称或代码搜索 A 股'
complete -c panban -n "__fish_panban_needs_command" -f -a "intraday" -d '获取一只股票的当日分时数据'
complete -c panban -n "__fish_panban_needs_command" -f -a "kline" -d '获取一只股票的日 K 数据，支持复权方式选择'
complete -c panban -n "__fish_panban_needs_command" -f -a "add" -d '添加自选股，重复添加不会产生重复项'
complete -c panban -n "__fish_panban_needs_command" -f -a "remove" -d '移除自选股，移除不存在的股票也会成功返回'
complete -c panban -n "__fish_panban_needs_command" -f -a "move" -d '调整自选股顺序，目标位置从 0 开始'
complete -c panban -n "__fish_panban_needs_command" -f -a "settings" -d '查看或修改 daemon 共享的数据源与刷新周期'
complete -c panban -n "__fish_panban_needs_command" -f -a "health" -d '查看行情连接、最近成功时间和连续失败次数'
complete -c panban -n "__fish_panban_needs_command" -f -a "capabilities" -d '列出 daemon 支持的操作，供脚本和 Agent 发现能力'
complete -c panban -n "__fish_panban_needs_command" -f -a "version" -d '显示应用、IPC 协议和 JSON 输出协议版本'
complete -c panban -n "__fish_panban_needs_command" -f -a "skill" -d '打印供 Agent 读取的 Markdown 使用说明（始终为 Markdown）'
complete -c panban -n "__fish_panban_needs_command" -f -a "migrate" -d '检查或执行当前 profile 的数据库迁移'
complete -c panban -n "__fish_panban_needs_command" -f -a "completions" -d '生成 Shell 自动补全脚本并写入 stdout'
complete -c panban -n "__fish_panban_needs_command" -f -a "manpage" -d '生成 man page 并写入 stdout'
complete -c panban -n "__fish_panban_needs_command" -f -a "daemon" -d '管理本地 daemon 的启动、状态、停止和重启'
complete -c panban -n "__fish_panban_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand list" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand list" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand list" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand list" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand quote" -l max-age-ms -d '接受不超过指定时间的缓存，单位为毫秒' -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l interval-ms -d '持续订阅的期望刷新间隔，单位为毫秒；daemon 会合并多个客户端的请求' -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l source -d '本次请求使用指定数据源，不修改持久化设置' -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand quote" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand quote" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand quote" -l watch -d '持续订阅行情，直到按 Ctrl+C 退出'
complete -c panban -n "__fish_panban_using_subcommand quote" -l jsonl -d '逐行输出完整 JSON 快照，运行错误也使用 JSON；供脚本和 Agent 使用'
complete -c panban -n "__fish_panban_using_subcommand quote" -l fresh -d '忽略缓存，强制请求最新行情'
complete -c panban -n "__fish_panban_using_subcommand quote" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand quote" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand search" -l source -d '本次请求使用指定数据源，不修改持久化设置' -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand search" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand search" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand search" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand search" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand intraday" -l source -d '本次请求使用指定数据源，不修改持久化设置' -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand intraday" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand intraday" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand intraday" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand intraday" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand kline" -l days -d '返回最近 N 根日 K' -r
complete -c panban -n "__fish_panban_using_subcommand kline" -l adjustment -d '复权方式：none 不复权，forward 前复权，backward 后复权' -r -f -a "none\t''
forward\t''
backward\t''"
complete -c panban -n "__fish_panban_using_subcommand kline" -l source -d '本次请求使用指定数据源，不修改持久化设置' -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand kline" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand kline" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand kline" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand kline" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand add" -l name -d '指定显示名称；省略时通过行情源查询' -r
complete -c panban -n "__fish_panban_using_subcommand add" -l source -d '本次请求使用指定数据源，不修改持久化设置' -r -f -a "eastmoney\t''
sina\t''"
complete -c panban -n "__fish_panban_using_subcommand add" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand add" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand add" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand add" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand remove" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand remove" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand remove" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand remove" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand move" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand move" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand move" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand move" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "get" -d '显示当前共享数据源、刷新周期和设置 revision'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "set-source" -d '设置并持久化默认行情数据源'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "set-refresh" -d '设置并持久化行情刷新周期，有效范围为 1–60 秒'
complete -c panban -n "__fish_panban_using_subcommand settings; and not __fish_seen_subcommand_from get set-source set-refresh help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from get" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-source" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from set-refresh" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "get" -d '显示当前共享数据源、刷新周期和设置 revision'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "set-source" -d '设置并持久化默认行情数据源'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "set-refresh" -d '设置并持久化行情刷新周期，有效范围为 1–60 秒'
complete -c panban -n "__fish_panban_using_subcommand settings; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand health" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand health" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand health" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand health" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand capabilities" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand capabilities" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand version" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand version" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand version" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand version" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand skill" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand skill" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand skill" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand skill" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand migrate" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand migrate" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand migrate" -l dry-run -d '在数据库副本上验证迁移，不修改当前数据库'
complete -c panban -n "__fish_panban_using_subcommand migrate" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand migrate" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand completions" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand completions" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand completions" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand completions" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand manpage" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand manpage" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand manpage" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand manpage" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "run" -d '在前台运行 daemon；通常由客户端自动启动，用于诊断'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "start" -d '启动当前 CLI 对应的 daemon，并解除手动停止状态'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "stop" -d '停止 daemon，并阻止客户端自动重新拉起'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "status" -d '显示 daemon 版本、协议、数据库和订阅状态，不自动启动'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "restart" -d '协调停止并重启 daemon，使用当前 CLI 对应的版本'
complete -c panban -n "__fish_panban_using_subcommand daemon; and not __fish_seen_subcommand_from run start stop status restart help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from run" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from start" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from stop" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from status" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l profile -d '使用独立数据目录，也可用 PANBAN_PROFILE；用于隔离 daemon、数据库和 IPC' -r -F
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l timeout -d 'daemon 请求超时时间，单位为秒' -r
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -l json -d '结果以 JSON 写入 stdout，运行错误以 JSON 写入 stderr'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from restart" -s h -l help -d 'Print help'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "run" -d '在前台运行 daemon；通常由客户端自动启动，用于诊断'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "start" -d '启动当前 CLI 对应的 daemon，并解除手动停止状态'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "stop" -d '停止 daemon，并阻止客户端自动重新拉起'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "status" -d '显示 daemon 版本、协议、数据库和订阅状态，不自动启动'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "restart" -d '协调停止并重启 daemon，使用当前 CLI 对应的版本'
complete -c panban -n "__fish_panban_using_subcommand daemon; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "list" -d '列出自选股，保持当前显示顺序'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "quote" -d '查询一只或多只股票的最新行情，也可持续订阅'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "search" -d '按股票名称或代码搜索 A 股'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "intraday" -d '获取一只股票的当日分时数据'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "kline" -d '获取一只股票的日 K 数据，支持复权方式选择'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "add" -d '添加自选股，重复添加不会产生重复项'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "remove" -d '移除自选股，移除不存在的股票也会成功返回'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "move" -d '调整自选股顺序，目标位置从 0 开始'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "settings" -d '查看或修改 daemon 共享的数据源与刷新周期'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "health" -d '查看行情连接、最近成功时间和连续失败次数'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "capabilities" -d '列出 daemon 支持的操作，供脚本和 Agent 发现能力'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "version" -d '显示应用、IPC 协议和 JSON 输出协议版本'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "skill" -d '打印供 Agent 读取的 Markdown 使用说明（始终为 Markdown）'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "migrate" -d '检查或执行当前 profile 的数据库迁移'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "completions" -d '生成 Shell 自动补全脚本并写入 stdout'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "manpage" -d '生成 man page 并写入 stdout'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "daemon" -d '管理本地 daemon 的启动、状态、停止和重启'
complete -c panban -n "__fish_panban_using_subcommand help; and not __fish_seen_subcommand_from list quote search intraday kline add remove move settings health capabilities version skill migrate completions manpage daemon help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "get" -d '显示当前共享数据源、刷新周期和设置 revision'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "set-source" -d '设置并持久化默认行情数据源'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from settings" -f -a "set-refresh" -d '设置并持久化行情刷新周期，有效范围为 1–60 秒'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "run" -d '在前台运行 daemon；通常由客户端自动启动，用于诊断'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "start" -d '启动当前 CLI 对应的 daemon，并解除手动停止状态'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "stop" -d '停止 daemon，并阻止客户端自动重新拉起'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "status" -d '显示 daemon 版本、协议、数据库和订阅状态，不自动启动'
complete -c panban -n "__fish_panban_using_subcommand help; and __fish_seen_subcommand_from daemon" -f -a "restart" -d '协调停止并重启 daemon，使用当前 CLI 对应的版本'
