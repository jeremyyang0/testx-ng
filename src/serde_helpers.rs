use serde::{Deserialize, Deserializer};

/// Deserialize `null` as `T::default()` (matching Go's `encoding/json` semantics).
pub fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

pub fn is_false(v: &bool) -> bool {
    !*v
}

pub fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

pub fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

pub fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}
