use chrono::Utc;
use gymflow_bridge::local::db::{AccessLogEntry, Card, LocalDatabase};

#[test]
fn test_sqlite_fallback_and_deduplication() {
    let db = LocalDatabase::open(":memory:").expect("Open in-memory db");

    // 1. Memorizza una tessera valida
    let now = Utc::now().timestamp();
    let card = Card {
        tag_uid: "A1B2C3D4".to_string(),
        member_id: "usr-999".to_string(),
        member_name: "Alessandro Rossi".to_string(),
        member_photo_url: None,
        subscription_expires_at: Some(now + 86400), // scade domani
        access_allowed: true,
        synced_at: now,
    };
    db.upsert_card(&card).expect("Upsert card");

    // 2. Verifica lookup
    let found = db.lookup_card("A1B2C3D4").expect("Lookup card").expect("Found card");
    assert_eq!(found.member_name, "Alessandro Rossi");
    assert!(found.access_allowed);

    // 3. Deduplicazione scansioni
    let dup1 = db.is_duplicate_scan("A1B2C3D4", 5).expect("Dedup check 1");
    assert!(!dup1, "La prima scansione non deve essere duplicata");
    let dup2 = db.is_duplicate_scan("A1B2C3D4", 5).expect("Dedup check 2");
    assert!(dup2, "La seconda scansione entro 5s deve essere considerata duplicata");

    // Altro tag non è duplicato
    let dup_other = db.is_duplicate_scan("99998888", 5).expect("Dedup other tag");
    assert!(!dup_other);

    // 4. Log access offline
    let log_id = db.log_access(&AccessLogEntry {
        id: None,
        tag_uid: "A1B2C3D4".to_string(),
        member_id: Some("usr-999".to_string()),
        member_name: Some("Alessandro Rossi".to_string()),
        scanned_at: now,
        result: "GRANTED".to_string(),
        reason: None,
        source: "LOCAL_FALLBACK".to_string(),
        door_opened: true,
        synced: false,
    }).expect("Log access");
    assert!(log_id > 0);

    // 5. Verifica log non sincronizzati
    let unsynced = db.get_unsynced_scans(10).expect("Get unsynced");
    assert_eq!(unsynced.len(), 1);
    assert_eq!(unsynced[0].tag_uid, "A1B2C3D4");
    assert_eq!(unsynced[0].source, "LOCAL_FALLBACK");
    assert!(!unsynced[0].synced);

    // 6. Marcatura come sincronizzato
    let marked = db.mark_scans_synced(&[unsynced[0].id.unwrap()]).expect("Mark synced");
    assert_eq!(marked, 1);

    let remaining_unsynced = db.count_unsynced_scans().expect("Count unsynced");
    assert_eq!(remaining_unsynced, 0);
}
