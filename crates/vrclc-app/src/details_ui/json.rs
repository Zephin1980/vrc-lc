//! The JSON tab: VRChat's answers as a foldable tree.

use super::*;

/// What the JSON tab shows unfolded at first: the top level and, for players, both the user
/// record and the profile page under it.
pub(super) fn json_open_default() -> HashSet<String> {
    HashSet::from([String::new(), "/user".into(), "/profile".into()])
}

pub(super) fn json_rows(json: Option<&serde_json::Value>) -> Vec<JsonRow> {
    let Some(json) = json else { return vec![JsonRow { value: "Loading…".into(), kind: 2, ..Default::default() }] };
    let open = with_d(|d| d.json_open.clone());
    let mut out = Vec::new();
    flatten(json, None, String::new(), 0, &open, false, &mut out);
    out
}

pub(super) fn flatten(v: &serde_json::Value, key: Option<&str>, path: String, depth: i32, open: &HashSet<String>, comma: bool, out: &mut Vec<JsonRow>) {
    use serde_json::Value;
    let key_s: SharedString = key.unwrap_or("").into();
    let row = |value: String, kind: i32, foldable: bool| JsonRow { depth, key: key_s.clone(), value: value.into(), kind, foldable, path: path.as_str().into(), comma };
    match v {
        Value::String(s) => {
            let mut t = serde_json::to_string(s).unwrap_or_default();
            if t.len() > 400 {
                t.truncate(400);
                t.push('…');
            }
            out.push(row(t, 0, false));
        }
        Value::Number(n) => out.push(row(n.to_string(), 1, false)),
        Value::Bool(b) => out.push(row(b.to_string(), 2, false)),
        Value::Null => out.push(row("null".into(), 2, false)),
        Value::Array(a) => {
            if !open.contains(&path) {
                out.push(row(if a.is_empty() { "[]".into() } else { "[…]".into() }, if a.is_empty() { 2 } else { 5 }, !a.is_empty()));
                return;
            }
            out.push(row("[".into(), 3, true));
            for (i, item) in a.iter().enumerate() {
                flatten(item, None, format!("{path}/{i}"), depth + 1, open, i + 1 < a.len(), out);
            }
            out.push(JsonRow { depth, value: "]".into(), kind: 4, comma, ..Default::default() });
        }
        Value::Object(o) => {
            if !open.contains(&path) {
                out.push(row(if o.is_empty() { "{}".into() } else { "{…}".into() }, if o.is_empty() { 2 } else { 5 }, !o.is_empty()));
                return;
            }
            out.push(row("{".into(), 3, true));
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            for (i, k) in keys.iter().enumerate() {
                flatten(&o[*k], Some(k), format!("{path}/{k}"), depth + 1, open, i + 1 < keys.len(), out);
            }
            out.push(JsonRow { depth, value: "}".into(), kind: 4, comma, ..Default::default() });
        }
    }
}
