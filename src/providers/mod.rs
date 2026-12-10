pub mod eporner;
pub mod listing;
pub mod pornhub;
pub mod redtube;
pub mod txxx;
pub mod xhamster;
pub mod xnxx;
pub mod xvideos;
pub mod youporn;

#[cfg(test)]
pub(crate) mod test_support {
    pub fn assert_no_none(value: &serde_json::Value) {
        match value {
            serde_json::Value::String(s) => assert!(s != "None" && !s.is_empty(), "{value}"),
            serde_json::Value::Array(items) => items.iter().for_each(assert_no_none),
            serde_json::Value::Object(map) => map.values().for_each(assert_no_none),
            _ => {}
        }
    }
}
