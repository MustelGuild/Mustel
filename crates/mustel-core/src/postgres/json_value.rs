//! Conversão de linhas PostgreSQL para [`serde_json::Value`] preservando tipos nativos.
//!
//! Caminho exclusivo do servidor MCP: diferente de [`crate::postgres::value`] (que reproduz o
//! `ToString()` do .NET para paridade de contrato do CSV legado), aqui `NULL` continua `null`,
//! números e booleanos vão como tipos JSON, `numeric` preserva exatidão como string, arrays trazem
//! seus elementos (incluindo `null`) e enums/intervalos/endereços de rede saem legíveis.

use serde_json::{Number, Value};
use tokio_postgres::Row;
use tokio_postgres::types::{FromSql, Kind, Type};

use crate::error::CoreError;

/// Limite de bytes exibidos em hexadecimal para colunas `bytea` (evita explodir o contexto).
pub const MAX_BYTEA_HEX_BYTES: usize = 4096;

/// Época do PostgreSQL (`2000-01-01`) em dias relativos à época Unix (`1970-01-01`).
const PG_EPOCH_DAYS: i64 = 10_957;

/// Segundos entre a época Unix (`1970-01-01`) e a época do PostgreSQL (`2000-01-01`).
const PG_EPOCH_SECS: i64 = PG_EPOCH_DAYS * 86_400;

/// Célula crua decodificada para conversão JSON.
#[derive(Debug)]
struct JsonCell {
    type_: Type,
    bytes: Vec<u8>,
}

impl<'a> FromSql<'a> for JsonCell {
    fn from_sql(
        type_: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self {
            type_: type_.clone(),
            bytes: raw.to_vec(),
        })
    }

    fn accepts(_type_: &Type) -> bool {
        true
    }
}

/// Converte todas as colunas de uma linha do `tokio-postgres` em valores JSON nativos.
pub fn row_to_json(row: &Row) -> Result<Vec<Value>, CoreError> {
    (0..row.len())
        .map(|index| {
            let cell: Option<JsonCell> = row
                .try_get(index)
                .map_err(|error| CoreError::postgres(error.to_string()))?;

            match cell {
                Some(cell) => Ok(decode_value(&cell.type_, &cell.bytes)),
                None => Ok(Value::Null),
            }
        })
        .collect()
}

/// Decodifica os bytes binários de um valor PostgreSQL conforme seu [`Type`].
fn decode_value(type_: &Type, bytes: &[u8]) -> Value {
    match type_.kind() {
        Kind::Domain(inner) => return decode_value(inner, bytes),
        Kind::Array(element) => {
            return decode_array(element, bytes).unwrap_or_else(|| fallback_value(type_, bytes));
        }
        Kind::Enum(_) => {
            return Value::String(String::from_utf8_lossy(bytes).into_owned());
        }
        _ => {}
    }

    match type_.name() {
        "bool" => Value::Bool(bytes.first().copied().unwrap_or_default() != 0),
        "int2" => read_i16(bytes)
            .map(|value| Value::Number(Number::from(value)))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "int4" => read_i32(bytes)
            .map(|value| Value::Number(Number::from(value)))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "int8" => read_i64(bytes)
            .map(|value| Value::Number(Number::from(value)))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "oid" => read_u32(bytes)
            .map(|value| Value::Number(Number::from(value)))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "float4" => read_i32(bytes)
            .map(|bits| decode_float(f64::from(f32::from_bits(bits as u32))))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "float8" => read_i64(bytes)
            .map(|bits| decode_float(f64::from_bits(bits as u64)))
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "numeric" => decode_numeric(bytes)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "text" | "varchar" | "bpchar" | "name" | "unknown" | "xml" | "citext" => {
            Value::String(String::from_utf8_lossy(bytes).into_owned())
        }
        "json" => serde_json::from_slice(bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned())),
        "jsonb" => bytes
            .get(1..)
            .and_then(|payload| serde_json::from_slice(payload).ok())
            .unwrap_or_else(|| {
                let slice = bytes.get(1..).unwrap_or(bytes);
                Value::String(String::from_utf8_lossy(slice).into_owned())
            }),
        "uuid" => decode_uuid(bytes)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "date" => read_i32(bytes)
            .map(format_date)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "time" => read_i64(bytes)
            .map(format_time)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "timestamp" => read_i64(bytes)
            .map(|micros| format_timestamp(micros, false))
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "timestamptz" => read_i64(bytes)
            .map(|micros| format_timestamp(micros, true))
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "bytea" => Value::String(format_bytea(bytes)),
        "inet" | "cidr" => decode_inet(bytes)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "interval" => decode_interval(bytes)
            .map(Value::String)
            .unwrap_or_else(|| fallback_value(type_, bytes)),
        "void" => Value::Null,
        _ => fallback_value(type_, bytes),
    }
}

