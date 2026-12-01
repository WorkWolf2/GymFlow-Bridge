use serde::{Deserialize, Serialize};

#[allow(non_camel_case_types)]
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum OutgoingVpsMessage {
    REGISTER {
        #[serde(rename = "apiKey")]
        api_key: String,
        #[serde(rename = "gymId")]
        gym_id: String,
        #[serde(rename = "deviceId")]
        device_id: String,
    },
    SCAN {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "tagUid")]
        tag_uid: String,
        #[serde(rename = "deviceId")]
        device_id: String,
        #[serde(rename = "deviceIp")]
        device_ip: String,
    },
    COMMAND_RESULT {
        #[serde(rename = "commandId")]
        command_id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    SYNC_CARDS {
        #[serde(rename = "gymId")]
        gym_id: String,
    },
    PING,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedCard {
    #[serde(rename = "tagUid")]
    pub tag_uid: String,
    #[serde(rename = "memberId", alias = "userId")]
    pub member_id: String,
    #[serde(rename = "memberName", alias = "userFullName")]
    pub member_name: String,
    #[serde(rename = "memberPhotoUrl")]
    pub member_photo_url: Option<String>,
    #[serde(rename = "subscriptionExpires")]
    pub subscription_expires: Option<String>,
    #[serde(rename = "accessAllowed", default = "default_access_allowed")]
    pub access_allowed: bool,
}

fn default_access_allowed() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanResultData {
    #[serde(default)]
    pub granted: bool,
    pub command: Option<String>,
    pub message: Option<String>,
    #[serde(rename = "relaySeconds")]
    pub relay_seconds: Option<u8>,
    #[serde(rename = "memberId", alias = "userId")]
    pub member_id: Option<String>,
    #[serde(rename = "memberName", alias = "userFullName")]
    pub member_name: Option<String>,
    #[serde(rename = "memberPhotoUrl")]
    pub member_photo_url: Option<String>,
    #[serde(rename = "subscriptionExpires")]
    pub subscription_expires: Option<String>,
}

#[allow(non_camel_case_types)]
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum IncomingVpsMessage {
    REGISTERED {
        #[serde(rename = "gymId")]
        gym_id: Option<String>,
    },
    SCAN_RESULT {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(default)]
        result: Option<ScanResultData>,
        // In alcuni casi la VPS invia i campi flattened direttamente nel payload
        #[serde(flatten)]
        flat_result: Option<ScanResultData>,
    },
    OPEN_DOOR {
        #[serde(rename = "commandId")]
        command_id: Option<String>,
        #[serde(rename = "relaySeconds")]
        relay_seconds: Option<u8>,
    },
    CARDS_SYNC {
        #[serde(default)]
        cards: Vec<SyncedCard>,
    },
    PONG,
    #[serde(other)]
    OTHER,
}
