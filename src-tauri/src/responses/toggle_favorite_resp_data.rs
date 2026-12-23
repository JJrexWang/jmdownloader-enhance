use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ToggleFavoriteRespData {
    pub status: String,
    pub msg: String,
    #[serde(rename = "type")]
    pub toggle_type: ToggleType,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ToggleType {
    #[default]
    Add,
    Remove,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toggle_favorite_add_and_remove() {
        // dummy 数据，只验证 type 字段的 add/remove 两种取值能正确解析
        let add: ToggleFavoriteRespData =
            serde_json::from_str(r#"{"status":"ok","msg":"dummy","type":"add"}"#).unwrap();
        assert_eq!(add.toggle_type, ToggleType::Add);

        let remove: ToggleFavoriteRespData =
            serde_json::from_str(r#"{"status":"ok","msg":"dummy","type":"remove"}"#).unwrap();
        assert_eq!(remove.toggle_type, ToggleType::Remove);
    }
}
