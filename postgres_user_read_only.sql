CREATE ROLE mustel_ro
  LOGIN
  NOSUPERUSER
  NOCREATEDB
  NOCREATEROLE
  NOREPLICATION
  NOBYPASSRLS
  PASSWORD 'troque-por-uma-senha-forte';

GRANT pg_read_all_data TO mustel_ro;

-- Opcional: reforça transações somente leitura por padrão também fora do Mustel
ALTER ROLE mustel_ro SET default_transaction_read_only = on;