/// Representação segura quando o tipo não tem decodificador específico ou o buffer é inválido.
fn fallback_value(type_: &Type, bytes: &[u8]) -> Value {
    Value::String(format!("<{}: {} bytes>", type_.name(), bytes.len()))
}

/// Converte `f64` para JSON mantendo `NaN`/`Infinity`/`-Infinity` como string.
fn decode_float(value: f64) -> Value {
    if let Some(number) = Number::from_f64(value) {
        Value::Number(number)
    } else if value.is_nan() {
        Value::String("NaN".to_string())
    } else if value.is_sign_positive() {
        Value::String("Infinity".to_string())
    } else {
        Value::String("-Infinity".to_string())
    }
}

/// Decodifica o formato binário de `numeric` do PostgreSQL em string exata.
///
/// Usa `rust_decimal` quando cabe em 28 dígitos; acima disso (ou para `NaN`/`Infinity`), lê
/// diretamente o cabeçalho binário em base 10.000 para nunca falhar nem perder precisão.
fn decode_numeric(bytes: &[u8]) -> Option<String> {
    if let Ok(decimal) = rust_decimal::Decimal::from_sql(&Type::NUMERIC, bytes) {
        return Some(decimal.to_string());
    }

    if bytes.len() < 8 {
        return None;
    }

    let ndigits = read_i16(&bytes[0..2])?;
    let weight = read_i16(&bytes[2..4])?;
    let sign = read_u16(&bytes[4..6])?;
    let dscale = read_u16(&bytes[6..8])? as usize;

    match sign {
        0xC000 => return Some("NaN".to_string()),
        0xD000 => return Some("Infinity".to_string()),
        0xF000 => return Some("-Infinity".to_string()),
        0x0000 | 0x4000 => {}
        _ => return None,
    }

    if ndigits < 0 {
        return None;
    }
    let count = ndigits as usize;
    if bytes.len() < 8 + count * 2 {
        return None;
    }

    let mut groups = Vec::with_capacity(count);
    for idx in 0..count {
        let start = 8 + idx * 2;
        groups.push(read_u16(&bytes[start..start + 2])?);
    }

    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }

    if weight < 0 {
        out.push('0');
    } else {
        let int_groups = weight as usize + 1;
        for idx in 0..int_groups {
            let group = groups.get(idx).copied().unwrap_or(0);
            if idx == 0 {
                out.push_str(&group.to_string());
            } else {
                out.push_str(&format!("{group:04}"));
            }
        }
    }

    if dscale > 0 {
        out.push('.');
        let mut frac = String::new();
        if weight < -1 {
            let zero_groups = (-weight - 1) as usize;
            for _ in 0..zero_groups {
                frac.push_str("0000");
                if frac.len() >= dscale {
                    break;
                }
            }
        }
        let first_frac_idx = if weight < 0 { 0 } else { weight as usize + 1 };
        for group in groups.iter().skip(first_frac_idx) {
            if frac.len() >= dscale {
                break;
            }
            frac.push_str(&format!("{group:04}"));
        }
        while frac.len() < dscale {
            frac.push('0');
        }
        frac.truncate(dscale);
        out.push_str(&frac);
    }

    Some(out)
}

