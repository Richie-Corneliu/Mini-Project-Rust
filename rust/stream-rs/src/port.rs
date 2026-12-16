//! The Rust port of `src/stream/`.

#![forbid(unsafe_code)]

use std::fmt::Write as _;

use serde_json::Value;

fn is_py_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001C}'..='\u{001F}')
}

/// Mask `user:pass@` in URLs matching `^[a-zA-Z][a-zA-Z0-9+.-]*://([^/@:\s]+):([^/\s]+)@`.
fn redact_str(url: &str) -> String {
    let bytes = url.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return url.to_owned();
    }
    let mut i = 1;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'+' | b'.' | b'-'))
    {
        i += 1;
    }
    if !bytes.get(i..i + 3).is_some_and(|s| s == b"://") {
        return url.to_owned();
    }
    let scheme_end = i + 3;

    // Scan username: `[^/@:\s]+`
    let rest = &url[scheme_end..];
    let mut user_bytes = 0;
    for c in rest.chars() {
        if c == ':' {
            break;
        }
        if c == '/' || c == '@' || is_py_whitespace(c) {
            return url.to_owned();
        }
        user_bytes += c.len_utf8();
    }
    if user_bytes == 0 || !rest.as_bytes().get(user_bytes).is_some_and(|&b| b == b':') {
        return url.to_owned();
    }

    // Scan password + greedy `@`: `([^/\s]+)@`
    let pass_start = scheme_end + user_bytes + 1;
    let mut last_at = None;
    for (rel, c) in url[pass_start..].char_indices() {
        if c == '/' || is_py_whitespace(c) {
            break;
        }
        if c == '@' {
            last_at = Some(pass_start + rel);
        }
    }
    match last_at {
        Some(at_idx) if at_idx > pass_start => {
            let mut out = String::with_capacity(scheme_end + 8 + (url.len() - at_idx - 1));
            out.push_str(&url[..scheme_end]);
            out.push_str("***:***@");
            out.push_str(&url[at_idx + 1..]);
            out
        }
        _ => url.to_owned(),
    }
}

fn format_py_float(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0" } else { "0.0" }.to_owned();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();

    if (-4..16).contains(&exp) {
        let mut out = String::from(sign);
        if exp < 0 {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let int_len = (exp as usize) + 1;
            if digits.len() <= int_len {
                out.push_str(&digits);
                for _ in 0..(int_len - digits.len()) {
                    out.push('0');
                }
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_len]);
                out.push('.');
                out.push_str(&digits[int_len..]);
            }
        }
        out
    } else {
        let mut out = String::from(sign);
        if digits.len() == 1 {
            out.push_str(&digits);
        } else {
            out.push_str(&digits[..1]);
            out.push('.');
            out.push_str(&digits[1..]);
        }
        if exp >= 0 {
            let _ = write!(out, "e+{exp:02}");
        } else {
            let _ = write!(out, "e-{:02}", -exp);
        }
        out
    }
}

fn py_str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                format_py_float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => py_str_repr(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::String(s)) = map.get("$int") {
                    return s.clone();
                }
                if let Some(Value::String(s)) = map.get("$num") {
                    return match s.as_str() {
                        "NaN" => "nan".to_owned(),
                        "Infinity" => "inf".to_owned(),
                        "-Infinity" => "-inf".to_owned(),
                        "-0" => "-0.0".to_owned(),
                        other => other.to_owned(),
                    };
                }
                if let Some(Value::Array(items)) = map.get("$tuple") {
                    if items.is_empty() {
                        return "()".to_owned();
                    }
                    if items.len() == 1 {
                        return format!("({},)", py_repr(&items[0]));
                    }
                    let parts: Vec<String> = items.iter().map(py_repr).collect();
                    return format!("({})", parts.join(", "));
                }
                if let Some(Value::Array(items)) = map.get("$set") {
                    if items.is_empty() {
                        return "set()".to_owned();
                    }
                    let parts: Vec<String> = items.iter().map(py_repr).collect();
                    return format!("{{{}}}", parts.join(", "));
                }
                if let Some(Value::Array(pairs)) = map.get("$dict") {
                    let parts: Vec<String> = pairs
                        .iter()
                        .filter_map(|p| p.as_array())
                        .filter(|p| p.len() == 2)
                        .map(|p| format!("{}: {}", py_repr(&p[0]), py_repr(&p[1])))
                        .collect();
                    return format!("{{{}}}", parts.join(", "));
                }
                if let Some(Value::Array(bytes)) = map.get("$bytes") {
                    let mut out = String::from("b'");
                    for b in bytes.iter().filter_map(Value::as_u64) {
                        let byte = b as u8;
                        match byte {
                            b'\\' => out.push_str("\\\\"),
                            b'\n' => out.push_str("\\n"),
                            b'\r' => out.push_str("\\r"),
                            b'\t' => out.push_str("\\t"),
                            b'\'' => out.push_str("\\'"),
                            0x20..=0x7E => out.push(byte as char),
                            _ => {
                                let _ = write!(out, "\\x{byte:02x}");
                            }
                        }
                    }
                    out.push('\'');
                    return out;
                }
            }
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| format!("{}: {}", py_str_repr(k), py_repr(val)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// Port of `redact_url` (`src/stream/video_streamer.py:17`).
pub fn redact_url(url: serde_json::Value) -> Result<String, String> {
    match url {
        Value::String(s) => Ok(redact_str(&s)),
        other => Ok(py_repr(&other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_rtsp_and_nested_at_credentials() {
        assert_eq!(
            redact_url(json!("rtsp://admin:SecretPass123@10.26.110.126/h264")).unwrap(),
            "rtsp://***:***@10.26.110.126/h264"
        );
        assert_eq!(
            redact_url(json!("rtsp://admin:p@ss:123@10.26.110.126/h264")).unwrap(),
            "rtsp://***:***@10.26.110.126/h264"
        );
        assert_eq!(
            redact_url(json!("rtsp://cam/stream")).unwrap(),
            "rtsp://cam/stream"
        );
    }

    #[test]
    fn preserves_non_redacted_edge_cases() {
        assert_eq!(
            redact_url(json!("rtsp://user@host/stream")).unwrap(),
            "rtsp://user@host/stream"
        );
        assert_eq!(
            redact_url(json!("rtsp://user:@host/stream")).unwrap(),
            "rtsp://user:@host/stream"
        );
        assert_eq!(
            redact_url(json!("rtsp://user:pa ss@host/stream")).unwrap(),
            "rtsp://user:pa ss@host/stream"
        );
        assert_eq!(
            redact_url(json!("1rtsp://user:pass@host/stream")).unwrap(),
            "1rtsp://user:pass@host/stream"
        );
    }

    #[test]
    fn formats_non_string_values_like_python_str() {
        assert_eq!(redact_url(json!(null)).unwrap(), "None");
        assert_eq!(redact_url(json!(true)).unwrap(), "True");
        assert_eq!(redact_url(json!(0)).unwrap(), "0");
        assert_eq!(redact_url(json!(["a", 1])).unwrap(), "['a', 1]");
        assert_eq!(
            redact_url(json!({"n": 9007199254740993i64, "f": 1e21, "t": 0.1, "neg": -7})).unwrap(),
            "{'n': 9007199254740993, 'f': 1e+21, 't': 0.1, 'neg': -7}"
        );
    }
}
