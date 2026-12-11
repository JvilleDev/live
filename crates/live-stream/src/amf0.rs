//! Minimal AMF0 encoder/decoder (the subset RTMP commands use).

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    String(String),
    Object(Vec<(String, Value)>),
    EcmaArray(Vec<(String, Value)>),
    Null,
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        if let Value::String(s) = self { Some(s) } else { None }
    }
    pub fn as_f64(&self) -> Option<f64> {
        if let Value::Number(n) = self { Some(*n) } else { None }
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(p) | Value::EcmaArray(p) => p.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

pub fn encode(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Number(n) => {
            out.push(0x00);
            out.extend_from_slice(&n.to_be_bytes());
        }
        Value::Bool(b) => {
            out.push(0x01);
            out.push(*b as u8);
        }
        Value::String(s) => {
            out.push(0x02);
            put_str(out, s);
        }
        Value::Object(props) => {
            out.push(0x03);
            for (k, v) in props {
                put_str(out, k);
                encode(out, v);
            }
            out.extend_from_slice(&[0, 0, 9]);
        }
        Value::EcmaArray(props) => {
            out.push(0x08);
            out.extend_from_slice(&(props.len() as u32).to_be_bytes());
            for (k, v) in props {
                put_str(out, k);
                encode(out, v);
            }
            out.extend_from_slice(&[0, 0, 9]);
        }
        Value::Null => out.push(0x05),
    }
}

pub fn encode_all(values: &[Value]) -> Vec<u8> {
    let mut out = vec![];
    for v in values {
        encode(&mut out, v);
    }
    out
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if b.len() < n {
        return None;
    }
    let (h, t) = b.split_at(n);
    *b = t;
    Some(h)
}

fn read_str(b: &mut &[u8]) -> Option<String> {
    let n = u16::from_be_bytes(take(b, 2)?.try_into().ok()?) as usize;
    Some(String::from_utf8_lossy(take(b, n)?).into_owned())
}

fn read_props(b: &mut &[u8]) -> Option<Vec<(String, Value)>> {
    let mut props = vec![];
    loop {
        if b.len() >= 3 && b[..3] == [0, 0, 9] {
            *b = &b[3..];
            return Some(props);
        }
        let k = read_str(b)?;
        props.push((k, decode_one(b)?));
    }
}

pub fn decode_one(b: &mut &[u8]) -> Option<Value> {
    let marker = take(b, 1)?[0];
    Some(match marker {
        0x00 => Value::Number(f64::from_be_bytes(take(b, 8)?.try_into().ok()?)),
        0x01 => Value::Bool(take(b, 1)?[0] != 0),
        0x02 => Value::String(read_str(b)?),
        0x03 => Value::Object(read_props(b)?),
        0x05 | 0x06 => Value::Null,
        0x08 => {
            take(b, 4)?;
            Value::EcmaArray(read_props(b)?)
        }
        _ => return None,
    })
}

pub fn decode_all(mut b: &[u8]) -> Vec<Value> {
    let mut out = vec![];
    while !b.is_empty() {
        match decode_one(&mut b) {
            Some(v) => out.push(v),
            None => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_command() {
        let vals = vec![
            Value::String("connect".into()),
            Value::Number(1.0),
            Value::Object(vec![("app".into(), Value::String("app".into())), ("fpad".into(), Value::Bool(false))]),
            Value::Null,
            Value::EcmaArray(vec![("a".into(), Value::Number(2.5))]),
        ];
        assert_eq!(decode_all(&encode_all(&vals)), vals);
    }

    #[test]
    fn truncated_input_does_not_panic() {
        let enc = encode_all(&[Value::Object(vec![("k".into(), Value::String("value".into()))])]);
        for n in 0..enc.len() {
            let _ = decode_all(&enc[..n]);
        }
    }
}