/// Decodifica um array binário do PostgreSQL (1D ou multidimensional) preservando `null`.
fn decode_array(element: &Type, bytes: &[u8]) -> Option<Value> {
    if bytes.len() < 12 {
        return None;
    }
    let ndim = read_i32(&bytes[0..4])?;
    // bytes[4..8] = has_null, bytes[8..12] = element oid
    if ndim < 0 {
        return None;
    }
    if ndim == 0 {
        return Some(Value::Array(Vec::new()));
    }
    let dims_count = ndim as usize;
    let header_len = 12 + dims_count * 8;
    if bytes.len() < header_len {
        return None;
    }

    let mut dims = Vec::with_capacity(dims_count);
    for idx in 0..dims_count {
        let start = 12 + idx * 8;
        let len = read_i32(&bytes[start..start + 4])?;
        if len < 0 {
            return None;
        }
        dims.push(len as usize);
    }

    let mut cursor = header_len;
    decode_array_dim(element, bytes, &dims, &mut cursor)
}

/// Lê recursivamente uma dimensão de um array binário do PostgreSQL.
fn decode_array_dim(
    element: &Type,
    bytes: &[u8],
    dims: &[usize],
    cursor: &mut usize,
) -> Option<Value> {
    let (&len, rest) = dims.split_first()?;
    let mut items = Vec::with_capacity(len);

    if rest.is_empty() {
        for _ in 0..len {
            let end = cursor.checked_add(4)?;
            let elem_len = read_i32(bytes.get(*cursor..end)?)?;
            *cursor = end;
            if elem_len == -1 {
                items.push(Value::Null);
            } else if elem_len < 0 {
                return None;
            } else {
                let data_end = cursor.checked_add(elem_len as usize)?;
                let slice = bytes.get(*cursor..data_end)?;
                *cursor = data_end;
                items.push(decode_value(element, slice));
            }
        }
    } else {
        for _ in 0..len {
            items.push(decode_array_dim(element, bytes, rest, cursor)?);
        }
    }

    Some(Value::Array(items))
}

