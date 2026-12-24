#!/usr/bin/env bash
# Cria ou atualiza um usuário somente leitura no PostgreSQL 18 (opção 1: `pg_read_all_data` +
# `default_transaction_read_only = on`), autenticando via arquivo `pgpass`.
#
# O `pg_read_all_data` concede `USAGE` em todos os schemas e `SELECT` em tabelas, views,
# materialized views e sequences — inclusive objetos e bancos criados no futuro.
#
# Uso:
#   ./postgres_user_read_only.sh [opções]
#
# Opções:
#   -h, --host <host>       Host do PostgreSQL (opcional se escolher do pgpass ou usar --all)
#   -p, --port <porta>      Porta do PostgreSQL (padrão: 5432 quando -h for informado)
#   -U, --user <usuario>    Usuário admin para conectar (padrão: postgres quando -h for informado)
#   -d, --dbname <banco>    Banco de manutenção para conectar (padrão: postgres)
#       --role <nome>       Nome do role somente leitura (padrão: mustel_ro)
#       --pgpass <caminho>  Caminho explícito do arquivo pgpass
#       --all               Aplica em todas as entradas concretas (host/user != '*') do pgpass
#       --password-stdin    Lê a senha do novo role via stdin (1 linha, sem '\r' final)
#       --generate-password Gera senha forte aleatória (24 chars) e exibe uma vez ao final
#       --sslmode <modo>    Define PGSSLMODE (ex.: require, prefer, disable)
#       --dry-run           Exibe pgpass, alvos, backend e SQL (senha ocultada) sem conectar
#       --help              Exibe esta ajuda
#
# Variáveis úteis:
#   PGPASSFILE / MUSTEL_PGPASS_FILE  Caminho alternativo do pgpass
#   PSQL_IMAGE                       Imagem usada no fallback podman/docker
#                                    (padrão: docker.io/library/postgres:18.6-alpine)
set -euo pipefail

# ---------------------------------------------------------------------------
# Valores padrão
# ---------------------------------------------------------------------------
host=""
port=""
admin_user=""
dbname="postgres"
ro_role="mustel_ro"
pgpass_arg=""
apply_all=0
password_stdin=0
generate_password=0
sslmode=""
dry_run=0

