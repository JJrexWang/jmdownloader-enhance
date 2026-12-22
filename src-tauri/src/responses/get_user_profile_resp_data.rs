use serde::{Deserialize, Serialize};
use specta::Type;

use super::string_to_i64;

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
// JM 接口会增删字段（2026-12-22 起登录响应不再返回 fname），
// 缺失字段一律用默认值，避免一个无关字段导致整个登录解析失败。
#[serde(rename_all = "camelCase", default)]
pub struct GetUserProfileRespData {
    pub uid: String,
    pub username: String,
    pub email: String,
    pub emailverified: String,
    pub photo: String,
    pub fname: String,
    pub gender: String,
    pub message: Option<String>,
    #[serde(deserialize_with = "string_to_i64")]
    pub coin: i64,
    #[serde(rename = "album_favorites")]
    pub album_favorites: i64,
    pub s: String,
    #[serde(rename = "level_name")]
    pub level_name: String,
    pub level: i64,
    pub next_level_exp: i64,
    pub exp: String,
    pub exp_percent: f64,
    #[serde(rename = "album_favorites_max")]
    pub album_favorites_max: i64,
    #[serde(rename = "ad_free")]
    pub ad_free: bool,
    pub charge: String,
    pub jar: String,
    #[serde(rename = "invitation_qrcode")]
    pub invitation_qrcode: String,
    #[serde(rename = "invitation_url")]
    pub invitation_url: String,
    #[serde(rename = "invited_cnt")]
    pub invited_cnt: String,
}


#[cfg(test)]
mod tests {
    use super::GetUserProfileRespData;

    #[test]
    fn parses_profile_without_fname() {
        // 2026-12-22 登录接口实际返回的字段形状（值已脱敏），不含 fname，
        // 且带 badges / ad_free_before / jwttoken 等结构体未声明的字段。
        let data = r#"{
            "uid": "1", "username": "tester", "email": "t@example.com",
            "emailverified": "yes", "photo": "nopic-Male.gif?v=0",
            "gender": "Male", "message": "Welcome tester!", "coin": 100,
            "album_favorites": 2, "s": "dummy", "level_name": "Lv",
            "level": 1, "nextLevelExp": 200, "exp": "150",
            "expPercent": 75.0, "badges": [], "album_favorites_max": 4500,
            "ad_free": false, "ad_free_before": "0000-00-00 00:00:00",
            "charge": "28/30", "jar": "1/3",
            "invitation_qrcode": "https://example.com/qr",
            "invitation_url": "https://example.com/signup",
            "invited_cnt": "0", "jwttoken": "dummy"
        }"#;
        let profile: GetUserProfileRespData = serde_json::from_str(data).unwrap();
        assert_eq!(profile.username, "tester");
        assert_eq!(profile.fname, "");
        assert_eq!(profile.coin, 100);
    }
}