/// Formata `uuid` (16 bytes) na forma canônica `8-4-4-4-12`.
fn decode_uuid(bytes: &[u8]) -> Option<String> {
    if bytes.len() != 16 {
        return None;
    }
    let hex = to_hex(bytes);
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// Formata `date` do PostgreSQL (dias desde `2000-01-01`) em ISO-8601 (`YYYY-MM-DD`).
fn format_date(pg_days: i32) -> String {
    if pg_days == i32::MIN {
        return "-infinity".to_string();
    }
    if pg_days == i32::MAX {
        return "infinity".to_string();
    }
    let (year, month, day) = civil_from_days(i64::from(pg_days) + PG_EPOCH_DAYS);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Formata `time` do PostgreSQL (microssegundos desde `00:00:00`).
fn format_time(micros: i64) -> String {
    let total_secs = micros.div_euclid(1_000_000);
    let rem_micros = micros.rem_euclid(1_000_000);
    let hour = total_secs / 3600;
    let minute = (total_secs % 3600) / 60;
    let second = total_secs % 60;
    if rem_micros == 0 {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        let trimmed = trim_fraction(rem_micros);
        format!("{hour:02}:{minute:02}:{second:02}.{trimmed}")
    }
}

/// Formata `timestamp`/`timestamptz` (microssegundos desde `2000-01-01`) em ISO-8601.
fn format_timestamp(pg_micros: i64, utc: bool) -> String {
    if pg_micros == i64::MIN {
        return "-infinity".to_string();
    }
    if pg_micros == i64::MAX {
        return "infinity".to_string();
    }
    let unix_micros = i128::from(pg_micros) + i128::from(PG_EPOCH_SECS) * 1_000_000;
    let total_secs = unix_micros.div_euclid(1_000_000) as i64;
    let rem_micros = unix_micros.rem_euclid(1_000_000) as i64;
    let days = total_secs.div_euclid(86_400);
    let day_secs = total_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;
    let second = day_secs % 60;
    let suffix = if utc { "Z" } else { "" };

    if rem_micros == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{suffix}")
    } else {
        let trimmed = trim_fraction(rem_micros);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{trimmed}{suffix}")
    }
}

/// Remove zeros à direita da fração de microssegundos (6 dígitos).
fn trim_fraction(micros: i64) -> String {
    let text = format!("{micros:06}");
    text.trim_end_matches('0').to_string()
}

/// Converte dias desde `1970-01-01` para `(ano, mês, dia)` pelo algoritmo de Howard Hinnant.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

/// Formata `bytea` como `\x...`, truncando acima de [`MAX_BYTEA_HEX_BYTES`].
fn format_bytea(bytes: &[u8]) -> String {
    if bytes.len() <= MAX_BYTEA_HEX_BYTES {
        format!("\\x{}", to_hex(bytes))
    } else {
        format!(
            "\\x{}... (truncated, {} bytes total)",
            to_hex(&bytes[..MAX_BYTEA_HEX_BYTES]),
            bytes.len()
        )
    }
}

/// Decodifica `inet`/`cidr` binários do PostgreSQL (`family`, `bits`, `is_cidr`, `len`, addr).
fn decode_inet(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 4 {
        return None;
    }
    let family = bytes[0];
    let bits = bytes[1];
    let is_cidr = bytes[2] != 0;
    let addr_len = bytes[3] as usize;
    let addr = bytes.get(4..4 + addr_len)?;

    let ip = match (family, addr_len) {
        (2, 4) => {
            let octets: [u8; 4] = addr.try_into().ok()?;
            std::net::Ipv4Addr::from(octets).to_string()
        }
        (3, 16) => {
            let octets: [u8; 16] = addr.try_into().ok()?;
            std::net::Ipv6Addr::from(octets).to_string()
        }
        _ => return None,
    };

    let full_bits = if family == 2 { 32 } else { 128 };
    if is_cidr || bits != full_bits {
        Some(format!("{ip}/{bits}"))
    } else {
        Some(ip)
    }
}

/// Decodifica `interval` binário (8 bytes micros + 4 bytes dias + 4 bytes meses).
fn decode_interval(bytes: &[u8]) -> Option<String> {
    if bytes.len() != 16 {
        return None;
    }
    let micros = read_i64(&bytes[0..8])?;
    let days = read_i32(&bytes[8..12])?;
    let months = read_i32(&bytes[12..16])?;

    let mut parts = Vec::new();
    let years = months / 12;
    let rem_months = months % 12;
    if years != 0 {
        parts.push(format!(
            "{years} {}",
            if years.abs() == 1 { "year" } else { "years" }
        ));
    }
    if rem_months != 0 {
        parts.push(format!(
            "{rem_months} {}",
            if rem_months.abs() == 1 { "mon" } else { "mons" }
        ));
    }
    if days != 0 {
        parts.push(format!(
            "{days} {}",
            if days.abs() == 1 { "day" } else { "days" }
        ));
    }
    if micros != 0 || parts.is_empty() {
        let sign = if micros < 0 { "-" } else { "" };
        let abs = micros.unsigned_abs();
        let total_secs = abs / 1_000_000;
        let rem_micros = (abs % 1_000_000) as i64;
        let hour = total_secs / 3600;
        let minute = (total_secs % 3600) / 60;
        let second = total_secs % 60;
        if rem_micros == 0 {
            parts.push(format!("{sign}{hour:02}:{minute:02}:{second:02}"));
        } else {
            parts.push(format!(
                "{sign}{hour:02}:{minute:02}:{second:02}.{}",
                trim_fraction(rem_micros)
            ));
        }
    }

    Some(parts.join(" "))
}

/// Converte bytes para hexadecimal minúsculo.
fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn read_i16(bytes: &[u8]) -> Option<i16> {
    bytes.try_into().ok().map(i16::from_be_bytes)
}

fn read_u16(bytes: &[u8]) -> Option<u16> {
    bytes.try_into().ok().map(u16::from_be_bytes)
}

fn read_i32(bytes: &[u8]) -> Option<i32> {
    bytes.try_into().ok().map(i32::from_be_bytes)
}

fn read_u32(bytes: &[u8]) -> Option<u32> {
    bytes.try_into().ok().map(u32::from_be_bytes)
}

fn read_i64(bytes: &[u8]) -> Option<i64> {
    bytes.try_into().ok().map(i64::from_be_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_scalars_json_and_special_floats() {
        assert_eq!(decode_value(&Type::BOOL, &[1]), json!(true));
        assert_eq!(decode_value(&Type::BOOL, &[0]), json!(false));
        assert_eq!(decode_value(&Type::INT2, &7i16.to_be_bytes()), json!(7));
        assert_eq!(decode_value(&Type::INT4, &42i32.to_be_bytes()), json!(42));
        assert_eq!(
            decode_value(&Type::INT8, &9_000_000_000i64.to_be_bytes()),
            json!(9_000_000_000i64)
        );
        assert_eq!(
            decode_value(&Type::FLOAT8, &f64::NAN.to_bits().to_be_bytes()),
            json!("NaN")
        );
        assert_eq!(
            decode_value(&Type::FLOAT8, &f64::INFINITY.to_bits().to_be_bytes()),
            json!("Infinity")
        );
        assert_eq!(
            decode_value(&Type::FLOAT8, &f64::NEG_INFINITY.to_bits().to_be_bytes()),
            json!("-Infinity")
        );
        assert_eq!(decode_value(&Type::JSON, br#"{"a":1}"#), json!({"a": 1}));
        let mut jsonb = vec![1u8];
        jsonb.extend_from_slice(br#"[1,2]"#);
        assert_eq!(decode_value(&Type::JSONB, &jsonb), json!([1, 2]));
        assert_eq!(decode_value(&Type::VOID, &[]), Value::Null);
    }

    #[test]
    fn decodes_numeric_including_high_precision_and_specials() {
        // 123456789012345678901234567890.1234 (34 dígitos — excede rust_decimal).
        let mut buf = Vec::new();
        buf.extend_from_slice(&9i16.to_be_bytes()); // ndigits
        buf.extend_from_slice(&7i16.to_be_bytes()); // weight (8 grupos inteiros)
        buf.extend_from_slice(&0x4000u16.to_be_bytes()); // negativo
        buf.extend_from_slice(&4u16.to_be_bytes()); // dscale
        for group in [12u16, 3456, 7890, 1234, 5678, 9012, 3456, 7890, 1234] {
            buf.extend_from_slice(&group.to_be_bytes());
        }
        assert_eq!(
            decode_value(&Type::NUMERIC, &buf),
            json!("-123456789012345678901234567890.1234")
        );

        let mut nan = Vec::new();
        nan.extend_from_slice(&0i16.to_be_bytes());
        nan.extend_from_slice(&0i16.to_be_bytes());
        nan.extend_from_slice(&0xC000u16.to_be_bytes());
        nan.extend_from_slice(&0u16.to_be_bytes());
        assert_eq!(decode_value(&Type::NUMERIC, &nan), json!("NaN"));
    }

    #[test]
    fn decodes_dates_times_timestamps_and_intervals() {
        // 2000-01-01 = dia 0 no PG.
        assert_eq!(format_date(0), "2000-01-01");
        assert_eq!(format_date(-1), "1999-12-31");
        assert_eq!(format_date(i32::MAX), "infinity");
        assert_eq!(format_time(3_661_500_000), "01:01:01.5");
        assert_eq!(format_timestamp(0, true), "2000-01-01T00:00:00Z");
        assert_eq!(format_timestamp(500_000, false), "2000-01-01T00:00:00.5");

        let mut interval = Vec::new();
        interval.extend_from_slice(&3_600_000_000i64.to_be_bytes()); // 1h
        interval.extend_from_slice(&2i32.to_be_bytes()); // 2 days
        interval.extend_from_slice(&13i32.to_be_bytes()); // 1 year 1 mon
        assert_eq!(
            decode_value(&Type::INTERVAL, &interval),
            json!("1 year 1 mon 2 days 01:00:00")
        );
    }

    #[test]
    fn decodes_uuid_inet_cidr_and_truncates_large_bytea() {
        let uuid = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ];
        assert_eq!(
            decode_value(&Type::UUID, &uuid),
            json!("01020304-0506-0708-090a-0b0c0d0e0f10")
        );

        let inet_v4 = [2u8, 32, 0, 4, 127, 0, 0, 1];
        assert_eq!(decode_value(&Type::INET, &inet_v4), json!("127.0.0.1"));
        let cidr_v4 = [2u8, 24, 1, 4, 10, 0, 0, 0];
        assert_eq!(decode_value(&Type::CIDR, &cidr_v4), json!("10.0.0.0/24"));

        let small = [0xde, 0xad, 0xbe, 0xef];
        assert_eq!(decode_value(&Type::BYTEA, &small), json!("\\xdeadbeef"));

        let large = vec![0xabu8; MAX_BYTEA_HEX_BYTES + 10];
        let text = decode_value(&Type::BYTEA, &large)
            .as_str()
            .expect("string")
            .to_string();
        assert!(text.starts_with("\\xabab"), "{text}");
        assert!(text.contains("truncated, 4106 bytes total"), "{text}");
    }

    #[test]
    fn decodes_arrays_enums_and_unknown_types() {
        // Array vazio (`ndim = 0`).
        let mut empty = Vec::new();
        empty.extend_from_slice(&0i32.to_be_bytes());
        empty.extend_from_slice(&0i32.to_be_bytes());
        empty.extend_from_slice(&Type::INT4.oid().to_be_bytes());
        assert_eq!(decode_value(&Type::INT4_ARRAY, &empty), json!([]));

        // Array 1D com `[10, NULL, 30]`.
        let mut arr = Vec::new();
        arr.extend_from_slice(&1i32.to_be_bytes()); // ndim
        arr.extend_from_slice(&1i32.to_be_bytes()); // has_null
        arr.extend_from_slice(&Type::INT4.oid().to_be_bytes());
        arr.extend_from_slice(&3i32.to_be_bytes()); // len
        arr.extend_from_slice(&1i32.to_be_bytes()); // lower bound
        arr.extend_from_slice(&4i32.to_be_bytes());
        arr.extend_from_slice(&10i32.to_be_bytes());
        arr.extend_from_slice(&(-1i32).to_be_bytes());
        arr.extend_from_slice(&4i32.to_be_bytes());
        arr.extend_from_slice(&30i32.to_be_bytes());
        assert_eq!(decode_value(&Type::INT4_ARRAY, &arr), json!([10, null, 30]));

        let enum_type = Type::new(
            "order_status".to_string(),
            999_001,
            Kind::Enum(vec!["open".to_string(), "closed".to_string()]),
            "public".to_string(),
        );
        assert_eq!(decode_value(&enum_type, b"open"), json!("open"));

        let custom = Type::new(
            "geometry".to_string(),
            999_002,
            Kind::Simple,
            "public".to_string(),
        );
        assert_eq!(
            decode_value(&custom, &[1, 2, 3]),
            json!("<geometry: 3 bytes>")
        );
    }
}