tmp_pgpass=""
cleanup() {
    if [[ -n "$tmp_pgpass" && -e "$tmp_pgpass" ]]; then
        rm -f -- "$tmp_pgpass"
    fi
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# Funções auxiliares
# ---------------------------------------------------------------------------
usage() {
    sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'
}

die() {
    printf 'Erro: %s\n' "$1" >&2
    exit 1
}

require_value() {
    local flag="$1"
    if [[ $# -lt 2 || -z "$2" ]]; then
        die "a opção $flag exige um valor."
    fi
}

validate_role_name() {
    local name="$1"
    if [[ ! "$name" =~ ^[a-zA-Z_][a-zA-Z0-9_-]*$ ]]; then
        die "nome de role inválido: '$name' (use apenas letras, dígitos, '_' ou '-', começando por letra ou '_')."
    fi
}

validate_port() {
    local value="$1"
    if [[ ! "$value" =~ ^[0-9]+$ ]] || (( value < 1 || value > 65535 )); then
        die "porta inválida: '$value'."
    fi
}

resolve_pgpass_file() {
    local candidate=""
    local xdg_cfg="${XDG_CONFIG_HOME:-$HOME/.config}"

    if [[ -n "$pgpass_arg" ]]; then
        if [[ ! -f "$pgpass_arg" || ! -r "$pgpass_arg" ]]; then
            die "arquivo pgpass não encontrado ou sem permissão de leitura: $pgpass_arg"
        fi
        printf '%s\n' "$pgpass_arg"
        return 0
    fi

    for candidate in \
        "${PGPASSFILE:-}" \
        "${MUSTEL_PGPASS_FILE:-}" \
        "$HOME/.pgpass" \
        "$xdg_cfg/postgresql/pgpass.conf"
    do
        if [[ -n "$candidate" && -f "$candidate" && -r "$candidate" ]]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done

    die "nenhum arquivo pgpass legível encontrado (procurei em \$PGPASSFILE, \$MUSTEL_PGPASS_FILE, ~/.pgpass e $xdg_cfg/postgresql/pgpass.conf). Use --pgpass <caminho>."
}

# Copia o pgpass (sem CRLF) para um arquivo temporário 0600 sem tocar no arquivo original.
# Isso evita problemas de permissão no libpq, CRLF vindo do Windows e relabel SELinux (:Z) no
# ~/.pgpass real ao montar em Podman rootless.
prepare_temp_pgpass() {
    local source_file="$1"
    local prev_umask
    prev_umask=$(umask)
    umask 077
    tmp_pgpass=$(mktemp "${TMPDIR:-/tmp}/mustel-pgpass.XXXXXX")
    chmod 600 "$tmp_pgpass"
    tr -d '\r' < "$source_file" > "$tmp_pgpass"
    umask "$prev_umask"
}

detect_backend() {
    if command -v psql >/dev/null 2>&1; then
        printf 'psql\n'
    elif command -v podman >/dev/null 2>&1; then
        printf 'podman\n'
    elif command -v docker >/dev/null 2>&1; then
        printf 'docker\n'
    else
        die "nem 'psql', nem 'podman', nem 'docker' foi encontrado no PATH."
    fi
}

# Analisa apenas os 4 primeiros campos (host:port:database:username) de cada linha do pgpass,
# respeitando escapes `:` e `\`. O 5º campo (senha) nunca é lido em variável nem impresso.
cand_hosts=()
cand_ports=()
cand_dbs=()
cand_users=()

add_candidate() {
    local h="$1" p="$2" d="$3" u="$4"
    local i
    for (( i = 0; i < ${#cand_hosts[@]}; i++ )); do
        if [[ "${cand_hosts[i]}" == "$h" && "${cand_ports[i]}" == "$p" && "${cand_users[i]}" == "$u" ]]; then
            # Prefere 'postgres' quando já existe entrada para o mesmo host:port:user.
            if [[ "${cand_dbs[i]}" != "postgres" && "$d" == "postgres" ]]; then
                cand_dbs[i]="postgres"
            fi
            return 0
        fi
    done
    cand_hosts+=("$h")
    cand_ports+=("$p")
    cand_dbs+=("$d")
    cand_users+=("$u")
}

parse_pgpass_targets() {
    local file="$1"
    local line len i ch next field_idx
    local fields=("" "" "" "")
    local h p d u

    while IFS= read -r line || [[ -n "$line" ]]; do
        line="${line%$'\r'}"
        # Ignora linhas vazias e comentários.
        if [[ -z "$line" || "$line" =~ ^[[:space:]]*# ]]; then
            continue
        fi

        fields=("" "" "" "")
        field_idx=0
        len=${#line}

        for (( i = 0; i < len; i++ )); do
            ch="${line:i:1}"
            if [[ "$ch" == '\' && $(( i + 1 )) -lt len ]]; then
                next="${line:i+1:1}"
                if [[ "$next" == ':' || "$next" == '\' ]]; then
                    fields[field_idx]+="$next"
                    i=$(( i + 1 ))
                    continue
                fi
            fi
            if [[ "$ch" == ':' ]]; then
                field_idx=$(( field_idx + 1 ))
                if (( field_idx >= 4 )); then
                    # Interrompe antes do 5º campo para nunca capturar a senha.
                    break
                fi
                continue
            fi
            fields[field_idx]+="$ch"
        done

        # Precisa ter encontrado ao menos os 4 primeiros campos separados por ':'.
        if (( field_idx < 4 )); then
            continue
        fi

        h="${fields[0]}"
        p="${fields[1]}"
        d="${fields[2]}"
        u="${fields[3]}"

        # Ignora curingas de host ou usuário na enumeração automática.
        if [[ -z "$h" || "$h" == "*" || -z "$u" || "$u" == "*" ]]; then
            continue
        fi
        if [[ -z "$p" || "$p" == "*" ]]; then
            p="5432"
        fi
        if [[ ! "$p" =~ ^[0-9]+$ ]] || (( p < 1 || p > 65535 )); then
            continue
        fi
        if [[ -z "$d" || "$d" == "*" ]]; then
            d="postgres"
        fi

        add_candidate "$h" "$p" "$d" "$u"
    done < "$file"
}

random_hex() {
    LC_ALL=C od -An -N8 -tx1 /dev/urandom | tr -d ' \n'
}

generate_strong_password() {
    local result="" chunk=""
    while (( ${#result} < 24 )); do
        chunk=$(LC_ALL=C dd if=/dev/urandom bs=64 count=1 2>/dev/null | LC_ALL=C tr -dc 'A-Za-z0-9')
        result+="$chunk"
    done
    printf '%s' "${result:0:24}"
}

build_sql() {
    local role="$1"
    local password="$2"
    local body_tag role_tag pass_tag

    while :; do
        body_tag="\$mro_body_$(random_hex)\$"
        role_tag="\$mro_r_$(random_hex)\$"
        pass_tag="\$mro_p_$(random_hex)\$"
        if [[ "$role" != *"$role_tag"* && "$password" != *"$pass_tag"* \
            && "$role" != *"$body_tag"* && "$password" != *"$body_tag"* ]]; then
            break
        fi
    done

    cat <<EOF
DO ${body_tag}
DECLARE
    v_role text := ${role_tag}${role}${role_tag};
    v_pass text := ${pass_tag}${password}${pass_tag};
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = v_role) THEN
        EXECUTE format(
            'CREATE ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
            v_role,
            v_pass
        );
    ELSE
        EXECUTE format(
            'ALTER ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS PASSWORD %L',
            v_role,
            v_pass
        );
    END IF;
    EXECUTE format('GRANT pg_read_all_data TO %I', v_role);
    EXECUTE format('ALTER ROLE %I SET default_transaction_read_only = on', v_role);
END
${body_tag};
EOF
}

run_psql_on_target() {
    local backend="$1"
    local t_host="$2"
    local t_port="$3"
    local t_user="$4"
    local t_db="$5"
    local sql="$6"
    local image="${PSQL_IMAGE:-docker.io/library/postgres:18.6-alpine}"

    if [[ "$backend" == "psql" ]]; then
        if [[ -n "$sslmode" ]]; then
            PGPASSFILE="$tmp_pgpass" PGSSLMODE="$sslmode" \
                psql -w -v ON_ERROR_STOP=1 -h "$t_host" -p "$t_port" -U "$t_user" -d "$t_db" -f - <<< "$sql"
        else
            PGPASSFILE="$tmp_pgpass" \
                psql -w -v ON_ERROR_STOP=1 -h "$t_host" -p "$t_port" -U "$t_user" -d "$t_db" -f - <<< "$sql"
        fi
    else
        local mount_opts="ro"
        if [[ "$backend" == "podman" ]]; then
            mount_opts="ro,Z"
        fi
        local env_args=(-e "PGPASSFILE=/tmp/.pgpass")
        if [[ -n "$sslmode" ]]; then
            env_args+=(-e "PGSSLMODE=$sslmode")
        fi
        "$backend" run --rm -i --network=host \
            -v "$tmp_pgpass:/tmp/.pgpass:$mount_opts" \
            "${env_args[@]}" \
            "$image" \
            psql -w -v ON_ERROR_STOP=1 -h "$t_host" -p "$t_port" -U "$t_user" -d "$t_db" -f - <<< "$sql"
    fi
}

# ---------------------------------------------------------------------------
# Parse de argumentos
# ---------------------------------------------------------------------------
while (( $# > 0 )); do
    case "$1" in
        -h|--host)
            require_value "$1" "${2:-}"
            host="$2"
            shift 2
            ;;
        -p|--port)
            require_value "$1" "${2:-}"
            port="$2"
            shift 2
            ;;
        -U|--user)
            require_value "$1" "${2:-}"
            admin_user="$2"
            shift 2
            ;;
        -d|--dbname)
            require_value "$1" "${2:-}"
            dbname="$2"
            shift 2
            ;;
        --role)
            require_value "$1" "${2:-}"
            ro_role="$2"
            shift 2
            ;;
        --pgpass)
            require_value "$1" "${2:-}"
            pgpass_arg="$2"
            shift 2
            ;;
        --all)
            apply_all=1
            shift
            ;;
        --password-stdin)
            password_stdin=1
            shift
            ;;
        --generate-password)
            generate_password=1
            shift
            ;;
        --sslmode)
            require_value "$1" "${2:-}"
            sslmode="$2"
            shift 2
            ;;
        --dry-run)
            dry_run=1
            shift
            ;;
        --help)
            usage
            exit 0
            ;;
        *)
            die "argumento desconhecido: '$1' (use --help para ver as opções)."
            ;;
    esac
done

# ---------------------------------------------------------------------------
# Validações iniciais
# ---------------------------------------------------------------------------
validate_role_name "$ro_role"

if (( password_stdin && generate_password )); then
    die "use apenas uma das opções: --password-stdin ou --generate-password."
fi

if (( apply_all )) && [[ -n "$host" ]]; then
    die "não combine --all com -h/--host."
fi

pgpass_file=$(resolve_pgpass_file)
backend=$(detect_backend)

# ---------------------------------------------------------------------------
# Seleção dos alvos
# ---------------------------------------------------------------------------
target_hosts=()
target_ports=()
target_users=()
target_dbs=()

if [[ -n "$host" ]]; then
    port="${port:-5432}"
    admin_user="${admin_user:-postgres}"
    validate_port "$port"
    target_hosts+=("$host")
    target_ports+=("$port")
    target_users+=("$admin_user")
    target_dbs+=("$dbname")
else
    parse_pgpass_targets "$pgpass_file"
    if (( ${#cand_hosts[@]} == 0 )); then
        die "nenhuma entrada concreta (host e usuário sem '*') encontrada em $pgpass_file. Informe -h <host> -U <usuario>."
    fi

    if (( apply_all )); then
        for (( i = 0; i < ${#cand_hosts[@]}; i++ )); do
            target_hosts+=("${cand_hosts[i]}")
            target_ports+=("${cand_ports[i]}")
            target_users+=("${cand_users[i]}")
            target_dbs+=("${cand_dbs[i]}")
        done
    elif (( ${#cand_hosts[@]} == 1 )); then
        target_hosts+=("${cand_hosts[0]}")
        target_ports+=("${cand_ports[0]}")
        target_users+=("${cand_users[0]}")
        target_dbs+=("${cand_dbs[0]}")
        printf 'Alvo selecionado automaticamente do pgpass: %s:%s (user=%s, db=%s)\n' \
            "${target_hosts[0]}" "${target_ports[0]}" "${target_users[0]}" "${target_dbs[0]}"
    elif [[ -t 0 ]]; then
        printf 'Entradas encontradas em %s:\n' "$pgpass_file"
        for (( i = 0; i < ${#cand_hosts[@]}; i++ )); do
            printf '  %d) %s:%s (user=%s, db=%s)\n' \
                $(( i + 1 )) "${cand_hosts[i]}" "${cand_ports[i]}" "${cand_users[i]}" "${cand_dbs[i]}"
        done
        printf '  a) Todos os servidores acima\n'
        read -rp 'Escolha o número do alvo (ou "a" para todos): ' choice
        if [[ "$choice" == "a" || "$choice" == "A" ]]; then
            for (( i = 0; i < ${#cand_hosts[@]}; i++ )); do
                target_hosts+=("${cand_hosts[i]}")
                target_ports+=("${cand_ports[i]}")
                target_users+=("${cand_users[i]}")
                target_dbs+=("${cand_dbs[i]}")
            done
        elif [[ "$choice" =~ ^[0-9]+$ ]] && (( choice >= 1 && choice <= ${#cand_hosts[@]} )); then
            idx=$(( choice - 1 ))
            target_hosts+=("${cand_hosts[idx]}")
            target_ports+=("${cand_ports[idx]}")
            target_users+=("${cand_users[idx]}")
            target_dbs+=("${cand_dbs[idx]}")
        else
            die "seleção inválida: '$choice'."
        fi
    else
        die "foram encontradas ${#cand_hosts[@]} entradas em $pgpass_file em modo não interativo. Informe -h <host> ou --all."
    fi
fi

# ---------------------------------------------------------------------------
# Modo dry-run
# ---------------------------------------------------------------------------
if (( dry_run )); then
    printf 'pgpass:  %s\n' "$pgpass_file"
    printf 'backend: %s\n' "$backend"
    printf 'role:    %s\n' "$ro_role"
    if [[ -n "$sslmode" ]]; then
        printf 'sslmode: %s\n' "$sslmode"
    fi
    printf 'alvos:\n'
    for (( i = 0; i < ${#target_hosts[@]}; i++ )); do
        printf '  - %s:%s (user=%s, db=%s)\n' \
            "${target_hosts[i]}" "${target_ports[i]}" "${target_users[i]}" "${target_dbs[i]}"
    done
    printf '\nSQL (senha omitida):\n'
    build_sql "$ro_role" "<redacted>"
    exit 0
fi

# ---------------------------------------------------------------------------
# Senha do novo usuário somente leitura
# ---------------------------------------------------------------------------
ro_password=""
if (( generate_password )); then
    ro_password=$(generate_strong_password)
elif (( password_stdin )); then
    IFS= read -r ro_password || true
    ro_password="${ro_password%$'\r'}"
    if [[ -z "$ro_password" ]]; then
        die "senha vazia recebida via stdin."
    fi
else
    if [[ ! -t 0 ]]; then
        die "stdin não é um TTY. Use --password-stdin ou --generate-password."
    fi
    read -rsp "Digite a senha para o role '$ro_role': " ro_password
    printf '\n'
    if [[ -z "$ro_password" ]]; then
        die "a senha não pode ser vazia."
    fi
    read -rsp "Confirme a senha para o role '$ro_role': " ro_password_confirm
    printf '\n'
    if [[ "$ro_password" != "$ro_password_confirm" ]]; then
        die "as senhas não conferem."
    fi
    unset ro_password_confirm
fi

# ---------------------------------------------------------------------------
# Execução nos alvos
# ---------------------------------------------------------------------------
prepare_temp_pgpass "$pgpass_file"
sql=$(build_sql "$ro_role" "$ro_password")

failures=0
printf 'Usando pgpass: %s (backend: %s)\n' "$pgpass_file" "$backend"
for (( i = 0; i < ${#target_hosts[@]}; i++ )); do
    t_host="${target_hosts[i]}"
    t_port="${target_ports[i]}"
    t_user="${target_users[i]}"
    t_db="${target_dbs[i]}"

    if run_psql_on_target "$backend" "$t_host" "$t_port" "$t_user" "$t_db" "$sql"; then
        printf 'OK   %s:%s (user=%s, db=%s) -> role %s configurado (pg_read_all_data + default_transaction_read_only=on)\n' \
            "$t_host" "$t_port" "$t_user" "$t_db" "$ro_role"
    else
        printf 'FAIL %s:%s (user=%s, db=%s)\n' \
            "$t_host" "$t_port" "$t_user" "$t_db" >&2
        failures=$(( failures + 1 ))
    fi
done

if (( generate_password && failures < ${#target_hosts[@]} )); then
    printf '\nSenha gerada para '\''%s'\'' (salve no keyring do Mustel):\n%s\n' "$ro_role" "$ro_password"
fi

if (( failures > 0 )); then
    printf '\nConcluído com %d falha(s).\n' "$failures" >&2
    exit 1
fi

printf '\nPróximo passo: salve a senha no Mustel e teste o preflight com:\n'
printf '  cargo run -p mustel --bin mustel -- mcp test\n'
